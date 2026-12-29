use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use sqlx::Row;

use crate::auth::{
    AuthenticatedCaller, assert_namespace_allowed, authenticate_request, filter_allowed_namespaces,
    load_active_caller, parse_optional_project_id, require_k8s_permission,
    resolve_effective_namespace, verify_internal_token,
};
use crate::components::parse_component_string_list;
use crate::k8s_client::{
    RunJobOptions, apply_custom_object, apply_manifest_yaml, delete_custom_object,
    delete_manifest_yaml, delete_namespace, delete_pod, delete_resource, diagnose_workload,
    ensure_namespace, find_workloads_using_image, get_cluster_capacity_metrics,
    get_cluster_overview, get_custom_object, get_pod_logs, get_resource_yaml, get_workload_detail,
    has_crd, list_custom_objects, list_events, list_ingresses, list_namespaces, list_nodes,
    list_pods, list_services, list_workloads, proxy_service_request, restart_workload, run_job,
    scale_workload, set_workload_images, undo_workload_rollout, upsert_image_pull_secret,
    wait_workload_ready,
};
use crate::{
    K8sClusterRow, K8sPluginState, error_response, fetch_cluster_by_reference,
    fetch_enabled_clusters,
};

fn serialize_cluster_summary(cluster: &K8sClusterRow, default_namespace_override: &str) -> Value {
    let default_namespace = if default_namespace_override.trim().is_empty() {
        cluster.default_namespace.as_str()
    } else {
        default_namespace_override.trim()
    };
    json!({
        "id": cluster.id,
        "name": cluster.name,
        "slug": cluster.slug,
        "environment": cluster.environment,
        "default_namespace": default_namespace,
        "last_version": cluster.last_version,
        "is_default": cluster.is_default
    })
}

fn payload_str(payload: &Value, primary: &str, fallback: Option<&str>) -> String {
    payload
        .get(primary)
        .or_else(|| fallback.and_then(|key| payload.get(key)))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string()
}

fn payload_bool(payload: &Value, key: &str, default_value: bool) -> bool {
    match payload.get(key) {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(text)) => matches!(
            text.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Some(Value::Number(number)) => number.as_i64().unwrap_or(0) != 0,
        _ => default_value,
    }
}

fn payload_i64(payload: &Value, key: &str) -> Option<i64> {
    payload.get(key).and_then(|value| {
        value
            .as_i64()
            .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
    })
}

fn payload_string_map(payload: &Value, key: &str) -> Option<BTreeMap<String, String>> {
    payload.get(key).and_then(Value::as_object).map(|entries| {
        entries
            .iter()
            .map(|(entry_key, entry_value)| {
                let text = match entry_value {
                    Value::String(raw) => raw.clone(),
                    other => other.to_string(),
                };
                (entry_key.clone(), text)
            })
            .collect()
    })
}

async fn resolve_service_caller(
    state: &K8sPluginState,
    headers: &HeaderMap,
    payload: &Value,
) -> Result<AuthenticatedCaller, (StatusCode, String)> {
    if headers.contains_key("x-tasknexus-user-id") {
        return authenticate_request(&state.pool, headers).await;
    }
    if let Some(user_id) = payload_i64(payload, "user_id") {
        return load_active_caller(&state.pool, user_id, "").await;
    }
    Err((
        StatusCode::UNAUTHORIZED,
        "调用用户作用域服务必须提供用户身份请求头或 user_id 参数。".to_string(),
    ))
}

async fn resolve_enabled_cluster(
    state: &K8sPluginState,
    payload: &Value,
) -> Result<K8sClusterRow, (StatusCode, String)> {
    let cluster = fetch_cluster_by_reference(&state.pool, payload).await?;
    if !cluster.enabled {
        return Err((
            StatusCode::NOT_FOUND,
            format!("未找到已启用的 Kubernetes 集群：{}", cluster.slug),
        ));
    }
    Ok(cluster)
}

fn resolve_service_namespace(cluster: &K8sClusterRow, payload: &Value) -> String {
    let requested = payload_str(payload, "namespace", Some("default_namespace"));
    if requested.is_empty() {
        cluster.default_namespace.clone()
    } else {
        requested
    }
}

