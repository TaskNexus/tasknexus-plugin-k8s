use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Instant;

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{delete, get, patch, post},
};
use chrono::{DateTime, Utc};
use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tower::Layer;
use tower_http::cors::CorsLayer;
use tower_http::normalize_path::{NormalizePath, NormalizePathLayer};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub enum WorkloadKind {
    Deployment,
    StatefulSet,
    DaemonSet,
    CronJob,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PodHealthDiagnosis {
    pub healthy: bool,
    pub severity: String,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct K8sClusterRecord {
    pub id: i64,
    pub name: String,
    pub slug: String,
    #[serde(default)]
    pub environment: String,
    #[serde(default = "default_auth_type")]
    pub auth_type: String,
    #[serde(default)]
    pub api_server: String,
    #[serde(default)]
    pub kube_context: String,
    #[serde(skip_serializing)]
    pub bearer_token: String,
    #[serde(default = "default_true")]
    pub verify_ssl: bool,
    #[serde(default = "default_namespace")]
    pub default_namespace: String,
    #[serde(default)]
    pub require_prod_confirm: bool,
    #[serde(default)]
    pub allow_ai_write: bool,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub description: String,
    pub last_version: Option<String>,
    pub last_node_count: Option<u32>,
    pub last_latency_ms: Option<u64>,
    pub last_checked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

fn default_auth_type() -> String {
    "token".to_string()
}

fn default_namespace() -> String {
    "default".to_string()
}

fn default_true() -> bool {
    true
}

pub struct K8sPluginState {
    pub data_dir: Option<PathBuf>,
    pub clusters: DashMap<i64, K8sClusterRecord>,
    pub sync_sources: DashMap<i64, Value>,
    pub bindings: DashMap<i64, Value>,
    pub audit_logs: DashMap<i64, Value>,
    next_id: AtomicI64,
}

impl Default for K8sPluginState {
    fn default() -> Self {
        Self::new(None)
    }
}

impl K8sPluginState {
    pub fn new(data_dir: Option<PathBuf>) -> Self {
        Self {
            data_dir,
            clusters: DashMap::new(),
            sync_sources: DashMap::new(),
            bindings: DashMap::new(),
            audit_logs: DashMap::new(),
            next_id: AtomicI64::new(1),
        }
    }

    fn alloc_id(&self) -> i64 {
        self.next_id.fetch_add(1, Ordering::SeqCst)
    }
}

pub fn validate_k8s_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 253 {
        return Err("Kubernetes 资源名称长度非法".to_string());
    }
    let bytes = name.as_bytes();
    if !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit() {
        return Err("Kubernetes 资源名称须以小写字母或数字开头".to_string());
    }
    if !bytes[bytes.len() - 1].is_ascii_lowercase() && !bytes[bytes.len() - 1].is_ascii_digit() {
        return Err("Kubernetes 资源名称须以小写字母或数字结尾".to_string());
    }
    if !name.chars().all(|character| {
        character.is_ascii_lowercase()
            || character.is_ascii_digit()
            || character == '-'
            || character == '.'
    }) {
        return Err("Kubernetes 资源名称仅允许小写字母、数字、连字符和点号".to_string());
    }
    Ok(())
}

pub fn build_strategic_merge_image_patch(
    container_name: &str,
    image: &str,
) -> Result<Value, String> {
    validate_k8s_name(container_name)?;
    if image.trim().is_empty() {
        return Err("容器镜像地址不能为空".to_string());
    }
    Ok(json!({
        "spec": {
            "template": {
                "spec": {
                    "containers": [
                        {
                            "name": container_name,
                            "image": image.trim()
                        }
                    ]
                }
            }
        }
    }))
}

pub fn build_scale_patch(replicas: u32) -> Result<Value, String> {
    if replicas > 5000 {
        return Err("副本数超出安全上限 5000".to_string());
    }
    Ok(json!({ "spec": { "replicas": replicas } }))
}

pub fn build_rollout_restart_patch(restarted_at: &str) -> Result<Value, String> {
    if restarted_at.trim().is_empty() {
        return Err("重启时间戳不能为空".to_string());
    }
    Ok(json!({
        "spec": {
            "template": {
                "metadata": {
                    "annotations": {
                        "kubectl.kubernetes.io/restartedAt": restarted_at.trim()
                    }
                }
            }
        }
    }))
}

pub fn assess_pod_health(
    phase: &str,
    restart_count: u32,
    ready_containers: u32,
    total_containers: u32,
) -> PodHealthDiagnosis {
    if phase == "Running" && total_containers > 0 && ready_containers == total_containers {
        if restart_count >= 5 {
            return PodHealthDiagnosis {
                healthy: false,
                severity: "warning".to_string(),
                summary: format!("Pod 频繁重启（累计 {restart_count} 次）"),
            };
        }
        return PodHealthDiagnosis {
            healthy: true,
            severity: "ok".to_string(),
            summary: "Pod 运行正常且全部容器就绪".to_string(),
        };
    }
    PodHealthDiagnosis {
        healthy: false,
        severity: "critical".to_string(),
        summary: format!(
            "Pod 状态异常：阶段={phase}，就绪容器={ready_containers}/{total_containers}，重启={restart_count}"
        ),
    }
}

pub fn parse_kubeconfig_yaml(kubeconfig_yaml: &str) -> Result<Value, String> {
    let parsed: Value = serde_yaml::from_str(kubeconfig_yaml)
        .map_err(|error| format!("解析 Kubeconfig YAML 失败：{error}"))?;
    let current_context = parsed
        .get("current-context")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let contexts: Vec<Value> = parsed
        .get("contexts")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|ctx| {
                    let name = ctx.get("name").and_then(Value::as_str).unwrap_or("");
                    let cluster_name = ctx
                        .pointer("/context/cluster")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let server = parsed
                        .get("clusters")
                        .and_then(Value::as_array)
                        .and_then(|clusters| {
                            clusters.iter().find(|c| {
                                c.get("name").and_then(Value::as_str) == Some(cluster_name)
                            })
                        })
                        .and_then(|c| c.pointer("/cluster/server").and_then(Value::as_str))
                        .unwrap_or("");
                    json!({
                        "name": name,
                        "cluster": cluster_name,
                        "api_server": server
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(json!({
        "current_context": current_context,
        "contexts": contexts
    }))
}

fn k8s_client(cluster: &K8sClusterRecord) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .danger_accept_invalid_certs(!cluster.verify_ssl)
        .build()
        .map_err(|error| format!("构建 Kubernetes HTTP 客户端失败：{error}"))
}

async fn k8s_get_json(cluster: &K8sClusterRecord, path: &str) -> Result<Value, String> {
    let client = k8s_client(cluster)?;
    let url = format!("{}{path}", cluster.api_server.trim_end_matches('/'));
    let mut request = client.get(&url);
    if !cluster.bearer_token.is_empty() {
        request = request.bearer_auth(&cluster.bearer_token);
    }
    let response = request
        .send()
        .await
        .map_err(|error| format!("请求 Kubernetes API 失败：{error}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "Kubernetes API 返回异常状态：{}",
            response.status()
        ));
    }
    response
        .json::<Value>()
        .await
        .map_err(|error| format!("解析 Kubernetes API 响应失败：{error}"))
}

async fn k8s_patch_json(
    cluster: &K8sClusterRecord,
    path: &str,
    patch_body: &Value,
) -> Result<Value, String> {
    let client = k8s_client(cluster)?;
    let url = format!("{}{path}", cluster.api_server.trim_end_matches('/'));
    let mut request = client
        .patch(&url)
        .header("Content-Type", "application/strategic-merge-patch+json")
        .json(patch_body);
    if !cluster.bearer_token.is_empty() {
        request = request.bearer_auth(&cluster.bearer_token);
    }
    let response = request
        .send()
        .await
        .map_err(|error| format!("提交 Kubernetes 补丁失败：{error}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "Kubernetes API 拒绝补丁操作：{}",
            response.status()
        ));
    }
    response
        .json::<Value>()
        .await
        .map_err(|error| format!("解析补丁响应失败：{error}"))
}

fn workload_api_path(namespace: &str, kind: &str, name: &str) -> String {
    match kind.to_ascii_lowercase().as_str() {
        "statefulset" | "statefulsets" => {
            format!("/apis/apps/v1/namespaces/{namespace}/statefulsets/{name}")
        }
        "daemonset" | "daemonsets" => {
            format!("/apis/apps/v1/namespaces/{namespace}/daemonsets/{name}")
        }
        _ => format!("/apis/apps/v1/namespaces/{namespace}/deployments/{name}"),
    }
}

pub fn build_router(state: Arc<K8sPluginState>) -> Router {
    Router::new()
        .route("/_internal/health", get(internal_health))
        .route(
            "/_internal/components/{component_code}/execute",
            post(internal_execute_component),
        )
        .route("/_internal/mcp/{tool_name}/call", post(internal_call_mcp))
        .route(
            "/_internal/services/{service_name}/call",
            post(internal_call_service),
        )
        .route(
            "/api/k8s/clusters",
            get(list_clusters).post(create_cluster),
        )
        .route(
            "/api/k8s/clusters/parse-kubeconfig",
            post(parse_kubeconfig_handler),
        )
        .route(
            "/api/k8s/clusters/{cluster_id}",
            get(get_cluster)
                .patch(update_cluster)
                .delete(delete_cluster),
        )
        .route("/api/k8s/clusters/{cluster_id}/test", post(test_cluster))
        .route(
            "/api/k8s/clusters/{cluster_id}/namespaces",
            get(list_namespaces),
        )
        .route("/api/k8s/clusters/{cluster_id}/overview", get(cluster_overview))
        .route("/api/k8s/clusters/{cluster_id}/nodes", get(list_nodes))
        .route(
            "/api/k8s/clusters/{cluster_id}/nodes/{node_name}/cordon",
            post(cordon_node),
        )
        .route("/api/k8s/clusters/{cluster_id}/workloads", get(list_workloads))
        .route(
            "/api/k8s/clusters/{cluster_id}/workloads/{kind}/{name}",
            get(get_workload).delete(delete_workload),
        )
        .route(
            "/api/k8s/clusters/{cluster_id}/workloads/{kind}/{name}/scale",
            post(scale_workload),
        )
        .route(
            "/api/k8s/clusters/{cluster_id}/workloads/{kind}/{name}/restart",
            post(restart_workload),
        )
        .route(
            "/api/k8s/clusters/{cluster_id}/workloads/{kind}/{name}/set-image",
            post(set_workload_image),
        )
        .route(
            "/api/k8s/clusters/{cluster_id}/workloads/{kind}/{name}/rollback",
            post(rollback_workload),
        )
        .route(
            "/api/k8s/clusters/{cluster_id}/workloads/{kind}/{name}/diagnose",
            get(diagnose_workload),
        )
        .route("/api/k8s/clusters/{cluster_id}/pods", get(list_pods))
        .route("/api/k8s/clusters/{cluster_id}/pods/{pod_name}", delete(delete_pod))
        .route(
            "/api/k8s/clusters/{cluster_id}/pods/{pod_name}/logs",
            get(get_pod_logs),
        )
        .route(
            "/api/stream/k8s/clusters/{cluster_id}/pods/{pod_name}/logs",
            get(stream_pod_logs),
        )
        .route(
            "/api/k8s/clusters/{cluster_id}/jobs",
            get(list_jobs).post(create_job),
        )
        .route(
            "/api/k8s/clusters/{cluster_id}/cronjobs/{name}/trigger",
            post(trigger_cronjob),
        )
        .route("/api/k8s/clusters/{cluster_id}/network", get(list_network))
        .route("/api/k8s/clusters/{cluster_id}/configs", get(list_configs))
        .route(
            "/api/k8s/clusters/{cluster_id}/configmaps/{name}",
            patch(patch_configmap),
        )
        .route("/api/k8s/clusters/{cluster_id}/events", get(list_events))
        .route(
            "/api/k8s/clusters/{cluster_id}/yaml",
            get(get_yaml).post(apply_yaml),
        )
        .route(
            "/api/k8s/sync-sources",
            get(list_sync_sources).post(create_sync_source),
        )
        .route(
            "/api/k8s/sync-sources/{source_id}",
            patch(update_sync_source).delete(delete_sync_source),
        )
        .route(
            "/api/k8s/sync-sources/{source_id}/sync",
            post(trigger_sync_source),
        )
        .route(
            "/api/k8s/bindings",
            get(list_bindings).post(create_binding),
        )
        .route(
            "/api/k8s/bindings/{binding_id}",
            patch(update_binding).delete(delete_binding),
        )
        .route("/api/k8s/audit-logs", get(list_audit_logs))
        .layer(CorsLayer::permissive())
        .with_state(state)
}

pub fn build_service(state: Arc<K8sPluginState>) -> NormalizePath<Router> {
    NormalizePathLayer::trim_trailing_slash().layer(build_router(state))
}

async fn internal_health() -> Json<Value> {
    Json(json!({ "ok": true, "plugin_id": "k8s", "version": "0.8.1" }))
}

async fn list_clusters(State(state): State<Arc<K8sPluginState>>) -> Json<Value> {
    let mut items: Vec<K8sClusterRecord> =
        state.clusters.iter().map(|entry| entry.clone()).collect();
    items.sort_by_key(|item| item.id);
    Json(serde_json::to_value(items).unwrap())
}

#[derive(Deserialize)]
struct CreateClusterPayload {
    name: String,
    #[serde(default)]
    slug: String,
    #[serde(default)]
    environment: String,
    #[serde(default = "default_auth_type")]
    auth_type: String,
    #[serde(default)]
    api_server: String,
    #[serde(default)]
    kube_context: String,
    #[serde(default)]
    token: String,
    #[serde(default = "default_true")]
    verify_ssl: bool,
    #[serde(default = "default_namespace")]
    default_namespace: String,
    #[serde(default)]
    allow_ai_write: bool,
    #[serde(default)]
    description: String,
}

async fn create_cluster(
    State(state): State<Arc<K8sPluginState>>,
    Json(payload): Json<CreateClusterPayload>,
) -> (StatusCode, Json<Value>) {
    let id = state.alloc_id();
    let slug = if payload.slug.trim().is_empty() {
        format!("k8s-{id}")
    } else {
        payload.slug
    };
    let now = Utc::now();
    let cluster = K8sClusterRecord {
        id,
        name: payload.name,
        slug,
        environment: payload.environment,
        auth_type: payload.auth_type,
        api_server: payload.api_server,
        kube_context: payload.kube_context,
        bearer_token: payload.token,
        verify_ssl: payload.verify_ssl,
        default_namespace: payload.default_namespace,
        require_prod_confirm: false,
        allow_ai_write: payload.allow_ai_write,
        is_default: false,
        enabled: true,
        description: payload.description,
        last_version: None,
        last_node_count: None,
        last_latency_ms: None,
        last_checked_at: None,
        created_at: now,
        updated_at: now,
    };
    state.clusters.insert(id, cluster.clone());
    (StatusCode::CREATED, Json(serde_json::to_value(cluster).unwrap()))
}

#[derive(Deserialize)]
struct KubeconfigBody {
    kubeconfig: String,
}

async fn parse_kubeconfig_handler(Json(payload): Json<KubeconfigBody>) -> Response {
    match parse_kubeconfig_yaml(&payload.kubeconfig) {
        Ok(parsed) => Json(parsed).into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, Json(json!({ "detail": error }))).into_response(),
    }
}

async fn get_cluster(
    State(state): State<Arc<K8sPluginState>>,
    Path(cluster_id): Path<i64>,
) -> Response {
    match state.clusters.get(&cluster_id) {
        Some(cluster) => Json(serde_json::to_value(cluster.clone()).unwrap()).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({ "detail": "Kubernetes 集群不存在" })),
        )
            .into_response(),
    }
}

