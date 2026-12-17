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
from .gitlab_sync import split_kubeconfig_by_context, sync_gitlab_source
from .mcp_tools import build_k8s_mcp_tools
from .models import K8sCluster, K8sGitLabSyncSource, K8sProjectNamespaceBinding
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

    def test_split_kubeconfig_isolates_clusters_and_users(self):
        multi_yaml = """apiVersion: v1
kind: Config
current-context: internal
clusters:
  - name: internal
    cluster:
      server: https://192.168.110.212:6443
  - name: tw-test
    cluster:
      server: https://175.99.26.15:6443
contexts:
  - name: internal
    context:
      cluster: internal
      user: user-internal
      namespace: feature-one
  - name: tw-test
    context:
      cluster: tw-test
      user: user-tw
users:
  - name: user-internal
    user:
      token: secret-internal
  - name: user-tw
    user:
      token: secret-tw
"""
        entries = split_kubeconfig_by_context(multi_yaml)
        self.assertEqual([item.context_name for item in entries], ["internal", "tw-test"])
        self.assertIn("secret-internal", entries[0].kubeconfig_yaml)
        self.assertNotIn("secret-tw", entries[0].kubeconfig_yaml)
        self.assertEqual(entries[0].default_namespace, "feature-one")
        self.assertTrue(entries[0].is_current_context)
        self.assertIn("secret-tw", entries[1].kubeconfig_yaml)
        self.assertNotIn("secret-internal", entries[1].kubeconfig_yaml)

        filtered = split_kubeconfig_by_context(multi_yaml, exclude_patterns=["tw-*"])
        self.assertEqual([item.context_name for item in filtered], ["internal"])

    def test_sync_gitlab_source_upserts_preserves_manual_fields_and_disables_missing(self):
        source = K8sGitLabSyncSource.objects.create(
            name="GEM 发布配置",
            slug="gem-publish",
            gitlab_base_url="http://git.gem.io",
            repository_path="tasknexus/tasknexus-gem-publish",
            branch="main",
            file_path="k8s/config",
            auto_test_connection=False,
            missing_context_policy=K8sGitLabSyncSource.MissingPolicies.DISABLE,
        )
        kubeconfig_v1 = """apiVersion: v1
kind: Config
current-context: internal
clusters:
  - name: internal
    cluster:
      server: https://192.168.110.212:6443
  - name: tw-test
    cluster:
      server: https://175.99.26.15:6443
contexts:
  - name: internal
    context:
      cluster: internal
      user: user-internal
      namespace: feature-one
  - name: tw-test
    context:
      cluster: tw-test
      user: user-tw
users:
  - name: user-internal
    user:
      token: token-v1
  - name: user-tw
    user:
      token: token-tw
"""
        with mock.patch(
            "tasknexus_k8s.gitlab_sync.fetch_gitlab_kubeconfig",
            return_value={"content": kubeconfig_v1, "commit_sha": "sha111", "content_sha256": "hash-v1"},
        ):
            first = sync_gitlab_source(source, operator=self.owner_user)
            self.assertEqual(first["status"], "succeeded")
            self.assertEqual(set(first["created"]), {"internal", "tw-test"})

            skipped = sync_gitlab_source(source, operator=self.owner_user)
            self.assertEqual(skipped["status"], "skipped")

        internal_cluster = K8sCluster.objects.get(synced_context="internal")
        internal_cluster.name = "内网主集群"
        internal_cluster.environment = "dev"
        internal_cluster.allow_ai_write = True
        internal_cluster.save()
        K8sProjectNamespaceBinding.objects.create(
            project=self.project,
            cluster=internal_cluster,
            allowed_namespaces=["feature-one"],
        )

        kubeconfig_v2 = """apiVersion: v1
kind: Config
current-context: internal
clusters:
  - name: internal
    cluster:
      server: https://192.168.110.213:6443
contexts:
  - name: internal
    context:
      cluster: internal
      user: user-internal
users:
  - name: user-internal
    user:
      token: token-v2
"""
        with mock.patch(
            "tasknexus_k8s.gitlab_sync.fetch_gitlab_kubeconfig",
            return_value={"content": kubeconfig_v2, "commit_sha": "sha222", "content_sha256": "hash-v2"},
        ):
            second = sync_gitlab_source(source, operator=self.owner_user)
            self.assertEqual(second["status"], "succeeded")
            self.assertEqual(second["updated"], ["internal"])
            self.assertEqual(second["disabled"], ["tw-test"])

        internal_cluster.refresh_from_db()
        self.assertEqual(internal_cluster.name, "内网主集群")
        self.assertEqual(internal_cluster.environment, "dev")
        self.assertTrue(internal_cluster.allow_ai_write)
        self.assertEqual(internal_cluster.api_server, "https://192.168.110.213:6443")
        self.assertEqual(internal_cluster.project_bindings.count(), 1)
        tw_cluster = K8sCluster.objects.get(synced_context="tw-test")
        self.assertFalse(tw_cluster.enabled)
