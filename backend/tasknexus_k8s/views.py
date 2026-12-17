from __future__ import annotations

from rest_framework import status
from rest_framework.permissions import IsAuthenticated
from rest_framework.response import Response
from rest_framework.settings import api_settings
from rest_framework.views import APIView

from config.pagination import StandardResultsSetPagination

from .authentication import OptionalPersonalAccessTokenAuthentication

from .client import (
    apply_manifest_yaml,
    cordon_node,
    delete_pod,
    delete_resource,
    diagnose_workload,
    extract_kubeconfig_metadata,
    get_cluster_overview,
    get_pod_logs,
    get_resource_yaml,
    get_workload_detail,
    list_configmaps,
    list_cronjobs,
    list_events,
    list_ingresses,
    list_jobs,
    list_namespaces,
    list_nodes,
    list_pods,
    list_secrets,
    list_services,
    list_workloads,
    restart_workload,
    run_job,
    scale_workload,
    set_workload_images,
    test_cluster_connection,
    trigger_cronjob,
    undo_workload_rollout,
    update_configmap,
)
from .exceptions import K8sPluginError
from .gitlab_sync import sync_gitlab_source
from .models import K8sAuditLog, K8sCluster, K8sGitLabSyncSource, K8sProjectNamespaceBinding
from .permissions import (
    assert_namespace_allowed,
    assert_production_confirmation,
    filter_allowed_namespaces,
    is_platform_owner,
    record_audit_log,
    require_k8s_permission,
    resolve_project,
)
from .serializers import (
    K8sAuditLogSerializer,
    K8sClusterSerializer,
    K8sGitLabSyncSourceSerializer,
    K8sProjectNamespaceBindingSerializer,
)


def _error_response(error: K8sPluginError) -> Response:
    return Response({"detail": error.message}, status=error.status_code)


class K8sAPIView(APIView):
    authentication_classes = [
        OptionalPersonalAccessTokenAuthentication,
        *api_settings.DEFAULT_AUTHENTICATION_CLASSES,
    ]
    permission_classes = [IsAuthenticated]


def _get_cluster(cluster_id: int) -> K8sCluster:
    cluster = K8sCluster.objects.filter(id=cluster_id).first()
    if cluster is None:
        raise K8sPluginError("指定的 Kubernetes 集群不存在。", 404)
    return cluster


def _resolve_request_project(request):
    project_id = request.query_params.get("project_id")
    if project_id in (None, "") and isinstance(request.data, dict):
        project_id = request.data.get("project_id")
    return resolve_project(project_id)


def _resolve_namespace(request, cluster: K8sCluster, project) -> str:
    namespace = str(request.query_params.get("namespace") or "").strip()
    if not namespace and isinstance(request.data, dict):
        namespace = str(request.data.get("namespace") or "").strip()
    if not namespace:
        if project is not None:
            binding = K8sProjectNamespaceBinding.objects.filter(project=project, cluster=cluster).first()
            if binding and binding.default_namespace:
                namespace = binding.default_namespace
            elif binding and binding.allowed_namespaces:
                first_pattern = str(binding.allowed_namespaces[0]).strip()
                if "*" not in first_pattern:
                    namespace = first_pattern
        if not namespace:
            namespace = cluster.default_namespace or "default"
    return namespace


class K8sClusterListCreateView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def get(self, request):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.view", project)
            queryset = K8sCluster.objects.all()
            if project is not None and not is_platform_owner(request.user):
                cluster_ids = list(
                    K8sProjectNamespaceBinding.objects.filter(project=project).values_list("cluster_id", flat=True)
                )
                queryset = queryset.filter(id__in=cluster_ids, enabled=True)
            return Response(K8sClusterSerializer(queryset, many=True).data)
        except K8sPluginError as error:
            return _error_response(error)

    def post(self, request):
        require_k8s_permission(request.user, "k8s.manage")
        serializer = K8sClusterSerializer(data=request.data)
        serializer.is_valid(raise_exception=True)
        cluster = serializer.save()
        record_audit_log(
            cluster=cluster,
            operator=request.user,
            action="cluster.create",
            resource_kind="K8sCluster",
            resource_name=cluster.slug,
            summary=f"接入集群 {cluster.name}（{cluster.environment}）",
        )
        return Response(K8sClusterSerializer(cluster).data, status=status.HTTP_201_CREATED)