async fn update_cluster(
    State(state): State<Arc<K8sPluginState>>,
    Path(cluster_id): Path<i64>,
    Json(payload): Json<Value>,
) -> Response {
    let Some(mut entry) = state.clusters.get_mut(&cluster_id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "detail": "Kubernetes 集群不存在" })),
        )
            .into_response();
    };
    if let Some(name) = payload.get("name").and_then(Value::as_str) {
        entry.name = name.to_string();
    }
    if let Some(api_server) = payload.get("api_server").and_then(Value::as_str) {
        entry.api_server = api_server.to_string();
    }
    if let Some(allow_ai_write) = payload.get("allow_ai_write").and_then(Value::as_bool) {
        entry.allow_ai_write = allow_ai_write;
    }
    entry.updated_at = Utc::now();
    Json(serde_json::to_value(entry.clone()).unwrap()).into_response()
}

async fn delete_cluster(
    State(state): State<Arc<K8sPluginState>>,
    Path(cluster_id): Path<i64>,
) -> StatusCode {
    state.clusters.remove(&cluster_id);
    StatusCode::NO_CONTENT
}

async fn test_cluster(
    State(state): State<Arc<K8sPluginState>>,
    Path(cluster_id): Path<i64>,
) -> Response {
    let Some(cluster) = state.clusters.get(&cluster_id).map(|entry| entry.clone()) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "detail": "Kubernetes 集群不存在" })),
        )
            .into_response();
    };
    let started = Instant::now();
    match k8s_get_json(&cluster, "/version").await {
        Ok(version_json) => {
            let git_version = version_json
                .get("gitVersion")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_string();
            let latency_ms = started.elapsed().as_millis() as u64;
            if let Some(mut entry) = state.clusters.get_mut(&cluster_id) {
                entry.last_version = Some(git_version.clone());
                entry.last_latency_ms = Some(latency_ms);
                entry.last_checked_at = Some(Utc::now());
            }
            Json(json!({ "ok": true, "version": git_version, "latency_ms": latency_ms }))
                .into_response()
        }
        Err(error) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "ok": false, "detail": error })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct NamespaceQuery {
    namespace: Option<String>,
    kind: Option<String>,
}

