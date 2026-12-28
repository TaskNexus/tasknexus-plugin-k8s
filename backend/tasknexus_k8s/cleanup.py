from __future__ import annotations

from datetime import timedelta

from django.db import transaction

from plugin_system.base import PluginCleanupProvider, PluginCleanupResult
from time_utils.utils import now

from .models import K8sAuditLog


def _iter_chunks(items: list[int], chunk_size: int):
    step = max(1, chunk_size)
    for start in range(0, len(items), step):
        yield items[start : start + step]


def preview_audit_logs(
    retention_days: int,
    keep_min: int,
    max_items: int,
) -> PluginCleanupResult:
    cutoff = now() - timedelta(days=retention_days)
    candidate_ids = list(
        K8sAuditLog.objects.filter(created_at__lt=cutoff)
        .order_by("created_at", "id")
        .values_list("id", flat=True)[:max_items]
    )
    return PluginCleanupResult(deleted_count=len(candidate_ids))


def execute_audit_logs(
    retention_days: int,
    keep_min: int,
    batch_size: int,
    max_items: int,
) -> PluginCleanupResult:
    cutoff = now() - timedelta(days=retention_days)
    candidate_ids = list(
        K8sAuditLog.objects.filter(created_at__lt=cutoff)
        .order_by("created_at", "id")
        .values_list("id", flat=True)[:max_items]
    )
    deleted_count = 0
    for chunk in _iter_chunks(candidate_ids, batch_size):
        with transaction.atomic():
            K8sAuditLog.objects.filter(id__in=chunk).delete()
        deleted_count += len(chunk)
    return PluginCleanupResult(deleted_count=deleted_count)


def build_k8s_cleanup_providers() -> list[PluginCleanupProvider]:
    return [
        PluginCleanupProvider(
            key="audit_logs",
            name_zh="Kubernetes 操作审计日志",
            name_en="Kubernetes Audit Logs",
            description_zh="清理超过保留天数的集群变更、扩缩容、YAML 应用与终端操作审计日志。",
            description_en="Delete Kubernetes cluster operation audit logs past retention.",
            preview=preview_audit_logs,
            execute=execute_audit_logs,
            default_enabled=True,
            default_retention_days=90,
            min_retention_days=7,
            max_retention_days=3650,
            guard_note_zh="仅清理历史审计日志，不影响集群凭据、命名空间授权与线上工作负载。",
            guard_note_en="Only deletes historical audit logs; clusters and workloads remain untouched.",
        ),
    ]
