from __future__ import annotations

import base64
import copy
import fnmatch
import hashlib
import re
from dataclasses import dataclass
from typing import Any
from urllib.parse import quote

import requests
import yaml
from django.utils import timezone as django_timezone

from plugin_system.crypto import decrypt_secret, encrypt_secret

from .client import test_cluster_connection
from .exceptions import K8sPluginError
from .models import K8sCluster, K8sGitLabSyncSource
from .permissions import record_audit_log

SLUG_INVALID_PATTERN = re.compile(r"[^a-z0-9-]+")


@dataclass(frozen=True)
class SyncedContextEntry:
    context_name: str
    cluster_name: str
    api_server: str
    default_namespace: str
    is_current_context: bool
    kubeconfig_yaml: str
    content_sha256: str


def _normalize_slug(raw_value: str) -> str:
    cleaned = SLUG_INVALID_PATTERN.sub("-", raw_value.strip().lower()).strip("-")
    return (cleaned or "cluster")[:64]


def _allocate_unique_slug(base_value: str, exclude_id: int | None = None) -> str:
    base_slug = _normalize_slug(base_value)
    candidate = base_slug
    counter = 2
    while True:
        queryset = K8sCluster.objects.filter(slug=candidate)
        if exclude_id is not None:
            queryset = queryset.exclude(id=exclude_id)
        if not queryset.exists():
            return candidate
        suffix = f"-{counter}"
        candidate = f"{base_slug[: 64 - len(suffix)]}{suffix}"
        counter += 1


def _matches_patterns(value: str, patterns: list[str]) -> bool:
    for pattern in patterns:
        cleaned = str(pattern).strip()
        if not cleaned:
            continue
        if cleaned == "*" or cleaned == value or fnmatch.fnmatchcase(value, cleaned):
            return True
    return False


def fetch_gitlab_kubeconfig(source: K8sGitLabSyncSource) -> dict[str, str]:
    base_url = source.gitlab_base_url.strip().rstrip("/")
    repository_path = source.repository_path.strip().strip("/")
    file_path = source.file_path.strip().lstrip("/")
    branch = source.branch.strip() or "main"
    if not base_url or not repository_path or not file_path:
        raise K8sPluginError("GitLab 同步源缺少地址、仓库路径或文件路径配置。", 400)

    token = decrypt_secret(source.encrypted_access_token).strip() if source.encrypted_access_token else ""
    encoded_project = quote(repository_path, safe="")
    encoded_file = quote(file_path, safe="")
    request_url = f"{base_url}/api/v4/projects/{encoded_project}/repository/files/{encoded_file}"
    headers = {"PRIVATE-TOKEN": token} if token else {}

    try:
        response = requests.get(
            request_url,
            headers=headers,
            params={"ref": branch},
            timeout=15,
            verify=source.verify_ssl,
        )
    except requests.RequestException as error:
        raise K8sPluginError(f"连接 GitLab 拉取 kubeconfig 失败：{error}", 502) from error

    if response.status_code in (401, 403):
        raise K8sPluginError("GitLab 凭据认证失败或缺少仓库读取权限（read_repository / read_api）。", response.status_code)
    if response.status_code == 404:
        raise K8sPluginError(f"未在 GitLab 仓库 {repository_path}（分支 {branch}）中找到文件 {file_path}。", 404)
    if response.status_code != 200:
        raise K8sPluginError(f"从 GitLab 获取文件失败（HTTP {response.status_code}）。", 502)

    payload = response.json()
    raw_content = payload.get("content") or ""
    encoding_name = str(payload.get("encoding") or "base64").lower()
    if encoding_name == "base64":
        try:
            decoded_text = base64.b64decode(raw_content).decode("utf-8")
        except Exception as error:
            raise K8sPluginError(f"解码 GitLab kubeconfig 文件失败：{error}", 400) from error
    else:
        decoded_text = str(raw_content)

    commit_sha = str(payload.get("last_commit_id") or payload.get("commit_id") or "")
    content_sha256 = hashlib.sha256(decoded_text.encode("utf-8")).hexdigest()
    return {
        "content": decoded_text,
        "commit_sha": commit_sha,
        "content_sha256": content_sha256,
    }


