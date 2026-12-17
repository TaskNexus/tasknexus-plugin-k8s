from __future__ import annotations

import asyncio
import json
import threading
from urllib.parse import parse_qs

from asgiref.sync import sync_to_async
from channels.generic.websocket import AsyncWebsocketConsumer
from rest_framework_simplejwt.tokens import AccessToken
from users.models import User

from .client import open_pod_exec_stream
from .exceptions import K8sPluginError
from .models import K8sCluster
from .permissions import assert_namespace_allowed, record_audit_log, require_k8s_permission, resolve_project

RESIZE_CHANNEL = 4


def _resolve_ws_user(scope) -> User | None:
    scope_user = scope.get("user")
    if scope_user is not None and getattr(scope_user, "is_authenticated", False):
        return scope_user
    query_params = parse_qs(scope.get("query_string", b"").decode("utf-8"))
    raw_token = (query_params.get("token") or [""])[0].strip()
    if not raw_token:
        return None
    try:
        validated = AccessToken(raw_token)
        user_id = validated.get("user_id")
        return User.objects.filter(id=user_id, is_active=True).first()
    except Exception:
        return None


def _authorize_exec(user: User, cluster_id: int, namespace: str, project_id: str | None):
    project = resolve_project(project_id)
    require_k8s_permission(user, "k8s.exec", project)
    cluster = K8sCluster.objects.filter(id=cluster_id).first()
    if cluster is None:
        raise K8sPluginError("指定的 Kubernetes 集群不存在。", 404)
    effective_namespace = namespace or cluster.default_namespace or "default"
    assert_namespace_allowed(user, cluster, effective_namespace, project, require_exec=True)
    return cluster, project, effective_namespace


class PodExecConsumer(AsyncWebsocketConsumer):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self.bundle = None
        self.ws_client = None
        self.stop_event = threading.Event()
        self.reader_thread: threading.Thread | None = None

    async def connect(self):
        user = await sync_to_async(_resolve_ws_user)(self.scope)
        if user is None:
            await self.close(code=4401)
            return

        kwargs = self.scope["url_route"]["kwargs"]
        cluster_id = int(kwargs["cluster_id"])
        pod_name = str(kwargs["pod_name"])
        query_params = parse_qs(self.scope.get("query_string", b"").decode("utf-8"))
        namespace = (query_params.get("namespace") or [""])[0].strip()
        container = (query_params.get("container") or [""])[0].strip()
        project_id = (query_params.get("project_id") or [None])[0]

        try:
            cluster, project, effective_namespace = await sync_to_async(_authorize_exec)(
                user,
                cluster_id,
                namespace,
                project_id,
            )
            bundle, ws_client = await sync_to_async(open_pod_exec_stream)(
                cluster,
                effective_namespace,
                pod_name,
                container=container,
            )
        except K8sPluginError as error:
            await self.accept()
            await self.send(text_data=json.dumps({"type": "error", "detail": error.message}, ensure_ascii=False))
            await self.close(code=4403)
            return
        except Exception as error:
            await self.accept()
            await self.send(text_data=json.dumps({"type": "error", "detail": str(error)}, ensure_ascii=False))
            await self.close(code=4500)
            return

        self.bundle = bundle
        self.ws_client = ws_client
        await self.accept()
        await sync_to_async(record_audit_log)(
            cluster=cluster,
            project=project,
            operator=user,
            action="pod.exec",
            namespace=effective_namespace,
            resource_kind="Pod",
            resource_name=pod_name,
            summary=f"进入容器 Web Exec 终端（容器：{container or '默认'}）",
        )

        loop = asyncio.get_running_loop()

        def read_loop() -> None:
            try:
                while not self.stop_event.is_set() and self.ws_client.is_open():
                    self.ws_client.update(timeout=0.5)
                    if self.ws_client.peek_stdout():
                        output = self.ws_client.read_stdout()
                        asyncio.run_coroutine_threadsafe(
                            self.send(text_data=json.dumps({"type": "output", "data": output}, ensure_ascii=False)),
                            loop,
                        )
                    if self.ws_client.peek_stderr():
                        error_output = self.ws_client.read_stderr()
                        asyncio.run_coroutine_threadsafe(
                            self.send(text_data=json.dumps({"type": "output", "data": error_output}, ensure_ascii=False)),
                            loop,
                        )
            finally:
                asyncio.run_coroutine_threadsafe(self.close(), loop)

        self.reader_thread = threading.Thread(target=read_loop, daemon=True)
        self.reader_thread.start()

    async def receive(self, text_data: str | None = None, bytes_data: bytes | None = None):
        if self.ws_client is None or not self.ws_client.is_open() or not text_data:
            return
        try:
            payload = json.loads(text_data)
        except ValueError:
            await sync_to_async(self.ws_client.write_stdin)(text_data)
            return
        message_type = payload.get("type")
        if message_type == "input":
            data = str(payload.get("data") or "")
            await sync_to_async(self.ws_client.write_stdin)(data)
        elif message_type == "resize":
            cols = max(20, int(payload.get("cols") or 80))
            rows = max(5, int(payload.get("rows") or 24))
            resize_payload = json.dumps({"Width": cols, "Height": rows})
            await sync_to_async(self.ws_client.write_channel)(RESIZE_CHANNEL, resize_payload)

    async def disconnect(self, close_code):
        self.stop_event.set()
        if self.ws_client is not None:
            try:
                self.ws_client.close()
            except Exception:
                pass
        if self.bundle is not None:
            try:
                self.bundle.close()
            except Exception:
                pass
