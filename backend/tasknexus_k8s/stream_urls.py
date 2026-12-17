from django.urls import path

from . import stream_views

urlpatterns = [
    path(
        "clusters/<int:cluster_id>/pods/<str:pod_name>/logs/",
        stream_views.stream_pod_logs_view,
        name="k8s-stream-pod-logs",
    ),
]