class K8sClusterDetailView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def get(self, request, cluster_id: int):
        require_k8s_permission(request.user, "k8s.view")
        try:
            cluster = _get_cluster(cluster_id)
        except K8sPluginError as error:
            return _error_response(error)
        return Response(K8sClusterSerializer(cluster).data)

    def patch(self, request, cluster_id: int):
        require_k8s_permission(request.user, "k8s.manage")
        try:
            cluster = _get_cluster(cluster_id)
        except K8sPluginError as error:
            return _error_response(error)
        serializer = K8sClusterSerializer(cluster, data=request.data, partial=True)
        serializer.is_valid(raise_exception=True)
        cluster = serializer.save()
        record_audit_log(
            cluster=cluster,
            operator=request.user,
            action="cluster.update",
            resource_kind="K8sCluster",
            resource_name=cluster.slug,
            summary=f"更新集群配置 {cluster.name}",
        )
        return Response(K8sClusterSerializer(cluster).data)

    def delete(self, request, cluster_id: int):
        require_k8s_permission(request.user, "k8s.manage")
        try:
            cluster = _get_cluster(cluster_id)
        except K8sPluginError as error:
            return _error_response(error)
        slug = cluster.slug
        name = cluster.name
        cluster.delete()
        record_audit_log(
            cluster=None,
            operator=request.user,
            action="cluster.delete",
            resource_kind="K8sCluster",
            resource_name=slug,
            summary=f"移除集群 {name}",
        )
        return Response(status=status.HTTP_204_NO_CONTENT)


class K8sClusterParseKubeconfigView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def post(self, request):
        require_k8s_permission(request.user, "k8s.manage")
        raw_text = str(request.data.get("kubeconfig") or "")
        try:
            return Response(extract_kubeconfig_metadata(raw_text))
        except K8sPluginError as error:
            return _error_response(error)


class K8sClusterTestView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def post(self, request, cluster_id: int):
        require_k8s_permission(request.user, "k8s.view")
        try:
            cluster = _get_cluster(cluster_id)
            result = test_cluster_connection(cluster)
            return Response(result)
        except K8sPluginError as error:
            return _error_response(error)


class K8sBindingListCreateView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def get(self, request):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.view", project)
            queryset = K8sProjectNamespaceBinding.objects.select_related("project", "cluster")
            if project is not None:
                queryset = queryset.filter(project=project)
            cluster_id = request.query_params.get("cluster_id")
            if cluster_id:
                queryset = queryset.filter(cluster_id=int(cluster_id))
            return Response(K8sProjectNamespaceBindingSerializer(queryset, many=True).data)
        except K8sPluginError as error:
            return _error_response(error)

    def post(self, request):
        require_k8s_permission(request.user, "k8s.manage")
        serializer = K8sProjectNamespaceBindingSerializer(data=request.data)
        serializer.is_valid(raise_exception=True)
        binding = serializer.save()
        record_audit_log(
            cluster=binding.cluster,
            project=binding.project,
            operator=request.user,
            action="binding.create",
            resource_kind="K8sProjectNamespaceBinding",
            resource_name=f"{binding.project_id}:{binding.cluster.slug}",
            summary=f"授权项目 {binding.project.name} 访问命名空间 {', '.join(binding.allowed_namespaces)}",
        )
        return Response(K8sProjectNamespaceBindingSerializer(binding).data, status=status.HTTP_201_CREATED)


