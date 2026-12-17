from django.db import models

from projects.models import Project
from users.models import User


class K8sGitLabSyncSource(models.Model):
    class MissingPolicies(models.TextChoices):
        DISABLE = "disable", "自动停用"
        KEEP = "keep", "保留不变"
        DELETE = "delete", "自动删除"

    class SyncStatuses(models.TextChoices):
        IDLE = "idle", "未同步"
        SUCCEEDED = "succeeded", "同步成功"
        SKIPPED = "skipped", "无变更"
        FAILED = "failed", "同步失败"

    name = models.CharField(max_length=128)
    slug = models.SlugField(max_length=64, unique=True)
    gitlab_base_url = models.CharField(max_length=512)
    repository_path = models.CharField(max_length=512)
    branch = models.CharField(max_length=128, default="main")
    file_path = models.CharField(max_length=512, default="k8s/config")
    encrypted_access_token = models.TextField(blank=True, default="")
    verify_ssl = models.BooleanField(default=True)
    context_include = models.JSONField(default=list, blank=True)
    context_exclude = models.JSONField(default=list, blank=True)
    missing_context_policy = models.CharField(
        max_length=16,
        choices=MissingPolicies.choices,
        default=MissingPolicies.DISABLE,
    )
    auto_test_connection = models.BooleanField(default=True)
    default_verify_cluster_ssl = models.BooleanField(default=True)
    last_commit_sha = models.CharField(max_length=64, blank=True, default="")
    last_content_sha256 = models.CharField(max_length=64, blank=True, default="")
    last_sync_status = models.CharField(
        max_length=16,
        choices=SyncStatuses.choices,
        default=SyncStatuses.IDLE,
    )
    last_sync_summary = models.CharField(max_length=512, blank=True, default="")
    last_sync_error = models.TextField(blank=True, default="")
    last_synced_at = models.DateTimeField(null=True, blank=True)
    enabled = models.BooleanField(default=True)
    created_at = models.DateTimeField(auto_now_add=True)
    updated_at = models.DateTimeField(auto_now=True)

    class Meta:
        ordering = ["name", "id"]

    def __str__(self) -> str:
        return f"K8sGitLabSyncSource<{self.slug}>"


class K8sCluster(models.Model):
    class Environments(models.TextChoices):
        DEV = "dev", "DEV"
        TEST = "test", "TEST"
        STAGING = "staging", "STAGING"
        PROD = "prod", "PROD"

    class AuthTypes(models.TextChoices):
        KUBECONFIG = "kubeconfig", "Kubeconfig"
        TOKEN = "token", "Bearer Token"
        IN_CLUSTER = "in_cluster", "In-Cluster"

    name = models.CharField(max_length=128)
    slug = models.SlugField(max_length=64, unique=True)
    environment = models.CharField(
        max_length=16,
        choices=Environments.choices,
        blank=True,
        default="",
    )
    auth_type = models.CharField(
        max_length=16,
        choices=AuthTypes.choices,
        default=AuthTypes.KUBECONFIG,
    )
    api_server = models.CharField(max_length=1024, blank=True, default="")
    kube_context = models.CharField(max_length=255, blank=True, default="")
    encrypted_kubeconfig = models.TextField(blank=True, default="")
    encrypted_token = models.TextField(blank=True, default="")
    encrypted_ca_cert = models.TextField(blank=True, default="")
    verify_ssl = models.BooleanField(default=True)
    default_namespace = models.CharField(max_length=128, blank=True, default="default")
    require_prod_confirm = models.BooleanField(default=True)
    allow_ai_write = models.BooleanField(default=False)
    is_default = models.BooleanField(default=False)
    enabled = models.BooleanField(default=True)
    description = models.TextField(blank=True, default="")
    last_version = models.CharField(max_length=64, blank=True, default="")
    last_node_count = models.PositiveIntegerField(default=0)
    last_latency_ms = models.PositiveIntegerField(null=True, blank=True)
    last_checked_at = models.DateTimeField(null=True, blank=True)
    sync_source = models.ForeignKey(
        K8sGitLabSyncSource,
        on_delete=models.SET_NULL,
        null=True,
        blank=True,
        related_name="clusters",
    )
    synced_context = models.CharField(max_length=255, blank=True, default="")
    synced_content_sha256 = models.CharField(max_length=64, blank=True, default="")
    last_synced_at = models.DateTimeField(null=True, blank=True)
    created_at = models.DateTimeField(auto_now_add=True)
    updated_at = models.DateTimeField(auto_now=True)

    class Meta:
        ordering = ["-is_default", "name", "id"]

    def __str__(self) -> str:
        return f"K8sCluster<{self.slug}:{self.environment}>"


class K8sProjectNamespaceBinding(models.Model):
    project = models.ForeignKey(
        Project,
        on_delete=models.CASCADE,
        related_name="k8s_namespace_bindings",
    )
    cluster = models.ForeignKey(
        K8sCluster,
        on_delete=models.CASCADE,
        related_name="project_bindings",
    )
    allowed_namespaces = models.JSONField(default=list, blank=True)
    default_namespace = models.CharField(max_length=128, blank=True, default="")
    allow_exec = models.BooleanField(default=True)
    allow_ai_write = models.BooleanField(default=False)
    created_at = models.DateTimeField(auto_now_add=True)
    updated_at = models.DateTimeField(auto_now=True)

    class Meta:
        unique_together = ("project", "cluster")
        ordering = ["project_id", "cluster_id"]


class K8sAuditLog(models.Model):
    class Sources(models.TextChoices):
        CONSOLE = "console", "控制台"
        WORKFLOW = "workflow", "工作流"
        MCP = "mcp", "MCP"
        SERVICE = "service", "跨插件服务"

    cluster = models.ForeignKey(
        K8sCluster,
        on_delete=models.SET_NULL,
        null=True,
        blank=True,
        related_name="audit_logs",
    )
    cluster_slug = models.CharField(max_length=64, blank=True, default="")
    project = models.ForeignKey(
        Project,
        on_delete=models.SET_NULL,
        null=True,
        blank=True,
        related_name="k8s_audit_logs",
    )
    operator = models.ForeignKey(
        User,
        on_delete=models.SET_NULL,
        null=True,
        blank=True,
        related_name="k8s_audit_logs",
    )
    source = models.CharField(max_length=16, choices=Sources.choices, default=Sources.CONSOLE)
    task_id = models.PositiveIntegerField(null=True, blank=True)
    namespace = models.CharField(max_length=128, blank=True, default="")
    resource_kind = models.CharField(max_length=64, blank=True, default="")
    resource_name = models.CharField(max_length=255, blank=True, default="")
    action = models.CharField(max_length=64)
    summary = models.CharField(max_length=512, blank=True, default="")
    before_snapshot = models.TextField(blank=True, default="")
    after_snapshot = models.TextField(blank=True, default="")
    succeeded = models.BooleanField(default=True)
    error_message = models.TextField(blank=True, default="")
    created_at = models.DateTimeField(auto_now_add=True)

    class Meta:
        ordering = ["-created_at", "-id"]
        indexes = [
            models.Index(fields=["cluster", "created_at"]),
            models.Index(fields=["namespace", "created_at"]),
            models.Index(fields=["action", "created_at"]),
        ]