pub async fn internal_call_service(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(service_name): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    if let Err((status, message)) = verify_internal_token(&headers, &state.internal_token) {
        return error_response(status, message);
    }
    let method = body
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let payload = body.get("payload").cloned().unwrap_or_else(|| json!({}));

    let result = match service_name.as_str() {
        "k8s.clusters" => dispatch_clusters_service(&state, &headers, method, &payload).await,
        "k8s.client" => dispatch_client_service(&state, method, &payload).await,
        other => Err((
            StatusCode::NOT_FOUND,
            format!("未知 Kubernetes 跨插件服务：{other}"),
        )),
    };

    match result {
        Ok(value) => Json(value).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

async fn dispatch_clusters_service(
    state: &K8sPluginState,
    headers: &HeaderMap,
    method: &str,
    payload: &Value,
) -> Result<Value, (StatusCode, String)> {
    match method {
        "list_clusters" => {
            let clusters = fetch_enabled_clusters(&state.pool).await?;
            let items: Vec<Value> = clusters.iter().map(K8sClusterRow::to_api_json).collect();
            Ok(Value::Array(items))
        }
        "get_cluster" => {
            let cluster = fetch_cluster_by_reference(&state.pool, payload).await?;
            Ok(cluster.to_api_json())
        }
        "list_accessible_clusters" => {
            let caller = resolve_service_caller(state, headers, payload).await?;
            let project_id = parse_optional_project_id(None, Some(payload))?;
            require_k8s_permission(&state.pool, &caller, "k8s.view", project_id).await?;
            let clusters = fetch_enabled_clusters(&state.pool).await?;
            let mut bindings_by_cluster: HashMap<i64, String> = HashMap::new();
            if let Some(target_project_id) = project_id {
                let rows = sqlx::query(
                    "SELECT cluster_id::bigint AS cluster_id, default_namespace
                     FROM public.k8s_k8sprojectnamespacebinding
                     WHERE project_id = $1",
                )
                .bind(target_project_id)
                .fetch_all(&state.pool)
                .await
                .map_err(|error| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("查询项目集群授权失败：{error}"),
                    )
                })?;
                for row in rows {
                    let cluster_id: i64 = row.try_get("cluster_id").unwrap_or_default();
                    let default_namespace: String =
                        row.try_get("default_namespace").unwrap_or_default();
                    bindings_by_cluster.insert(cluster_id, default_namespace);
                }
            }
            let mut results = Vec::new();
            for cluster in clusters {
                if project_id.is_some()
                    && !caller.is_platform_owner()
                    && !bindings_by_cluster.contains_key(&cluster.id)
                {
                    continue;
                }
                let override_namespace = bindings_by_cluster
                    .get(&cluster.id)
                    .map(String::as_str)
                    .unwrap_or("");
                results.push(serialize_cluster_summary(&cluster, override_namespace));
            }
            Ok(Value::Array(results))
        }
        "list_allowed_namespaces" => {
            let caller = resolve_service_caller(state, headers, payload).await?;
            let project_id = parse_optional_project_id(None, Some(payload))?;
            require_k8s_permission(&state.pool, &caller, "k8s.view", project_id).await?;
            let cluster = resolve_enabled_cluster(state, payload).await?;
            let connection = state.build_k8s_connection(&cluster).await?;
            let namespaces = list_namespaces(&connection).await?;
            let allowed =
                filter_allowed_namespaces(&state.pool, &caller, &cluster, namespaces, project_id)
                    .await?;
            Ok(json!({ "cluster": cluster.slug, "namespaces": allowed }))
        }
        "assert_access" => {
            let caller = resolve_service_caller(state, headers, payload).await?;
            let project_id = parse_optional_project_id(None, Some(payload))?;
            let action = {
                let raw = payload_str(payload, "action", None);
                if raw.is_empty() {
                    "k8s.view".to_string()
                } else {
                    raw
                }
            };
            require_k8s_permission(&state.pool, &caller, &action, project_id).await?;
            let cluster = resolve_enabled_cluster(state, payload).await?;
            let requested_namespace = payload_str(payload, "namespace", None);
            let effective_namespace = resolve_effective_namespace(
                &state.pool,
                &cluster,
                (!requested_namespace.is_empty()).then_some(requested_namespace.as_str()),
                project_id,
            )
            .await?;
            assert_namespace_allowed(
                &state.pool,
                Some(&caller),
                &cluster,
                &effective_namespace,
                project_id,
                action == "k8s.exec",
                false,
            )
            .await?;
            Ok(json!({
                "cluster": serialize_cluster_summary(&cluster, ""),
                "namespace": effective_namespace
            }))
        }
        "find_workloads_using_image" => {
            let query = payload_str(payload, "image_query", Some("image"));
            let matches = find_workloads_using_image(state, &query).await?;
            Ok(json!({ "items": matches }))
        }
        "upsert_image_pull_secret" => {
            let cluster = resolve_enabled_cluster(state, payload).await?;
            let namespace = resolve_service_namespace(&cluster, payload);
            let secret_name = payload_str(payload, "secret_name", Some("name"));
            let registry = payload_str(payload, "registry", None);
            let username = payload_str(payload, "username", None);
            let password = payload_str(payload, "password", None);
            if secret_name.is_empty() || registry.is_empty() {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "同步镜像拉取密钥必须提供 secret_name 与 registry。".to_string(),
                ));
            }
            let connection = state.build_k8s_connection(&cluster).await?;
            upsert_image_pull_secret(
                &connection,
                &cluster.slug,
                &namespace,
                &secret_name,
                &registry,
                &username,
                &password,
            )
            .await
        }
        other => Err((
            StatusCode::NOT_FOUND,
            format!("未知 Kubernetes 跨插件服务调用：k8s.clusters.{other}"),
        )),
    }
}

