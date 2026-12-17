from __future__ import annotations

import copy
from types import SimpleNamespace
from unittest import mock

from django.test import TestCase

from projects.models import Project, ProjectMember
from users.models import User

from .client import (
    build_derived_job_manifest,
    build_rfc1123_job_name,
    extract_kubeconfig_metadata,
    run_job,
)
from .exceptions import K8sPluginError
from .mcp_tools import build_k8s_mcp_tools
from .models import K8sCluster, K8sProjectNamespaceBinding
from .permissions import (
    assert_namespace_allowed,
    assert_production_confirmation,
    filter_allowed_namespaces,
    match_namespace_pattern,
)
from .plugin import K8sPlugin
from .serializers import K8sClusterSerializer

SAMPLE_KUBECONFIG = """apiVersion: v1
kind: Config
current-context: prod-context
clusters:
  - name: prod-cluster
    cluster:
      server: https://10.16.10.2:6443
contexts:
  - name: prod-context
    context:
      cluster: prod-cluster
      user: admin
  - name: dev-context
    context:
      cluster: prod-cluster
      user: admin
users:
  - name: admin
    user:
      token: dummy-token
"""

SAMPLE_DEPLOYMENT = {
    "metadata": {
        "name": "perfsight-api",
        "namespace": "perfsight",
        "labels": {"app": "perfsight"},
        "annotations": {},
    },
    "spec": {
        "template": {
            "spec": {
                "serviceAccountName": "perfsight",
                "imagePullSecrets": [{"name": "aliyun"}],
                "volumes": [{"name": "tmp", "emptyDir": {}}],
                "containers": [
                    {
                        "name": "api",
                        "image": "registry.example.com/team/perfsight:old",
                        "args": ["-role=api"],
                        "envFrom": [{"secretRef": {"name": "perfsight"}}],
                        "livenessProbe": {"httpGet": {"path": "/healthz", "port": 8080}},
                    }
                ],
            }
        }
    },
}