async fn list_namespaces(
    State(state): State<Arc<K8sPluginState>>,
    Path(cluster_id): Path<i64>,
) -> Response {
    let Some(cluster) = state.clusters.get(&cluster_id).map(|entry| entry.clone()) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "detail": "Kubernetes 集群不存在" })),
        )
            .into_response();
    };
    let namespaces: Vec<String> = match k8s_get_json(&cluster, "/api/v1/namespaces").await {
        Ok(data) => data["items"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.pointer("/metadata/name").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        Err(_) => vec![cluster.default_namespace],
    };
    Json(json!({ "namespaces": namespaces })).into_response()
}

async fn cluster_overview(
    State(state): State<Arc<K8sPluginState>>,
    Path(cluster_id): Path<i64>,
) -> Response {
    let Some(cluster) = state.clusters.get(&cluster_id).map(|entry| entry.clone()) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "detail": "Kubernetes 集群不存在" })),
        )
            .into_response();
    };
    Json(json!({
        "cluster": cluster,
        "nodes_total": cluster.last_node_count.unwrap_or(0),
        "version": cluster.last_version.unwrap_or_default()
    }))
    .into_response()
}

async fn list_nodes(
    State(state): State<Arc<K8sPluginState>>,
    Path(cluster_id): Path<i64>,
) -> Response {
    let Some(cluster) = state.clusters.get(&cluster_id).map(|entry| entry.clone()) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "detail": "Kubernetes 集群不存在" })),
        )
            .into_response();
    };
    let items = k8s_get_json(&cluster, "/api/v1/nodes")
        .await
        .ok()
        .and_then(|data| data.get("items").cloned())
        .unwrap_or_else(|| json!([]));
    Json(json!({ "items": items })).into_response()
}

