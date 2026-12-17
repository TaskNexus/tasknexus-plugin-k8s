from django.urls import path

from . import views

urlpatterns = [
    path("clusters/", views.K8sClusterListCreateView.as_view(), name="k8s-clusters"),
    path("clusters/parse-kubeconfig/", views.K8sClusterParseKubeconfigView.as_view(), name="k8s-parse-kubeconfig"),
    path("clusters/<int:cluster_id>/", views.K8sClusterDetailView.as_view(), name="k8s-cluster-detail"),
    path("clusters/<int:cluster_id>/test/", views.K8sClusterTestView.as_view(), name="k8s-cluster-test"),
    path("clusters/<int:cluster_id>/namespaces/", views.K8sNamespacesView.as_view(), name="k8s-namespaces"),
    path("clusters/<int:cluster_id>/overview/", views.K8sOverviewView.as_view(), name="k8s-overview"),
    path("clusters/<int:cluster_id>/nodes/", views.K8sNodesView.as_view(), name="k8s-nodes"),
    path("clusters/<int:cluster_id>/nodes/<str:node_name>/cordon/", views.K8sNodeCordonView.as_view(), name="k8s-node-cordon"),
    path("clusters/<int:cluster_id>/workloads/", views.K8sWorkloadsView.as_view(), name="k8s-workloads"),
    path("clusters/<int:cluster_id>/workloads/<str:kind>/<str:name>/", views.K8sWorkloadDetailView.as_view(), name="k8s-workload-detail"),
    path("clusters/<int:cluster_id>/workloads/<str:kind>/<str:name>/scale/", views.K8sWorkloadScaleView.as_view(), name="k8s-workload-scale"),
    path("clusters/<int:cluster_id>/workloads/<str:kind>/<str:name>/restart/", views.K8sWorkloadRestartView.as_view(), name="k8s-workload-restart"),
    path("clusters/<int:cluster_id>/workloads/<str:kind>/<str:name>/set-image/", views.K8sWorkloadSetImageView.as_view(), name="k8s-workload-set-image"),
    path("clusters/<int:cluster_id>/workloads/<str:kind>/<str:name>/rollback/", views.K8sWorkloadRollbackView.as_view(), name="k8s-workload-rollback"),
    path("clusters/<int:cluster_id>/workloads/<str:kind>/<str:name>/diagnose/", views.K8sWorkloadDiagnoseView.as_view(), name="k8s-workload-diagnose"),
    path("clusters/<int:cluster_id>/pods/", views.K8sPodsView.as_view(), name="k8s-pods"),
    path("clusters/<int:cluster_id>/pods/<str:pod_name>/", views.K8sPodDetailView.as_view(), name="k8s-pod-detail"),
    path("clusters/<int:cluster_id>/pods/<str:pod_name>/logs/", views.K8sPodLogsView.as_view(), name="k8s-pod-logs"),
    path("clusters/<int:cluster_id>/jobs/", views.K8sJobsView.as_view(), name="k8s-jobs"),
    path("clusters/<int:cluster_id>/cronjobs/<str:cronjob_name>/trigger/", views.K8sCronJobTriggerView.as_view(), name="k8s-cronjob-trigger"),
    path("clusters/<int:cluster_id>/network/", views.K8sNetworkView.as_view(), name="k8s-network"),
    path("clusters/<int:cluster_id>/configs/", views.K8sConfigsView.as_view(), name="k8s-configs"),
    path("clusters/<int:cluster_id>/configmaps/<str:name>/", views.K8sConfigMapUpdateView.as_view(), name="k8s-configmap-update"),
    path("clusters/<int:cluster_id>/events/", views.K8sEventsView.as_view(), name="k8s-events"),
    path("clusters/<int:cluster_id>/yaml/", views.K8sYamlView.as_view(), name="k8s-yaml"),
    path("bindings/", views.K8sBindingListCreateView.as_view(), name="k8s-bindings"),
    path("bindings/<int:binding_id>/", views.K8sBindingDetailView.as_view(), name="k8s-binding-detail"),
    path("audit-logs/", views.K8sAuditLogListView.as_view(), name="k8s-audit-logs"),
]
