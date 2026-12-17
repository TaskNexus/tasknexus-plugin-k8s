from __future__ import annotations

from rest_framework import serializers

from plugin_system.crypto import encrypt_secret
from users.display import get_user_display_name

from .client import extract_kubeconfig_metadata
from .models import K8sAuditLog, K8sCluster, K8sProjectNamespaceBinding


class K8sClusterSerializer(serializers.ModelSerializer):
    kubeconfig = serializers.CharField(write_only=True, required=False, allow_blank=True)
    token = serializers.CharField(write_only=True, required=False, allow_blank=True)
    ca_cert = serializers.CharField(write_only=True, required=False, allow_blank=True)
    has_kubeconfig = serializers.SerializerMethodField()
    has_token = serializers.SerializerMethodField()
    has_ca_cert = serializers.SerializerMethodField()
    project_binding_count = serializers.SerializerMethodField()

    class Meta:
        model = K8sCluster
        fields = [
            "id",
            "name",
            "slug",
            "environment",
            "auth_type",
            "api_server",
            "kube_context",
            "kubeconfig",
            "token",
            "ca_cert",
            "has_kubeconfig",
            "has_token",
            "has_ca_cert",
            "verify_ssl",
            "default_namespace",
            "require_prod_confirm",
            "allow_ai_write",
            "is_default",
            "enabled",
            "description",
            "last_version",
            "last_node_count",
            "last_latency_ms",
            "last_checked_at",
            "project_binding_count",
            "created_at",
            "updated_at",
        ]
        read_only_fields = [
            "id",
            "has_kubeconfig",
            "has_token",
            "has_ca_cert",
            "last_version",
            "last_node_count",
            "last_latency_ms",
            "last_checked_at",
            "project_binding_count",
            "created_at",
            "updated_at",
        ]

    def get_has_kubeconfig(self, instance: K8sCluster) -> bool:
        return bool(instance.encrypted_kubeconfig)

    def get_has_token(self, instance: K8sCluster) -> bool:
        return bool(instance.encrypted_token)

    def get_has_ca_cert(self, instance: K8sCluster) -> bool:
        return bool(instance.encrypted_ca_cert)

    def get_project_binding_count(self, instance: K8sCluster) -> int:
        return instance.project_bindings.count()

    def validate(self, attrs: dict) -> dict:
        auth_type = attrs.get("auth_type", self.instance.auth_type if self.instance else K8sCluster.AuthTypes.KUBECONFIG)
        kubeconfig = attrs.get("kubeconfig")
        token = attrs.get("token")
        api_server = attrs.get("api_server", self.instance.api_server if self.instance else "")

        if auth_type == K8sCluster.AuthTypes.KUBECONFIG:
            if kubeconfig:
                metadata = extract_kubeconfig_metadata(kubeconfig)
                if not attrs.get("kube_context") and metadata["current_context"]:
                    attrs["kube_context"] = metadata["current_context"]
                if not api_server and metadata["api_server"]:
                    attrs["api_server"] = metadata["api_server"]
            elif self.instance is None or not self.instance.encrypted_kubeconfig:
                raise serializers.ValidationError({"kubeconfig": "Kubeconfig 接入模式必须提供 Kubeconfig 内容。"})
        elif auth_type == K8sCluster.AuthTypes.TOKEN:
            if not str(api_server or "").strip():
                raise serializers.ValidationError({"api_server": "Token 接入模式必须填写 API Server 地址。"})
            if not token and (self.instance is None or not self.instance.encrypted_token):
                raise serializers.ValidationError({"token": "Token 接入模式必须提供 Bearer Token。"})
        return attrs

    def create(self, validated_data: dict) -> K8sCluster:
        kubeconfig = validated_data.pop("kubeconfig", "")
        token = validated_data.pop("token", "")
        ca_cert = validated_data.pop("ca_cert", "")
        if kubeconfig:
            validated_data["encrypted_kubeconfig"] = encrypt_secret(kubeconfig)
        if token:
            validated_data["encrypted_token"] = encrypt_secret(token)
        if ca_cert:
            validated_data["encrypted_ca_cert"] = encrypt_secret(ca_cert)
        if validated_data.get("is_default"):
            K8sCluster.objects.filter(is_default=True).update(is_default=False)
        return K8sCluster.objects.create(**validated_data)

    def update(self, instance: K8sCluster, validated_data: dict) -> K8sCluster:
        kubeconfig = validated_data.pop("kubeconfig", None)
        token = validated_data.pop("token", None)
        ca_cert = validated_data.pop("ca_cert", None)
        if kubeconfig:
            instance.encrypted_kubeconfig = encrypt_secret(kubeconfig)
        if token:
            instance.encrypted_token = encrypt_secret(token)
        if ca_cert:
            instance.encrypted_ca_cert = encrypt_secret(ca_cert)
        if validated_data.get("is_default"):
            K8sCluster.objects.exclude(id=instance.id).filter(is_default=True).update(is_default=False)
        for field_name, field_value in validated_data.items():
            setattr(instance, field_name, field_value)
        instance.save()
        return instance


class K8sProjectNamespaceBindingSerializer(serializers.ModelSerializer):
    project_name = serializers.CharField(source="project.name", read_only=True)
    cluster_name = serializers.CharField(source="cluster.name", read_only=True)
    cluster_slug = serializers.CharField(source="cluster.slug", read_only=True)
    cluster_environment = serializers.CharField(source="cluster.environment", read_only=True)

    class Meta:
        model = K8sProjectNamespaceBinding
        fields = [
            "id",
            "project",
            "project_name",
            "cluster",
            "cluster_name",
            "cluster_slug",
            "cluster_environment",
            "allowed_namespaces",
            "default_namespace",
            "allow_exec",
            "allow_ai_write",
            "created_at",
            "updated_at",
        ]
        read_only_fields = [
            "id",
            "project_name",
            "cluster_name",
            "cluster_slug",
            "cluster_environment",
            "created_at",
            "updated_at",
        ]

    def validate_allowed_namespaces(self, value: object) -> list[str]:
        if not isinstance(value, list):
            raise serializers.ValidationError("允许的命名空间列表必须是数组。")
        cleaned = [str(item).strip() for item in value if str(item).strip()]
        if not cleaned:
            raise serializers.ValidationError("请至少授权一个命名空间或匹配前缀。")
        return list(dict.fromkeys(cleaned))


class K8sAuditLogSerializer(serializers.ModelSerializer):
    operator_name = serializers.SerializerMethodField()
    project_name = serializers.SerializerMethodField()

    class Meta:
        model = K8sAuditLog
        fields = [
            "id",
            "cluster",
            "cluster_slug",
            "project",
            "project_name",
            "operator",
            "operator_name",
            "source",
            "task_id",
            "namespace",
            "resource_kind",
            "resource_name",
            "action",
            "summary",
            "before_snapshot",
            "after_snapshot",
            "succeeded",
            "error_message",
            "created_at",
        ]

    def get_operator_name(self, instance: K8sAuditLog) -> str:
        if instance.operator is None:
            return "系统"
        return get_user_display_name(instance.operator)

    def get_project_name(self, instance: K8sAuditLog) -> str:
        return instance.project.name if instance.project else ""