class K8sBindingDetailView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def patch(self, request, binding_id: int):
        require_k8s_permission(request.user, "k8s.manage")
        binding = K8sProjectNamespaceBinding.objects.filter(id=binding_id).first()
        if binding is None:
            return Response({"detail": "项目命名空间授权记录不存在。"}, status=status.HTTP_404_NOT_FOUND)
        serializer = K8sProjectNamespaceBindingSerializer(binding, data=request.data, partial=True)
        serializer.is_valid(raise_exception=True)
        binding = serializer.save()
        record_audit_log(
            cluster=binding.cluster,
            project=binding.project,
            operator=request.user,
            action="binding.update",
            resource_kind="K8sProjectNamespaceBinding",
            resource_name=f"{binding.project_id}:{binding.cluster.slug}",
            summary=f"更新项目 {binding.project.name} 命名空间授权为 {', '.join(binding.allowed_namespaces)}",
        )
        return Response(K8sProjectNamespaceBindingSerializer(binding).data)

    def delete(self, request, binding_id: int):
        require_k8s_permission(request.user, "k8s.manage")
        binding = K8sProjectNamespaceBinding.objects.select_related("cluster", "project").filter(id=binding_id).first()
        if binding is None:
            return Response({"detail": "项目命名空间授权记录不存在。"}, status=status.HTTP_404_NOT_FOUND)
        record_audit_log(
            cluster=binding.cluster,
            project=binding.project,
            operator=request.user,
            action="binding.delete",
            resource_kind="K8sProjectNamespaceBinding",
            resource_name=f"{binding.project_id}:{binding.cluster.slug}",
            summary=f"撤销项目 {binding.project.name} 对集群 {binding.cluster.name} 的访问授权",
        )
        binding.delete()
        return Response(status=status.HTTP_204_NO_CONTENT)


class K8sProjectBindingsView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def get(self, request, project_id: int):
        try:
            project = resolve_project(project_id)
            require_k8s_permission(request.user, "k8s.view", project)
            queryset = K8sProjectNamespaceBinding.objects.select_related("project", "cluster").filter(project=project)
            return Response(K8sProjectNamespaceBindingSerializer(queryset, many=True).data)
        except K8sPluginError as error:
            return _error_response(error)

    def put(self, request, project_id: int):
        try:
            project = resolve_project(project_id)
            require_k8s_permission(request.user, "k8s.manage")
            raw_items = request.data.get("bindings")
            if not isinstance(raw_items, list):
                raise K8sPluginError("请求体必须包含 bindings 数组。", 400)
            kept_ids: list[int] = []
            for item in raw_items:
                payload = dict(item)
                payload["project"] = project.id
                cluster_id = payload.get("cluster")
                existing = K8sProjectNamespaceBinding.objects.filter(project=project, cluster_id=cluster_id).first()
                serializer = K8sProjectNamespaceBindingSerializer(existing, data=payload)
                serializer.is_valid(raise_exception=True)
                saved = serializer.save()
                kept_ids.append(saved.id)
            K8sProjectNamespaceBinding.objects.filter(project=project).exclude(id__in=kept_ids).delete()
            updated = K8sProjectNamespaceBinding.objects.select_related("project", "cluster").filter(project=project)
            return Response(K8sProjectNamespaceBindingSerializer(updated, many=True).data)
        except K8sPluginError as error:
            return _error_response(error)


class K8sNamespacesView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def get(self, request, cluster_id: int):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.view", project)
            cluster = _get_cluster(cluster_id)
            namespaces = list_namespaces(cluster)
            allowed = filter_allowed_namespaces(request.user, cluster, namespaces, project)
            return Response({"namespaces": allowed, "default_namespace": _resolve_namespace(request, cluster, project)})
        except K8sPluginError as error:
            return _error_response(error)


class K8sOverviewView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def get(self, request, cluster_id: int):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.view", project)
            cluster = _get_cluster(cluster_id)
            namespace = _resolve_namespace(request, cluster, project)
            assert_namespace_allowed(request.user, cluster, namespace, project)
            overview = get_cluster_overview(cluster, namespace)
            recent_changes = K8sAuditLog.objects.filter(cluster=cluster, namespace=namespace).count()
            overview["recent_change_count"] = recent_changes
            return Response(overview)
        except K8sPluginError as error:
            return _error_response(error)


class K8sNodesView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def get(self, request, cluster_id: int):
        try:
            require_k8s_permission(request.user, "k8s.view")
            cluster = _get_cluster(cluster_id)
            return Response({"nodes": list_nodes(cluster)})
        except K8sPluginError as error:
            return _error_response(error)