const SUPPORTED_CLIENT_METHODS: &[&str] = &[
    "list_namespaces",
    "ensure_namespace",
    "delete_namespace",
    "list_nodes",
    "get_cluster_overview",
    "get_cluster_capacity_metrics",
    "list_workloads",
    "get_workload_detail",
    "set_workload_images",
    "set_image",
    "scale_workload",
    "restart_workload",
    "undo_workload_rollout",
    "rollback_workload",
    "wait_workload_ready",
    "diagnose_workload",
    "list_pods",
    "delete_pod",
    "get_pod_logs",
    "pod_logs",
    "iter_pod_log_lines",
    "run_job",
    "list_services",
    "list_ingresses",
    "list_events",
    "get_resource_yaml",
    "describe_resource",
    "apply_manifest_yaml",
    "apply_manifest",
    "delete_manifest_yaml",
    "delete_resource",
    "list_custom_objects",
    "get_custom_object",
    "apply_custom_object",
    "delete_custom_object",
    "has_crd",
    "proxy_service_request",
    "find_workloads_using_image",
    "upsert_image_pull_secret",
];

async fn dispatch_client_service(
    state: &K8sPluginState,
    method: &str,
    payload: &Value,
) -> Result<Value, (StatusCode, String)> {
    if !SUPPORTED_CLIENT_METHODS.contains(&method) {
        return Err((
            StatusCode::NOT_FOUND,
            format!("未知 Kubernetes 跨插件服务调用：k8s.client.{method}"),
        ));
    }
    if method == "find_workloads_using_image" {
        let query = payload_str(payload, "image_query", Some("image"));
        let matches = find_workloads_using_image(state, &query).await?;
        return Ok(json!({ "items": matches }));
    }

    let cluster = resolve_enabled_cluster(state, payload).await?;
    let connection = state.build_k8s_connection(&cluster).await?;
    let namespace = resolve_service_namespace(&cluster, payload);

    match method {
        "list_namespaces" => {
            let namespaces = list_namespaces(&connection).await?;
            Ok(json!({
                "namespaces": namespaces,
                "default_namespace": cluster.default_namespace
            }))
        }
        "ensure_namespace" => {
            let labels = payload_string_map(payload, "labels");
            let annotations = payload_string_map(payload, "annotations");
            ensure_namespace(&connection, &namespace, labels.as_ref(), annotations.as_ref()).await
        }
        "delete_namespace" => {
            let target = payload_str(payload, "namespace", None);
            delete_namespace(&connection, &target).await
        }
        "list_nodes" => {
            let nodes = list_nodes(&connection).await?;
            Ok(json!({ "nodes": nodes }))
        }
        "get_cluster_overview" => get_cluster_overview(&connection, &namespace).await,
        "get_cluster_capacity_metrics" => get_cluster_capacity_metrics(&connection).await,
        "list_workloads" => {
            let kind = {
                let raw = payload_str(payload, "kind", None);
                if raw.is_empty() {
                    "Deployment".to_string()
                } else {
                    raw
                }
            };
            let items = list_workloads(&connection, &namespace, &kind).await?;
            Ok(json!({ "namespace": namespace, "kind": kind, "items": items }))
        }
        "get_workload_detail" => {
            let kind = {
                let raw = payload_str(payload, "kind", None);
                if raw.is_empty() {
                    "Deployment".to_string()
                } else {
                    raw
                }
            };
            let name = payload_str(payload, "name", Some("workload"));
            get_workload_detail(&connection, &namespace, &kind, &name).await
        }
        "set_workload_images" | "set_image" => {
            let kind = {
                let raw = payload_str(payload, "kind", Some("workload_kind"));
                if raw.is_empty() {
                    "Deployment".to_string()
                } else {
                    raw
                }
            };
            let name = payload_str(payload, "name", Some("workload"));
            let mut images = payload_string_map(payload, "container_images")
                .or_else(|| payload_string_map(payload, "images"))
                .unwrap_or_default();
            if images.is_empty() {
                let container = payload_str(payload, "container", None);
                let image = payload_str(payload, "image", None);
                if !container.is_empty() && !image.is_empty() {
                    images.insert(container, image);
                }
            }
            let change_cause = payload_str(payload, "change_cause", None);
            set_workload_images(&connection, &namespace, &kind, &name, &images, &change_cause).await
        }
        "scale_workload" => {
            let kind = {
                let raw = payload_str(payload, "kind", Some("workload_kind"));
                if raw.is_empty() {
                    "Deployment".to_string()
                } else {
                    raw
                }
            };
            let name = payload_str(payload, "name", Some("workload"));
            let replicas = payload_i64(payload, "replicas").ok_or_else(|| {
                (StatusCode::BAD_REQUEST, "副本数必须是有效整数。".to_string())
            })?;
            scale_workload(&connection, &namespace, &kind, &name, replicas).await
        }
        "restart_workload" => {
            let kind = {
                let raw = payload_str(payload, "kind", Some("workload_kind"));
                if raw.is_empty() {
                    "Deployment".to_string()
                } else {
                    raw
                }
            };
            let name = payload_str(payload, "name", Some("workload"));
            restart_workload(&connection, &namespace, &kind, &name).await
        }
        "undo_workload_rollout" | "rollback_workload" => {
            let kind = {
                let raw = payload_str(payload, "kind", Some("workload_kind"));
                if raw.is_empty() {
                    "Deployment".to_string()
                } else {
                    raw
                }
            };
            let name = payload_str(payload, "name", Some("workload"));
            let revision = payload_i64(payload, "target_revision")
                .or_else(|| payload_i64(payload, "revision"))
                .filter(|value| *value > 0);
            undo_workload_rollout(&connection, &namespace, &kind, &name, revision).await
        }
        "wait_workload_ready" => {
            let kind = {
                let raw = payload_str(payload, "kind", Some("workload_kind"));
                if raw.is_empty() {
                    "Deployment".to_string()
                } else {
                    raw
                }
            };
            let name = payload_str(payload, "name", Some("workload"));
            let timeout = payload_i64(payload, "timeout_seconds")
                .or_else(|| payload_i64(payload, "wait_timeout"))
                .unwrap_or(300)
                .max(5) as u64;
            let poll_interval = payload_i64(payload, "poll_interval_seconds")
                .unwrap_or(3)
                .max(1) as u64;
            wait_workload_ready(&connection, &namespace, &kind, &name, timeout, poll_interval).await
        }
        "diagnose_workload" => {
            let kind = {
                let raw = payload_str(payload, "kind", Some("workload_kind"));
                if raw.is_empty() {
                    "Deployment".to_string()
                } else {
                    raw
                }
            };
            let name = payload_str(payload, "name", Some("workload"));
            diagnose_workload(&connection, &cluster.slug, &namespace, &kind, &name).await
        }
        "list_pods" => {
            let label_selector = payload_str(payload, "label_selector", None);
            let items = list_pods(&connection, &namespace, &label_selector).await?;
            Ok(json!({ "namespace": namespace, "items": items }))
        }
        "delete_pod" => {
            let pod_name = payload_str(payload, "pod_name", Some("pod"));
            delete_pod(&connection, &namespace, &pod_name).await
        }
        "get_pod_logs" | "pod_logs" => {
            let pod_name = payload_str(payload, "pod_name", Some("pod"));
            let container = payload_str(payload, "container", None);
            let tail_lines = payload_i64(payload, "tail_lines").unwrap_or(200);
            let previous = payload_bool(payload, "previous", false);
            let timestamps = payload_bool(payload, "timestamps", true);
            let logs = get_pod_logs(
                &connection,
                &namespace,
                &pod_name,
                &container,
                tail_lines,
                previous,
                timestamps,
            )
            .await?;
            Ok(json!({
                "pod": pod_name,
                "namespace": namespace,
                "container": container,
                "logs": logs
            }))
        }
        "iter_pod_log_lines" => {
            let pod_name = payload_str(payload, "pod_name", Some("pod"));
            let container = payload_str(payload, "container", None);
            let tail_lines = payload_i64(payload, "tail_lines").unwrap_or(200);
            let previous = payload_bool(payload, "previous", false);
            let timestamps = payload_bool(payload, "timestamps", true);
            let logs = get_pod_logs(
                &connection,
                &namespace,
                &pod_name,
                &container,
                tail_lines,
                previous,
                timestamps,
            )
            .await?;
            let lines: Vec<String> = logs.lines().map(str::to_string).collect();
            Ok(json!({
                "pod": pod_name,
                "namespace": namespace,
                "lines": lines
            }))
        }
        "run_job" => {
            let options = RunJobOptions {
                job_prefix: {
                    let prefix = payload_str(payload, "job_prefix", Some("job_name"));
                    if prefix.is_empty() {
                        "tasknexus-job".to_string()
                    } else {
                        prefix
                    }
                },
                manifest_yaml: payload_str(payload, "manifest_yaml", None),
                source_deployment_name: payload_str(
                    payload,
                    "source_deployment_name",
                    Some("source_deployment"),
                ),
                source_container: payload_str(payload, "source_container", None),
                image: payload_str(payload, "image", None),
                command: parse_component_string_list(payload.get("command"))?,
                args: parse_component_string_list(payload.get("args"))?,
                run_mode: {
                    let mode = payload_str(payload, "run_mode", None);
                    if mode.is_empty() {
                        "auto".to_string()
                    } else {
                        mode
                    }
                },
                watch_hash: payload_str(payload, "watch_hash", None),
                state_annotation: payload_str(payload, "state_annotation", None),
                backoff_limit: payload_i64(payload, "backoff_limit").unwrap_or(1),
                ttl_seconds_after_finished: payload_i64(payload, "ttl_seconds_after_finished")
                    .unwrap_or(3600),
                wait_timeout: payload_i64(payload, "wait_timeout").unwrap_or(300).max(10) as u64,
            };
            run_job(&connection, &namespace, options).await
        }
        "list_services" => {
            let services = list_services(&connection, &namespace).await?;
            Ok(json!({ "namespace": namespace, "services": services }))
        }
        "list_ingresses" => {
            let ingresses = list_ingresses(&connection, &namespace).await?;
            Ok(json!({ "namespace": namespace, "ingresses": ingresses }))
        }
        "list_events" => {
            let involved_name = payload_str(payload, "involved_name", None);
            let items = list_events(&connection, &namespace, &involved_name).await?;
            Ok(json!({ "namespace": namespace, "items": items }))
        }
        "get_resource_yaml" => {
            let kind = payload_str(payload, "kind", None);
            let name = payload_str(payload, "name", None);
            let api_version = payload_str(payload, "api_version", Some("apiVersion"));
            let yaml_text = get_resource_yaml(
                &connection,
                &namespace,
                (!api_version.is_empty()).then_some(api_version.as_str()),
                &kind,
                &name,
            )
            .await?;
            Ok(json!({
                "kind": kind,
                "name": name,
                "namespace": namespace,
                "yaml": yaml_text
            }))
        }
        "describe_resource" => {
            let kind = {
                let raw = payload_str(payload, "kind", None);
                if raw.is_empty() {
                    "Deployment".to_string()
                } else {
                    raw
                }
            };
            let name = payload_str(payload, "name", None);
            let api_version = payload_str(payload, "api_version", Some("apiVersion"));
            let yaml_text = get_resource_yaml(
                &connection,
                &namespace,
                (!api_version.is_empty()).then_some(api_version.as_str()),
                &kind,
                &name,
            )
            .await?;
            let mut events = list_events(&connection, &namespace, &name)
                .await
                .unwrap_or_default();
            events.truncate(20);
            Ok(json!({
                "cluster": cluster.slug,
                "namespace": namespace,
                "kind": kind,
                "name": name,
                "yaml": yaml_text,
                "events": events
            }))
        }
        "apply_manifest_yaml" | "apply_manifest" => {
            let manifest_yaml = payload_str(payload, "manifest_yaml", Some("yaml"));
            if manifest_yaml.is_empty() {
                let ensured = ensure_namespace(&connection, &namespace, None, None).await?;
                return Ok(json!({ "dry_run": false, "results": [ensured] }));
            }
            let dry_run = payload_bool(payload, "dry_run", false);
            let results = apply_manifest_yaml(&connection, &namespace, &manifest_yaml, dry_run).await?;
            Ok(json!({ "dry_run": dry_run, "results": results }))
        }
        "delete_manifest_yaml" => {
            let manifest_yaml = payload_str(payload, "manifest_yaml", Some("yaml"));
            let results = delete_manifest_yaml(&connection, &namespace, &manifest_yaml).await?;
            Ok(json!({ "results": results }))
        }
        "delete_resource" => {
            let kind = payload_str(payload, "kind", None);
            let name = payload_str(payload, "name", None);
            let api_version = payload_str(payload, "api_version", Some("apiVersion"));
            delete_resource(
                &connection,
                &namespace,
                (!api_version.is_empty()).then_some(api_version.as_str()),
                &kind,
                &name,
            )
            .await
        }
        "list_custom_objects" => {
            let group = payload_str(payload, "group", None);
            let version = payload_str(payload, "version", None);
            let plural = payload_str(payload, "plural", None);
            let label_selector = payload_str(payload, "label_selector", None);
            let field_selector = payload_str(payload, "field_selector", None);
            let items = list_custom_objects(
                &connection,
                &namespace,
                &group,
                &version,
                &plural,
                &label_selector,
                &field_selector,
            )
            .await?;
            Ok(json!({ "items": items }))
        }
        "get_custom_object" => {
            let group = payload_str(payload, "group", None);
            let version = payload_str(payload, "version", None);
            let plural = payload_str(payload, "plural", None);
            let name = payload_str(payload, "name", None);
            get_custom_object(&connection, &namespace, &group, &version, &plural, &name).await
        }
        "apply_custom_object" => {
            let group = payload_str(payload, "group", None);
            let version = payload_str(payload, "version", None);
            let plural = payload_str(payload, "plural", None);
            let name = payload_str(payload, "name", None);
            let body = payload.get("body").ok_or_else(|| {
                (StatusCode::BAD_REQUEST, "应用自定义资源必须提供 body 对象。".to_string())
            })?;
            apply_custom_object(&connection, &namespace, &group, &version, &plural, &name, body)
                .await
        }
        "delete_custom_object" => {
            let group = payload_str(payload, "group", None);
            let version = payload_str(payload, "version", None);
            let plural = payload_str(payload, "plural", None);
            let name = payload_str(payload, "name", None);
            delete_custom_object(&connection, &namespace, &group, &version, &plural, &name).await
        }
        "has_crd" => {
            let group = payload_str(payload, "group", None);
            let version = payload_str(payload, "version", None);
            let plural = payload_str(payload, "plural", None);
            let exists = has_crd(&connection, &group, &version, &plural).await?;
            Ok(json!({
                "exists": exists,
                "group": group,
                "version": version,
                "plural": plural
            }))
        }
        "proxy_service_request" => {
            let service_name = payload_str(payload, "service_name", Some("service"));
            let port = payload
                .get("port")
                .map(|value| match value {
                    Value::String(text) => text.trim().to_string(),
                    Value::Number(number) => number.to_string(),
                    _ => String::new(),
                })
                .unwrap_or_default();
            let path = payload_str(payload, "path", None);
            let scheme = {
                let raw = payload_str(payload, "scheme", None);
                if raw.is_empty() {
                    "http".to_string()
                } else {
                    raw
                }
            };
            let http_method = {
                let raw = payload_str(payload, "method", Some("http_method"));
                if raw.is_empty() {
                    "GET".to_string()
                } else {
                    raw
                }
            };
            let timeout = payload_i64(payload, "timeout").unwrap_or(20).max(1) as u64;
            proxy_service_request(
                &connection,
                &namespace,
                &service_name,
                &port,
                &path,
                &scheme,
                &http_method,
                payload.get("query_params"),
                payload.get("headers").and_then(Value::as_object),
                payload.get("body"),
                timeout,
            )
            .await
        }
        "upsert_image_pull_secret" => {
            let secret_name = payload_str(payload, "secret_name", Some("name"));
            let registry = payload_str(payload, "registry", None);
            let username = payload_str(payload, "username", None);
            let password = payload_str(payload, "password", None);
            upsert_image_pull_secret(
                &connection,
                &cluster.slug,
                &namespace,
                &secret_name,
                &registry,
                &username,
                &password,
            )
            .await
        }
        other => Err((
            StatusCode::NOT_FOUND,
            format!("未知 Kubernetes 跨插件服务调用：k8s.client.{other}"),
        )),
    }
}