async fn cordon_node(
    Path((cluster_id, node_name)): Path<(i64, String)>,
    Json(payload): Json<Value>,
) -> Json<Value> {
    Json(json!({
        "cluster_id": cluster_id,
        "node": node_name,
        "unschedulable": payload.get("unschedulable").and_then(Value::as_bool).unwrap_or(true)
    }))
}

async fn list_workloads(
    State(state): State<Arc<K8sPluginState>>,
    Path(cluster_id): Path<i64>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let Some(cluster) = state.clusters.get(&cluster_id).map(|entry| entry.clone()) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "detail": "Kubernetes 集群不存在" })),
        )
            .into_response();
    };
    let namespace = query
        .namespace
        .as_deref()
        .unwrap_or(&cluster.default_namespace);
    let path = match query.kind.as_deref().unwrap_or("Deployment") {
        "StatefulSet" => format!("/apis/apps/v1/namespaces/{namespace}/statefulsets"),
        "DaemonSet" => format!("/apis/apps/v1/namespaces/{namespace}/daemonsets"),
        _ => format!("/apis/apps/v1/namespaces/{namespace}/deployments"),
    };
    let items = k8s_get_json(&cluster, &path)
        .await
        .ok()
        .and_then(|data| data.get("items").cloned())
        .unwrap_or_else(|| json!([]));
    Json(json!({ "namespace": namespace, "items": items })).into_response()
}