class K8sNodeCordonView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def post(self, request, cluster_id: int, node_name: str):
        try:
            require_k8s_permission(request.user, "k8s.manage")
            cluster = _get_cluster(cluster_id)
            unschedulable = bool(request.data.get("unschedulable", True))
            result = cordon_node(cluster, node_name, unschedulable)
            record_audit_log(
                cluster=cluster,
                operator=request.user,
                action="node.cordon" if unschedulable else "node.uncordon",
                resource_kind="Node",
                resource_name=node_name,
                summary=f"{'禁止调度' if unschedulable else '恢复调度'}节点 {node_name}",
            )
            return Response(result)
        except K8sPluginError as error:
            return _error_response(error)


class K8sWorkloadsView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def get(self, request, cluster_id: int):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.view", project)
            cluster = _get_cluster(cluster_id)
            namespace = _resolve_namespace(request, cluster, project)
            kind = str(request.query_params.get("kind") or "Deployment")
            assert_namespace_allowed(request.user, cluster, namespace, project)
            items = list_workloads(cluster, namespace, kind)
            return Response({"namespace": namespace, "kind": kind, "items": items})
        except K8sPluginError as error:
            return _error_response(error)


class K8sWorkloadDetailView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def get(self, request, cluster_id: int, kind: str, name: str):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.view", project)
            cluster = _get_cluster(cluster_id)
            namespace = _resolve_namespace(request, cluster, project)
            assert_namespace_allowed(request.user, cluster, namespace, project)
            return Response(get_workload_detail(cluster, namespace, kind, name))
        except K8sPluginError as error:
            return _error_response(error)

    def delete(self, request, cluster_id: int, kind: str, name: str):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.delete", project)
            cluster = _get_cluster(cluster_id)
            namespace = _resolve_namespace(request, cluster, project)
            assert_namespace_allowed(request.user, cluster, namespace, project)
            confirm_name = str(request.data.get("confirm_name") or request.query_params.get("confirm_name") or "")
            assert_production_confirmation(cluster, name, confirm_name)
            before_yaml = get_resource_yaml(cluster, namespace, kind, name)
            result = delete_resource(cluster, namespace, kind, name)
            record_audit_log(
                cluster=cluster,
                project=project,
                operator=request.user,
                action="workload.delete",
                namespace=namespace,
                resource_kind=kind,
                resource_name=name,
                summary=f"删除 {kind}/{name}",
                before_snapshot=before_yaml,
            )
            return Response(result)
        except K8sPluginError as error:
            return _error_response(error)


class K8sWorkloadScaleView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def post(self, request, cluster_id: int, kind: str, name: str):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.operate", project)
            cluster = _get_cluster(cluster_id)
            namespace = _resolve_namespace(request, cluster, project)
            assert_namespace_allowed(request.user, cluster, namespace, project)
            replicas = int(request.data.get("replicas"))
            if replicas == 0:
                confirm_name = str(request.data.get("confirm_name") or "")
                assert_production_confirmation(cluster, name, confirm_name)
            result = scale_workload(cluster, namespace, kind, name, replicas)
            record_audit_log(
                cluster=cluster,
                project=project,
                operator=request.user,
                action="workload.scale",
                namespace=namespace,
                resource_kind=kind,
                resource_name=name,
                summary=f"调整 {kind}/{name} 副本数：{result['previous_replicas']} -> {replicas}",
            )
            return Response(result)
        except (TypeError, ValueError):
            return Response({"detail": "副本数必须是有效整数。"}, status=status.HTTP_400_BAD_REQUEST)
        except K8sPluginError as error:
            return _error_response(error)


class K8sWorkloadRestartView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def post(self, request, cluster_id: int, kind: str, name: str):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.operate", project)
            cluster = _get_cluster(cluster_id)
            namespace = _resolve_namespace(request, cluster, project)
            assert_namespace_allowed(request.user, cluster, namespace, project)
            result = restart_workload(cluster, namespace, kind, name)
            record_audit_log(
                cluster=cluster,
                project=project,
                operator=request.user,
                action="workload.restart",
                namespace=namespace,
                resource_kind=kind,
                resource_name=name,
                summary=f"触发 {kind}/{name} 滚动重启",
            )
            return Response(result)
        except K8sPluginError as error:
            return _error_response(error)


