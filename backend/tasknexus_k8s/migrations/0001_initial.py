from django.conf import settings
from django.db import migrations, models
import django.db.models.deletion


class Migration(migrations.Migration):
    initial = True

    dependencies = [
        ("projects", "0001_initial"),
        migrations.swappable_dependency(settings.AUTH_USER_MODEL),
    ]

    operations = [
        migrations.CreateModel(
            name="K8sCluster",
            fields=[
                ("id", models.BigAutoField(auto_created=True, primary_key=True, serialize=False, verbose_name="ID")),
                ("name", models.CharField(max_length=128)),
                ("slug", models.SlugField(max_length=64, unique=True)),
                (
                    "environment",
                    models.CharField(
                        choices=[("dev", "DEV"), ("test", "TEST"), ("staging", "STAGING"), ("prod", "PROD")],
                        default="dev",
                        max_length=16,
                    ),
                ),
                (
                    "auth_type",
                    models.CharField(
                        choices=[("kubeconfig", "Kubeconfig"), ("token", "Bearer Token"), ("in_cluster", "In-Cluster")],
                        default="kubeconfig",
                        max_length=16,
                    ),
                ),
                ("api_server", models.CharField(blank=True, default="", max_length=1024)),
                ("kube_context", models.CharField(blank=True, default="", max_length=255)),
                ("encrypted_kubeconfig", models.TextField(blank=True, default="")),
                ("encrypted_token", models.TextField(blank=True, default="")),
                ("encrypted_ca_cert", models.TextField(blank=True, default="")),
                ("verify_ssl", models.BooleanField(default=True)),
                ("default_namespace", models.CharField(blank=True, default="default", max_length=128)),
                ("require_prod_confirm", models.BooleanField(default=True)),
                ("allow_ai_write", models.BooleanField(default=False)),
                ("is_default", models.BooleanField(default=False)),
                ("enabled", models.BooleanField(default=True)),
                ("description", models.TextField(blank=True, default="")),
                ("last_version", models.CharField(blank=True, default="", max_length=64)),
                ("last_node_count", models.PositiveIntegerField(default=0)),
                ("last_latency_ms", models.PositiveIntegerField(blank=True, null=True)),
                ("last_checked_at", models.DateTimeField(blank=True, null=True)),
                ("created_at", models.DateTimeField(auto_now_add=True)),
                ("updated_at", models.DateTimeField(auto_now=True)),
            ],
            options={"ordering": ["-is_default", "name", "id"]},
        ),
        migrations.CreateModel(
            name="K8sProjectNamespaceBinding",
            fields=[
                ("id", models.BigAutoField(auto_created=True, primary_key=True, serialize=False, verbose_name="ID")),
                ("allowed_namespaces", models.JSONField(blank=True, default=list)),
                ("default_namespace", models.CharField(blank=True, default="", max_length=128)),
                ("allow_exec", models.BooleanField(default=True)),
                ("allow_ai_write", models.BooleanField(default=False)),
                ("created_at", models.DateTimeField(auto_now_add=True)),
                ("updated_at", models.DateTimeField(auto_now=True)),
                (
                    "cluster",
                    models.ForeignKey(
                        on_delete=django.db.models.deletion.CASCADE,
                        related_name="project_bindings",
                        to="k8s.k8scluster",
                    ),
                ),
                (
                    "project",
                    models.ForeignKey(
                        on_delete=django.db.models.deletion.CASCADE,
                        related_name="k8s_namespace_bindings",
                        to="projects.project",
                    ),
                ),
            ],
            options={
                "ordering": ["project_id", "cluster_id"],
                "unique_together": {("project", "cluster")},
            },
        ),
        migrations.CreateModel(
            name="K8sAuditLog",
            fields=[
                ("id", models.BigAutoField(auto_created=True, primary_key=True, serialize=False, verbose_name="ID")),
                ("cluster_slug", models.CharField(blank=True, default="", max_length=64)),
                (
                    "source",
                    models.CharField(
                        choices=[("console", "控制台"), ("workflow", "工作流"), ("mcp", "MCP"), ("service", "跨插件服务")],
                        default="console",
                        max_length=16,
                    ),
                ),
                ("task_id", models.PositiveIntegerField(blank=True, null=True)),
                ("namespace", models.CharField(blank=True, default="", max_length=128)),
                ("resource_kind", models.CharField(blank=True, default="", max_length=64)),
                ("resource_name", models.CharField(blank=True, default="", max_length=255)),
                ("action", models.CharField(max_length=64)),
                ("summary", models.CharField(blank=True, default="", max_length=512)),
                ("before_snapshot", models.TextField(blank=True, default="")),
                ("after_snapshot", models.TextField(blank=True, default="")),
                ("succeeded", models.BooleanField(default=True)),
                ("error_message", models.TextField(blank=True, default="")),
                ("created_at", models.DateTimeField(auto_now_add=True)),
                (
                    "cluster",
                    models.ForeignKey(
                        blank=True,
                        null=True,
                        on_delete=django.db.models.deletion.SET_NULL,
                        related_name="audit_logs",
                        to="k8s.k8scluster",
                    ),
                ),
                (
                    "operator",
                    models.ForeignKey(
                        blank=True,
                        null=True,
                        on_delete=django.db.models.deletion.SET_NULL,
                        related_name="k8s_audit_logs",
                        to=settings.AUTH_USER_MODEL,
                    ),
                ),
                (
                    "project",
                    models.ForeignKey(
                        blank=True,
                        null=True,
                        on_delete=django.db.models.deletion.SET_NULL,
                        related_name="k8s_audit_logs",
                        to="projects.project",
                    ),
                ),
            ],
            options={"ordering": ["-created_at", "-id"]},
        ),
        migrations.AddIndex(
            model_name="k8sauditlog",
            index=models.Index(fields=["cluster", "created_at"], name="k8s_k8saudi_cluster_67d1b9_idx"),
        ),
        migrations.AddIndex(
            model_name="k8sauditlog",
            index=models.Index(fields=["namespace", "created_at"], name="k8s_k8saudi_namespa_e29cc2_idx"),
        ),
        migrations.AddIndex(
            model_name="k8sauditlog",
            index=models.Index(fields=["action", "created_at"], name="k8s_k8saudi_action_0c0a0b_idx"),
        ),
    ]
