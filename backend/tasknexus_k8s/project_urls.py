from django.urls import path

from . import views

urlpatterns = [
    path("<int:project_id>/k8s/bindings/", views.K8sProjectBindingsView.as_view(), name="k8s-project-bindings"),
]