class K8sWorkloadSetImageView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def post(self, request, cluster_id: int, kind: str, name: str):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.operate", project)
            cluster = _get_cluster(cluster_id)
            namespace = _resolve_namespace(request, cluster, project)
            assert_namespace_allowed(request.user, cluster, namespace, project)
            container_images = request.data.get("images")
            if not isinstance(container_images, dict):
                container_name = str(request.data.get("container") or "").strip()
                image_value = str(request.data.get("image") or "").strip()
                if not container_name or not image_value:
                    raise K8sPluginError("请提供 container 与 image，或提供 images 映射对象。", 400)
                container_images = {container_name: image_value}
            change_cause = str(request.data.get("change_cause") or "")
            result = set_workload_images(cluster, namespace, kind, name, container_images, change_cause=change_cause)
            record_audit_log(
                cluster=cluster,
                project=project,
                operator=request.user,
                action="workload.set_image",
                namespace=namespace,
                resource_kind=kind,
                resource_name=name,
                summary=f"更新 {kind}/{name} 容器镜像：{', '.join(f'{key}={value}' for key, value in container_images.items())}",
                before_snapshot=str(result["previous_images"]),
                after_snapshot=str(result["updated_images"]),
            )
            return Response(result)
        except K8sPluginError as error:
            return _error_response(error)


class K8sWorkloadRollbackView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def post(self, request, cluster_id: int, kind: str, name: str):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.operate", project)
            cluster = _get_cluster(cluster_id)
            namespace = _resolve_namespace(request, cluster, project)
            assert_namespace_allowed(request.user, cluster, namespace, project)
            confirm_name = str(request.data.get("confirm_name") or "")
            assert_production_confirmation(cluster, name, confirm_name)
            raw_revision = request.data.get("revision")
            target_revision = int(raw_revision) if raw_revision not in (None, "") else None
            result = undo_workload_rollout(cluster, namespace, kind, name, target_revision=target_revision)
            record_audit_log(
                cluster=cluster,
                project=project,
                operator=request.user,
                action="workload.rollback",
                namespace=namespace,
                resource_kind=kind,
                resource_name=name,
                summary=f"回滚 {kind}/{name} 至 Revision #{result['rolled_back_to_revision']}",
            )
            return Response(result)
        except (TypeError, ValueError):
            return Response({"detail": "Revision 参数必须是正整数。"}, status=status.HTTP_400_BAD_REQUEST)
        except K8sPluginError as error:
            return _error_response(error)


class K8sWorkloadDiagnoseView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def get(self, request, cluster_id: int, kind: str, name: str):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.logs", project)
            cluster = _get_cluster(cluster_id)
            namespace = _resolve_namespace(request, cluster, project)
            assert_namespace_allowed(request.user, cluster, namespace, project)
            return Response(diagnose_workload(cluster, namespace, kind, name))
        except K8sPluginError as error:
            return _error_response(error)


class K8sPodsView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def get(self, request, cluster_id: int):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.view", project)
            cluster = _get_cluster(cluster_id)
            namespace = _resolve_namespace(request, cluster, project)
            label_selector = str(request.query_params.get("label_selector") or "")
            assert_namespace_allowed(request.user, cluster, namespace, project)
            return Response({"namespace": namespace, "items": list_pods(cluster, namespace, label_selector)})
        except K8sPluginError as error:
            return _error_response(error)


class K8sPodDetailView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def delete(self, request, cluster_id: int, pod_name: str):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.delete", project)
            cluster = _get_cluster(cluster_id)
            namespace = _resolve_namespace(request, cluster, project)
            assert_namespace_allowed(request.user, cluster, namespace, project)
            confirm_name = str(request.data.get("confirm_name") or request.query_params.get("confirm_name") or "")
            assert_production_confirmation(cluster, pod_name, confirm_name)
            result = delete_pod(cluster, namespace, pod_name)
            record_audit_log(
                cluster=cluster,
                project=project,
                operator=request.user,
                action="pod.delete",
                namespace=namespace,
                resource_kind="Pod",
                resource_name=pod_name,
                summary=f"删除/重建 Pod {pod_name}",
            )
            return Response(result)
        except K8sPluginError as error:
            return _error_response(error)