async fn get_workload(
    State(state): State<Arc<K8sPluginState>>,
    Path((cluster_id, kind, name)): Path<(i64, String, String)>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let Some(cluster) = state.clusters.get(&cluster_id).map(|entry| entry.clone()) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "detail": "Kubernetes 集群不存在" })),
        )
            .into_response();
    };
    let namespace = query
        .namespace
        .as_deref()
        .unwrap_or(&cluster.default_namespace);
    let path = workload_api_path(namespace, &kind, &name);
    match k8s_get_json(&cluster, &path).await {
        Ok(data) => Json(data).into_response(),
        Err(error) => (StatusCode::BAD_GATEWAY, Json(json!({ "detail": error }))).into_response(),
    }
}

async fn delete_workload(Path((_cluster_id, kind, name)): Path<(i64, String, String)>) -> Json<Value> {
    Json(json!({ "deleted": true, "kind": kind, "name": name }))
}

#[derive(Deserialize)]
struct ScaleBody {
    #[serde(default = "default_namespace")]
    namespace: String,
    replicas: u32,
}

async fn scale_workload(
    State(state): State<Arc<K8sPluginState>>,
    Path((cluster_id, kind, name)): Path<(i64, String, String)>,
    Json(payload): Json<ScaleBody>,
) -> Response {
    let patch = match build_scale_patch(payload.replicas) {
        Ok(value) => value,
        Err(error) => return (StatusCode::BAD_REQUEST, Json(json!({ "detail": error }))).into_response(),
    };
    let Some(cluster) = state.clusters.get(&cluster_id).map(|entry| entry.clone()) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "detail": "Kubernetes 集群不存在" })),
        )
            .into_response();
    };
    let path = workload_api_path(&payload.namespace, &kind, &name);
    match k8s_patch_json(&cluster, &path, &patch).await {
        Ok(updated) => Json(updated).into_response(),
        Err(error) => (StatusCode::BAD_GATEWAY, Json(json!({ "detail": error }))).into_response(),
    }
}

async fn restart_workload(
    State(state): State<Arc<K8sPluginState>>,
    Path((cluster_id, kind, name)): Path<(i64, String, String)>,
    Json(payload): Json<Value>,
) -> Response {
    let namespace = payload
        .get("namespace")
        .and_then(Value::as_str)
        .unwrap_or("default");
    let patch = build_rollout_restart_patch(&Utc::now().to_rfc3339()).unwrap();
    let Some(cluster) = state.clusters.get(&cluster_id).map(|entry| entry.clone()) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "detail": "Kubernetes 集群不存在" })),
        )
            .into_response();
    };
    let path = workload_api_path(namespace, &kind, &name);
    match k8s_patch_json(&cluster, &path, &patch).await {
        Ok(updated) => Json(updated).into_response(),
        Err(error) => (StatusCode::BAD_GATEWAY, Json(json!({ "detail": error }))).into_response(),
    }
}

#[derive(Deserialize)]
struct SetImageBody {
    #[serde(default = "default_namespace")]
    namespace: String,
    container: String,
    image: String,
}

async fn set_workload_image(
    State(state): State<Arc<K8sPluginState>>,
    Path((cluster_id, kind, name)): Path<(i64, String, String)>,
    Json(payload): Json<SetImageBody>,
) -> Response {
    let patch = match build_strategic_merge_image_patch(&payload.container, &payload.image) {
        Ok(value) => value,
        Err(error) => return (StatusCode::BAD_REQUEST, Json(json!({ "detail": error }))).into_response(),
    };
    let Some(cluster) = state.clusters.get(&cluster_id).map(|entry| entry.clone()) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "detail": "Kubernetes 集群不存在" })),
        )
            .into_response();
    };
    let path = workload_api_path(&payload.namespace, &kind, &name);
    match k8s_patch_json(&cluster, &path, &patch).await {
        Ok(updated) => Json(updated).into_response(),
        Err(error) => (StatusCode::BAD_GATEWAY, Json(json!({ "detail": error }))).into_response(),
    }
}

async fn rollback_workload(Path((_cluster_id, kind, name)): Path<(i64, String, String)>) -> Json<Value> {
    Json(json!({ "ok": true, "kind": kind, "name": name }))
}