def split_kubeconfig_by_context(
    raw_yaml: str,
    include_patterns: list[str] | None = None,
    exclude_patterns: list[str] | None = None,
) -> list[SyncedContextEntry]:
    try:
        parsed = yaml.safe_load(raw_yaml)
    except yaml.YAMLError as error:
        raise K8sPluginError(f"远端 kubeconfig YAML 解析失败：{error}", 400) from error
    if not isinstance(parsed, dict) or not parsed.get("contexts"):
        raise K8sPluginError("远端 kubeconfig 缺少有效的 contexts 定义。", 400)

    clusters_by_name = {
        str(item["name"]): item
        for item in (parsed.get("clusters") or [])
        if isinstance(item, dict) and item.get("name")
    }
    users_by_name = {
        str(item["name"]): item
        for item in (parsed.get("users") or [])
        if isinstance(item, dict) and item.get("name")
    }
    current_context = str(parsed.get("current-context") or "")
    includes = [str(item).strip() for item in (include_patterns or []) if str(item).strip()]
    excludes = [str(item).strip() for item in (exclude_patterns or []) if str(item).strip()]

    entries: list[SyncedContextEntry] = []
    for raw_context in parsed.get("contexts") or []:
        if not isinstance(raw_context, dict) or not raw_context.get("name"):
            continue
        context_name = str(raw_context["name"]).strip()
        if includes and not _matches_patterns(context_name, includes):
            continue
        if excludes and _matches_patterns(context_name, excludes):
            continue

        context_body = raw_context.get("context") or {}
        if not isinstance(context_body, dict):
            continue
        cluster_name = str(context_body.get("cluster") or "").strip()
        user_name = str(context_body.get("user") or "").strip()
        default_namespace = str(context_body.get("namespace") or "").strip() or "default"

        cluster_entry = clusters_by_name.get(cluster_name)
        if cluster_entry is None:
            raise K8sPluginError(f"Context {context_name} 引用的集群 {cluster_name} 不存在。", 400)
        user_entry = users_by_name.get(user_name)

        single_document: dict[str, Any] = {
            "apiVersion": str(parsed.get("apiVersion") or "v1"),
            "kind": "Config",
            "current-context": context_name,
            "preferences": copy.deepcopy(parsed.get("preferences") or {}),
            "clusters": [copy.deepcopy(cluster_entry)],
            "contexts": [copy.deepcopy(raw_context)],
            "users": [copy.deepcopy(user_entry)] if user_entry is not None else [],
        }
        single_yaml = yaml.safe_dump(single_document, allow_unicode=True, sort_keys=False)
        api_server = str((cluster_entry.get("cluster") or {}).get("server") or "")
        entries.append(
            SyncedContextEntry(
                context_name=context_name,
                cluster_name=cluster_name,
                api_server=api_server,
                default_namespace=default_namespace,
                is_current_context=context_name == current_context,
                kubeconfig_yaml=single_yaml,
                content_sha256=hashlib.sha256(single_yaml.encode("utf-8")).hexdigest(),
            )
        )

    if not entries:
        raise K8sPluginError("过滤后没有可同步的 Kubernetes Context。", 400)
    return entries