class K8sPodLogsView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def get(self, request, cluster_id: int, pod_name: str):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.logs", project)
            cluster = _get_cluster(cluster_id)
            namespace = _resolve_namespace(request, cluster, project)
            assert_namespace_allowed(request.user, cluster, namespace, project)
            container = str(request.query_params.get("container") or "")
            tail_lines = int(request.query_params.get("tail_lines") or 200)
            previous = str(request.query_params.get("previous") or "").lower() in ("1", "true", "yes")
            timestamps = str(request.query_params.get("timestamps") or "true").lower() not in ("0", "false", "no")
            logs = get_pod_logs(
                cluster,
                namespace,
                pod_name,
                container=container,
                tail_lines=tail_lines,
                previous=previous,
                timestamps=timestamps,
            )
            return Response({"pod": pod_name, "namespace": namespace, "container": container, "logs": logs})
        except K8sPluginError as error:
            return _error_response(error)


class K8sJobsView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def get(self, request, cluster_id: int):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.view", project)
            cluster = _get_cluster(cluster_id)
            namespace = _resolve_namespace(request, cluster, project)
            assert_namespace_allowed(request.user, cluster, namespace, project)
            return Response(
                {
                    "namespace": namespace,
                    "jobs": list_jobs(cluster, namespace),
                    "cronjobs": list_cronjobs(cluster, namespace),
                }
            )
        except K8sPluginError as error:
            return _error_response(error)

    def post(self, request, cluster_id: int):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.operate", project)
            cluster = _get_cluster(cluster_id)
            namespace = _resolve_namespace(request, cluster, project)
            assert_namespace_allowed(request.user, cluster, namespace, project)
            result = run_job(
                cluster,
                namespace,
                job_prefix=str(request.data.get("job_prefix") or "tasknexus-job"),
                manifest_yaml=str(request.data.get("manifest_yaml") or ""),
                source_deployment_name=str(request.data.get("source_deployment") or ""),
                source_container=str(request.data.get("source_container") or ""),
                image=str(request.data.get("image") or ""),
                args=request.data.get("args"),
                command=request.data.get("command"),
                run_mode=str(request.data.get("run_mode") or "auto"),
                watch_hash=str(request.data.get("watch_hash") or ""),
                state_annotation=str(request.data.get("state_annotation") or ""),
                wait_timeout=int(request.data.get("wait_timeout") or 300),
            )
            record_audit_log(
                cluster=cluster,
                project=project,
                operator=request.user,
                action="job.run",
                namespace=namespace,
                resource_kind="Job",
                resource_name=result.get("job_name") or "",
                summary=f"执行一次性 Job（状态：{result['status']}）",
            )
            return Response(result)
        except K8sPluginError as error:
            return _error_response(error)


class K8sCronJobTriggerView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def post(self, request, cluster_id: int, cronjob_name: str):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.operate", project)
            cluster = _get_cluster(cluster_id)
            namespace = _resolve_namespace(request, cluster, project)
            assert_namespace_allowed(request.user, cluster, namespace, project)
            result = trigger_cronjob(cluster, namespace, cronjob_name)
            record_audit_log(
                cluster=cluster,
                project=project,
                operator=request.user,
                action="cronjob.trigger",
                namespace=namespace,
                resource_kind="CronJob",
                resource_name=cronjob_name,
                summary=f"手动触发 CronJob {cronjob_name}，创建 Job {result['job_name']}",
            )
            return Response(result, status=status.HTTP_201_CREATED)
        except K8sPluginError as error:
            return _error_response(error)


class K8sNetworkView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def get(self, request, cluster_id: int):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.view", project)
            cluster = _get_cluster(cluster_id)
            namespace = _resolve_namespace(request, cluster, project)
            assert_namespace_allowed(request.user, cluster, namespace, project)
            return Response(
                {
                    "namespace": namespace,
                    "services": list_services(cluster, namespace),
                    "ingresses": list_ingresses(cluster, namespace),
                }
            )
        except K8sPluginError as error:
            return _error_response(error)