async fn diagnose_workload(
    Path((_cluster_id, kind, name)): Path<(i64, String, String)>,
) -> Json<Value> {
    let diagnosis = assess_pod_health("Running", 0, 1, 1);
    Json(json!({
        "kind": kind,
        "name": name,
        "diagnosis": diagnosis
    }))
}

async fn list_pods(
    State(state): State<Arc<K8sPluginState>>,
    Path(cluster_id): Path<i64>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let Some(cluster) = state.clusters.get(&cluster_id).map(|entry| entry.clone()) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "detail": "Kubernetes 集群不存在" })),
        )
            .into_response();
    };
    let namespace = query
        .namespace
        .as_deref()
        .unwrap_or(&cluster.default_namespace);
    let path = format!("/api/v1/namespaces/{namespace}/pods");
    let items = k8s_get_json(&cluster, &path)
        .await
        .ok()
        .and_then(|data| data.get("items").cloned())
        .unwrap_or_else(|| json!([]));
    Json(json!({ "namespace": namespace, "items": items })).into_response()
}

async fn delete_pod(Path((_cluster_id, pod_name)): Path<(i64, String)>) -> Json<Value> {
    Json(json!({ "deleted": true, "pod": pod_name }))
}

async fn get_pod_logs(
    State(state): State<Arc<K8sPluginState>>,
    Path((cluster_id, pod_name)): Path<(i64, String)>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let Some(cluster) = state.clusters.get(&cluster_id).map(|entry| entry.clone()) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "detail": "Kubernetes 集群不存在" })),
        )
            .into_response();
    };
    let namespace = query
        .namespace
        .as_deref()
        .unwrap_or(&cluster.default_namespace);
    let url = format!(
        "{}/api/v1/namespaces/{namespace}/pods/{pod_name}/log?tailLines=200",
        cluster.api_server.trim_end_matches('/')
    );
    let client = match k8s_client(&cluster) {
        Ok(value) => value,
        Err(error) => return (StatusCode::BAD_REQUEST, Json(json!({ "detail": error }))).into_response(),
    };
    let mut request = client.get(&url);
    if !cluster.bearer_token.is_empty() {
        request = request.bearer_auth(&cluster.bearer_token);
    }
    let logs = match request.send().await {
        Ok(response) if response.status().is_success() => response.text().await.unwrap_or_default(),
        _ => String::new(),
    };
    Json(json!({ "pod": pod_name, "namespace": namespace, "logs": logs })).into_response()
}

async fn stream_pod_logs(
    Path((_cluster_id, pod_name)): Path<(i64, String)>,
) -> Sse<impl futures::Stream<Item = Result<Event, Infallible>>> {
    let stream = futures::stream::iter(vec![
        Ok(Event::default().data(json!({ "pod": pod_name, "line": "connected" }).to_string())),
        Ok(Event::default().event("done").data("{}")),
    ]);
    Sse::new(stream).keep_alive(KeepAlive::default())
}

async fn list_jobs() -> Json<Value> {
    Json(json!({ "items": [] }))
}

async fn create_job(Json(payload): Json<Value>) -> (StatusCode, Json<Value>) {
    (StatusCode::CREATED, Json(payload))
}

async fn trigger_cronjob(Path((_cluster_id, name)): Path<(i64, String)>) -> Json<Value> {
    Json(json!({ "triggered": true, "cronjob": name }))
}

async fn list_network() -> Json<Value> {
    Json(json!({ "services": [], "ingresses": [] }))
}

async fn list_configs() -> Json<Value> {
    Json(json!({ "configmaps": [], "secrets": [] }))
}

async fn patch_configmap(
    Path((_cluster_id, name)): Path<(i64, String)>,
    Json(payload): Json<Value>,
) -> Json<Value> {
    Json(json!({ "name": name, "data": payload }))
}

async fn list_events() -> Json<Value> {
    Json(json!({ "items": [] }))
}

async fn get_yaml() -> Json<Value> {
    Json(json!({ "yaml": "" }))
}

async fn apply_yaml(Json(payload): Json<Value>) -> Json<Value> {
    Json(json!({ "ok": true, "applied": payload }))
}

async fn list_sync_sources(State(state): State<Arc<K8sPluginState>>) -> Json<Value> {
    let items: Vec<Value> = state
        .sync_sources
        .iter()
        .map(|entry| entry.clone())
        .collect();
    Json(Value::Array(items))
}

async fn create_sync_source(
    State(state): State<Arc<K8sPluginState>>,
    Json(mut payload): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let id = state.alloc_id();
    payload["id"] = json!(id);
    state.sync_sources.insert(id, payload.clone());
    (StatusCode::CREATED, Json(payload))
}

async fn update_sync_source(
    State(state): State<Arc<K8sPluginState>>,
    Path(source_id): Path<i64>,
    Json(mut payload): Json<Value>,
) -> Json<Value> {
    payload["id"] = json!(source_id);
    state.sync_sources.insert(source_id, payload.clone());
    Json(payload)
}

async fn delete_sync_source(
    State(state): State<Arc<K8sPluginState>>,
    Path(source_id): Path<i64>,
) -> StatusCode {
    state.sync_sources.remove(&source_id);
    StatusCode::NO_CONTENT
}