def sync_gitlab_source(
    source: K8sGitLabSyncSource,
    *,
    operator=None,
    force: bool = False,
) -> dict[str, Any]:
    synced_at = django_timezone.now()
    try:
        fetched = fetch_gitlab_kubeconfig(source)
        entries = split_kubeconfig_by_context(
            fetched["content"],
            include_patterns=list(source.context_include or []),
            exclude_patterns=list(source.context_exclude or []),
        )
    except K8sPluginError as error:
        source.last_sync_status = K8sGitLabSyncSource.SyncStatuses.FAILED
        source.last_sync_error = error.message
        source.last_sync_summary = error.message[:512]
        source.last_synced_at = synced_at
        source.save(
            update_fields=[
                "last_sync_status",
                "last_sync_error",
                "last_sync_summary",
                "last_synced_at",
                "updated_at",
            ]
        )
        record_audit_log(
            cluster=None,
            operator=operator,
            action="gitlab_sync.run",
            resource_kind="K8sGitLabSyncSource",
            resource_name=source.slug,
            summary=f"GitLab 同步源 {source.name} 同步失败",
            succeeded=False,
            error_message=error.message,
        )
        raise

    existing_by_context = {
        cluster.synced_context: cluster
        for cluster in K8sCluster.objects.filter(sync_source=source)
        if cluster.synced_context
    }
    remote_contexts = {entry.context_name for entry in entries}

    if (
        not force
        and source.last_content_sha256 == fetched["content_sha256"]
        and remote_contexts.issubset(existing_by_context.keys())
    ):
        summary = f"远端配置无变更（{len(entries)} 个集群均为最新）"
        source.last_commit_sha = fetched["commit_sha"]
        source.last_sync_status = K8sGitLabSyncSource.SyncStatuses.SKIPPED
        source.last_sync_summary = summary
        source.last_sync_error = ""
        source.last_synced_at = synced_at
        source.save(
            update_fields=[
                "last_commit_sha",
                "last_sync_status",
                "last_sync_summary",
                "last_sync_error",
                "last_synced_at",
                "updated_at",
            ]
        )
        return {
            "status": "skipped",
            "commit_sha": fetched["commit_sha"],
            "created": [],
            "updated": [],
            "unchanged": sorted(remote_contexts),
            "disabled": [],
            "deleted": [],
            "connection_checks": [],
            "summary": summary,
        }

    created_names: list[str] = []
    updated_names: list[str] = []
    unchanged_names: list[str] = []
    disabled_names: list[str] = []
    deleted_names: list[str] = []
    changed_clusters: list[K8sCluster] = []

    has_default_cluster = K8sCluster.objects.filter(is_default=True).exists()

    for entry in entries:
        cluster = existing_by_context.get(entry.context_name)
        if cluster is None:
            candidate_slug = _normalize_slug(entry.context_name)
            cluster = K8sCluster.objects.filter(slug=candidate_slug).first()

        if cluster is None:
            slug = _allocate_unique_slug(entry.context_name)
            should_be_default = not has_default_cluster and entry.is_current_context
            cluster = K8sCluster.objects.create(
                name=entry.context_name,
                slug=slug,
                environment="",
                auth_type=K8sCluster.AuthTypes.KUBECONFIG,
                api_server=entry.api_server,
                kube_context=entry.context_name,
                encrypted_kubeconfig=encrypt_secret(entry.kubeconfig_yaml),
                verify_ssl=source.default_verify_cluster_ssl,
                default_namespace=entry.default_namespace,
                require_prod_confirm=True,
                allow_ai_write=False,
                is_default=should_be_default,
                enabled=True,
                sync_source=source,
                synced_context=entry.context_name,
                synced_content_sha256=entry.content_sha256,
                last_synced_at=synced_at,
            )
            if should_be_default:
                has_default_cluster = True
            created_names.append(entry.context_name)
            changed_clusters.append(cluster)
        elif (
            force
            or cluster.synced_content_sha256 != entry.content_sha256
            or cluster.sync_source_id != source.id
            or not cluster.enabled
        ):
            cluster.auth_type = K8sCluster.AuthTypes.KUBECONFIG
            cluster.api_server = entry.api_server
            cluster.kube_context = entry.context_name
            cluster.encrypted_kubeconfig = encrypt_secret(entry.kubeconfig_yaml)
            cluster.enabled = True
            cluster.sync_source = source
            cluster.synced_context = entry.context_name
            cluster.synced_content_sha256 = entry.content_sha256
            cluster.last_synced_at = synced_at
            cluster.save(
                update_fields=[
                    "auth_type",
                    "api_server",
                    "kube_context",
                    "encrypted_kubeconfig",
                    "enabled",
                    "sync_source",
                    "synced_context",
                    "synced_content_sha256",
                    "last_synced_at",
                    "updated_at",
                ]
            )
            updated_names.append(entry.context_name)
            changed_clusters.append(cluster)
        else:
            cluster.last_synced_at = synced_at
            cluster.save(update_fields=["last_synced_at", "updated_at"])
            unchanged_names.append(entry.context_name)

    for context_name, stale_cluster in existing_by_context.items():
        if context_name in remote_contexts:
            continue
        if source.missing_context_policy == K8sGitLabSyncSource.MissingPolicies.DELETE:
            deleted_names.append(context_name)
            stale_cluster.delete()
        elif source.missing_context_policy == K8sGitLabSyncSource.MissingPolicies.DISABLE:
            if stale_cluster.enabled:
                stale_cluster.enabled = False
                stale_cluster.save(update_fields=["enabled", "updated_at"])
                disabled_names.append(context_name)

    connection_checks: list[dict[str, Any]] = []
    if source.auto_test_connection:
        for cluster in changed_clusters:
            try:
                probe = test_cluster_connection(cluster)
                connection_checks.append(
                    {
                        "cluster": cluster.slug,
                        "connected": True,
                        "version": probe["version"],
                        "node_count": probe["node_count"],
                        "latency_ms": probe["latency_ms"],
                    }
                )
            except K8sPluginError as probe_error:
                connection_checks.append(
                    {
                        "cluster": cluster.slug,
                        "connected": False,
                        "error": probe_error.message,
                    }
                )

    summary_parts = [
        f"新增 {len(created_names)}",
        f"更新 {len(updated_names)}",
        f"未变 {len(unchanged_names)}",
    ]
    if disabled_names:
        summary_parts.append(f"停用 {len(disabled_names)}")
    if deleted_names:
        summary_parts.append(f"删除 {len(deleted_names)}")
    summary = "，".join(summary_parts)

    source.last_commit_sha = fetched["commit_sha"]
    source.last_content_sha256 = fetched["content_sha256"]
    source.last_sync_status = K8sGitLabSyncSource.SyncStatuses.SUCCEEDED
    source.last_sync_summary = summary
    source.last_sync_error = ""
    source.last_synced_at = synced_at
    source.save(
        update_fields=[
            "last_commit_sha",
            "last_content_sha256",
            "last_sync_status",
            "last_sync_summary",
            "last_sync_error",
            "last_synced_at",
            "updated_at",
        ]
    )

    record_audit_log(
        cluster=None,
        operator=operator,
        action="gitlab_sync.run",
        resource_kind="K8sGitLabSyncSource",
        resource_name=source.slug,
        summary=f"GitLab 同步源 {source.name}：{summary}",
    )
    return {
        "status": "succeeded",
        "commit_sha": fetched["commit_sha"],
        "created": created_names,
        "updated": updated_names,
        "unchanged": unchanged_names,
        "disabled": disabled_names,
        "deleted": deleted_names,
        "connection_checks": connection_checks,
        "summary": summary,
    }