class K8sConfigsView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def get(self, request, cluster_id: int):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.view", project)
            cluster = _get_cluster(cluster_id)
            namespace = _resolve_namespace(request, cluster, project)
            assert_namespace_allowed(request.user, cluster, namespace, project)
            reveal = str(request.query_params.get("reveal_secrets") or "").lower() in ("1", "true", "yes")
            if reveal:
                require_k8s_permission(request.user, "k8s.apply", project)
                record_audit_log(
                    cluster=cluster,
                    project=project,
                    operator=request.user,
                    action="secret.reveal",
                    namespace=namespace,
                    resource_kind="Secret",
                    resource_name="*",
                    summary=f"明文查看命名空间 {namespace} 下的 Secret 键值",
                )
            return Response(
                {
                    "namespace": namespace,
                    "configmaps": list_configmaps(cluster, namespace),
                    "secrets": list_secrets(cluster, namespace, reveal_values=reveal),
                }
            )
        except K8sPluginError as error:
            return _error_response(error)


class K8sConfigMapUpdateView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def patch(self, request, cluster_id: int, name: str):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.apply", project)
            cluster = _get_cluster(cluster_id)
            namespace = _resolve_namespace(request, cluster, project)
            assert_namespace_allowed(request.user, cluster, namespace, project)
            data = request.data.get("data")
            if not isinstance(data, dict):
                raise K8sPluginError("ConfigMap data 必须是字符串键值对对象。", 400)
            normalized = {str(key): str(value) for key, value in data.items()}
            result = update_configmap(cluster, namespace, name, normalized)
            record_audit_log(
                cluster=cluster,
                project=project,
                operator=request.user,
                action="configmap.update",
                namespace=namespace,
                resource_kind="ConfigMap",
                resource_name=name,
                summary=f"更新 ConfigMap {name}（{len(normalized)} 个键）",
            )
            return Response(result)
        except K8sPluginError as error:
            return _error_response(error)


class K8sEventsView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def get(self, request, cluster_id: int):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.view", project)
            cluster = _get_cluster(cluster_id)
            namespace = _resolve_namespace(request, cluster, project)
            involved_name = str(request.query_params.get("involved_name") or "")
            assert_namespace_allowed(request.user, cluster, namespace, project)
            return Response({"namespace": namespace, "items": list_events(cluster, namespace, involved_name)})
        except K8sPluginError as error:
            return _error_response(error)


class K8sYamlView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def get(self, request, cluster_id: int):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.view", project)
            cluster = _get_cluster(cluster_id)
            namespace = _resolve_namespace(request, cluster, project)
            kind = str(request.query_params.get("kind") or "")
            name = str(request.query_params.get("name") or "")
            assert_namespace_allowed(request.user, cluster, namespace, project)
            yaml_text = get_resource_yaml(cluster, namespace, kind, name)
            return Response({"kind": kind, "name": name, "namespace": namespace, "yaml": yaml_text})
        except K8sPluginError as error:
            return _error_response(error)

    def post(self, request, cluster_id: int):
        try:
            project = _resolve_request_project(request)
            cluster = _get_cluster(cluster_id)
            namespace = _resolve_namespace(request, cluster, project)
            dry_run = bool(request.data.get("dry_run", False))
            manifest_yaml = str(request.data.get("yaml") or "")
            require_k8s_permission(request.user, "k8s.view" if dry_run else "k8s.apply", project)
            assert_namespace_allowed(request.user, cluster, namespace, project)
            results = apply_manifest_yaml(cluster, namespace, manifest_yaml, dry_run=dry_run)
            if not dry_run:
                for item in results:
                    record_audit_log(
                        cluster=cluster,
                        project=project,
                        operator=request.user,
                        action=f"manifest.{item['operation']}",
                        namespace=item["namespace"],
                        resource_kind=item["kind"],
                        resource_name=item["name"],
                        summary=f"应用 YAML（{item['operation']}）{item['kind']}/{item['name']}",
                        before_snapshot=item["before_yaml"],
                        after_snapshot=item["after_yaml"],
                    )
            return Response({"dry_run": dry_run, "results": results})
        except K8sPluginError as error:
            return _error_response(error)