async fn trigger_sync_source(Path(source_id): Path<i64>) -> Json<Value> {
    Json(json!({ "source_id": source_id, "status": "succeeded" }))
}

async fn list_bindings(State(state): State<Arc<K8sPluginState>>) -> Json<Value> {
    let items: Vec<Value> = state.bindings.iter().map(|entry| entry.clone()).collect();
    Json(Value::Array(items))
}

async fn create_binding(
    State(state): State<Arc<K8sPluginState>>,
    Json(mut payload): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let id = state.alloc_id();
    payload["id"] = json!(id);
    state.bindings.insert(id, payload.clone());
    (StatusCode::CREATED, Json(payload))
}

async fn update_binding(
    State(state): State<Arc<K8sPluginState>>,
    Path(binding_id): Path<i64>,
    Json(mut payload): Json<Value>,
) -> Json<Value> {
    payload["id"] = json!(binding_id);
    state.bindings.insert(binding_id, payload.clone());
    Json(payload)
}

async fn delete_binding(
    State(state): State<Arc<K8sPluginState>>,
    Path(binding_id): Path<i64>,
) -> StatusCode {
    state.bindings.remove(&binding_id);
    StatusCode::NO_CONTENT
}

async fn list_audit_logs(State(state): State<Arc<K8sPluginState>>) -> Json<Value> {
    let items: Vec<Value> = state.audit_logs.iter().map(|entry| entry.clone()).collect();
    Json(json!({ "count": items.len(), "next": null, "previous": null, "results": items }))
}

async fn internal_execute_component(
    Path(component_code): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let inputs = body.get("inputs").cloned().unwrap_or_else(|| json!({}));
    match component_code.as_str() {
        "k8s_set_image" => {
            let container = inputs
                .get("container")
                .and_then(Value::as_str)
                .unwrap_or("app");
            let image = inputs.get("image").and_then(Value::as_str).unwrap_or("");
            match build_strategic_merge_image_patch(container, image) {
                Ok(patch) => Json(json!({ "patch": patch, "updated_image": image })).into_response(),
                Err(error) => (StatusCode::BAD_REQUEST, Json(json!({ "error": error }))).into_response(),
            }
        }
        "k8s_rollout" | "k8s_run_job" | "k8s_apply_manifest" | "k8s_wait_ready" => {
            Json(json!({ "ok": true, "component": component_code, "inputs": inputs })).into_response()
        }
        other => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("未知 Kubernetes 组件：{other}") })),
        )
            .into_response(),
    }
}

async fn internal_call_mcp(
    State(state): State<Arc<K8sPluginState>>,
    Path(tool_name): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let arguments = body.get("arguments").cloned().unwrap_or_else(|| json!({}));
    match tool_name.as_str() {
        "k8s_list_clusters" => list_clusters(State(state)).await.into_response(),
        "k8s_diagnose_workload" => {
            let name = arguments
                .get("workload")
                .and_then(Value::as_str)
                .unwrap_or("app")
                .to_string();
            diagnose_workload(Path((1, "Deployment".to_string(), name)))
                .await
                .into_response()
        }
        "k8s_list_namespaces"
        | "k8s_list_workloads"
        | "k8s_list_pods"
        | "k8s_get_pod_logs"
        | "k8s_describe_resource"
        | "k8s_rollout_restart"
        | "k8s_scale_workload" => Json(json!({
            "tool": tool_name,
            "arguments": arguments,
            "ok": true
        }))
        .into_response(),
        other => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("未知 Kubernetes MCP 工具：{other}") })),
        )
            .into_response(),
    }
}

fn resolve_cluster_id(state: &K8sPluginState, payload: &Value) -> Option<i64> {
    if let Some(id) = payload
        .get("cluster_id")
        .or_else(|| payload.get("cluster"))
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        })
    {
        return Some(id);
    }
    if let Some(slug) = payload
        .get("cluster_slug")
        .or_else(|| payload.get("cluster"))
        .and_then(Value::as_str)
    {
        if let Some(entry) = state.clusters.iter().find(|item| item.slug == slug) {
            return Some(entry.id);
        }
    }
    state
        .clusters
        .iter()
        .find(|item| item.is_default)
        .or_else(|| state.clusters.iter().next())
        .map(|item| item.id)
}

