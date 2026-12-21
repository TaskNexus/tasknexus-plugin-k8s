from __future__ import annotations

import asyncio
import json
import threading
from typing import Any, AsyncIterator

from asgiref.sync import sync_to_async
from django.http import JsonResponse, StreamingHttpResponse
from rest_framework.exceptions import APIException
from rest_framework.request import Request
from rest_framework.settings import api_settings
from users.authentication import PersonalAccessTokenAuthentication

from .client import iter_pod_log_lines
from .exceptions import K8sPluginError
from .models import K8sCluster
from .permissions import assert_namespace_allowed, require_k8s_permission, resolve_project

KEEPALIVE_SECONDS = 15.0


def _authenticate_request(django_request) -> Any:
    drf_request = Request(django_request)
    authenticators = [PersonalAccessTokenAuthentication, *api_settings.DEFAULT_AUTHENTICATION_CLASSES]
    for authenticator_class in authenticators:
        try:
            result = authenticator_class().authenticate(drf_request)
        except APIException:
            continue
        if result is not None:
            user, _ = result
            if user is not None and getattr(user, "is_authenticated", False):
                return user
    return None


def _prepare_log_stream(user, cluster_id: int, namespace: str, project_id: str | None):
    project = resolve_project(project_id)
    require_k8s_permission(user, "k8s.logs", project)
    cluster = K8sCluster.objects.filter(id=cluster_id).first()
    if cluster is None:
        raise K8sPluginError("指定的 Kubernetes 集群不存在。", 404)
    effective_namespace = namespace or cluster.default_namespace or "default"
    assert_namespace_allowed(user, cluster, effective_namespace, project)
    return cluster, effective_namespace


def _format_sse(event_name: str, payload: dict[str, Any]) -> str:
    return f"event: {event_name}\ndata: {json.dumps(payload, ensure_ascii=False)}\n\n"


async def stream_pod_logs_view(request, cluster_id: int, pod_name: str):
    if request.method not in ("GET", "POST"):
        return JsonResponse({"detail": "仅支持 GET 或 POST 请求。"}, status=405)

    user = await sync_to_async(_authenticate_request)(request)
    if user is None:
        return JsonResponse({"detail": "未认证或凭据无效。"}, status=401)

    body_data: dict[str, Any] = {}
    if request.method == "POST" and request.body:
        try:
            parsed = json.loads(request.body.decode("utf-8"))
            if isinstance(parsed, dict):
                body_data = parsed
        except ValueError:
            return JsonResponse({"detail": "请求体不是有效的 JSON 对象。"}, status=400)

    def read_param(key: str, default: Any = "") -> Any:
        if key in body_data and body_data[key] not in (None, ""):
            return body_data[key]
        return request.GET.get(key, default)

    namespace = str(read_param("namespace", "")).strip()
    container = str(read_param("container", "")).strip()
    project_id = read_param("project_id", None)
    tail_lines = int(read_param("tail_lines", 200) or 200)
    previous = str(read_param("previous", "false")).lower() in ("1", "true", "yes")
    timestamps = str(read_param("timestamps", "true")).lower() not in ("0", "false", "no")
    follow = str(read_param("follow", "true")).lower() not in ("0", "false", "no")

    try:
        cluster, effective_namespace = await sync_to_async(_prepare_log_stream)(
            user,
            cluster_id,
            namespace,
            project_id,
        )
    except K8sPluginError as error:
        return JsonResponse({"detail": error.message}, status=error.status_code)
    except Exception as error:
        return JsonResponse({"detail": str(error)}, status=403)

    loop = asyncio.get_running_loop()
    queue: asyncio.Queue[tuple[str, dict[str, Any]] | None] = asyncio.Queue(maxsize=512)
    stop_event = threading.Event()

    def producer() -> None:
        line_number = 0
        try:
            for line in iter_pod_log_lines(
                cluster,
                effective_namespace,
                pod_name,
                container=container,
                tail_lines=tail_lines,
                previous=previous,
                timestamps=timestamps,
                follow=follow,
            ):
                if stop_event.is_set():
                    break
                line_number += 1
                asyncio.run_coroutine_threadsafe(
                    queue.put(("log", {"seq": line_number, "line": line})),
                    loop,
                ).result(timeout=10)
        except K8sPluginError as error:
            asyncio.run_coroutine_threadsafe(
                queue.put(("error", {"detail": error.message})),
                loop,
            ).result(timeout=5)
        except Exception as error:
            if not stop_event.is_set():
                asyncio.run_coroutine_threadsafe(
                    queue.put(("error", {"detail": f"日志流读取中断：{error}"})),
                    loop,
                ).result(timeout=5)
        finally:
            asyncio.run_coroutine_threadsafe(queue.put(None), loop)

    worker_thread = threading.Thread(target=producer, daemon=True)
    worker_thread.start()

    async def event_generator() -> AsyncIterator[str]:
        yield _format_sse(
            "ready",
            {
                "cluster": cluster.slug,
                "namespace": effective_namespace,
                "pod": pod_name,
                "container": container,
            },
        )
        try:
            while True:
                try:
                    item = await asyncio.wait_for(queue.get(), timeout=KEEPALIVE_SECONDS)
                except asyncio.TimeoutError:
                    yield ": keepalive\n\n"
                    continue
                if item is None:
                    yield _format_sse("done", {"pod": pod_name})
                    break
                event_name, payload = item
                yield _format_sse(event_name, payload)
        finally:
            stop_event.set()

    response = StreamingHttpResponse(event_generator(), content_type="text/event-stream; charset=utf-8")
    response["Cache-Control"] = "no-cache"
    response["X-Accel-Buffering"] = "no"
    return response


stream_pod_logs_view.csrf_exempt = True