class K8sSyncSourceListCreateView(K8sAPIView):
    def get(self, request):
        require_k8s_permission(request.user, "k8s.manage")
        sources = K8sGitLabSyncSource.objects.all()
        return Response(K8sGitLabSyncSourceSerializer(sources, many=True).data)

    def post(self, request):
        require_k8s_permission(request.user, "k8s.manage")
        serializer = K8sGitLabSyncSourceSerializer(data=request.data)
        serializer.is_valid(raise_exception=True)
        source = serializer.save()
        record_audit_log(
            cluster=None,
            operator=request.user,
            action="gitlab_sync.create",
            resource_kind="K8sGitLabSyncSource",
            resource_name=source.slug,
            summary=f"新增 GitLab 集群同步源 {source.name}（{source.repository_path}@{source.branch}）",
        )
        return Response(K8sGitLabSyncSourceSerializer(source).data, status=status.HTTP_201_CREATED)


class K8sSyncSourceDetailView(K8sAPIView):
    def get(self, request, source_id: int):
        require_k8s_permission(request.user, "k8s.manage")
        source = K8sGitLabSyncSource.objects.filter(id=source_id).first()
        if source is None:
            return Response({"detail": "指定的 GitLab 同步源不存在。"}, status=status.HTTP_404_NOT_FOUND)
        return Response(K8sGitLabSyncSourceSerializer(source).data)

    def patch(self, request, source_id: int):
        require_k8s_permission(request.user, "k8s.manage")
        source = K8sGitLabSyncSource.objects.filter(id=source_id).first()
        if source is None:
            return Response({"detail": "指定的 GitLab 同步源不存在。"}, status=status.HTTP_404_NOT_FOUND)
        serializer = K8sGitLabSyncSourceSerializer(source, data=request.data, partial=True)
        serializer.is_valid(raise_exception=True)
        source = serializer.save()
        record_audit_log(
            cluster=None,
            operator=request.user,
            action="gitlab_sync.update",
            resource_kind="K8sGitLabSyncSource",
            resource_name=source.slug,
            summary=f"更新 GitLab 同步源 {source.name}",
        )
        return Response(K8sGitLabSyncSourceSerializer(source).data)

    def delete(self, request, source_id: int):
        require_k8s_permission(request.user, "k8s.manage")
        source = K8sGitLabSyncSource.objects.filter(id=source_id).first()
        if source is None:
            return Response({"detail": "指定的 GitLab 同步源不存在。"}, status=status.HTTP_404_NOT_FOUND)
        slug = source.slug
        name = source.name
        source.delete()
        record_audit_log(
            cluster=None,
            operator=request.user,
            action="gitlab_sync.delete",
            resource_kind="K8sGitLabSyncSource",
            resource_name=slug,
            summary=f"移除 GitLab 同步源 {name}",
        )
        return Response(status=status.HTTP_204_NO_CONTENT)


class K8sSyncSourceTriggerView(K8sAPIView):
    def post(self, request, source_id: int):
        require_k8s_permission(request.user, "k8s.manage")
        source = K8sGitLabSyncSource.objects.filter(id=source_id).first()
        if source is None:
            return Response({"detail": "指定的 GitLab 同步源不存在。"}, status=status.HTTP_404_NOT_FOUND)
        force = bool(request.data.get("force", False)) if isinstance(request.data, dict) else False
        try:
            result = sync_gitlab_source(source, operator=request.user, force=force)
            return Response({"source": K8sGitLabSyncSourceSerializer(source).data, "result": result})
        except K8sPluginError as error:
            return _error_response(error)


class K8sAuditLogListView(K8sAPIView):
    permission_classes = [IsAuthenticated]

    def get(self, request):
        try:
            project = _resolve_request_project(request)
            require_k8s_permission(request.user, "k8s.view", project)
            queryset = K8sAuditLog.objects.select_related("operator", "project", "cluster")
            if project is not None:
                queryset = queryset.filter(project=project)
            cluster_id = request.query_params.get("cluster_id")
            if cluster_id:
                queryset = queryset.filter(cluster_id=int(cluster_id))
            namespace = str(request.query_params.get("namespace") or "").strip()
            if namespace:
                queryset = queryset.filter(namespace=namespace)
            action = str(request.query_params.get("action") or "").strip()
            if action:
                queryset = queryset.filter(action__icontains=action)
            paginator = StandardResultsSetPagination()
            page = paginator.paginate_queryset(queryset, request)
            serializer = K8sAuditLogSerializer(page, many=True)
            return paginator.get_paginated_response(serializer.data)
        except K8sPluginError as error:
            return _error_response(error)
