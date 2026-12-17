from django.urls import re_path

from .consumers import PodExecConsumer

websocket_urlpatterns = [
    re_path(
        r"^ws/k8s/clusters/(?P<cluster_id>\d+)/pods/(?P<pod_name>[^/]+)/exec/$",
        PodExecConsumer.as_asgi(),
    ),
]
