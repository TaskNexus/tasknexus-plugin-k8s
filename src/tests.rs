use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axum::{
    Json, Router,
    body::Body,
    extract::Request,
    http::{HeaderMap, HeaderValue, Method, StatusCode},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::Utc;
use futures::StreamExt;
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use tokio::sync::Mutex;
use tower::ServiceExt;

use crate::auth::{
    AuthenticatedCaller, NamespaceBindingRecord, PluginAccessPolicyRow, PluginActionRule,
    assert_deletable_namespace, assert_production_confirmation, check_namespace_policy,
    decode_header_value, evaluate_permission_decision, extract_header_user_id,
    extract_header_username, match_namespace_pattern, parse_access_policy, verify_internal_token,
};
use crate::components::{parse_component_string_list, split_shell_words};
use crate::gitlab_sync::normalize_cluster_slug;
use crate::k8s_client::{
    K8sConnection, RunJobOptions, apply_custom_object, apply_manifest_yaml,
    build_derived_job_manifest, build_rfc1123_job_name, build_unified_diff, delete_custom_object,
    delete_manifest_yaml, delete_namespace, diagnose_workload, encode_path_segment,
    ensure_namespace, get_cluster_capacity_metrics, get_custom_object, get_resource_yaml, has_crd,
    list_custom_objects, list_workloads, parse_cpu_millicores, parse_memory_mib,
    parse_workload_target, parse_yaml_documents, proxy_service_request,
    resolve_builtin_resource_route, run_job, sanitize_k8s_object, serialize_configmap,
    serialize_cronjob, serialize_event, serialize_ingress, serialize_job, serialize_secret,
    serialize_service, trigger_cronjob, undo_workload_rollout, upsert_image_pull_secret,
};
use crate::kubeconfig::{
    ResolvedK8sEndpoint, parse_pem_certificates, resolve_kubeconfig_endpoint,
    split_kubeconfig_by_context,
};
use crate::ws_exec::{
    build_k8s_exec_ws_url, decode_k8s_channel_frame, encode_k8s_channel_frame,
    parse_browser_exec_message,
};
use crate::{
    K8sClusterRow, K8sPluginState, assess_pod_health, build_service,
    build_strategic_merge_image_patch, parse_kubeconfig_yaml,
};

fn sample_cluster(environment: &str, require_prod_confirm: bool, allow_ai_write: bool) -> K8sClusterRow {
    let now = Utc::now();
    K8sClusterRow {
        id: 1,
        name: "生产集群".to_string(),
        slug: "prod-hz".to_string(),
        environment: environment.to_string(),
        auth_type: "kubeconfig".to_string(),
        api_server: "https://10.16.10.2:6443".to_string(),
        kube_context: "prod-context".to_string(),
        encrypted_kubeconfig: "enc::kubeconfig".to_string(),
        encrypted_token: String::new(),
        encrypted_ca_cert: String::new(),
        verify_ssl: true,
        default_namespace: "default".to_string(),
        require_prod_confirm,
        allow_ai_write,
        is_default: true,
        enabled: true,
        description: String::new(),
        last_version: "v1.31.0".to_string(),
        last_node_count: 3,
        last_latency_ms: Some(12),
        last_checked_at: Some(now),
        project_binding_count: 1,
        sync_source_id: Some(1),
        sync_source_name: "GEM 发布集群配置".to_string(),
        synced_context: "prod-context".to_string(),
        last_synced_at: Some(now),
        created_at: now,
        updated_at: now,
    }
}

fn sample_caller(id: i64, role: &str, is_superuser: bool) -> AuthenticatedCaller {
    AuthenticatedCaller {
        id,
        username: "tester".to_string(),
        platform_role: role.to_string(),
        is_superuser,
    }
}

#[test]
fn verifies_internal_token_fail_closed_and_header_decoding() {
    let empty_headers = HeaderMap::new();
    assert_eq!(
        verify_internal_token(&empty_headers, "").unwrap_err().0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        verify_internal_token(&empty_headers, "secret-token").unwrap_err().0,
        StatusCode::UNAUTHORIZED
    );

    let mut wrong_headers = HeaderMap::new();
    wrong_headers.insert("x-tasknexus-plugin-token", HeaderValue::from_static("wrong"));
    assert_eq!(
        verify_internal_token(&wrong_headers, "secret-token").unwrap_err().0,
        StatusCode::UNAUTHORIZED
    );

    let mut valid_headers = HeaderMap::new();
    valid_headers.insert(
        "x-tasknexus-plugin-token",
        HeaderValue::from_static("secret-token"),
    );
    assert!(verify_internal_token(&valid_headers, "secret-token").is_ok());

    valid_headers.insert("x-tasknexus-user-id", HeaderValue::from_static("42"));
    valid_headers.insert(
        "x-tasknexus-username",
        HeaderValue::from_static("%E6%9E%97%E7%BA%AF%E6%9D%B0"),
    );
    assert_eq!(extract_header_user_id(&valid_headers), Some(42));
    assert_eq!(extract_header_username(&valid_headers), "林纯杰");
    assert_eq!(decode_header_value("admin"), "admin");

    let mut invalid_uid_headers = HeaderMap::new();
    invalid_uid_headers.insert("x-tasknexus-user-id", HeaderValue::from_static("0"));
    assert_eq!(extract_header_user_id(&invalid_uid_headers), None);
}

#[test]
fn enforces_all_seven_k8s_permissions_and_action_overrides() {
    let reporter = sample_caller(10, "REPORTER", false);
    let developer = sample_caller(11, "DEVELOPER", false);
    let maintainer = sample_caller(12, "MAINTAINER", false);
    let owner = sample_caller(13, "OWNER", false);
    let default_policy = PluginAccessPolicyRow::default();

    assert!(evaluate_permission_decision(&reporter, "REPORTER", "k8s.view", &default_policy, None).is_ok());
    assert!(evaluate_permission_decision(&reporter, "REPORTER", "k8s.logs", &default_policy, None).is_ok());
    assert_eq!(
        evaluate_permission_decision(&reporter, "REPORTER", "k8s.operate", &default_policy, None)
            .unwrap_err()
            .0,
        StatusCode::FORBIDDEN
    );
    assert!(evaluate_permission_decision(&developer, "DEVELOPER", "k8s.operate", &default_policy, None).is_ok());
    assert_eq!(
        evaluate_permission_decision(&developer, "DEVELOPER", "k8s.exec", &default_policy, None)
            .unwrap_err()
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        evaluate_permission_decision(&developer, "DEVELOPER", "k8s.apply", &default_policy, None)
            .unwrap_err()
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        evaluate_permission_decision(&developer, "DEVELOPER", "k8s.delete", &default_policy, None)
            .unwrap_err()
            .0,
        StatusCode::FORBIDDEN
    );
    assert!(evaluate_permission_decision(&maintainer, "MAINTAINER", "k8s.exec", &default_policy, None).is_ok());
    assert!(evaluate_permission_decision(&maintainer, "MAINTAINER", "k8s.apply", &default_policy, None).is_ok());
    assert!(evaluate_permission_decision(&maintainer, "MAINTAINER", "k8s.delete", &default_policy, None).is_ok());
    assert_eq!(
        evaluate_permission_decision(&maintainer, "MAINTAINER", "k8s.manage", &default_policy, None)
            .unwrap_err()
            .0,
        StatusCode::FORBIDDEN
    );
    assert!(evaluate_permission_decision(&owner, "OWNER", "k8s.manage", &default_policy, None).is_ok());

    let parsed_policy = parse_access_policy(
        &json!(["DEVELOPER", "MAINTAINER"]),
        &json!([]),
        &json!({
            "k8s.exec": {
                "allowed_roles": ["OWNER"],
                "allowed_user_ids": [11]
            }
        }),
    );
    assert_eq!(
        evaluate_permission_decision(&reporter, "REPORTER", "k8s.view", &parsed_policy, None)
            .unwrap_err()
            .0,
        StatusCode::FORBIDDEN
    );
    assert!(evaluate_permission_decision(&developer, "DEVELOPER", "k8s.exec", &parsed_policy, None).is_ok());
    assert_eq!(
        evaluate_permission_decision(&maintainer, "MAINTAINER", "k8s.exec", &parsed_policy, None)
            .unwrap_err()
            .0,
        StatusCode::FORBIDDEN
    );

    let mut custom_rules = HashMap::new();
    let mut allowed_ids = HashSet::new();
    allowed_ids.insert(10);
    custom_rules.insert(
        "k8s.manage".to_string(),
        PluginActionRule {
            allowed_roles: Vec::new(),
            allowed_user_ids: allowed_ids,
        },
    );
    let override_policy = PluginAccessPolicyRow {
        allowed_roles: Vec::new(),
        allowed_user_ids: HashSet::new(),
        action_permissions: custom_rules,
    };
    assert!(evaluate_permission_decision(&reporter, "REPORTER", "k8s.manage", &override_policy, None).is_ok());
}

#[test]
fn enforces_namespace_isolation_ai_write_exec_and_production_guards() {
    let patterns = vec!["game-*".to_string(), "perfsight".to_string()];
    assert!(match_namespace_pattern("game-prod", &patterns));
    assert!(match_namespace_pattern("perfsight", &patterns));
    assert!(!match_namespace_pattern("kube-system", &patterns));

    let prod_cluster = sample_cluster("prod", true, false);
    let dev_user = sample_caller(20, "DEVELOPER", false);
    let owner_user = sample_caller(1, "OWNER", false);
    let binding = NamespaceBindingRecord {
        id: 1,
        project_id: 9,
        cluster_id: 1,
        allowed_namespaces: patterns,
        default_namespace: "perfsight".to_string(),
        allow_exec: false,
        allow_ai_write: false,
    };

    assert!(
        check_namespace_policy(
            Some(&dev_user),
            &prod_cluster,
            "perfsight",
            Some(&binding),
            true,
            false,
            false
        )
        .is_ok()
    );
    assert_eq!(
        check_namespace_policy(
            Some(&dev_user),
            &prod_cluster,
            "kube-system",
            Some(&binding),
            true,
            false,
            false
        )
        .unwrap_err()
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        check_namespace_policy(
            Some(&dev_user),
            &prod_cluster,
            "perfsight",
            Some(&binding),
            true,
            true,
            false
        )
        .unwrap_err()
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        check_namespace_policy(
            Some(&dev_user),
            &prod_cluster,
            "perfsight",
            Some(&binding),
            true,
            false,
            true
        )
        .unwrap_err()
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        check_namespace_policy(Some(&dev_user), &prod_cluster, "default", None, true, false, false)
            .unwrap_err()
            .0,
        StatusCode::FORBIDDEN
    );
    assert!(
        check_namespace_policy(Some(&owner_user), &prod_cluster, "default", None, true, false, false)
            .is_ok()
    );

    let ai_enabled_cluster = sample_cluster("prod", true, true);
    assert_eq!(
        check_namespace_policy(
            Some(&dev_user),
            &ai_enabled_cluster,
            "perfsight",
            Some(&binding),
            true,
            false,
            true
        )
        .unwrap_err()
        .0,
        StatusCode::FORBIDDEN
    );

    assert_eq!(
        assert_production_confirmation(&prod_cluster, "game-server", "wrong-name")
            .unwrap_err()
            .0,
        StatusCode::BAD_REQUEST
    );
    assert!(assert_production_confirmation(&prod_cluster, "game-server", "game-server").is_ok());

    let dev_cluster = sample_cluster("dev", true, false);
    assert!(assert_production_confirmation(&dev_cluster, "game-server", "").is_ok());

    for protected in ["default", "kube-system", "kube-public", "kube-node-lease", ""] {
        assert_eq!(
            assert_deletable_namespace(protected).unwrap_err().0,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(assert_deletable_namespace("biz-demo").unwrap(), "biz-demo");
}

#[test]
fn parses_kubeconfig_strictly_and_loads_multi_ca_chain() {
    let kubeconfig = r#"apiVersion: v1
kind: Config
current-context: prod-context
clusters:
  - name: dev-cluster
    cluster:
      server: https://10.0.0.1:6443
  - name: prod-cluster
    cluster:
      server: https://10.16.10.2:6443
contexts:
  - name: dev-context
    context:
      cluster: dev-cluster
      user: dev-user
      namespace: dev-ns
  - name: prod-context
    context:
      cluster: prod-cluster
      user: prod-user
      namespace: prod-ns
users:
  - name: dev-user
    user:
      token: token-dev
  - name: prod-user
    user:
      token: token-prod
"#;

    let metadata = parse_kubeconfig_yaml(kubeconfig).unwrap();
    assert_eq!(metadata["contexts"], json!(["dev-context", "prod-context"]));
    assert_eq!(metadata["current_context"], json!("prod-context"));
    assert_eq!(metadata["api_server"], json!("https://10.16.10.2:6443"));

    let resolved = resolve_kubeconfig_endpoint(kubeconfig, "prod-context", "", true).unwrap();
    assert_eq!(resolved.api_server, "https://10.16.10.2:6443");
    assert_eq!(resolved.bearer_token.as_deref(), Some("token-prod"));

    let missing_context = resolve_kubeconfig_endpoint(kubeconfig, "missing-context", "", true);
    assert_eq!(missing_context.unwrap_err().0, StatusCode::BAD_REQUEST);

    let split_all = split_kubeconfig_by_context(kubeconfig, &[], &[]).unwrap();
    assert_eq!(split_all.len(), 2);
    assert!(split_all[0].kubeconfig_yaml.contains("token-dev"));
    assert!(!split_all[0].kubeconfig_yaml.contains("token-prod"));
    assert_eq!(split_all[1].default_namespace, "prod-ns");
    assert!(split_all[1].is_current_context);

    let filtered = split_kubeconfig_by_context(kubeconfig, &[], &["dev-*".to_string()]).unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].context_name, "prod-context");
    assert_eq!(normalize_cluster_slug("Prod_Cluster/01"), "prod-cluster-01");

    let cert_one = STANDARD.encode(b"fake-der-certificate-one");
    let cert_two = STANDARD.encode(b"fake-der-certificate-two");
    let pem_chain = format!(
        "-----BEGIN CERTIFICATE-----\n{cert_one}\n-----END CERTIFICATE-----\n-----BEGIN CERTIFICATE-----\n{cert_two}\n-----END CERTIFICATE-----\n"
    );
    let parsed_chain = parse_pem_certificates(pem_chain.as_bytes()).unwrap();
    assert_eq!(parsed_chain.len(), 2);
    assert_eq!(
        parse_pem_certificates(b"not a pem").unwrap_err().0,
        StatusCode::BAD_REQUEST
    );
}

#[test]
fn serializes_all_frontend_dtos_and_secret_masking() {
    let cluster = sample_cluster("prod", true, false);
    let cluster_json = cluster.to_api_json();
    assert_eq!(cluster_json["has_kubeconfig"], json!(true));
    assert!(cluster_json.get("encrypted_kubeconfig").is_none());

    let job_dto = serialize_job(&json!({
        "metadata": { "name": "migrate-1", "namespace": "app", "creationTimestamp": "2026-01-01T00:00:00Z" },
        "spec": { "completions": 1, "template": { "spec": { "containers": [{ "image": "app:v2" }] } } },
        "status": {
            "succeeded": 1,
            "startTime": "2026-01-01T00:00:01Z",
            "completionTime": "2026-01-01T00:00:09Z",
            "conditions": [{ "type": "Complete", "status": "True" }]
        }
    }));
    assert_eq!(job_dto["name"], json!("migrate-1"));
    assert_eq!(job_dto["status"], json!("Complete"));
    assert_eq!(job_dto["images"], json!(["app:v2"]));

    let cronjob_dto = serialize_cronjob(&json!({
        "metadata": { "name": "nightly", "namespace": "app", "creationTimestamp": "2026-01-01T00:00:00Z" },
        "spec": {
            "schedule": "0 3 * * *",
            "suspend": false,
            "jobTemplate": { "spec": { "template": { "spec": { "containers": [{ "image": "cron:v1" }] } } } }
        },
        "status": { "active": [{ "name": "nightly-1" }], "lastScheduleTime": "2026-01-02T03:00:00Z" }
    }));
    assert_eq!(cronjob_dto["schedule"], json!("0 3 * * *"));
    assert_eq!(cronjob_dto["active_count"], json!(1));

    let service_dto = serialize_service(&json!({
        "metadata": { "name": "api-svc", "namespace": "app", "creationTimestamp": "2026-01-01T00:00:00Z" },
        "spec": {
            "type": "NodePort",
            "clusterIP": "10.96.0.10",
            "selector": { "app": "api" },
            "ports": [{ "port": 80, "targetPort": 8080, "protocol": "TCP", "nodePort": 30080 }]
        }
    }));
    assert_eq!(service_dto["ports"], json!(["80:8080/TCP (NodePort 30080)"]));

    let ingress_dto = serialize_ingress(&json!({
        "metadata": { "name": "api-ing", "namespace": "app" },
        "spec": {
            "ingressClassName": "nginx",
            "rules": [{ "host": "api.example.com" }],
            "tls": [{ "hosts": ["api.example.com"] }]
        }
    }));
    assert_eq!(ingress_dto["hosts"], json!(["api.example.com"]));
    assert_eq!(ingress_dto["tls"], json!(true));

    let configmap_dto = serialize_configmap(&json!({
        "metadata": { "name": "app-cfg", "namespace": "app" },
        "data": { "B": "2", "A": "1" }
    }));
    assert_eq!(configmap_dto["keys"], json!(["A", "B"]));

    let raw_secret = json!({
        "metadata": { "name": "db-secret", "namespace": "app" },
        "type": "Opaque",
        "data": {
            "password": STANDARD.encode("s3cr3t-中文"),
            "corrupt": "%%%not-base64%%%"
        }
    });
    let masked = serialize_secret(&raw_secret, false);
    assert_eq!(masked["data"]["password"], json!("••••••••"));
    let revealed = serialize_secret(&raw_secret, true);
    assert_eq!(revealed["data"]["password"], json!("s3cr3t-中文"));
    assert_eq!(revealed["data"]["corrupt"], json!("<二进制数据>"));

    let event_dto = serialize_event(&json!({
        "metadata": { "name": "ev-1", "creationTimestamp": "2026-01-01T00:00:00Z" },
        "type": "Warning",
        "reason": "BackOff",
        "message": "Back-off restarting failed container",
        "count": 4,
        "involvedObject": { "kind": "Pod", "name": "api-1" },
        "lastTimestamp": "2026-01-01T00:05:00Z"
    }));
    assert_eq!(event_dto["involved_kind"], json!("Pod"));
    assert_eq!(event_dto["involved_name"], json!("api-1"));
    assert_eq!(event_dto["last_timestamp"], json!("2026-01-01T00:05:00Z"));
}

#[test]
fn routes_all_resource_kinds_sanitizes_diffs_and_builds_jobs() {
    let cases = [
        ("Pod", "/api/v1/namespaces/app/pods/p1", true),
        ("Service", "/api/v1/namespaces/app/services/p1", true),
        ("ConfigMap", "/api/v1/namespaces/app/configmaps/p1", true),
        ("Secret", "/api/v1/namespaces/app/secrets/p1", true),
        ("Ingress", "/apis/networking.k8s.io/v1/namespaces/app/ingresses/p1", true),
        ("Job", "/apis/batch/v1/namespaces/app/jobs/p1", true),
        ("CronJob", "/apis/batch/v1/namespaces/app/cronjobs/p1", true),
        ("Deployment", "/apis/apps/v1/namespaces/app/deployments/p1", true),
        ("StatefulSet", "/apis/apps/v1/namespaces/app/statefulsets/p1", true),
        ("DaemonSet", "/apis/apps/v1/namespaces/app/daemonsets/p1", true),
        ("HorizontalPodAutoscaler", "/apis/autoscaling/v2/namespaces/app/horizontalpodautoscalers/p1", true),
        ("PVC", "/api/v1/namespaces/app/persistentvolumeclaims/p1", true),
        ("Namespace", "/api/v1/namespaces/p1", false),
        ("Node", "/api/v1/nodes/p1", false),
        ("ClusterRole", "/apis/rbac.authorization.k8s.io/v1/clusterroles/p1", false),
    ];
    for (kind, expected_item_path, expected_namespaced) in cases {
        let route = resolve_builtin_resource_route(None, kind, "app", "p1").unwrap();
        assert_eq!(route.item_path, expected_item_path);
        assert_eq!(route.namespaced, expected_namespaced);
    }

    let multi_yaml = "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: cm-a\n---\n\n---\napiVersion: v1\nkind: Service\nmetadata:\n  name: svc-a\n";
    let docs = parse_yaml_documents(multi_yaml).unwrap();
    assert_eq!(docs.len(), 2);
    assert_eq!(docs[0]["kind"], json!("ConfigMap"));
    assert_eq!(docs[1]["kind"], json!("Service"));

    let sanitized = sanitize_k8s_object(&json!({
        "metadata": { "name": "demo", "uid": "123", "resourceVersion": "99", "managedFields": [] },
        "spec": { "replicas": 2 },
        "status": { "readyReplicas": 2 }
    }));
    assert!(sanitized.get("status").is_none());
    assert!(sanitized.pointer("/metadata/uid").is_none());
    assert_eq!(sanitized.pointer("/metadata/name"), Some(&json!("demo")));

    let diff = build_unified_diff("a: 1\nb: 2\n", "a: 1\nb: 3\n", "ConfigMap/x (当前)", "ConfigMap/x (变更后)");
    assert!(diff.contains("--- ConfigMap/x (当前)"));
    assert!(diff.contains("-b: 2"));
    assert!(diff.contains("+b: 3"));
    assert!(build_unified_diff("same\n", "same\n", "a", "b").is_empty());

    let job_name = build_rfc1123_job_name(&format!("PerfSight_Migrate_{}", "a".repeat(70)), Some("20261217-160000"));
    assert!(job_name.len() <= 63);
    assert!(job_name.ends_with("-20261217-160000"));

    let deployment = json!({
        "metadata": { "name": "api", "namespace": "app", "labels": { "app": "api" } },
        "spec": {
            "template": {
                "spec": {
                    "serviceAccountName": "app-sa",
                    "imagePullSecrets": [{ "name": "aliyun" }],
                    "containers": [{
                        "name": "api",
                        "image": "repo/app:old",
                        "livenessProbe": { "httpGet": { "path": "/healthz", "port": 8080 } },
                        "ports": [{ "containerPort": 8080 }]
                    }]
                }
            }
        }
    });
    let derived = build_derived_job_manifest(
        &deployment,
        &job_name,
        "app",
        "repo/app:new",
        None,
        Some(&["-role=migrate".to_string()]),
        "api",
        1,
        3600,
    )
    .unwrap();
    assert_eq!(derived["kind"], json!("Job"));
    assert_eq!(derived.pointer("/spec/template/spec/restartPolicy"), Some(&json!("Never")));
    assert_eq!(derived.pointer("/spec/template/spec/containers/0/image"), Some(&json!("repo/app:new")));
    assert!(derived.pointer("/spec/template/spec/containers/0/livenessProbe").is_none());

    assert_eq!(parse_cpu_millicores("2"), 2000);
    assert_eq!(parse_cpu_millicores("500m"), 500);
    assert_eq!(parse_cpu_millicores("250000000n"), 250);
    assert_eq!(parse_memory_mib("2Gi"), 2048);
    assert_eq!(parse_memory_mib("512Mi"), 512);
    assert_eq!(parse_memory_mib("1048576Ki"), 1024);

    assert_eq!(parse_workload_target("", "sts/redis").unwrap(), ("StatefulSet".to_string(), "redis".to_string()));
    assert_eq!(split_shell_words("-flag 'hello world' \"a b\"").unwrap(), vec!["-flag", "hello world", "a b"]);
    assert_eq!(
        parse_component_string_list(Some(&json!("[\"-a\", \"-b\"]"))).unwrap(),
        Some(vec!["-a".to_string(), "-b".to_string()])
    );

    let patch = build_strategic_merge_image_patch("api-server", "ghcr.io/org/api:v2").unwrap();
    assert_eq!(patch["spec"]["template"]["spec"]["containers"][0]["image"], json!("ghcr.io/org/api:v2"));
    assert!(!assess_pod_health("CrashLoopBackOff", 6, 0, 1).healthy);
}

#[test]
fn verifies_websocket_exec_framing_and_manifest_completeness() {
    let ws_url = build_k8s_exec_ws_url("https://10.16.10.2:6443/", "app", "pod-1", "api").unwrap();
    assert!(ws_url.starts_with("wss://10.16.10.2:6443/api/v1/namespaces/app/pods/pod-1/exec?"));
    assert!(ws_url.contains("container=api"));

    let stdin_frame = parse_browser_exec_message(r#"{"type":"input","data":"ls -la\n"}"#);
    assert_eq!(stdin_frame[0], 0);
    assert_eq!(&stdin_frame[1..], b"ls -la\n");

    let resize_frame = parse_browser_exec_message(r#"{"type":"resize","cols":10,"rows":2}"#);
    assert_eq!(resize_frame[0], 4);
    let resize_json: Value = serde_json::from_slice(&resize_frame[1..]).unwrap();
    assert_eq!(resize_json, json!({ "Width": 20, "Height": 5 }));

    let stdout_decoded = decode_k8s_channel_frame(&encode_k8s_channel_frame(1, b"hello")).unwrap();
    assert_eq!(stdout_decoded, json!({ "type": "output", "data": "hello" }));
    assert!(decode_k8s_channel_frame(&encode_k8s_channel_frame(3, br#"{"status":"Success"}"#)).is_none());
    let err_decoded = decode_k8s_channel_frame(&encode_k8s_channel_frame(3, br#"{"status":"Failure","message":"exec failed"}"#)).unwrap();
    assert_eq!(err_decoded, json!({ "type": "error", "detail": "exec failed" }));

    let manifest: Value = serde_json::from_str(include_str!("../plugin.json")).unwrap();
    assert_eq!(manifest["permissions"].as_object().unwrap().len(), 7);
    assert_eq!(manifest["permission_groups"].as_array().unwrap().len(), 1);
    assert_eq!(manifest["ws_mounts"], json!(["/ws/k8s"]));
    assert_eq!(manifest["cleanup_providers"].as_array().unwrap().len(), 1);
    assert_eq!(manifest["components"].as_array().unwrap().len(), 5);
    for component in manifest["components"].as_array().unwrap() {
        assert!(component["inputs_schema"]["properties"].is_object());
        assert!(component["outputs_schema"]["properties"].is_object());
    }
    assert_eq!(manifest["mcp_tools"].as_array().unwrap().len(), 9);
    for tool in manifest["mcp_tools"].as_array().unwrap() {
        assert!(tool["input_schema"]["properties"].is_object());
    }
    let service_methods_total: usize = manifest["services"]
        .as_array()
        .unwrap()
        .iter()
        .map(|service| service["methods"].as_array().unwrap().len())
        .sum();
    assert!(service_methods_total >= 31);
}

#[tokio::test]
async fn router_enforces_fail_closed_auth_and_internal_token() {
    let pool = PgPoolOptions::new()
        .connect_lazy("postgres://tasknexus:tasknexus@127.0.0.1:5432/tasknexus")
        .unwrap();
    let state = Arc::new(K8sPluginState::with_jwt_secret(
        pool,
        String::new(),
        "internal-secret-xyz".to_string(),
        "jwt-secret".to_string(),
    ));
    let app = build_service(state);

    let health_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/_internal/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(health_resp.status(), StatusCode::OK);

    for (method, uri, body_text) in [
        (Method::GET, "/_internal/manifest", ""),
        (Method::GET, "/_internal/cleanup/providers", ""),
        (Method::POST, "/_internal/cleanup/preview", "{}"),
        (Method::POST, "/_internal/components/k8s_set_image/execute", "{}"),
        (Method::POST, "/_internal/mcp/k8s_list_clusters/call", "{}"),
        (Method::POST, "/_internal/services/k8s.client/call", "{}"),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header("content-type", "application/json")
                    .body(Body::from(body_text))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "route {uri} must reject missing token");
    }

    let providers_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/_internal/cleanup/providers")
                .header("x-tasknexus-plugin-token", "internal-secret-xyz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(providers_resp.status(), StatusCode::OK);

    for (method, uri, body_text) in [
        (Method::GET, "/api/k8s/clusters", ""),
        (Method::GET, "/api/k8s/clusters/1/yaml?kind=Pod&name=demo", ""),
        (Method::GET, "/api/stream/k8s/clusters/1/pods/demo/logs", ""),
        (Method::POST, "/api/stream/k8s/clusters/1/pods/demo/logs", "{}"),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header("content-type", "application/json")
                    .body(Body::from(body_text))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "route {uri} must require x-tasknexus-user-id");
    }

    let mcp_no_user = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/_internal/mcp/k8s_list_clusters/call")
                .header("content-type", "application/json")
                .header("x-tasknexus-plugin-token", "internal-secret-xyz")
                .body(Body::from(r#"{"arguments":{}}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(mcp_no_user.status(), StatusCode::UNAUTHORIZED);

    let unknown_service = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/_internal/services/k8s.unknown/call")
                .header("content-type", "application/json")
                .header("x-tasknexus-plugin-token", "internal-secret-xyz")
                .body(Body::from(r#"{"method":"list_clusters","payload":{}}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unknown_service.status(), StatusCode::NOT_FOUND);

    let unknown_method = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/_internal/services/k8s.client/call")
                .header("content-type", "application/json")
                .header("x-tasknexus-plugin-token", "internal-secret-xyz")
                .body(Body::from(r#"{"method":"non_existent_method","payload":{}}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unknown_method.status(), StatusCode::NOT_FOUND);

    assert_eq!(
        encode_path_segment("group/my-repo/kube_config.yaml"),
        "group%2Fmy-repo%2Fkube_config.yaml"
    );
}

#[tokio::test]
async fn mock_k8s_server_executes_real_apply_rollback_diagnose_jobs_and_streaming() {
    let applied_store: Arc<Mutex<HashMap<String, Value>>> = Arc::new(Mutex::new(HashMap::new()));
    let store_for_get = Arc::clone(&applied_store);
    let store_for_post = Arc::clone(&applied_store);
    let store_for_patch = Arc::clone(&applied_store);
    let rollback_patches: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let rollback_capture = Arc::clone(&rollback_patches);

    let mock_router = Router::new()
        .route(
            "/api/v1/namespaces/app/configmaps/cfg-1",
            get({
                let store = store_for_get;
                move || async move {
                    let guard = store.lock().await;
                    match guard.get("cfg-1") {
                        Some(value) => (StatusCode::OK, Json(value.clone())),
                        None => (
                            StatusCode::NOT_FOUND,
                            Json(json!({ "message": "configmaps \"cfg-1\" not found" })),
                        ),
                    }
                }
            })
            .patch({
                let store = store_for_patch;
                move |Json(body): Json<Value>| async move {
                    let mut guard = store.lock().await;
                    guard.insert("cfg-1".to_string(), body.clone());
                    (StatusCode::OK, Json(body))
                }
            })
            .delete(|| async { (StatusCode::OK, Json(json!({ "status": "Success" }))) }),
        )
        .route(
            "/apis/apps/v1/namespaces/app/deployments",
            get(|| async {
                Json(json!({
                    "items": [{
                        "metadata": { "name": "web", "namespace": "app" },
                        "spec": {
                            "replicas": 2,
                            "template": {
                                "spec": {
                                    "containers": [{ "name": "web", "image": "repo/web:v2" }]
                                }
                            }
                        }
                    }]
                }))
            }),
        )
        .route(
            "/apis/apps/v1/namespaces/app/statefulsets",
            get(|| async { Json(json!({ "items": [] })) }),
        )
        .route(
            "/apis/apps/v1/namespaces/app/daemonsets",
            get(|| async { Json(json!({ "items": [] })) }),
        )
        .route(
            "/apis/apps/v1/namespaces/app/statefulsets/redis",
            get(|| async {
                Json(json!({
                    "apiVersion": "apps/v1",
                    "kind": "StatefulSet",
                    "metadata": { "name": "redis", "namespace": "app", "uid": "sts-uid-1" },
                    "spec": {
                        "replicas": 1,
                        "template": { "spec": { "containers": [{ "name": "redis", "image": "redis:7" }] } }
                    },
                    "status": { "currentRevision": "redis-rev-2" }
                }))
            })
            .patch(|Json(body): Json<Value>| async move { Json(body) }),
        )
        .route(
            "/apis/apps/v1/namespaces/app/controllerrevisions",
            get(|| async {
                Json(json!({
                    "items": [
                        {
                            "metadata": {
                                "name": "redis-rev-1",
                                "namespace": "app",
                                "ownerReferences": [{ "uid": "sts-uid-1" }]
                            },
                            "revision": 1,
                            "data": {
                                "spec": {
                                    "template": {
                                        "spec": { "containers": [{ "name": "redis", "image": "redis:6" }] }
                                    }
                                }
                            }
                        },
                        {
                            "metadata": {
                                "name": "redis-rev-2",
                                "namespace": "app",
                                "ownerReferences": [{ "uid": "sts-uid-1" }]
                            },
                            "revision": 2,
                            "data": {
                                "spec": {
                                    "template": {
                                        "spec": { "containers": [{ "name": "redis", "image": "redis:7" }] }
                                    }
                                }
                            }
                        }
                    ]
                }))
            }),
        )
        .route(
            "/apis/apps/v1/namespaces/app/controllerrevisions/redis-rev-1",
            get(|| async {
                Json(json!({
                    "metadata": {
                        "name": "redis-rev-1",
                        "namespace": "app",
                        "ownerReferences": [{ "uid": "sts-uid-1" }]
                    },
                    "revision": 1,
                    "data": {
                        "spec": {
                            "template": {
                                "spec": { "containers": [{ "name": "redis", "image": "redis:6" }] }
                            }
                        }
                    }
                }))
            }),
        )
        .route(
            "/api/v1/namespaces/new-ns",
            get(|| async { (StatusCode::NOT_FOUND, Json(json!({ "message": "not found" }))) }),
        )
        .route(
            "/api/v1/namespaces",
            post(|Json(body): Json<Value>| async move { (StatusCode::CREATED, Json(body)) }),
        )
        .route(
            "/api/v1/namespaces/app/secrets/regcred",
            get(|| async { (StatusCode::NOT_FOUND, Json(json!({ "message": "not found" }))) }),
        )
        .route(
            "/api/v1/namespaces/app/secrets",
            post(|Json(body): Json<Value>| async move { (StatusCode::CREATED, Json(body)) }),
        )
        .route(
            "/apis/custom.io/v1",
            get(|| async {
                Json(json!({
                    "resources": [{
                        "name": "widgets",
                        "kind": "Widget",
                        "namespaced": true
                    }]
                }))
            }),
        )
        .route(
            "/apis/custom.io/v1/namespaces/app/widgets/w-1",
            get(|| async { (StatusCode::NOT_FOUND, Json(json!({ "message": "not found" }))) }),
        )
        .route(
            "/apis/custom.io/v1/namespaces/app/widgets",
            post(|Json(body): Json<Value>| async move { (StatusCode::CREATED, Json(body)) }),
        )
        .route(
            "/api/v1/namespaces/app/configmaps",
            post({
                let store = store_for_post;
                move |Json(body): Json<Value>| async move {
                    let mut guard = store.lock().await;
                    guard.insert("cfg-1".to_string(), body.clone());
                    (StatusCode::CREATED, Json(body))
                }
            }),
        )
        .route(
            "/apis/apps/v1/namespaces/app/deployments/web",
            get(|| async {
                Json(json!({
                    "apiVersion": "apps/v1",
                    "kind": "Deployment",
                    "metadata": {
                        "name": "web",
                        "namespace": "app",
                        "uid": "dep-uid-1",
                        "annotations": {
                            "deployment.kubernetes.io/revision": "2",
                            "tasknexus.io/migrations-sha256": "same-hash"
                        }
                    },
                    "spec": {
                        "replicas": 2,
                        "selector": { "matchLabels": { "app": "web" } },
                        "template": {
                            "spec": {
                                "containers": [{ "name": "web", "image": "repo/web:v2" }]
                            }
                        }
                    },
                    "status": { "readyReplicas": 1, "updatedReplicas": 2, "availableReplicas": 1 }
                }))
            })
            .patch({
                let capture = rollback_capture;
                move |Json(body): Json<Value>| async move {
                    capture.lock().await.push(body.clone());
                    Json(body)
                }
            }),
        )
        .route(
            "/apis/apps/v1/namespaces/app/replicasets",
            get(|| async {
                Json(json!({
                    "items": [
                        {
                            "metadata": {
                                "name": "web-rs-2",
                                "namespace": "app",
                                "ownerReferences": [{ "uid": "dep-uid-1" }],
                                "annotations": { "deployment.kubernetes.io/revision": "2" }
                            },
                            "spec": { "replicas": 2, "template": { "spec": { "containers": [{ "name": "web", "image": "repo/web:v2" }] } } },
                            "status": { "readyReplicas": 1 }
                        },
                        {
                            "metadata": {
                                "name": "web-rs-1",
                                "namespace": "app",
                                "ownerReferences": [{ "uid": "dep-uid-1" }],
                                "annotations": { "deployment.kubernetes.io/revision": "1" }
                            },
                            "spec": { "replicas": 0, "template": { "spec": { "containers": [{ "name": "web", "image": "repo/web:v1" }] } } },
                            "status": { "readyReplicas": 0 }
                        }
                    ]
                }))
            }),
        )
        .route(
            "/apis/apps/v1/namespaces/app/replicasets/web-rs-1",
            get(|| async {
                Json(json!({
                    "metadata": { "name": "web-rs-1", "namespace": "app" },
                    "spec": {
                        "template": {
                            "metadata": { "labels": { "app": "web", "pod-template-hash": "abc" } },
                            "spec": { "containers": [{ "name": "web", "image": "repo/web:v1" }] }
                        }
                    }
                }))
            }),
        )
        .route(
            "/api/v1/namespaces/app/pods",
            get(|| async {
                Json(json!({
                    "items": [{
                        "metadata": { "name": "web-pod-1", "namespace": "app" },
                        "spec": { "nodeName": "node-1", "containers": [{ "name": "web", "image": "repo/web:v2" }] },
                        "status": {
                            "phase": "Running",
                            "containerStatuses": [{
                                "name": "web",
                                "ready": false,
                                "restartCount": 3,
                                "state": { "waiting": { "reason": "CrashLoopBackOff" } },
                                "lastState": { "terminated": { "reason": "OOMKilled", "exitCode": 137 } }
                            }]
                        }
                    }]
                }))
            }),
        )
        .route(
            "/api/v1/namespaces/app/pods/web-pod-1/log",
            get(|| async { "第一行日志\n第二行报错 OOM\n" }),
        )
        .route(
            "/api/v1/namespaces/app/events",
            get(|| async {
                Json(json!({
                    "items": [{
                        "metadata": { "name": "ev-oom" },
                        "type": "Warning",
                        "reason": "OOMKilling",
                        "message": "Memory cgroup out of memory",
                        "count": 2,
                        "involvedObject": { "kind": "Pod", "name": "web-pod-1" },
                        "lastTimestamp": "2026-01-01T00:00:00Z"
                    }]
                }))
            }),
        )
        .route(
            "/apis/batch/v1/namespaces/app/cronjobs/nightly",
            get(|| async {
                Json(json!({
                    "metadata": { "name": "nightly", "namespace": "app" },
                    "spec": {
                        "schedule": "0 3 * * *",
                        "jobTemplate": {
                            "spec": {
                                "template": {
                                    "spec": { "restartPolicy": "Never", "containers": [{ "name": "c", "image": "busybox" }] }
                                }
                            }
                        }
                    }
                }))
            }),
        )
        .route(
            "/apis/batch/v1/namespaces/app/jobs",
            post(|Json(body): Json<Value>| async move { (StatusCode::CREATED, Json(body)) }),
        )
        .route(
            "/api/v1/namespaces/temp-ns",
            axum::routing::delete(|| async { Json(json!({ "status": "Success" })) }),
        )
        .route(
            "/apis/agones.dev/v1/namespaces/app/fleets",
            get(|| async { Json(json!({ "items": [{ "metadata": { "name": "fleet-1" } }] })) })
                .post(|Json(body): Json<Value>| async move { (StatusCode::CREATED, Json(body)) }),
        )
        .route(
            "/apis/agones.dev/v1/namespaces/app/fleets/fleet-1",
            get(|| async { Json(json!({ "metadata": { "name": "fleet-1" }, "status": { "readyReplicas": 2 } })) })
                .patch(|Json(body): Json<Value>| async move { Json(body) })
                .delete(|| async { Json(json!({ "status": "Success" })) }),
        )
        .route(
            "/apis/agones.dev/v1/fleets",
            get(|| async { Json(json!({ "items": [] })) }),
        )
        .route(
            "/api/v1/namespaces/loki/services/http:loki-gw:80/proxy/loki/api/v1/ready",
            get(|| async { "ready" }),
        )
        .route(
            "/api/v1/nodes",
            get(|| async {
                Json(json!({
                    "items": [{
                        "metadata": { "name": "node-1" },
                        "spec": { "unschedulable": false },
                        "status": {
                            "conditions": [{ "type": "Ready", "status": "True" }],
                            "allocatable": { "cpu": "16", "memory": "32Gi", "pods": "110" },
                            "nodeInfo": { "architecture": "amd64" }
                        }
                    }]
                }))
            }),
        )
        .route(
            "/api/v1/pods",
            get(|| async {
                Json(json!({
                    "items": [{
                        "metadata": { "namespace": "app" },
                        "status": { "phase": "Running" },
                        "spec": { "containers": [{ "resources": { "requests": { "cpu": "500m", "memory": "1Gi" } } }] }
                    }]
                }))
            }),
        )
        .route(
            "/apis/metrics.k8s.io/v1beta1/nodes",
            get(|| async {
                Json(json!({
                    "items": [{ "metadata": { "name": "node-1" }, "usage": { "cpu": "2000m", "memory": "4Gi" } }]
                }))
            }),
        );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, mock_router).await;
    });

    let connection = K8sConnection::from_endpoint(ResolvedK8sEndpoint {
        api_server: format!("http://{addr}"),
        bearer_token: Some("mock-token".to_string()),
        basic_auth: None,
        ca_pem: None,
        client_cert_pem: None,
        client_key_pem: None,
        verify_ssl: false,
    })
    .unwrap();

    let created = apply_manifest_yaml(
        &connection,
        "app",
        "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: cfg-1\ndata:\n  K: v1\n",
        false,
    )
    .await
    .unwrap();
    assert_eq!(created[0]["operation"], json!("create"));

    let updated = apply_manifest_yaml(
        &connection,
        "app",
        "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: cfg-1\ndata:\n  K: v2\n",
        false,
    )
    .await
    .unwrap();
    assert_eq!(updated[0]["operation"], json!("update"));
    assert!(updated[0]["diff"].as_str().unwrap().contains("+  K: v2"));

    let yaml_out = get_resource_yaml(&connection, "app", None, "ConfigMap", "cfg-1")
        .await
        .unwrap();
    assert!(yaml_out.contains("cfg-1"));

    let deleted_yaml = delete_manifest_yaml(
        &connection,
        "app",
        "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: cfg-1\n",
    )
    .await
    .unwrap();
    assert_eq!(deleted_yaml[0]["deleted"], json!(true));

    let dynamic_crd = apply_manifest_yaml(
        &connection,
        "app",
        "apiVersion: custom.io/v1\nkind: Widget\nmetadata:\n  name: w-1\nspec:\n  size: 3\n",
        false,
    )
    .await
    .unwrap();
    assert_eq!(dynamic_crd[0]["operation"], json!("create"));
    assert_eq!(dynamic_crd[0]["kind"], json!("Widget"));

    let ensured = ensure_namespace(&connection, "new-ns", None, None)
        .await
        .unwrap();
    assert_eq!(ensured["operation"], json!("create"));

    let secret_result = upsert_image_pull_secret(
        &connection,
        "prod-hz",
        "app",
        "regcred",
        "registry.example.com",
        "deployer",
        "secret-pass",
    )
    .await
    .unwrap();
    assert_eq!(secret_result["operation"], json!("created"));

    let workloads = list_workloads(&connection, "app", "Deployment").await.unwrap();
    assert_eq!(workloads.len(), 1);
    assert_eq!(workloads[0]["name"], json!("web"));

    let sts_rollback = undo_workload_rollout(&connection, "app", "StatefulSet", "redis", None)
        .await
        .unwrap();
    assert_eq!(sts_rollback["rolled_back_to_revision"], json!(1));

    let rollback = undo_workload_rollout(&connection, "app", "Deployment", "web", None)
        .await
        .unwrap();
    assert_eq!(rollback["rolled_back_to_revision"], json!(1));
    let patches = rollback_patches.lock().await;
    assert_eq!(patches.len(), 1);
    assert!(patches[0].pointer("/spec/template/metadata/labels/pod-template-hash").is_none());

    let diagnosis = diagnose_workload(&connection, "prod-hz", "app", "Deployment", "web")
        .await
        .unwrap();
    assert_eq!(diagnosis["healthy"], json!(false));
    assert!(
        diagnosis["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item.as_str().unwrap().contains("OOMKilled"))
    );
    assert_eq!(diagnosis["rollback_candidate"]["revision"], json!(1));
    assert_eq!(diagnosis["error_logs"].as_array().unwrap().len(), 1);

    let triggered = trigger_cronjob(&connection, "app", "nightly").await.unwrap();
    assert!(triggered["job_name"].as_str().unwrap().starts_with("nightly-manual-"));

    let skipped_job = run_job(
        &connection,
        "app",
        RunJobOptions {
            job_prefix: "migrate".to_string(),
            source_deployment_name: "deployment/web".to_string(),
            run_mode: "auto".to_string(),
            watch_hash: "same-hash".to_string(),
            state_annotation: "tasknexus.io/migrations-sha256".to_string(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(skipped_job["status"], json!("skipped"));

    assert_eq!(delete_namespace(&connection, "kube-system").await.unwrap_err().0, StatusCode::BAD_REQUEST);
    let deleted_ns = delete_namespace(&connection, "temp-ns").await.unwrap();
    assert_eq!(deleted_ns, json!({ "namespace": "temp-ns", "deleted": true }));

    let custom_items = list_custom_objects(&connection, "app", "agones.dev", "v1", "fleets", "", "")
        .await
        .unwrap();
    assert_eq!(custom_items.len(), 1);
    let custom_one = get_custom_object(&connection, "app", "agones.dev", "v1", "fleets", "fleet-1")
        .await
        .unwrap();
    assert_eq!(custom_one["status"]["readyReplicas"], json!(2));
    let applied_custom = apply_custom_object(
        &connection,
        "app",
        "agones.dev",
        "v1",
        "fleets",
        "fleet-1",
        &json!({ "apiVersion": "agones.dev/v1", "kind": "Fleet" }),
    )
    .await
    .unwrap();
    assert_eq!(applied_custom["operation"], json!("update"));
    let deleted_custom = delete_custom_object(&connection, "app", "agones.dev", "v1", "fleets", "fleet-1")
        .await
        .unwrap();
    assert_eq!(deleted_custom["deleted"], json!(true));
    assert!(has_crd(&connection, "agones.dev", "v1", "fleets").await.unwrap());

    let proxy = proxy_service_request(
        &connection,
        "loki",
        "loki-gw",
        "80",
        "/loki/api/v1/ready",
        "http",
        "GET",
        None,
        None,
        None,
        10,
    )
    .await
    .unwrap();
    assert_eq!(proxy["status"], json!(200));
    assert_eq!(proxy["body"], json!("ready"));

    let capacity = get_cluster_capacity_metrics(&connection).await.unwrap();
    assert_eq!(capacity["total_cpu_millicores"], json!(16000));
    assert_eq!(capacity["total_memory_mib"], json!(32768));
    assert_eq!(capacity["requested_cpu_millicores"], json!(500));
    assert_eq!(capacity["actual_cpu_millicores"], json!(2000));
    assert_eq!(capacity["actual_memory_mib"], json!(4096));

    let log_stream_resp = connection
        .open_pod_log_stream("app", "web-pod-1", "", 100, false, true, false)
        .await
        .unwrap();
    let mut chunks = log_stream_resp.bytes_stream();
    let mut collected = Vec::new();
    while let Some(Ok(chunk)) = chunks.next().await {
        collected.extend_from_slice(&chunk);
    }
    assert_eq!(String::from_utf8(collected).unwrap(), "第一行日志\n第二行报错 OOM\n");
}