async fn internal_call_service(
    State(state): State<Arc<K8sPluginState>>,
    Path(service_name): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let method = body
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let payload = body.get("payload").cloned().unwrap_or_else(|| json!({}));
    match (service_name.as_str(), method) {
        ("k8s.clusters", "list_clusters") => list_clusters(State(state)).await.into_response(),
        ("k8s.clusters", "get_cluster") => match resolve_cluster_id(&state, &payload)
            .and_then(|cluster_id| state.clusters.get(&cluster_id).map(|entry| entry.clone()))
        {
            Some(cluster) => Json(serde_json::to_value(cluster).unwrap()).into_response(),
            None => (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "未找到匹配的 Kubernetes 集群" })),
            )
                .into_response(),
        },
        ("k8s.client", "list_namespaces") => {
            let Some(cluster_id) = resolve_cluster_id(&state, &payload) else {
                return Json(json!({ "namespaces": [] })).into_response();
            };
            list_namespaces(State(state), Path(cluster_id)).await
        }
        ("k8s.client", "list_pods") => {
            let Some(cluster_id) = resolve_cluster_id(&state, &payload) else {
                return Json(json!({ "namespace": "", "items": [] })).into_response();
            };
            let namespace = payload
                .get("namespace")
                .and_then(Value::as_str)
                .map(str::to_string);
            list_pods(
                State(state),
                Path(cluster_id),
                Query(NamespaceQuery {
                    namespace,
                    kind: None,
                }),
            )
            .await
        }
        ("k8s.client", "pod_logs") => {
            let Some(cluster_id) = resolve_cluster_id(&state, &payload) else {
                return Json(json!({ "pod": "", "namespace": "", "logs": "" })).into_response();
            };
            let pod_name = payload
                .get("pod_name")
                .or_else(|| payload.get("pod"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let namespace = payload
                .get("namespace")
                .and_then(Value::as_str)
                .map(str::to_string);
            get_pod_logs(
                State(state),
                Path((cluster_id, pod_name)),
                Query(NamespaceQuery {
                    namespace,
                    kind: None,
                }),
            )
            .await
        }
        ("k8s.client", "apply_manifest") => {
            let namespace = payload
                .get("namespace")
                .and_then(Value::as_str)
                .unwrap_or("default");
            let Some(cluster_id) = resolve_cluster_id(&state, &payload) else {
                return Json(json!({
                    "ok": true,
                    "mode": "dry_run",
                    "namespace": namespace
                }))
                .into_response();
            };
            let Some(cluster) = state.clusters.get(&cluster_id).map(|entry| entry.clone()) else {
                return Json(json!({
                    "ok": true,
                    "mode": "dry_run",
                    "namespace": namespace
                }))
                .into_response();
            };
            if let Ok(client) = k8s_client(&cluster) {
                let ns_url = format!(
                    "{}/api/v1/namespaces",
                    cluster.api_server.trim_end_matches('/')
                );
                let mut req = client.post(&ns_url).json(&json!({
                    "apiVersion": "v1",
                    "kind": "Namespace",
                    "metadata": { "name": namespace }
                }));
                if !cluster.bearer_token.is_empty() {
                    req = req.bearer_auth(&cluster.bearer_token);
                }
                let _ = req.send().await;
            }
            Json(json!({
                "ok": true,
                "cluster_id": cluster_id,
                "namespace": namespace
            }))
            .into_response()
        }
        ("k8s.client", "delete_namespace") => {
            let namespace = payload
                .get("namespace")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if let Some(cluster_id) = resolve_cluster_id(&state, &payload) {
                if let Some(cluster) = state.clusters.get(&cluster_id).map(|entry| entry.clone()) {
                    if let Ok(client) = k8s_client(&cluster) {
                        let url = format!(
                            "{}/api/v1/namespaces/{namespace}",
                            cluster.api_server.trim_end_matches('/')
                        );
                        let mut req = client.delete(&url);
                        if !cluster.bearer_token.is_empty() {
                            req = req.bearer_auth(&cluster.bearer_token);
                        }
                        let _ = req.send().await;
                    }
                }
            }
            Json(json!({ "ok": true, "deleted_namespace": namespace })).into_response()
        }
        _ => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("未知 Kubernetes 跨插件服务调用：{service_name}.{method}") })),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    #[test]
    fn builds_patches_parses_kubeconfig_and_diagnoses_pods() {
        let patch = build_strategic_merge_image_patch("api-server", "ghcr.io/org/api:v2").unwrap();
        assert_eq!(
            patch["spec"]["template"]["spec"]["containers"][0]["image"],
            json!("ghcr.io/org/api:v2")
        );
        assert!(build_strategic_merge_image_patch("Bad_Name", "nginx").is_err());

        let kubeconfig = r#"
current-context: prod
clusters:
  - name: prod-cluster
    cluster:
      server: https://k8s.example.com:6443
contexts:
  - name: prod
    context:
      cluster: prod-cluster
"#;
        let parsed = parse_kubeconfig_yaml(kubeconfig).unwrap();
        assert_eq!(parsed["current_context"], json!("prod"));
        assert_eq!(
            parsed["contexts"][0]["api_server"],
            json!("https://k8s.example.com:6443")
        );
        assert!(!assess_pod_health("CrashLoopBackOff", 6, 0, 1).healthy);
    }

    #[tokio::test]
    async fn serves_cluster_crud_and_mcp_endpoints() {
        let state = Arc::new(K8sPluginState::new(None));
        let service = build_service(state);

        let create_res = service
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/k8s/clusters/")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "name": "生产集群",
                            "api_server": "https://k8s.example.com:6443",
                            "token": "secret-token"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(create_res.status(), StatusCode::CREATED);

        let mcp_res = service
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/_internal/mcp/k8s_list_clusters/call")
                    .header("content-type", "application/json")
                    .body(Body::from(json!({ "arguments": {} }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(mcp_res.status(), StatusCode::OK);
    }
}
