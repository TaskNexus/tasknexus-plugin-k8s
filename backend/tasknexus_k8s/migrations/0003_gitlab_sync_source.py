from django.db import migrations, models
import django.db.models.deletion


class Migration(migrations.Migration):
    dependencies = [
        ("k8s", "0002_optional_environment"),
    ]

    operations = [
        migrations.CreateModel(
            name="K8sGitLabSyncSource",
            fields=[
                ("id", models.BigAutoField(auto_created=True, primary_key=True, serialize=False, verbose_name="ID")),
                ("name", models.CharField(max_length=128)),
                ("slug", models.SlugField(max_length=64, unique=True)),
                ("gitlab_base_url", models.CharField(max_length=512)),
                ("repository_path", models.CharField(max_length=512)),
                ("branch", models.CharField(default="main", max_length=128)),
                ("file_path", models.CharField(default="k8s/config", max_length=512)),
                ("encrypted_access_token", models.TextField(blank=True, default="")),
                ("verify_ssl", models.BooleanField(default=True)),
                ("context_include", models.JSONField(blank=True, default=list)),
                ("context_exclude", models.JSONField(blank=True, default=list)),
                (
                    "missing_context_policy",
                    models.CharField(
                        choices=[("disable", "自动停用"), ("keep", "保留不变"), ("delete", "自动删除")],
                        default="disable",
                        max_length=16,
                    ),
                ),
                ("auto_test_connection", models.BooleanField(default=True)),
                ("default_verify_cluster_ssl", models.BooleanField(default=True)),
                ("last_commit_sha", models.CharField(blank=True, default="", max_length=64)),
                ("last_content_sha256", models.CharField(blank=True, default="", max_length=64)),
                (
                    "last_sync_status",
                    models.CharField(
                        choices=[
                            ("idle", "未同步"),
                            ("succeeded", "同步成功"),
                            ("skipped", "无变更"),
                            ("failed", "同步失败"),
                        ],
                        default="idle",
                        max_length=16,
                    ),
                ),
                ("last_sync_summary", models.CharField(blank=True, default="", max_length=512)),
                ("last_sync_error", models.TextField(blank=True, default="")),
                ("last_synced_at", models.DateTimeField(blank=True, null=True)),
                ("enabled", models.BooleanField(default=True)),
                ("created_at", models.DateTimeField(auto_now_add=True)),
                ("updated_at", models.DateTimeField(auto_now=True)),
            ],
            options={"ordering": ["name", "id"]},
        ),
        migrations.AddField(
            model_name="k8scluster",
            name="sync_source",
            field=models.ForeignKey(
                blank=True,
                null=True,
                on_delete=django.db.models.deletion.SET_NULL,
                related_name="clusters",
                to="k8s.k8sgitlabsyncsource",
            ),
        ),
        migrations.AddField(
            model_name="k8scluster",
            name="synced_context",
            field=models.CharField(blank=True, default="", max_length=255),
        ),
        migrations.AddField(
            model_name="k8scluster",
            name="synced_content_sha256",
            field=models.CharField(blank=True, default="", max_length=64),
        ),
        migrations.AddField(
            model_name="k8scluster",
            name="last_synced_at",
            field=models.DateTimeField(blank=True, null=True),
        ),
    ]
