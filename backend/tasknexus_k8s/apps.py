from django.apps import AppConfig


class K8sConfig(AppConfig):
    default_auto_field = "django.db.models.BigAutoField"
    name = "tasknexus_k8s"
    label = "k8s"
    verbose_name = "Kubernetes"
