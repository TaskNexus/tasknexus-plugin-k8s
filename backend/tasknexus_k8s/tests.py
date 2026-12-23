from __future__ import annotations

import copy
from types import SimpleNamespace
from unittest import mock

from django.test import TestCase

from projects.models import Project, ProjectMember
from users.models import User

from .client import (
    apply_custom_object,
    build_derived_job_manifest,
    build_rfc1123_job_name,
    delete_custom_object,
    delete_namespace,
    ensure_namespace,
    extract_kubeconfig_metadata,
    get_cluster_capacity_metrics,
    get_custom_object,
    has_crd,
    list_custom_objects,
    parse_cpu_millicores,
    parse_memory_mib,
    proxy_service_request,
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
from .services import k8s_client_service, k8s_cluster_service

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

    def test_custom_objects_and_service_proxy_client(self):
        cluster = K8sCluster.objects.create(name="代理测试集群", slug="proxy-cluster", environment="test")
        fake_bundle = mock.MagicMock()
        fake_bundle.custom_objects.list_namespaced_custom_object.return_value = {
            "items": [{"metadata": {"name": "gs-1"}, "status": {"state": "Allocated"}}]
        }
        fake_bundle.custom_objects.get_namespaced_custom_object.return_value = {
            "metadata": {"name": "gs-1"},
            "status": {"state": "Allocated"},
        }
        fake_http_response = mock.MagicMock()
        fake_http_response.status = 200
        fake_http_response.read.return_value = b'{"status":"success","data":{"result":[]}}'
        fake_http_response.headers = {"Content-Type": "application/json"}
        fake_bundle.api_client.param_serialize.return_value = (
            "GET",
            "https://10.16.10.2:6443/api/v1/namespaces/loki/services/http:loki-gateway:80/proxy/loki/api/v1/query_range",
            {"X-Scope-OrgID": "foo"},
            None,
            [],
        )
        fake_bundle.api_client.call_api.return_value = fake_http_response

        with mock.patch("tasknexus_k8s.client.build_k8s_client", return_value=fake_bundle):
            items = list_custom_objects(
                cluster,
                "default",
                group="agones.dev",
                version="v1",
                plural="gameservers",
                label_selector="agones.dev/role=gameserver",
            )
            self.assertEqual(len(items), 1)
            self.assertEqual(items[0]["metadata"]["name"], "gs-1")

            detail = get_custom_object(
                cluster,
                "default",
                group="agones.dev",
                version="v1",
                plural="gameservers",
                name="gs-1",
            )
            self.assertEqual(detail["status"]["state"], "Allocated")

            proxy_result = proxy_service_request(
                cluster,
                "loki",
                "loki-gateway",
                80,
                "/loki/api/v1/query_range",
                query_params={"query": '{namespace="default"}', "limit": 100},
                headers={"X-Scope-OrgID": "foo"},
            )
            self.assertEqual(proxy_result["status"], 200)
            self.assertIn('"status":"success"', proxy_result["body"])
            _, serialize_kwargs = fake_bundle.api_client.param_serialize.call_args
            self.assertEqual(
                serialize_kwargs["resource_path"],
                "/api/v1/namespaces/loki/services/http:loki-gateway:80/proxy/loki/api/v1/query_range",
            )
            self.assertEqual(serialize_kwargs["header_params"]["X-Scope-OrgID"], "foo")
            fake_http_response.release_conn.assert_called_once()

    def test_cross_plugin_cluster_access_and_client_services(self):
        cluster_allowed = K8sCluster.objects.create(
            name="测试集群A",
            slug="cluster-a",
            environment="test",
            default_namespace="default",
        )
        K8sCluster.objects.create(
            name="未授权集群B",
            slug="cluster-b",
            environment="prod",
            default_namespace="default",
        )
        K8sProjectNamespaceBinding.objects.create(
            project=self.project,
            cluster=cluster_allowed,
            allowed_namespaces=["feature-*", "default"],
            default_namespace="feature-one",
        )

        visible = k8s_cluster_service.list_accessible_clusters(self.developer_user, project_id=self.project.id)
        self.assertEqual([item["slug"] for item in visible], ["cluster-a"])
        self.assertEqual(visible[0]["default_namespace"], "feature-one")

        access = k8s_cluster_service.assert_access(
            self.developer_user,
            cluster_allowed.id,
            "",
            action="k8s.logs",
            project_id=self.project.id,
        )
        self.assertEqual(access["namespace"], "feature-one")
        self.assertEqual(access["cluster"]["slug"], "cluster-a")

        with self.assertRaises(K8sPluginError):
            k8s_cluster_service.assert_access(
                self.developer_user,
                cluster_allowed.id,
                "kube-system",
                action="k8s.logs",
                project_id=self.project.id,
            )

        with mock.patch("tasknexus_k8s.services.list_namespaces", return_value=["default", "feature-one", "kube-system"]):
            namespaces = k8s_cluster_service.list_allowed_namespaces(
                self.developer_user,
                cluster_allowed.id,
                project_id=self.project.id,
            )
        self.assertEqual(namespaces, ["default", "feature-one"])

        with mock.patch("tasknexus_k8s.services.list_pods", return_value=[{"name": "pod-1"}]) as mocked_list_pods:
            pods = k8s_client_service.list_pods(cluster_allowed.id, "feature-one", label_selector="app=demo")
            self.assertEqual(pods, [{"name": "pod-1"}])
            mocked_list_pods.assert_called_once()

    def test_quantity_parsers(self):
        self.assertEqual(parse_cpu_millicores("2"), 2000)
        self.assertEqual(parse_cpu_millicores("500m"), 500)
        self.assertEqual(parse_cpu_millicores("250000000n"), 250)
        self.assertEqual(parse_memory_mib("2Gi"), 2048)
        self.assertEqual(parse_memory_mib("512Mi"), 512)
        self.assertEqual(parse_memory_mib("1048576Ki"), 1024)

    def test_namespace_lifecycle_and_protected_rejection(self):
        from kubernetes.client.exceptions import ApiException

        cluster = K8sCluster.objects.create(name="测试集群NS", slug="cluster-ns", environment="dev")
        fake_bundle = SimpleNamespace(
            core_v1=mock.Mock(),
            close=mock.Mock(),
        )
        fake_bundle.core_v1.read_namespace.side_effect = ApiException(status=404, reason="Not Found")
        with mock.patch("tasknexus_k8s.client.build_k8s_client", return_value=fake_bundle):
            created = ensure_namespace(cluster, "biz-demo", labels={"managed": "yes"})
        self.assertEqual(created, {"namespace": "biz-demo", "operation": "create"})
        fake_bundle.core_v1.create_namespace.assert_called_once()

        with self.assertRaises(K8sPluginError) as context:
            delete_namespace(cluster, "kube-system")
        self.assertEqual(context.exception.status_code, 400)

        fake_bundle_delete = SimpleNamespace(core_v1=mock.Mock(), close=mock.Mock())
        with mock.patch("tasknexus_k8s.client.build_k8s_client", return_value=fake_bundle_delete):
            deleted = delete_namespace(cluster, "biz-demo")
        self.assertEqual(deleted, {"namespace": "biz-demo", "deleted": True})
        fake_bundle_delete.core_v1.delete_namespace.assert_called_once()

    def test_custom_object_apply_delete_and_capacity_metrics(self):
        from kubernetes.client.exceptions import ApiException

        cluster = K8sCluster.objects.create(name="容量集群", slug="cluster-cap", environment="dev")
        fake_bundle = SimpleNamespace(
            core_v1=mock.Mock(),
            custom_objects=mock.Mock(),
            close=mock.Mock(),
        )
        fake_bundle.custom_objects.get_namespaced_custom_object.side_effect = ApiException(status=404, reason="Not Found")
        fake_bundle.custom_objects.create_namespaced_custom_object.return_value = {"metadata": {"name": "fleet-a"}}
        with mock.patch("tasknexus_k8s.client.build_k8s_client", return_value=fake_bundle):
            applied = apply_custom_object(
                cluster,
                "biz-demo",
                group="agones.dev",
                version="v1",
                plural="fleets",
                name="fleet-a",
                body={"apiVersion": "agones.dev/v1", "kind": "Fleet"},
            )
            self.assertEqual(applied["operation"], "create")
            removed = delete_custom_object(
                cluster,
                "biz-demo",
                group="agones.dev",
                version="v1",
                plural="fleets",
                name="fleet-a",
            )
            self.assertTrue(removed["deleted"])
            fake_bundle.custom_objects.list_cluster_custom_object.side_effect = ApiException(status=404, reason="Not Found")
            self.assertFalse(has_crd(cluster, "agones.dev", "v1", "fleets"))

        fake_node = SimpleNamespace(
            metadata=SimpleNamespace(name="node-1"),
            spec=SimpleNamespace(unschedulable=False),
            status=SimpleNamespace(
                conditions=[SimpleNamespace(type="Ready", status="True")],
                allocatable={"cpu": "24", "memory": "32Gi", "pods": "110"},
                node_info=SimpleNamespace(architecture="amd64"),
            ),
        )
        fake_pod = SimpleNamespace(
            metadata=SimpleNamespace(namespace="feature-one"),
            status=SimpleNamespace(phase="Running"),
            spec=SimpleNamespace(
                containers=[
                    SimpleNamespace(
                        resources=SimpleNamespace(requests={"cpu": "500m", "memory": "1Gi"})
                    )
                ]
            ),
        )
        cap_bundle = SimpleNamespace(
            core_v1=mock.Mock(),
            custom_objects=mock.Mock(),
            close=mock.Mock(),
        )
        cap_bundle.core_v1.list_node.return_value = SimpleNamespace(items=[fake_node])
        cap_bundle.core_v1.list_pod_for_all_namespaces.return_value = SimpleNamespace(items=[fake_pod])
        cap_bundle.custom_objects.list_cluster_custom_object.return_value = {
            "items": [{"metadata": {"name": "node-1"}, "usage": {"cpu": "2000m", "memory": "4Gi"}}]
        }
        with mock.patch("tasknexus_k8s.client.build_k8s_client", return_value=cap_bundle):
            metrics = get_cluster_capacity_metrics(cluster)
        self.assertEqual(metrics["ready_schedulable_nodes"], 1)
        self.assertEqual(metrics["total_cpu_millicores"], 24000)
        self.assertEqual(metrics["total_memory_mib"], 32768)
        self.assertEqual(metrics["requested_cpu_millicores"], 500)
        self.assertEqual(metrics["requested_memory_mib"], 1024)
        self.assertEqual(metrics["actual_cpu_millicores"], 2000)
        self.assertEqual(metrics["actual_memory_mib"], 4096)
        self.assertEqual(metrics["requested_by_namespace"]["feature-one"]["pods"], 1)