class K8sPluginUnitTests(TestCase):
    def setUp(self):
        self.owner_user = User.objects.create_user(
            username="k8s_owner",
            password="test-password-123",
            platform_role="OWNER",
        )
        self.developer_user = User.objects.create_user(
            username="k8s_dev",
            password="test-password-123",
            platform_role="DEVELOPER",
        )
        self.project = Project.objects.create(name="GEM 研发项目", created_by=self.owner_user)
        ProjectMember.objects.create(project=self.project, user=self.developer_user, role="DEVELOPER")

    def test_extract_kubeconfig_metadata(self):
        metadata = extract_kubeconfig_metadata(SAMPLE_KUBECONFIG)
        self.assertEqual(metadata["contexts"], ["prod-context", "dev-context"])
        self.assertEqual(metadata["current_context"], "prod-context")
        self.assertEqual(metadata["api_server"], "https://10.16.10.2:6443")

    def test_cluster_serializer_encrypts_and_never_exposes_kubeconfig(self):
        serializer = K8sClusterSerializer(
            data={
                "name": "杭州生产集群",
                "slug": "prod-hz",
                "environment": "prod",
                "auth_type": "kubeconfig",
                "kubeconfig": SAMPLE_KUBECONFIG,
            }
        )
        self.assertTrue(serializer.is_valid(), serializer.errors)
        cluster = serializer.save()
        self.assertEqual(cluster.kube_context, "prod-context")
        self.assertEqual(cluster.api_server, "https://10.16.10.2:6443")
        self.assertTrue(cluster.encrypted_kubeconfig)
        self.assertNotIn("dummy-token", cluster.encrypted_kubeconfig)

        output = K8sClusterSerializer(cluster).data
        self.assertTrue(output["has_kubeconfig"])
        self.assertNotIn("kubeconfig", output)
        self.assertNotIn("encrypted_kubeconfig", output)

    def test_namespace_pattern_and_project_isolation(self):
        self.assertTrue(match_namespace_pattern("game-prod", ["game-*"]))
        self.assertTrue(match_namespace_pattern("perfsight", ["perfsight", "qa-*"]))
        self.assertFalse(match_namespace_pattern("kube-system", ["game-*", "perfsight"]))

        cluster = K8sCluster.objects.create(
            name="生产集群",
            slug="prod-iso",
            environment="prod",
            require_prod_confirm=True,
            allow_ai_write=False,
        )
        K8sProjectNamespaceBinding.objects.create(
            project=self.project,
            cluster=cluster,
            allowed_namespaces=["game-*", "perfsight"],
            default_namespace="perfsight",
            allow_exec=False,
            allow_ai_write=False,
        )

        allowed = filter_allowed_namespaces(
            self.developer_user,
            cluster,
            ["default", "kube-system", "game-prod", "perfsight"],
            self.project,
        )
        self.assertEqual(allowed, ["game-prod", "perfsight"])

        with self.assertRaises(K8sPluginError):
            assert_namespace_allowed(self.developer_user, cluster, "kube-system", self.project)

        with self.assertRaises(K8sPluginError):
            assert_namespace_allowed(self.developer_user, cluster, "perfsight", self.project, require_exec=True)

        with self.assertRaises(K8sPluginError):
            assert_namespace_allowed(self.developer_user, cluster, "perfsight", self.project, require_ai_write=True)

        with self.assertRaises(K8sPluginError):
            assert_production_confirmation(cluster, "game-server", "wrong-name")
        assert_production_confirmation(cluster, "game-server", "game-server")

    def test_build_rfc1123_job_name_and_derived_manifest(self):
        job_name = build_rfc1123_job_name("PerfSight_Migrate_" + "a" * 70, timestamp="20261217-160000")
        self.assertLessEqual(len(job_name), 63)
        self.assertTrue(job_name.endswith("-20261217-160000"))

        manifest = build_derived_job_manifest(
            source_deployment=SAMPLE_DEPLOYMENT,
            job_name=job_name,
            namespace="perfsight",
            image="registry.example.com/team/perfsight:new",
            args=["-role=migrate"],
            source_container="api",
        )
        self.assertEqual(manifest["kind"], "Job")
        pod_spec = manifest["spec"]["template"]["spec"]
        self.assertEqual(pod_spec["restartPolicy"], "Never")
        self.assertEqual(pod_spec["serviceAccountName"], "perfsight")
        self.assertEqual(pod_spec["imagePullSecrets"], [{"name": "aliyun"}])
        container = pod_spec["containers"][0]
        self.assertEqual(container["name"], "job")
        self.assertEqual(container["image"], "registry.example.com/team/perfsight:new")
        self.assertEqual(container["args"], ["-role=migrate"])
        self.assertNotIn("livenessProbe", container)

    def test_run_job_skips_when_annotation_hash_matches(self):
        cluster = K8sCluster.objects.create(name="测试集群", slug="test-job", environment="test")
        annotated_deployment = copy.deepcopy(SAMPLE_DEPLOYMENT)
        annotated_deployment["metadata"]["annotations"]["tasknexus.io/migrations-sha256"] = "abc123"

        fake_bundle = mock.MagicMock()
        fake_bundle.apps_v1.read_namespaced_deployment.return_value = SimpleNamespace()
        fake_bundle.api_client.sanitize_for_serialization.return_value = annotated_deployment

        with mock.patch("tasknexus_k8s.client.build_k8s_client", return_value=fake_bundle):
            result = run_job(
                cluster,
                "perfsight",
                job_prefix="perfsight-migrate",
                source_deployment_name="deployment/perfsight-api",
                source_container="api",
                image="registry.example.com/team/perfsight:new",
                args=["-role=migrate"],
                run_mode="auto",
                watch_hash="abc123",
                state_annotation="tasknexus.io/migrations-sha256",
            )
        self.assertEqual(result["status"], "skipped")
        fake_bundle.batch_v1.create_namespaced_job.assert_not_called()

    def test_plugin_contract_and_mcp_tools(self):
        plugin = K8sPlugin()
        self.assertEqual(plugin.plugin_id, "k8s")
        self.assertEqual(len(plugin.get_url_mounts()), 3)
        self.assertEqual(len(plugin.get_param_control_types()), 3)
        self.assertIn("k8s.clusters", plugin.get_services())
        self.assertIn("k8s.client", plugin.get_services())
        mcp_tools = build_k8s_mcp_tools()
        tool_names = {tool.name for tool in mcp_tools}
        self.assertIn("k8s_diagnose_workload", tool_names)
        self.assertIn("k8s_get_pod_logs", tool_names)
        self.assertIn("k8s_rollout_restart", tool_names)
