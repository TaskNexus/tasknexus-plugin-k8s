pub mod auth;
pub mod cleanup;
pub mod components;
pub mod gitlab_sync;
pub mod k8s_client;
pub mod kubeconfig;
pub mod mcp;
pub mod services;
pub mod ws_exec;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{delete, get, patch, post},
};
use chrono::{DateTime, Utc};
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use tokio::sync::mpsc;
use tower::Layer;
use tower_http::cors::CorsLayer;
use tower_http::normalize_path::{NormalizePath, NormalizePathLayer};
use uuid::Uuid;

use crate::auth::{
    AuthenticatedCaller, assert_namespace_allowed, assert_production_confirmation,
    authenticate_request, filter_allowed_namespaces, parse_optional_project_id,
    require_k8s_permission, resolve_effective_namespace, verify_internal_token,
    verify_project_exists,
};
use crate::cleanup::{internal_cleanup_preview, internal_cleanup_providers, internal_cleanup_run};
use crate::components::{internal_execute_component, parse_component_string_list};
use crate::gitlab_sync::sync_gitlab_source;
use crate::k8s_client::{
    K8sConnection, RunJobOptions, apply_manifest_yaml, cordon_node, delete_pod as k8s_delete_pod,
    delete_resource, diagnose_workload as k8s_diagnose_workload, get_cluster_overview,
    get_pod_logs as k8s_get_pod_logs, get_resource_yaml, get_workload_detail,
    list_configmaps, list_cronjobs, list_events as k8s_list_events, list_ingresses,
    list_jobs as k8s_list_jobs, list_namespaces as k8s_list_namespaces, list_nodes as k8s_list_nodes,
    list_pods as k8s_list_pods, list_secrets, list_services, list_workloads as k8s_list_workloads,
    parse_yaml_documents, restart_workload as k8s_restart_workload, run_job,
    scale_workload as k8s_scale_workload, set_workload_images, test_cluster_connection,
    trigger_cronjob as k8s_trigger_cronjob, undo_workload_rollout, update_configmap,
};
pub use crate::kubeconfig::{
    ResolvedK8sEndpoint, ensure_rustls_crypto_provider, extract_kubeconfig_metadata,
    resolve_kubeconfig_endpoint,
};
use crate::mcp::internal_call_mcp;
use crate::services::internal_call_service;
use crate::ws_exec::ws_pod_exec;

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

#[derive(Debug, Clone)]
pub struct K8sClusterRow {
    pub id: i64,
    pub name: String,
    pub slug: String,
    pub environment: String,
    pub auth_type: String,
    pub api_server: String,
    pub kube_context: String,
    pub encrypted_kubeconfig: String,
    pub encrypted_token: String,
    pub encrypted_ca_cert: String,
    pub verify_ssl: bool,
    pub default_namespace: String,
    pub require_prod_confirm: bool,
    pub allow_ai_write: bool,
    pub is_default: bool,
    pub enabled: bool,
    pub description: String,
    pub last_version: String,
    pub last_node_count: i32,
    pub last_latency_ms: Option<i32>,
    pub last_checked_at: Option<DateTime<Utc>>,
    pub project_binding_count: i64,
    pub sync_source_id: Option<i64>,
    pub sync_source_name: String,
    pub synced_context: String,
    pub last_synced_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl K8sClusterRow {
    pub fn from_pg_row(row: &sqlx::postgres::PgRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
            slug: row.try_get("slug")?,
            environment: row.try_get("environment")?,
            auth_type: row.try_get("auth_type")?,
            api_server: row.try_get("api_server")?,
            kube_context: row.try_get("kube_context")?,
            encrypted_kubeconfig: row.try_get("encrypted_kubeconfig")?,
            encrypted_token: row.try_get("encrypted_token")?,
            encrypted_ca_cert: row.try_get("encrypted_ca_cert")?,
            verify_ssl: row.try_get("verify_ssl")?,
            default_namespace: row.try_get("default_namespace")?,
            require_prod_confirm: row.try_get("require_prod_confirm")?,
            allow_ai_write: row.try_get("allow_ai_write")?,
            is_default: row.try_get("is_default")?,
            enabled: row.try_get("enabled")?,
            description: row.try_get("description")?,
            last_version: row.try_get("last_version")?,
            last_node_count: row.try_get("last_node_count")?,
            last_latency_ms: row.try_get("last_latency_ms")?,
            last_checked_at: row.try_get("last_checked_at")?,
            project_binding_count: row.try_get("project_binding_count")?,
            sync_source_id: row.try_get("sync_source_id")?,
            sync_source_name: row.try_get("sync_source_name")?,
            synced_context: row.try_get("synced_context")?,
            last_synced_at: row.try_get("last_synced_at")?,
            created_at: row.try_get("created_at")?,
            updated_at: row.try_get("updated_at")?,
        })
    }

    pub fn to_api_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "slug": self.slug,
            "environment": self.environment,
            "auth_type": self.auth_type,
            "api_server": self.api_server,
            "kube_context": self.kube_context,
            "has_kubeconfig": !self.encrypted_kubeconfig.is_empty(),
            "has_token": !self.encrypted_token.is_empty(),
            "has_ca_cert": !self.encrypted_ca_cert.is_empty(),
            "verify_ssl": self.verify_ssl,
            "default_namespace": self.default_namespace,
            "require_prod_confirm": self.require_prod_confirm,
            "allow_ai_write": self.allow_ai_write,
            "is_default": self.is_default,
            "enabled": self.enabled,
            "description": self.description,
            "last_version": self.last_version,
            "last_node_count": self.last_node_count,
            "last_latency_ms": self.last_latency_ms,
            "last_checked_at": self.last_checked_at,
            "project_binding_count": self.project_binding_count,
            "sync_source": self.sync_source_id,
            "sync_source_name": self.sync_source_name,
            "synced_context": self.synced_context,
            "last_synced_at": self.last_synced_at,
            "created_at": self.created_at,
            "updated_at": self.updated_at
        })
    }
}

pub struct K8sPluginState {
    pub pool: PgPool,
    pub host_url: String,
    pub internal_token: String,
    pub jwt_secret: String,
    pub http_client: reqwest::Client,
}

impl K8sPluginState {
    pub fn new(pool: PgPool, host_url: String, internal_token: String) -> Self {
        let jwt_secret = std::env::var("JWT_SECRET").unwrap_or_default();
        Self::with_jwt_secret(pool, host_url, internal_token, jwt_secret)
    }

    pub fn with_jwt_secret(
        pool: PgPool,
        host_url: String,
        internal_token: String,
        jwt_secret: String,
    ) -> Self {
        ensure_rustls_crypto_provider();
        let http_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            pool,
            host_url: host_url.trim_end_matches('/').to_string(),
            internal_token,
            jwt_secret,
            http_client,
        }
    }

    pub async fn encrypt_secret(&self, plaintext: &str) -> Result<String, (StatusCode, String)> {
        if plaintext.is_empty() {
            return Ok(String::new());
        }
        if self.host_url.is_empty() {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "未配置宿主服务地址 TASKNEXUS_HOST_URL，无法加密凭据".to_string(),
            ));
        }
        let endpoint = format!("{}/_internal/host/crypto/encrypt", self.host_url);
        let mut request = self
            .http_client
            .post(&endpoint)
            .json(&json!({ "plaintext": plaintext }));
        if !self.internal_token.trim().is_empty() {
            request = request.header("x-tasknexus-plugin-token", self.internal_token.trim());
        }
        let response = request.send().await.map_err(|error| {
            (
                StatusCode::BAD_GATEWAY,
                format!("调用宿主加密接口失败：{error}"),
            )
        })?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err((
                StatusCode::BAD_GATEWAY,
                format!("宿主加密接口返回异常（HTTP {status}）：{body}"),
            ));
        }
        let body: Value = response.json().await.map_err(|error| {
            (
                StatusCode::BAD_GATEWAY,
                format!("解析宿主加密响应失败：{error}"),
            )
        })?;
        body.get("ciphertext")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| {
                (
                    StatusCode::BAD_GATEWAY,
                    "宿主加密接口响应缺少 ciphertext 字段".to_string(),
                )
            })
    }

    pub async fn decrypt_secret(&self, ciphertext: &str) -> Result<String, (StatusCode, String)> {
        if ciphertext.is_empty() {
            return Ok(String::new());
        }
        if self.host_url.is_empty() {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "未配置宿主服务地址 TASKNEXUS_HOST_URL，无法解密凭据".to_string(),
            ));
        }
        let endpoint = format!("{}/_internal/host/crypto/decrypt", self.host_url);
        let mut request = self
            .http_client
            .post(&endpoint)
            .json(&json!({ "ciphertext": ciphertext }));
        if !self.internal_token.trim().is_empty() {
            request = request.header("x-tasknexus-plugin-token", self.internal_token.trim());
        }
        let response = request.send().await.map_err(|error| {
            (
                StatusCode::BAD_GATEWAY,
                format!("调用宿主解密接口失败：{error}"),
            )
        })?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err((
                StatusCode::BAD_GATEWAY,
                format!("宿主解密接口返回异常（HTTP {status}）：{body}"),
            ));
        }
        let body: Value = response.json().await.map_err(|error| {
            (
                StatusCode::BAD_GATEWAY,
                format!("解析宿主解密响应失败：{error}"),
            )
        })?;
        body.get("plaintext")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| {
                (
                    StatusCode::BAD_GATEWAY,
                    "宿主解密接口响应缺少 plaintext 字段".to_string(),
                )
            })
    }

    pub async fn record_audit(
        &self,
        cluster: Option<&K8sClusterRow>,
        project_id: Option<i64>,
        operator_id: Option<i64>,
        source: &str,
        task_id: Option<i64>,
        namespace: &str,
        resource_kind: &str,
        resource_name: &str,
        action: &str,
        summary: &str,
        before_snapshot: &str,
        after_snapshot: &str,
        succeeded: bool,
        error_message: &str,
    ) {
        let cluster_id = cluster.map(|item| item.id);
        let cluster_slug = cluster.map(|item| item.slug.as_str()).unwrap_or("");
        let truncated_summary: String = summary.chars().take(512).collect();
        let truncated_before: String = before_snapshot.chars().take(65536).collect();
        let truncated_after: String = after_snapshot.chars().take(65536).collect();
        let truncated_error: String = error_message.chars().take(4096).collect();
        let task_id_i32 = task_id.and_then(|value| i32::try_from(value).ok());
        let _ = sqlx::query(
            "INSERT INTO public.k8s_k8sauditlog
             (cluster_id, cluster_slug, project_id, operator_id, source, task_id,
              namespace, resource_kind, resource_name, action, summary, before_snapshot,
              after_snapshot, succeeded, error_message, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, NOW())",
        )
        .bind(cluster_id)
        .bind(cluster_slug)
        .bind(project_id)
        .bind(operator_id)
        .bind(source)
        .bind(task_id_i32)
        .bind(namespace)
        .bind(resource_kind)
        .bind(resource_name)
        .bind(action)
        .bind(&truncated_summary)
        .bind(&truncated_before)
        .bind(&truncated_after)
        .bind(succeeded)
        .bind(&truncated_error)
        .execute(&self.pool)
        .await;
    }

    pub async fn resolve_k8s_endpoint(
        &self,
        cluster: &K8sClusterRow,
    ) -> Result<ResolvedK8sEndpoint, (StatusCode, String)> {
        if cluster.auth_type == "kubeconfig" {
            if cluster.encrypted_kubeconfig.trim().is_empty() {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "集群未配置 Kubeconfig 凭据。".to_string(),
                ));
            }
            let kubeconfig_text = self.decrypt_secret(&cluster.encrypted_kubeconfig).await?;
            return resolve_kubeconfig_endpoint(
                &kubeconfig_text,
                &cluster.kube_context,
                &cluster.api_server,
                cluster.verify_ssl,
            );
        }

        if cluster.auth_type == "in_cluster" {
            let api_server = if !cluster.api_server.trim().is_empty() {
                cluster.api_server.trim().trim_end_matches('/').to_string()
            } else {
                let host = std::env::var("KUBERNETES_SERVICE_HOST")
                    .unwrap_or_else(|_| "kubernetes.default.svc".to_string());
                let port = std::env::var("KUBERNETES_SERVICE_PORT")
                    .unwrap_or_else(|_| "443".to_string());
                format!("https://{host}:{port}")
            };
            let token = std::fs::read_to_string(
                "/var/run/secrets/kubernetes.io/serviceaccount/token",
            )
            .map_err(|error| {
                (
                    StatusCode::BAD_REQUEST,
                    format!("加载 In-Cluster 服务账号令牌失败：{error}"),
                )
            })?
            .trim()
            .to_string();
            let ca_bytes = std::fs::read("/var/run/secrets/kubernetes.io/serviceaccount/ca.crt")
                .map_err(|error| {
                    (
                        StatusCode::BAD_REQUEST,
                        format!("加载 In-Cluster CA 证书失败：{error}"),
                    )
                })?;
            return Ok(ResolvedK8sEndpoint {
                api_server,
                bearer_token: Some(token),
                basic_auth: None,
                ca_pem: Some(ca_bytes),
                client_cert_pem: None,
                client_key_pem: None,
                verify_ssl: cluster.verify_ssl,
            });
        }

        if cluster.auth_type == "token" {
            let api_server = cluster.api_server.trim().trim_end_matches('/').to_string();
            let token = if !cluster.encrypted_token.is_empty() {
                self.decrypt_secret(&cluster.encrypted_token)
                    .await?
                    .trim()
                    .to_string()
            } else {
                String::new()
            };
            if api_server.is_empty() || token.is_empty() {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "Token 接入模式必须同时配置 API Server 地址与 Bearer Token。".to_string(),
                ));
            }
            let ca_pem = if !cluster.encrypted_ca_cert.is_empty() {
                let ca_text = self.decrypt_secret(&cluster.encrypted_ca_cert).await?;
                if ca_text.trim().is_empty() {
                    None
                } else {
                    Some(ca_text.into_bytes())
                }
            } else {
                None
            };
            return Ok(ResolvedK8sEndpoint {
                api_server,
                bearer_token: Some(token),
                basic_auth: None,
                ca_pem,
                client_cert_pem: None,
                client_key_pem: None,
                verify_ssl: cluster.verify_ssl,
            });
        }

        Err((
            StatusCode::BAD_REQUEST,
            format!("不支持的集群认证模式：{}", cluster.auth_type),
        ))
    }

    pub async fn build_k8s_connection(
        &self,
        cluster: &K8sClusterRow,
    ) -> Result<K8sConnection, (StatusCode, String)> {
        let endpoint = self.resolve_k8s_endpoint(cluster).await?;
        K8sConnection::from_endpoint(endpoint)
    }
}

pub fn error_response(status: StatusCode, message: impl Into<String>) -> Response {
    let text = message.into();
    (status, Json(json!({ "detail": text, "error": text }))).into_response()
}

fn format_user_display_name(first_name: &str, username: &str, empty_label: &str) -> String {
    let trimmed_first = first_name.trim();
    if !trimmed_first.is_empty() {
        return trimmed_first.to_string();
    }
    let trimmed_username = username.trim();
    if !trimmed_username.is_empty() {
        return trimmed_username.to_string();
    }
    empty_label.to_string()
}

fn format_user_avatar_url(user_id: Option<i64>, avatar_file: &str) -> String {
    let Some(id) = user_id else {
        return String::new();
    };
    let trimmed = avatar_file.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let stem = std::path::Path::new(trimmed)
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    let version = stem.rsplit('_').next().unwrap_or("");
    if version.is_empty() {
        format!("/api/auth/users/{id}/avatar/")
    } else {
        format!("/api/auth/users/{id}/avatar/?v={version}")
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
    extract_kubeconfig_metadata(kubeconfig_yaml).map(|metadata| metadata.to_json())
}

const CLUSTER_SELECT_SQL: &str =
    "SELECT c.id::bigint AS id, c.name, c.slug, c.environment, c.auth_type, c.api_server,
            c.kube_context, c.encrypted_kubeconfig, c.encrypted_token, c.encrypted_ca_cert,
            c.verify_ssl, c.default_namespace, c.require_prod_confirm, c.allow_ai_write,
            c.is_default, c.enabled, c.description, c.last_version, c.last_node_count,
            c.last_latency_ms, c.last_checked_at,
            (SELECT COUNT(*)::bigint FROM public.k8s_k8sprojectnamespacebinding b WHERE b.cluster_id = c.id) AS project_binding_count,
            c.sync_source_id::bigint AS sync_source_id,
            COALESCE(s.name, '') AS sync_source_name,
            c.synced_context, c.last_synced_at, c.created_at, c.updated_at
     FROM public.k8s_k8scluster c
     LEFT JOIN public.k8s_k8sgitlabsyncsource s ON s.id = c.sync_source_id";

pub async fn fetch_cluster_by_id(
    pool: &PgPool,
    cluster_id: i64,
) -> Result<K8sClusterRow, (StatusCode, String)> {
    let query_sql = format!("{CLUSTER_SELECT_SQL} WHERE c.id = $1");
    let row = sqlx::query(&query_sql)
        .bind(cluster_id)
        .fetch_optional(pool)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("查询 Kubernetes 集群失败：{error}"),
            )
        })?
        .ok_or_else(|| (StatusCode::NOT_FOUND, "指定的 Kubernetes 集群不存在。".to_string()))?;
    K8sClusterRow::from_pg_row(&row).map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("解析 Kubernetes 集群记录失败：{error}"),
        )
    })
}

pub async fn fetch_enabled_clusters(pool: &PgPool) -> Result<Vec<K8sClusterRow>, (StatusCode, String)> {
    let query_sql = format!(
        "{CLUSTER_SELECT_SQL} WHERE c.enabled = TRUE ORDER BY c.is_default DESC, c.name ASC, c.id ASC"
    );
    let rows = sqlx::query(&query_sql)
        .fetch_all(pool)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("查询已启用的 Kubernetes 集群列表失败：{error}"),
            )
        })?;
    let mut clusters = Vec::with_capacity(rows.len());
    for row in rows {
        clusters.push(K8sClusterRow::from_pg_row(&row).map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("解析 Kubernetes 集群记录失败：{error}"),
            )
        })?);
    }
    Ok(clusters)
}

pub async fn fetch_visible_enabled_clusters(
    pool: &PgPool,
    caller: &AuthenticatedCaller,
    project_id: Option<i64>,
) -> Result<Vec<K8sClusterRow>, (StatusCode, String)> {
    let rows = if let (Some(target_project_id), false) = (project_id, caller.is_platform_owner()) {
        sqlx::query(
            "SELECT c.id::bigint AS id, c.name, c.slug, c.environment, c.auth_type, c.api_server,
                    c.kube_context, c.encrypted_kubeconfig, c.encrypted_token, c.encrypted_ca_cert,
                    c.verify_ssl, c.default_namespace, c.require_prod_confirm, c.allow_ai_write,
                    c.is_default, c.enabled, c.description, c.last_version, c.last_node_count,
                    c.last_latency_ms, c.last_checked_at,
                    (SELECT COUNT(*)::bigint FROM public.k8s_k8sprojectnamespacebinding b2 WHERE b2.cluster_id = c.id) AS project_binding_count,
                    c.sync_source_id::bigint AS sync_source_id,
                    COALESCE(s.name, '') AS sync_source_name,
                    c.synced_context, c.last_synced_at, c.created_at, c.updated_at
             FROM public.k8s_k8scluster c
             INNER JOIN public.k8s_k8sprojectnamespacebinding b ON b.cluster_id = c.id
             LEFT JOIN public.k8s_k8sgitlabsyncsource s ON s.id = c.sync_source_id
             WHERE b.project_id = $1 AND c.enabled = TRUE
             ORDER BY c.is_default DESC, c.name ASC, c.id ASC",
        )
        .bind(target_project_id)
        .fetch_all(pool)
        .await
    } else {
        let query_sql = format!(
            "{CLUSTER_SELECT_SQL} WHERE c.enabled = TRUE ORDER BY c.is_default DESC, c.name ASC, c.id ASC"
        );
        sqlx::query(&query_sql).fetch_all(pool).await
    }
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("查询可见 Kubernetes 集群失败：{error}"),
        )
    })?;

    let mut clusters = Vec::with_capacity(rows.len());
    for row in rows {
        clusters.push(K8sClusterRow::from_pg_row(&row).map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("解析 Kubernetes 集群记录失败：{error}"),
            )
        })?);
    }
    Ok(clusters)
}

pub async fn fetch_cluster_by_reference(
    pool: &PgPool,
    payload: &Value,
) -> Result<K8sClusterRow, (StatusCode, String)> {
    let reference_value = payload
        .get("cluster_id")
        .or_else(|| payload.get("cluster_ref"))
        .or_else(|| payload.get("cluster"))
        .or_else(|| payload.get("cluster_slug"));

    if let Some(cluster_id) = reference_value.and_then(|value| {
        value
            .as_i64()
            .or_else(|| value.as_str().and_then(|text| text.trim().parse::<i64>().ok()))
    }) {
        return fetch_cluster_by_id(pool, cluster_id).await;
    }

    if let Some(slug) = payload
        .get("cluster_slug")
        .or_else(|| payload.get("cluster_ref"))
        .or_else(|| payload.get("cluster"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let query_sql = format!("{CLUSTER_SELECT_SQL} WHERE c.slug = $1 LIMIT 1");
        let row = sqlx::query(&query_sql)
            .bind(slug)
            .fetch_optional(pool)
            .await
            .map_err(|error| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("查询 Kubernetes 集群失败：{error}"),
                )
            })?
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    format!("未找到匹配的 Kubernetes 集群：{slug}"),
                )
            })?;
        return K8sClusterRow::from_pg_row(&row).map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("解析 Kubernetes 集群记录失败：{error}"),
            )
        });
    }

    let query_sql = format!(
        "{CLUSTER_SELECT_SQL} WHERE c.enabled = TRUE ORDER BY c.is_default DESC, c.id ASC LIMIT 1"
    );
    let row = sqlx::query(&query_sql)
        .fetch_optional(pool)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("查询默认 Kubernetes 集群失败：{error}"),
            )
        })?
        .ok_or_else(|| (StatusCode::NOT_FOUND, "未找到可用的 Kubernetes 集群。".to_string()))?;
    K8sClusterRow::from_pg_row(&row).map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("解析 Kubernetes 集群记录失败：{error}"),
        )
    })
}

pub fn build_router(state: Arc<K8sPluginState>) -> Router {
    Router::new()
        .route("/_internal/health", get(internal_health))
        .route("/_internal/manifest", get(internal_manifest))
        .route("/_internal/hooks/{hook_name}", post(internal_hook))
        .route(
            "/_internal/components/{component_code}/execute",
            post(internal_execute_component),
        )
        .route("/_internal/mcp/{tool_name}/call", post(internal_call_mcp))
        .route(
            "/_internal/services/{service_name}/call",
            post(internal_call_service),
        )
        .route("/_internal/cleanup/providers", get(internal_cleanup_providers))
        .route("/_internal/cleanup/preview", post(internal_cleanup_preview))
        .route("/_internal/cleanup/run", post(internal_cleanup_run))
        .route(
            "/ws/k8s/clusters/{cluster_id}/pods/{pod_name}/exec",
            get(ws_pod_exec),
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
                .put(update_cluster)
                .patch(update_cluster)
                .delete(delete_cluster),
        )
        .route("/api/k8s/clusters/{cluster_id}/test", post(test_cluster))
        .route(
            "/api/k8s/clusters/{cluster_id}/namespaces",
            get(list_namespaces),
        )
        .route(
            "/api/k8s/clusters/{cluster_id}/overview",
            get(cluster_overview),
        )
        .route("/api/k8s/clusters/{cluster_id}/nodes", get(list_nodes))
        .route(
            "/api/k8s/clusters/{cluster_id}/nodes/{node_name}/cordon",
            post(cordon_node_handler),
        )
        .route(
            "/api/k8s/clusters/{cluster_id}/workloads",
            get(list_workloads),
        )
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
        .route(
            "/api/k8s/clusters/{cluster_id}/pods/{pod_name}",
            delete(delete_pod),
        )
        .route(
            "/api/k8s/clusters/{cluster_id}/pods/{pod_name}/logs",
            get(get_pod_logs),
        )
        .route(
            "/api/stream/k8s/clusters/{cluster_id}/pods/{pod_name}/logs",
            get(stream_pod_logs_get).post(stream_pod_logs_post),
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
            get(get_sync_source)
                .put(update_sync_source)
                .patch(update_sync_source)
                .delete(delete_sync_source),
        )
        .route(
            "/api/k8s/sync-sources/{source_id}/sync",
            post(trigger_sync_source),
        )
        .route("/api/k8s/bindings", get(list_bindings).post(create_binding))
        .route(
            "/api/k8s/bindings/{binding_id}",
            patch(update_binding).delete(delete_binding),
        )
        .route(
            "/api/projects/{project_id}/k8s/bindings",
            get(list_project_bindings).put(replace_project_bindings),
        )
        .route("/api/k8s/audit-logs", get(list_audit_logs))
        .layer(CorsLayer::permissive())
        .with_state(state)
}

pub fn build_service(state: Arc<K8sPluginState>) -> NormalizePath<Router> {
    NormalizePathLayer::trim_trailing_slash().layer(build_router(state))
}

async fn internal_health() -> Json<Value> {
    Json(json!({
        "ok": true,
        "plugin_id": "k8s",
        "version": env!("CARGO_PKG_VERSION")
    }))
}

async fn internal_manifest(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
) -> Response {
    if let Err((status, message)) = verify_internal_token(&headers, &state.internal_token) {
        return error_response(status, message);
    }
    let manifest: Value = serde_json::from_str(include_str!("../plugin.json"))
        .unwrap_or_else(|_| json!({ "id": "k8s" }));
    Json(manifest).into_response()
}

async fn internal_hook(State(state): State<Arc<K8sPluginState>>, headers: HeaderMap) -> Response {
    if let Err((status, message)) = verify_internal_token(&headers, &state.internal_token) {
        return error_response(status, message);
    }
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize, Default)]
struct ClusterListQuery {
    project_id: Option<i64>,
}

async fn list_clusters(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Query(query): Query<ClusterListQuery>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, None) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.view", project_id).await
    {
        return error_response(status, message);
    }
    let rows = if let (Some(target_project_id), false) = (project_id, caller.is_platform_owner()) {
        sqlx::query(
            "SELECT c.id::bigint AS id, c.name, c.slug, c.environment, c.auth_type, c.api_server,
                    c.kube_context, c.encrypted_kubeconfig, c.encrypted_token, c.encrypted_ca_cert,
                    c.verify_ssl, c.default_namespace, c.require_prod_confirm, c.allow_ai_write,
                    c.is_default, c.enabled, c.description, c.last_version, c.last_node_count,
                    c.last_latency_ms, c.last_checked_at,
                    (SELECT COUNT(*)::bigint FROM public.k8s_k8sprojectnamespacebinding b2 WHERE b2.cluster_id = c.id) AS project_binding_count,
                    c.sync_source_id::bigint AS sync_source_id,
                    COALESCE(s.name, '') AS sync_source_name,
                    c.synced_context, c.last_synced_at, c.created_at, c.updated_at
             FROM public.k8s_k8scluster c
             INNER JOIN public.k8s_k8sprojectnamespacebinding b ON b.cluster_id = c.id
             LEFT JOIN public.k8s_k8sgitlabsyncsource s ON s.id = c.sync_source_id
             WHERE b.project_id = $1 AND c.enabled = TRUE
             ORDER BY c.is_default DESC, c.name ASC, c.id ASC",
        )
        .bind(target_project_id)
        .fetch_all(&state.pool)
        .await
    } else {
        let query_sql = format!(
            "{CLUSTER_SELECT_SQL} ORDER BY c.is_default DESC, c.name ASC, c.id ASC"
        );
        sqlx::query(&query_sql).fetch_all(&state.pool).await
    };
    let rows = match rows {
        Ok(items) => items,
        Err(error) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("查询 Kubernetes 集群列表失败：{error}"),
            );
        }
    };
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        match K8sClusterRow::from_pg_row(&row) {
            Ok(cluster) => items.push(cluster.to_api_json()),
            Err(error) => {
                return error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("解析 Kubernetes 集群列表失败：{error}"),
                );
            }
        }
    }
    Json(Value::Array(items)).into_response()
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
    kubeconfig: String,
    #[serde(default)]
    token: String,
    #[serde(default)]
    ca_cert: String,
    #[serde(default = "default_true")]
    verify_ssl: bool,
    #[serde(default = "default_namespace")]
    default_namespace: String,
    #[serde(default = "default_true")]
    require_prod_confirm: bool,
    #[serde(default)]
    allow_ai_write: bool,
    #[serde(default)]
    is_default: bool,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default)]
    description: String,
}

fn default_auth_type() -> String {
    "kubeconfig".to_string()
}

fn default_namespace() -> String {
    "default".to_string()
}

fn default_true() -> bool {
    true
}

async fn create_cluster(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Json(payload): Json<CreateClusterPayload>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.manage", None).await
    {
        return error_response(status, message);
    }

    let mut api_server = payload.api_server.trim().to_string();
    let mut kube_context = payload.kube_context.trim().to_string();
    if payload.auth_type == "kubeconfig" {
        if payload.kubeconfig.trim().is_empty() {
            return error_response(
                StatusCode::BAD_REQUEST,
                "Kubeconfig 接入模式必须提供 Kubeconfig 内容。",
            );
        }
        let metadata = match extract_kubeconfig_metadata(&payload.kubeconfig) {
            Ok(parsed) => parsed,
            Err(message) => return error_response(StatusCode::BAD_REQUEST, message),
        };
        if kube_context.is_empty() {
            kube_context = metadata.current_context;
        }
        if api_server.is_empty() {
            api_server = metadata.api_server;
        }
    } else if payload.auth_type == "token" {
        if api_server.is_empty() {
            return error_response(
                StatusCode::BAD_REQUEST,
                "Token 接入模式必须填写 API Server 地址。",
            );
        }
        if payload.token.trim().is_empty() {
            return error_response(
                StatusCode::BAD_REQUEST,
                "Token 接入模式必须提供 Bearer Token。",
            );
        }
    }
    let slug = if payload.slug.trim().is_empty() {
        format!("k8s-{}", Uuid::now_v7().simple())
    } else {
        payload.slug.trim().to_string()
    };
    let encrypted_kubeconfig = match state.encrypt_secret(&payload.kubeconfig).await {
        Ok(value) => value,
        Err((status, message)) => return error_response(status, message),
    };
    let encrypted_token = match state.encrypt_secret(&payload.token).await {
        Ok(value) => value,
        Err((status, message)) => return error_response(status, message),
    };
    let encrypted_ca_cert = match state.encrypt_secret(&payload.ca_cert).await {
        Ok(value) => value,
        Err((status, message)) => return error_response(status, message),
    };
    if payload.is_default {
        let _ = sqlx::query(
            "UPDATE public.k8s_k8scluster SET is_default = FALSE WHERE is_default = TRUE",
        )
        .execute(&state.pool)
        .await;
    }
    let inserted_id: i64 = match sqlx::query_scalar(
        "INSERT INTO public.k8s_k8scluster
         (name, slug, environment, auth_type, api_server, kube_context, encrypted_kubeconfig,
          encrypted_token, encrypted_ca_cert, verify_ssl, default_namespace, require_prod_confirm,
          allow_ai_write, is_default, enabled, description, last_version, last_node_count,
          last_latency_ms, last_checked_at, sync_source_id, synced_context, synced_content_sha256,
          last_synced_at, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16,
                 '', 0, NULL, NULL, NULL, '', '', NULL, NOW(), NOW())
         RETURNING id::bigint",
    )
    .bind(payload.name.trim())
    .bind(&slug)
    .bind(payload.environment.trim())
    .bind(payload.auth_type.trim())
    .bind(&api_server)
    .bind(&kube_context)
    .bind(&encrypted_kubeconfig)
    .bind(&encrypted_token)
    .bind(&encrypted_ca_cert)
    .bind(payload.verify_ssl)
    .bind(payload.default_namespace.trim())
    .bind(payload.require_prod_confirm)
    .bind(payload.allow_ai_write)
    .bind(payload.is_default)
    .bind(payload.enabled)
    .bind(&payload.description)
    .fetch_one(&state.pool)
    .await
    {
        Ok(id) => id,
        Err(error) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                format!("创建 Kubernetes 集群失败：{error}"),
            );
        }
    };
    match fetch_cluster_by_id(&state.pool, inserted_id).await {
        Ok(cluster) => {
            state
                .record_audit(
                    Some(&cluster),
                    None,
                    Some(caller.id),
                    "console",
                    None,
                    "",
                    "K8sCluster",
                    &cluster.slug,
                    "cluster.create",
                    &format!("接入集群 {}（{}）", cluster.name, cluster.environment),
                    "",
                    "",
                    true,
                    "",
                )
                .await;
            (StatusCode::CREATED, Json(cluster.to_api_json())).into_response()
        }
        Err((status, message)) => error_response(status, message),
    }
}

#[derive(Deserialize)]
struct KubeconfigBody {
    kubeconfig: String,
}

async fn parse_kubeconfig_handler(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Json(payload): Json<KubeconfigBody>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.manage", None).await
    {
        return error_response(status, message);
    }
    match parse_kubeconfig_yaml(&payload.kubeconfig) {
        Ok(parsed) => Json(parsed).into_response(),
        Err(message) => error_response(StatusCode::BAD_REQUEST, message),
    }
}

async fn get_cluster(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(cluster_id): Path<i64>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.view", None).await
    {
        return error_response(status, message);
    }
    match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(cluster) => Json(cluster.to_api_json()).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

async fn update_cluster(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(cluster_id): Path<i64>,
    Json(payload): Json<Value>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.manage", None).await
    {
        return error_response(status, message);
    }
    let existing = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let name = payload
        .get("name")
        .and_then(Value::as_str)
        .map(|value| value.trim().to_string())
        .unwrap_or(existing.name);
    let slug = payload
        .get("slug")
        .and_then(Value::as_str)
        .map(|value| value.trim().to_string())
        .unwrap_or(existing.slug);
    let environment = payload
        .get("environment")
        .and_then(Value::as_str)
        .map(|value| value.trim().to_string())
        .unwrap_or(existing.environment);
    let auth_type = payload
        .get("auth_type")
        .and_then(Value::as_str)
        .map(|value| value.trim().to_string())
        .unwrap_or(existing.auth_type);
    let mut api_server = payload
        .get("api_server")
        .and_then(Value::as_str)
        .map(|value| value.trim().to_string())
        .unwrap_or(existing.api_server);
    let mut kube_context = payload
        .get("kube_context")
        .and_then(Value::as_str)
        .map(|value| value.trim().to_string())
        .unwrap_or(existing.kube_context);
    let encrypted_kubeconfig = match payload.get("kubeconfig").and_then(Value::as_str) {
        Some(raw) if !raw.trim().is_empty() => {
            if auth_type == "kubeconfig" {
                let metadata = match extract_kubeconfig_metadata(raw) {
                    Ok(parsed) => parsed,
                    Err(message) => return error_response(StatusCode::BAD_REQUEST, message),
                };
                if kube_context.is_empty() {
                    kube_context = metadata.current_context;
                }
                if api_server.is_empty() {
                    api_server = metadata.api_server;
                }
            }
            match state.encrypt_secret(raw).await {
                Ok(value) => value,
                Err((status, message)) => return error_response(status, message),
            }
        }
        _ => existing.encrypted_kubeconfig,
    };
    let encrypted_token = match payload.get("token").and_then(Value::as_str) {
        Some(raw) if !raw.is_empty() => match state.encrypt_secret(raw).await {
            Ok(value) => value,
            Err((status, message)) => return error_response(status, message),
        },
        _ => existing.encrypted_token,
    };
    let encrypted_ca_cert = match payload.get("ca_cert").and_then(Value::as_str) {
        Some(raw) if !raw.is_empty() => match state.encrypt_secret(raw).await {
            Ok(value) => value,
            Err((status, message)) => return error_response(status, message),
        },
        _ => existing.encrypted_ca_cert,
    };
    let verify_ssl = payload
        .get("verify_ssl")
        .and_then(Value::as_bool)
        .unwrap_or(existing.verify_ssl);
    let default_namespace = payload
        .get("default_namespace")
        .and_then(Value::as_str)
        .map(|value| value.trim().to_string())
        .unwrap_or(existing.default_namespace);
    let require_prod_confirm = payload
        .get("require_prod_confirm")
        .and_then(Value::as_bool)
        .unwrap_or(existing.require_prod_confirm);
    let allow_ai_write = payload
        .get("allow_ai_write")
        .and_then(Value::as_bool)
        .unwrap_or(existing.allow_ai_write);
    let is_default = payload
        .get("is_default")
        .and_then(Value::as_bool)
        .unwrap_or(existing.is_default);
    let enabled = payload
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(existing.enabled);
    let description = payload
        .get("description")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or(existing.description);

    if is_default {
        let _ = sqlx::query(
            "UPDATE public.k8s_k8scluster SET is_default = FALSE WHERE is_default = TRUE AND id <> $1",
        )
        .bind(cluster_id)
        .execute(&state.pool)
        .await;
    }

    if let Err(error) = sqlx::query(
        "UPDATE public.k8s_k8scluster
         SET name = $2, slug = $3, environment = $4, auth_type = $5, api_server = $6,
             kube_context = $7, encrypted_kubeconfig = $8, encrypted_token = $9,
             encrypted_ca_cert = $10, verify_ssl = $11, default_namespace = $12,
             require_prod_confirm = $13, allow_ai_write = $14, is_default = $15,
             enabled = $16, description = $17, updated_at = NOW()
         WHERE id = $1",
    )
    .bind(cluster_id)
    .bind(&name)
    .bind(&slug)
    .bind(&environment)
    .bind(&auth_type)
    .bind(&api_server)
    .bind(&kube_context)
    .bind(&encrypted_kubeconfig)
    .bind(&encrypted_token)
    .bind(&encrypted_ca_cert)
    .bind(verify_ssl)
    .bind(&default_namespace)
    .bind(require_prod_confirm)
    .bind(allow_ai_write)
    .bind(is_default)
    .bind(enabled)
    .bind(&description)
    .execute(&state.pool)
    .await
    {
        return error_response(
            StatusCode::BAD_REQUEST,
            format!("更新 Kubernetes 集群失败：{error}"),
        );
    }
    match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(updated) => {
            state
                .record_audit(
                    Some(&updated),
                    None,
                    Some(caller.id),
                    "console",
                    None,
                    "",
                    "K8sCluster",
                    &updated.slug,
                    "cluster.update",
                    &format!("更新集群配置 {}", updated.name),
                    "",
                    "",
                    true,
                    "",
                )
                .await;
            Json(updated.to_api_json()).into_response()
        }
        Err((status, message)) => error_response(status, message),
    }
}

async fn delete_cluster(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(cluster_id): Path<i64>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.manage", None).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err(error) = sqlx::query("DELETE FROM public.k8s_k8scluster WHERE id = $1")
        .bind(cluster_id)
        .execute(&state.pool)
        .await
    {
        return error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("删除 Kubernetes 集群失败：{error}"),
        );
    }
    state
        .record_audit(
            None,
            None,
            Some(caller.id),
            "console",
            None,
            "",
            "K8sCluster",
            &cluster.slug,
            "cluster.delete",
            &format!("移除集群 {}", cluster.name),
            "",
            "",
            true,
            "",
        )
        .await;
    StatusCode::NO_CONTENT.into_response()
}

async fn test_cluster(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(cluster_id): Path<i64>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.view", None).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    match test_cluster_connection(&state, &cluster).await {
        Ok(result) => Json(result).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

#[derive(Deserialize, Default)]
struct NamespaceQuery {
    project_id: Option<i64>,
    namespace: Option<String>,
    kind: Option<String>,
    name: Option<String>,
    api_version: Option<String>,
    label_selector: Option<String>,
    involved_name: Option<String>,
    container: Option<String>,
    tail_lines: Option<i64>,
    previous: Option<String>,
    timestamps: Option<String>,
    follow: Option<String>,
    reveal_secrets: Option<String>,
    confirm_name: Option<String>,
}

fn parse_optional_json_body(bytes: &Bytes) -> Result<Option<Value>, (StatusCode, String)> {
    if bytes.is_empty() {
        return Ok(None);
    }
    let parsed: Value = serde_json::from_slice(bytes).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "请求体不是有效的 JSON 对象。".to_string(),
        )
    })?;
    if !parsed.is_object() {
        return Err((
            StatusCode::BAD_REQUEST,
            "请求体不是有效的 JSON 对象。".to_string(),
        ));
    }
    Ok(Some(parsed))
}

fn parse_query_bool(raw: Option<&str>, default_value: bool) -> bool {
    let Some(text) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return default_value;
    };
    if default_value {
        !matches!(text.to_ascii_lowercase().as_str(), "0" | "false" | "no")
    } else {
        matches!(text.to_ascii_lowercase().as_str(), "1" | "true" | "yes")
    }
}

fn read_string_from_body_or_query<'a>(
    body: Option<&'a Value>,
    query_value: Option<&'a str>,
    field_name: &str,
) -> Option<&'a str> {
    query_value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            body.and_then(|value| value.get(field_name))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
        })
}

async fn list_namespaces(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(cluster_id): Path<i64>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, None) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.view", project_id).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    let all_namespaces = match k8s_list_namespaces(&connection).await {
        Ok(list) => list,
        Err((status, message)) => return error_response(status, message),
    };
    let allowed = match filter_allowed_namespaces(
        &state.pool,
        &caller,
        &cluster,
        all_namespaces,
        project_id,
    )
    .await
    {
        Ok(list) => list,
        Err((status, message)) => return error_response(status, message),
    };
    let default_namespace = match resolve_effective_namespace(
        &state.pool,
        &cluster,
        query.namespace.as_deref(),
        project_id,
    )
    .await
    {
        Ok(namespace) => namespace,
        Err((status, message)) => return error_response(status, message),
    };
    Json(json!({
        "namespaces": allowed,
        "default_namespace": default_namespace
    }))
    .into_response()
}

async fn cluster_overview(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(cluster_id): Path<i64>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, None) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.view", project_id).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = match resolve_effective_namespace(
        &state.pool,
        &cluster,
        query.namespace.as_deref(),
        project_id,
    )
    .await
    {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) = assert_namespace_allowed(
        &state.pool,
        Some(&caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await
    {
        return error_response(status, message);
    }
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    let mut overview = match get_cluster_overview(&connection, &namespace).await {
        Ok(data) => data,
        Err((status, message)) => return error_response(status, message),
    };
    let recent_change_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM public.k8s_k8sauditlog WHERE cluster_id = $1 AND namespace = $2",
    )
    .bind(cluster.id)
    .bind(&namespace)
    .fetch_one(&state.pool)
    .await
    .unwrap_or(0);
    if let Some(object) = overview.as_object_mut() {
        object.insert(
            "recent_change_count".to_string(),
            json!(recent_change_count),
        );
    }
    Json(overview).into_response()
}

async fn list_nodes(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(cluster_id): Path<i64>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.view", None).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    match k8s_list_nodes(&connection).await {
        Ok(nodes) => Json(json!({ "nodes": nodes })).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

async fn cordon_node_handler(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path((cluster_id, node_name)): Path<(i64, String)>,
    Json(payload): Json<Value>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.manage", None).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let unschedulable = payload
        .get("unschedulable")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    let result = match cordon_node(&connection, &node_name, unschedulable).await {
        Ok(data) => data,
        Err((status, message)) => return error_response(status, message),
    };
    state
        .record_audit(
            Some(&cluster),
            None,
            Some(caller.id),
            "console",
            None,
            "",
            "Node",
            &node_name,
            if unschedulable {
                "node.cordon"
            } else {
                "node.uncordon"
            },
            &format!(
                "{}节点 {node_name}",
                if unschedulable { "禁止调度" } else { "恢复调度" }
            ),
            "",
            "",
            true,
            "",
        )
        .await;
    Json(result).into_response()
}

async fn list_workloads(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(cluster_id): Path<i64>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, None) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.view", project_id).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = match resolve_effective_namespace(
        &state.pool,
        &cluster,
        query.namespace.as_deref(),
        project_id,
    )
    .await
    {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    let kind = query
        .kind
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "Deployment".to_string());
    if let Err((status, message)) = assert_namespace_allowed(
        &state.pool,
        Some(&caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await
    {
        return error_response(status, message);
    }
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    match k8s_list_workloads(&connection, &namespace, &kind).await {
        Ok(items) => Json(json!({ "namespace": namespace, "kind": kind, "items": items })).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

async fn get_workload(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path((cluster_id, kind, name)): Path<(i64, String, String)>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, None) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.view", project_id).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = match resolve_effective_namespace(
        &state.pool,
        &cluster,
        query.namespace.as_deref(),
        project_id,
    )
    .await
    {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) = assert_namespace_allowed(
        &state.pool,
        Some(&caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await
    {
        return error_response(status, message);
    }
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    match get_workload_detail(&connection, &namespace, &kind, &name).await {
        Ok(detail) => Json(detail).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

async fn delete_workload(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path((cluster_id, kind, name)): Path<(i64, String, String)>,
    Query(query): Query<NamespaceQuery>,
    body_bytes: Bytes,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let body = match parse_optional_json_body(&body_bytes) {
        Ok(parsed) => parsed,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, body.as_ref()) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.delete", project_id).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let requested_ns = read_string_from_body_or_query(
        body.as_ref(),
        query.namespace.as_deref(),
        "namespace",
    );
    let namespace =
        match resolve_effective_namespace(&state.pool, &cluster, requested_ns, project_id).await {
            Ok(resolved) => resolved,
            Err((status, message)) => return error_response(status, message),
        };
    if let Err((status, message)) = assert_namespace_allowed(
        &state.pool,
        Some(&caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await
    {
        return error_response(status, message);
    }
    let confirm_name = read_string_from_body_or_query(
        body.as_ref(),
        query.confirm_name.as_deref(),
        "confirm_name",
    )
    .unwrap_or("");
    if let Err((status, message)) = assert_production_confirmation(&cluster, &name, confirm_name) {
        return error_response(status, message);
    }
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    let before_yaml = get_resource_yaml(&connection, &namespace, None, &kind, &name)
        .await
        .unwrap_or_default();
    let result = match delete_resource(&connection, &namespace, None, &kind, &name).await {
        Ok(deleted) => deleted,
        Err((status, message)) => return error_response(status, message),
    };
    state
        .record_audit(
            Some(&cluster),
            project_id,
            Some(caller.id),
            "console",
            None,
            &namespace,
            &kind,
            &name,
            "workload.delete",
            &format!("删除 {kind}/{name}"),
            &before_yaml,
            "",
            true,
            "",
        )
        .await;
    Json(result).into_response()
}

async fn scale_workload(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path((cluster_id, kind, name)): Path<(i64, String, String)>,
    Query(query): Query<NamespaceQuery>,
    Json(payload): Json<Value>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, Some(&payload)) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.operate", project_id).await
    {
        return error_response(status, message);
    }
    let Some(replicas) = payload.get("replicas").and_then(|value| {
        value
            .as_i64()
            .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
    }) else {
        return error_response(StatusCode::BAD_REQUEST, "副本数必须是有效整数。");
    };
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let requested_ns = read_string_from_body_or_query(
        Some(&payload),
        query.namespace.as_deref(),
        "namespace",
    );
    let namespace =
        match resolve_effective_namespace(&state.pool, &cluster, requested_ns, project_id).await {
            Ok(resolved) => resolved,
            Err((status, message)) => return error_response(status, message),
        };
    if let Err((status, message)) = assert_namespace_allowed(
        &state.pool,
        Some(&caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await
    {
        return error_response(status, message);
    }
    if replicas == 0 {
        let confirm_name = payload
            .get("confirm_name")
            .and_then(Value::as_str)
            .unwrap_or("");
        if let Err((status, message)) = assert_production_confirmation(&cluster, &name, confirm_name)
        {
            return error_response(status, message);
        }
    }
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    match k8s_scale_workload(&connection, &namespace, &kind, &name, replicas).await {
        Ok(result) => {
            let previous_replicas = result["previous_replicas"].as_i64().unwrap_or(0);
            state
                .record_audit(
                    Some(&cluster),
                    project_id,
                    Some(caller.id),
                    "console",
                    None,
                    &namespace,
                    &kind,
                    &name,
                    "workload.scale",
                    &format!("调整 {kind}/{name} 副本数：{previous_replicas} -> {replicas}"),
                    "",
                    "",
                    true,
                    "",
                )
                .await;
            Json(result).into_response()
        }
        Err((status, message)) => error_response(status, message),
    }
}

async fn restart_workload(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path((cluster_id, kind, name)): Path<(i64, String, String)>,
    Query(query): Query<NamespaceQuery>,
    Json(payload): Json<Value>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, Some(&payload)) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.operate", project_id).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let requested_ns = read_string_from_body_or_query(
        Some(&payload),
        query.namespace.as_deref(),
        "namespace",
    );
    let namespace =
        match resolve_effective_namespace(&state.pool, &cluster, requested_ns, project_id).await {
            Ok(resolved) => resolved,
            Err((status, message)) => return error_response(status, message),
        };
    if let Err((status, message)) = assert_namespace_allowed(
        &state.pool,
        Some(&caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await
    {
        return error_response(status, message);
    }
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    match k8s_restart_workload(&connection, &namespace, &kind, &name).await {
        Ok(result) => {
            state
                .record_audit(
                    Some(&cluster),
                    project_id,
                    Some(caller.id),
                    "console",
                    None,
                    &namespace,
                    &kind,
                    &name,
                    "workload.restart",
                    &format!("触发 {kind}/{name} 滚动重启"),
                    "",
                    "",
                    true,
                    "",
                )
                .await;
            Json(result).into_response()
        }
        Err((status, message)) => error_response(status, message),
    }
}

async fn set_workload_image(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path((cluster_id, kind, name)): Path<(i64, String, String)>,
    Query(query): Query<NamespaceQuery>,
    Json(payload): Json<Value>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, Some(&payload)) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.operate", project_id).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let requested_ns = read_string_from_body_or_query(
        Some(&payload),
        query.namespace.as_deref(),
        "namespace",
    );
    let namespace =
        match resolve_effective_namespace(&state.pool, &cluster, requested_ns, project_id).await {
            Ok(resolved) => resolved,
            Err((status, message)) => return error_response(status, message),
        };
    if let Err((status, message)) = assert_namespace_allowed(
        &state.pool,
        Some(&caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await
    {
        return error_response(status, message);
    }

    let mut container_images = BTreeMap::new();
    if let Some(images_map) = payload.get("images").and_then(Value::as_object) {
        for (container_name, image_value) in images_map {
            let image = image_value.as_str().unwrap_or("").trim();
            if image.is_empty() {
                return error_response(StatusCode::BAD_REQUEST, "容器镜像地址不能为空。");
            }
            container_images.insert(container_name.clone(), image.to_string());
        }
    } else {
        let container_name = payload
            .get("container")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let image = payload
            .get("image")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if container_name.is_empty() || image.is_empty() {
            return error_response(
                StatusCode::BAD_REQUEST,
                "请提供 container 与 image，或提供 images 映射对象。",
            );
        }
        container_images.insert(container_name.to_string(), image.to_string());
    }

    let change_cause = payload
        .get("change_cause")
        .and_then(Value::as_str)
        .unwrap_or("");
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    match set_workload_images(
        &connection,
        &namespace,
        &kind,
        &name,
        &container_images,
        change_cause,
    )
    .await
    {
        Ok(result) => {
            let summary_pairs: Vec<String> = container_images
                .iter()
                .map(|(container, image)| format!("{container}={image}"))
                .collect();
            let before_snapshot = result["previous_images"].to_string();
            let after_snapshot = result["updated_images"].to_string();
            state
                .record_audit(
                    Some(&cluster),
                    project_id,
                    Some(caller.id),
                    "console",
                    None,
                    &namespace,
                    &kind,
                    &name,
                    "workload.set_image",
                    &format!("更新 {kind}/{name} 容器镜像：{}", summary_pairs.join(", ")),
                    &before_snapshot,
                    &after_snapshot,
                    true,
                    "",
                )
                .await;
            Json(result).into_response()
        }
        Err((status, message)) => error_response(status, message),
    }
}

async fn rollback_workload(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path((cluster_id, kind, name)): Path<(i64, String, String)>,
    Query(query): Query<NamespaceQuery>,
    Json(payload): Json<Value>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, Some(&payload)) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.operate", project_id).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let requested_ns = read_string_from_body_or_query(
        Some(&payload),
        query.namespace.as_deref(),
        "namespace",
    );
    let namespace =
        match resolve_effective_namespace(&state.pool, &cluster, requested_ns, project_id).await {
            Ok(resolved) => resolved,
            Err((status, message)) => return error_response(status, message),
        };
    if let Err((status, message)) = assert_namespace_allowed(
        &state.pool,
        Some(&caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await
    {
        return error_response(status, message);
    }
    let confirm_name = payload
        .get("confirm_name")
        .and_then(Value::as_str)
        .unwrap_or("");
    if let Err((status, message)) = assert_production_confirmation(&cluster, &name, confirm_name) {
        return error_response(status, message);
    }
    let target_revision = match payload.get("revision") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if text.trim().is_empty() => None,
        Some(Value::Number(number)) => match number.as_i64().filter(|value| *value > 0) {
            Some(parsed) => Some(parsed),
            None => return error_response(StatusCode::BAD_REQUEST, "Revision 参数必须是正整数。"),
        },
        Some(Value::String(text)) => match text.trim().parse::<i64>().ok().filter(|value| *value > 0) {
            Some(parsed) => Some(parsed),
            None => return error_response(StatusCode::BAD_REQUEST, "Revision 参数必须是正整数。"),
        },
        _ => return error_response(StatusCode::BAD_REQUEST, "Revision 参数必须是正整数。"),
    };
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    match undo_workload_rollout(&connection, &namespace, &kind, &name, target_revision).await {
        Ok(result) => {
            let rolled = result["rolled_back_to_revision"].as_i64().unwrap_or(0);
            state
                .record_audit(
                    Some(&cluster),
                    project_id,
                    Some(caller.id),
                    "console",
                    None,
                    &namespace,
                    &kind,
                    &name,
                    "workload.rollback",
                    &format!("回滚 {kind}/{name} 至 Revision #{rolled}"),
                    "",
                    "",
                    true,
                    "",
                )
                .await;
            Json(result).into_response()
        }
        Err((status, message)) => error_response(status, message),
    }
}

async fn diagnose_workload(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path((cluster_id, kind, name)): Path<(i64, String, String)>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, None) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.logs", project_id).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = match resolve_effective_namespace(
        &state.pool,
        &cluster,
        query.namespace.as_deref(),
        project_id,
    )
    .await
    {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) = assert_namespace_allowed(
        &state.pool,
        Some(&caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await
    {
        return error_response(status, message);
    }
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    match k8s_diagnose_workload(&connection, &cluster.slug, &namespace, &kind, &name).await {
        Ok(report) => Json(report).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

async fn list_pods(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(cluster_id): Path<i64>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, None) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.view", project_id).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = match resolve_effective_namespace(
        &state.pool,
        &cluster,
        query.namespace.as_deref(),
        project_id,
    )
    .await
    {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) = assert_namespace_allowed(
        &state.pool,
        Some(&caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await
    {
        return error_response(status, message);
    }
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    let label_selector = query.label_selector.unwrap_or_default();
    match k8s_list_pods(&connection, &namespace, &label_selector).await {
        Ok(items) => Json(json!({ "namespace": namespace, "items": items })).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

async fn delete_pod(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path((cluster_id, pod_name)): Path<(i64, String)>,
    Query(query): Query<NamespaceQuery>,
    body_bytes: Bytes,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let body = match parse_optional_json_body(&body_bytes) {
        Ok(parsed) => parsed,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, body.as_ref()) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.delete", project_id).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let requested_ns = read_string_from_body_or_query(
        body.as_ref(),
        query.namespace.as_deref(),
        "namespace",
    );
    let namespace =
        match resolve_effective_namespace(&state.pool, &cluster, requested_ns, project_id).await {
            Ok(resolved) => resolved,
            Err((status, message)) => return error_response(status, message),
        };
    if let Err((status, message)) = assert_namespace_allowed(
        &state.pool,
        Some(&caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await
    {
        return error_response(status, message);
    }
    let confirm_name = read_string_from_body_or_query(
        body.as_ref(),
        query.confirm_name.as_deref(),
        "confirm_name",
    )
    .unwrap_or("");
    if let Err((status, message)) =
        assert_production_confirmation(&cluster, &pod_name, confirm_name)
    {
        return error_response(status, message);
    }
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    let result = match k8s_delete_pod(&connection, &namespace, &pod_name).await {
        Ok(deleted) => deleted,
        Err((status, message)) => return error_response(status, message),
    };
    state
        .record_audit(
            Some(&cluster),
            project_id,
            Some(caller.id),
            "console",
            None,
            &namespace,
            "Pod",
            &pod_name,
            "pod.delete",
            &format!("删除/重建 Pod {pod_name}"),
            "",
            "",
            true,
            "",
        )
        .await;
    Json(result).into_response()
}

async fn get_pod_logs(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path((cluster_id, pod_name)): Path<(i64, String)>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, None) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.logs", project_id).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = match resolve_effective_namespace(
        &state.pool,
        &cluster,
        query.namespace.as_deref(),
        project_id,
    )
    .await
    {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) = assert_namespace_allowed(
        &state.pool,
        Some(&caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await
    {
        return error_response(status, message);
    }
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    let container = query.container.unwrap_or_default().trim().to_string();
    let tail_lines = query.tail_lines.unwrap_or(200);
    let previous = parse_query_bool(query.previous.as_deref(), false);
    let timestamps = parse_query_bool(query.timestamps.as_deref(), true);
    match k8s_get_pod_logs(
        &connection,
        &namespace,
        &pod_name,
        &container,
        tail_lines,
        previous,
        timestamps,
    )
    .await
    {
        Ok(logs) => Json(json!({
            "pod": pod_name,
            "namespace": namespace,
            "container": container,
            "logs": logs
        }))
        .into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

async fn stream_pod_logs_get(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path((cluster_id, pod_name)): Path<(i64, String)>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    stream_pod_logs_common(state, headers, cluster_id, pod_name, query, None).await
}

async fn stream_pod_logs_post(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path((cluster_id, pod_name)): Path<(i64, String)>,
    Query(query): Query<NamespaceQuery>,
    body_bytes: Bytes,
) -> Response {
    let body = match parse_optional_json_body(&body_bytes) {
        Ok(parsed) => parsed,
        Err((status, message)) => return error_response(status, message),
    };
    stream_pod_logs_common(state, headers, cluster_id, pod_name, query, body).await
}

fn read_stream_bool(body: Option<&Value>, query_value: Option<&str>, key: &str, default_value: bool) -> bool {
    if let Some(raw) = body.and_then(|value| value.get(key)).filter(|value| !value.is_null()) {
        if let Some(flag) = raw.as_bool() {
            return flag;
        }
        if let Some(text) = raw.as_str() {
            return parse_query_bool(Some(text), default_value);
        }
        if let Some(number) = raw.as_i64() {
            return number != 0;
        }
    }
    parse_query_bool(query_value, default_value)
}

async fn stream_pod_logs_common(
    state: Arc<K8sPluginState>,
    headers: HeaderMap,
    cluster_id: i64,
    pod_name: String,
    query: NamespaceQuery,
    body: Option<Value>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, body.as_ref()) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.logs", project_id).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let requested_ns = body
        .as_ref()
        .and_then(|value| value.get("namespace"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            query
                .namespace
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
        });
    let effective_namespace =
        match resolve_effective_namespace(&state.pool, &cluster, requested_ns, project_id).await {
            Ok(resolved) => resolved,
            Err((status, message)) => return error_response(status, message),
        };
    if let Err((status, message)) = assert_namespace_allowed(
        &state.pool,
        Some(&caller),
        &cluster,
        &effective_namespace,
        project_id,
        false,
        false,
    )
    .await
    {
        return error_response(status, message);
    }

    let container = body
        .as_ref()
        .and_then(|value| value.get("container"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            query
                .container
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
        })
        .unwrap_or("")
        .to_string();

    let tail_lines = body
        .as_ref()
        .and_then(|value| value.get("tail_lines"))
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
        })
        .or(query.tail_lines)
        .unwrap_or(200)
        .clamp(1, 5000);
    let previous = read_stream_bool(body.as_ref(), query.previous.as_deref(), "previous", false);
    let timestamps =
        read_stream_bool(body.as_ref(), query.timestamps.as_deref(), "timestamps", true);
    let follow = read_stream_bool(body.as_ref(), query.follow.as_deref(), "follow", true);

    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    let upstream_response = match connection
        .open_pod_log_stream(
            &effective_namespace,
            &pod_name,
            &container,
            tail_lines,
            previous,
            timestamps,
            follow,
        )
        .await
    {
        Ok(response) => response,
        Err((status, message)) => return error_response(status, message),
    };

    let (sender, receiver) = mpsc::channel::<Result<Event, Infallible>>(256);
    let cluster_slug = cluster.slug.clone();
    let ready_namespace = effective_namespace.clone();
    let ready_pod = pod_name.clone();
    let ready_container = container.clone();

    tokio::spawn(async move {
        let ready_event = Event::default().event("ready").data(
            json!({
                "cluster": cluster_slug,
                "namespace": ready_namespace,
                "pod": ready_pod,
                "container": ready_container
            })
            .to_string(),
        );
        if sender.send(Ok(ready_event)).await.is_err() {
            return;
        }

        let mut byte_stream = upstream_response.bytes_stream();
        let mut pending_bytes: Vec<u8> = Vec::new();
        let mut line_number: u64 = 0;

        while let Some(chunk_result) = byte_stream.next().await {
            match chunk_result {
                Ok(chunk) => {
                    pending_bytes.extend_from_slice(&chunk);
                    while let Some(newline_pos) =
                        pending_bytes.iter().position(|&byte| byte == b'\n')
                    {
                        let mut line_bytes: Vec<u8> = pending_bytes.drain(..=newline_pos).collect();
                        line_bytes.pop();
                        if line_bytes.last() == Some(&b'\r') {
                            line_bytes.pop();
                        }
                        let line_text = String::from_utf8_lossy(&line_bytes).into_owned();
                        line_number += 1;
                        let event = Event::default().event("log").data(
                            json!({ "seq": line_number, "line": line_text }).to_string(),
                        );
                        if sender.send(Ok(event)).await.is_err() {
                            return;
                        }
                    }
                }
                Err(error) => {
                    let error_event = Event::default().event("error").data(
                        json!({ "detail": format!("日志流读取中断：{error}") }).to_string(),
                    );
                    let _ = sender.send(Ok(error_event)).await;
                    break;
                }
            }
        }

        if !pending_bytes.is_empty() {
            if pending_bytes.last() == Some(&b'\r') {
                pending_bytes.pop();
            }
            let tail_text = String::from_utf8_lossy(&pending_bytes).into_owned();
            line_number += 1;
            let event = Event::default()
                .event("log")
                .data(json!({ "seq": line_number, "line": tail_text }).to_string());
            let _ = sender.send(Ok(event)).await;
        }

        let done_event = Event::default()
            .event("done")
            .data(json!({ "pod": ready_pod }).to_string());
        let _ = sender.send(Ok(done_event)).await;
    });

    let event_stream = futures::stream::unfold(receiver, |mut channel| async move {
        channel.recv().await.map(|item| (item, channel))
    });
    let sse = Sse::new(event_stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)).text("keepalive"));
    let mut response = sse.into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    response.headers_mut().insert(
        HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    response
}

async fn list_jobs(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(cluster_id): Path<i64>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, None) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.view", project_id).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = match resolve_effective_namespace(
        &state.pool,
        &cluster,
        query.namespace.as_deref(),
        project_id,
    )
    .await
    {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) = assert_namespace_allowed(
        &state.pool,
        Some(&caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await
    {
        return error_response(status, message);
    }
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    let jobs = match k8s_list_jobs(&connection, &namespace).await {
        Ok(items) => items,
        Err((status, message)) => return error_response(status, message),
    };
    let cronjobs = match list_cronjobs(&connection, &namespace).await {
        Ok(items) => items,
        Err((status, message)) => return error_response(status, message),
    };
    Json(json!({
        "namespace": namespace,
        "jobs": jobs,
        "cronjobs": cronjobs
    }))
    .into_response()
}

async fn create_job(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(cluster_id): Path<i64>,
    Query(query): Query<NamespaceQuery>,
    Json(payload): Json<Value>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, Some(&payload)) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.operate", project_id).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let requested_ns = read_string_from_body_or_query(
        Some(&payload),
        query.namespace.as_deref(),
        "namespace",
    );
    let namespace =
        match resolve_effective_namespace(&state.pool, &cluster, requested_ns, project_id).await {
            Ok(resolved) => resolved,
            Err((status, message)) => return error_response(status, message),
        };
    if let Err((status, message)) = assert_namespace_allowed(
        &state.pool,
        Some(&caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await
    {
        return error_response(status, message);
    }

    let command = match parse_component_string_list(payload.get("command")) {
        Ok(list) => list,
        Err((status, message)) => return error_response(status, message),
    };
    let args = match parse_component_string_list(payload.get("args")) {
        Ok(list) => list,
        Err((status, message)) => return error_response(status, message),
    };
    let options = RunJobOptions {
        job_prefix: payload
            .get("job_prefix")
            .or_else(|| payload.get("job_name"))
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .unwrap_or("tasknexus-job")
            .to_string(),
        manifest_yaml: payload
            .get("manifest_yaml")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        source_deployment_name: payload
            .get("source_deployment")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        source_container: payload
            .get("source_container")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        image: payload
            .get("image")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        command,
        args,
        run_mode: payload
            .get("run_mode")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .unwrap_or("auto")
            .to_string(),
        watch_hash: payload
            .get("watch_hash")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        state_annotation: payload
            .get("state_annotation")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        backoff_limit: payload
            .get("backoff_limit")
            .and_then(Value::as_i64)
            .unwrap_or(1),
        ttl_seconds_after_finished: payload
            .get("ttl_seconds_after_finished")
            .and_then(Value::as_i64)
            .unwrap_or(3600),
        wait_timeout: payload
            .get("wait_timeout")
            .and_then(Value::as_i64)
            .unwrap_or(300)
            .max(10) as u64,
    };

    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    match run_job(&connection, &namespace, options).await {
        Ok(result) => {
            let job_name = result["job_name"].as_str().unwrap_or("");
            let status_text = result["status"].as_str().unwrap_or("succeeded");
            state
                .record_audit(
                    Some(&cluster),
                    project_id,
                    Some(caller.id),
                    "console",
                    None,
                    &namespace,
                    "Job",
                    job_name,
                    "job.run",
                    &format!("执行一次性 Job（状态：{status_text}）"),
                    "",
                    "",
                    true,
                    "",
                )
                .await;
            Json(result).into_response()
        }
        Err((status, message)) => error_response(status, message),
    }
}

async fn trigger_cronjob(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path((cluster_id, name)): Path<(i64, String)>,
    Query(query): Query<NamespaceQuery>,
    body_bytes: Bytes,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let body = match parse_optional_json_body(&body_bytes) {
        Ok(parsed) => parsed,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, body.as_ref()) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.operate", project_id).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let requested_ns = read_string_from_body_or_query(
        body.as_ref(),
        query.namespace.as_deref(),
        "namespace",
    );
    let namespace =
        match resolve_effective_namespace(&state.pool, &cluster, requested_ns, project_id).await {
            Ok(resolved) => resolved,
            Err((status, message)) => return error_response(status, message),
        };
    if let Err((status, message)) = assert_namespace_allowed(
        &state.pool,
        Some(&caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await
    {
        return error_response(status, message);
    }
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    match k8s_trigger_cronjob(&connection, &namespace, &name).await {
        Ok(result) => {
            let job_name = result["job_name"].as_str().unwrap_or("");
            state
                .record_audit(
                    Some(&cluster),
                    project_id,
                    Some(caller.id),
                    "console",
                    None,
                    &namespace,
                    "CronJob",
                    &name,
                    "cronjob.trigger",
                    &format!("手动触发 CronJob {name}，创建 Job {job_name}"),
                    "",
                    "",
                    true,
                    "",
                )
                .await;
            (StatusCode::CREATED, Json(result)).into_response()
        }
        Err((status, message)) => error_response(status, message),
    }
}

async fn list_network(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(cluster_id): Path<i64>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, None) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.view", project_id).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = match resolve_effective_namespace(
        &state.pool,
        &cluster,
        query.namespace.as_deref(),
        project_id,
    )
    .await
    {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) = assert_namespace_allowed(
        &state.pool,
        Some(&caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await
    {
        return error_response(status, message);
    }
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    let services = match list_services(&connection, &namespace).await {
        Ok(items) => items,
        Err((status, message)) => return error_response(status, message),
    };
    let ingresses = match list_ingresses(&connection, &namespace).await {
        Ok(items) => items,
        Err((status, message)) => return error_response(status, message),
    };
    Json(json!({
        "namespace": namespace,
        "services": services,
        "ingresses": ingresses
    }))
    .into_response()
}

async fn list_configs(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(cluster_id): Path<i64>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, None) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.view", project_id).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = match resolve_effective_namespace(
        &state.pool,
        &cluster,
        query.namespace.as_deref(),
        project_id,
    )
    .await
    {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) = assert_namespace_allowed(
        &state.pool,
        Some(&caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await
    {
        return error_response(status, message);
    }
    let reveal = parse_query_bool(query.reveal_secrets.as_deref(), false);
    if reveal {
        if let Err((status, message)) =
            require_k8s_permission(&state.pool, &caller, "k8s.apply", project_id).await
        {
            return error_response(status, message);
        }
        state
            .record_audit(
                Some(&cluster),
                project_id,
                Some(caller.id),
                "console",
                None,
                &namespace,
                "Secret",
                "*",
                "secret.reveal",
                &format!("明文查看命名空间 {namespace} 下的 Secret 键值"),
                "",
                "",
                true,
                "",
            )
            .await;
    }
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    let configmaps = match list_configmaps(&connection, &namespace).await {
        Ok(items) => items,
        Err((status, message)) => return error_response(status, message),
    };
    let secrets = match list_secrets(&connection, &namespace, reveal).await {
        Ok(items) => items,
        Err((status, message)) => return error_response(status, message),
    };
    Json(json!({
        "namespace": namespace,
        "configmaps": configmaps,
        "secrets": secrets
    }))
    .into_response()
}

async fn patch_configmap(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path((cluster_id, name)): Path<(i64, String)>,
    Query(query): Query<NamespaceQuery>,
    Json(payload): Json<Value>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, Some(&payload)) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.apply", project_id).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let requested_ns = read_string_from_body_or_query(
        Some(&payload),
        query.namespace.as_deref(),
        "namespace",
    );
    let namespace =
        match resolve_effective_namespace(&state.pool, &cluster, requested_ns, project_id).await {
            Ok(resolved) => resolved,
            Err((status, message)) => return error_response(status, message),
        };
    if let Err((status, message)) = assert_namespace_allowed(
        &state.pool,
        Some(&caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await
    {
        return error_response(status, message);
    }
    let Some(data_map) = payload.get("data").and_then(Value::as_object) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "ConfigMap data 必须是字符串键值对对象。",
        );
    };
    let mut normalized = BTreeMap::new();
    for (key, value) in data_map {
        let text = match value {
            Value::String(raw) => raw.clone(),
            other => other.to_string(),
        };
        normalized.insert(key.clone(), text);
    }
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    match update_configmap(&connection, &namespace, &name, &normalized).await {
        Ok(updated) => {
            state
                .record_audit(
                    Some(&cluster),
                    project_id,
                    Some(caller.id),
                    "console",
                    None,
                    &namespace,
                    "ConfigMap",
                    &name,
                    "configmap.update",
                    &format!("更新 ConfigMap {name}（{} 个键）", normalized.len()),
                    "",
                    "",
                    true,
                    "",
                )
                .await;
            Json(updated).into_response()
        }
        Err((status, message)) => error_response(status, message),
    }
}

async fn list_events(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(cluster_id): Path<i64>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, None) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.view", project_id).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = match resolve_effective_namespace(
        &state.pool,
        &cluster,
        query.namespace.as_deref(),
        project_id,
    )
    .await
    {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) = assert_namespace_allowed(
        &state.pool,
        Some(&caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await
    {
        return error_response(status, message);
    }
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    let involved_name = query.involved_name.unwrap_or_default();
    match k8s_list_events(&connection, &namespace, &involved_name).await {
        Ok(items) => Json(json!({ "namespace": namespace, "items": items })).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

async fn get_yaml(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(cluster_id): Path<i64>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, None) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.view", project_id).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = match resolve_effective_namespace(
        &state.pool,
        &cluster,
        query.namespace.as_deref(),
        project_id,
    )
    .await
    {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) = assert_namespace_allowed(
        &state.pool,
        Some(&caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await
    {
        return error_response(status, message);
    }
    let kind = query.kind.unwrap_or_default();
    let name = query.name.unwrap_or_default();
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    match get_resource_yaml(
        &connection,
        &namespace,
        query.api_version.as_deref(),
        &kind,
        &name,
    )
    .await
    {
        Ok(yaml_text) => Json(json!({
            "kind": kind,
            "name": name,
            "namespace": namespace,
            "yaml": yaml_text
        }))
        .into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

async fn apply_yaml(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(cluster_id): Path<i64>,
    Query(query): Query<NamespaceQuery>,
    Json(payload): Json<Value>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, Some(&payload)) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    let dry_run = payload
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let required_action = if dry_run { "k8s.view" } else { "k8s.apply" };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, required_action, project_id).await
    {
        return error_response(status, message);
    }
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let requested_ns = read_string_from_body_or_query(
        Some(&payload),
        query.namespace.as_deref(),
        "namespace",
    );
    let namespace =
        match resolve_effective_namespace(&state.pool, &cluster, requested_ns, project_id).await {
            Ok(resolved) => resolved,
            Err((status, message)) => return error_response(status, message),
        };
    if let Err((status, message)) = assert_namespace_allowed(
        &state.pool,
        Some(&caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await
    {
        return error_response(status, message);
    }
    let manifest_yaml = payload
        .get("yaml")
        .or_else(|| payload.get("manifest_yaml"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let documents = match parse_yaml_documents(manifest_yaml) {
        Ok(docs) => docs,
        Err((status, message)) => return error_response(status, message),
    };
    for document in &documents {
        if let Some(doc_namespace) = document
            .pointer("/metadata/namespace")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            if let Err((status, message)) = assert_namespace_allowed(
                &state.pool,
                Some(&caller),
                &cluster,
                doc_namespace,
                project_id,
                false,
                false,
            )
            .await
            {
                return error_response(status, message);
            }
        }
    }
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(connection) => connection,
        Err((status, message)) => return error_response(status, message),
    };
    let results = match apply_manifest_yaml(&connection, &namespace, manifest_yaml, dry_run).await {
        Ok(items) => items,
        Err((status, message)) => return error_response(status, message),
    };
    if !dry_run {
        for item in &results {
            let operation = item["operation"].as_str().unwrap_or("update");
            let item_kind = item["kind"].as_str().unwrap_or("");
            let item_name = item["name"].as_str().unwrap_or("");
            let item_namespace = item["namespace"].as_str().unwrap_or("");
            let before_yaml = item["before_yaml"].as_str().unwrap_or("");
            let after_yaml = item["after_yaml"].as_str().unwrap_or("");
            state
                .record_audit(
                    Some(&cluster),
                    project_id,
                    Some(caller.id),
                    "console",
                    None,
                    item_namespace,
                    item_kind,
                    item_name,
                    &format!("manifest.{operation}"),
                    &format!("应用 YAML（{operation}）{item_kind}/{item_name}"),
                    before_yaml,
                    after_yaml,
                    true,
                    "",
                )
                .await;
        }
    }
    Json(json!({ "dry_run": dry_run, "results": results })).into_response()
}

fn format_sync_source_row(row: &sqlx::postgres::PgRow) -> Value {
    let encrypted_access_token: String = row.try_get("encrypted_access_token").unwrap_or_default();
    json!({
        "id": row.try_get::<i64, _>("id").unwrap_or_default(),
        "name": row.try_get::<String, _>("name").unwrap_or_default(),
        "slug": row.try_get::<String, _>("slug").unwrap_or_default(),
        "gitlab_base_url": row.try_get::<String, _>("gitlab_base_url").unwrap_or_default(),
        "repository_path": row.try_get::<String, _>("repository_path").unwrap_or_default(),
        "branch": row.try_get::<String, _>("branch").unwrap_or_default(),
        "file_path": row.try_get::<String, _>("file_path").unwrap_or_default(),
        "has_access_token": !encrypted_access_token.is_empty(),
        "verify_ssl": row.try_get::<bool, _>("verify_ssl").unwrap_or(true),
        "context_include": row.try_get::<Value, _>("context_include").unwrap_or_else(|_| json!([])),
        "context_exclude": row.try_get::<Value, _>("context_exclude").unwrap_or_else(|_| json!([])),
        "missing_context_policy": row.try_get::<String, _>("missing_context_policy").unwrap_or_default(),
        "auto_test_connection": row.try_get::<bool, _>("auto_test_connection").unwrap_or(true),
        "default_verify_cluster_ssl": row.try_get::<bool, _>("default_verify_cluster_ssl").unwrap_or(true),
        "last_commit_sha": row.try_get::<String, _>("last_commit_sha").unwrap_or_default(),
        "last_sync_status": row.try_get::<String, _>("last_sync_status").unwrap_or_default(),
        "last_sync_summary": row.try_get::<String, _>("last_sync_summary").unwrap_or_default(),
        "last_sync_error": row.try_get::<String, _>("last_sync_error").unwrap_or_default(),
        "last_synced_at": row.try_get::<Option<DateTime<Utc>>, _>("last_synced_at").ok().flatten(),
        "enabled": row.try_get::<bool, _>("enabled").unwrap_or(true),
        "cluster_count": row.try_get::<i64, _>("cluster_count").unwrap_or(0),
        "created_at": row.try_get::<DateTime<Utc>, _>("created_at").ok(),
        "updated_at": row.try_get::<DateTime<Utc>, _>("updated_at").ok()
    })
}

pub async fn fetch_sync_source_json(
    pool: &PgPool,
    source_id: i64,
) -> Result<Value, (StatusCode, String)> {
    let row = sqlx::query(
        "SELECT s.id::bigint AS id, s.name, s.slug, s.gitlab_base_url, s.repository_path,
                s.branch, s.file_path, s.encrypted_access_token, s.verify_ssl, s.context_include,
                s.context_exclude, s.missing_context_policy, s.auto_test_connection,
                s.default_verify_cluster_ssl, s.last_commit_sha, s.last_sync_status,
                s.last_sync_summary, s.last_sync_error, s.last_synced_at, s.enabled,
                (SELECT COUNT(*)::bigint FROM public.k8s_k8scluster c WHERE c.sync_source_id = s.id) AS cluster_count,
                s.created_at, s.updated_at
         FROM public.k8s_k8sgitlabsyncsource s
         WHERE s.id = $1",
    )
    .bind(source_id)
    .fetch_optional(pool)
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("查询 GitLab 同步源失败：{error}"),
        )
    })?
    .ok_or_else(|| (StatusCode::NOT_FOUND, "指定的 GitLab 同步源不存在。".to_string()))?;
    Ok(format_sync_source_row(&row))
}

async fn list_sync_sources(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.manage", None).await
    {
        return error_response(status, message);
    }
    let rows = match sqlx::query(
        "SELECT s.id::bigint AS id, s.name, s.slug, s.gitlab_base_url, s.repository_path,
                s.branch, s.file_path, s.encrypted_access_token, s.verify_ssl, s.context_include,
                s.context_exclude, s.missing_context_policy, s.auto_test_connection,
                s.default_verify_cluster_ssl, s.last_commit_sha, s.last_sync_status,
                s.last_sync_summary, s.last_sync_error, s.last_synced_at, s.enabled,
                (SELECT COUNT(*)::bigint FROM public.k8s_k8scluster c WHERE c.sync_source_id = s.id) AS cluster_count,
                s.created_at, s.updated_at
         FROM public.k8s_k8sgitlabsyncsource s
         ORDER BY s.name ASC, s.id ASC",
    )
    .fetch_all(&state.pool)
    .await
    {
        Ok(items) => items,
        Err(error) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("查询 GitLab 同步源列表失败：{error}"),
            );
        }
    };
    let items: Vec<Value> = rows.iter().map(format_sync_source_row).collect();
    Json(Value::Array(items)).into_response()
}

async fn get_sync_source(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(source_id): Path<i64>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.manage", None).await
    {
        return error_response(status, message);
    }
    match fetch_sync_source_json(&state.pool, source_id).await {
        Ok(item) => Json(item).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

#[derive(Deserialize)]
struct CreateSyncSourcePayload {
    name: String,
    #[serde(default)]
    slug: String,
    gitlab_base_url: String,
    repository_path: String,
    #[serde(default = "default_branch")]
    branch: String,
    #[serde(default = "default_file_path")]
    file_path: String,
    #[serde(default)]
    access_token: String,
    #[serde(default = "default_true")]
    verify_ssl: bool,
    #[serde(default)]
    context_include: Vec<String>,
    #[serde(default)]
    context_exclude: Vec<String>,
    #[serde(default = "default_missing_policy")]
    missing_context_policy: String,
    #[serde(default = "default_true")]
    auto_test_connection: bool,
    #[serde(default = "default_true")]
    default_verify_cluster_ssl: bool,
    #[serde(default = "default_true")]
    enabled: bool,
}

fn default_branch() -> String {
    "main".to_string()
}

fn default_file_path() -> String {
    "k8s/config".to_string()
}

fn default_missing_policy() -> String {
    "disable".to_string()
}

async fn create_sync_source(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Json(payload): Json<CreateSyncSourcePayload>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.manage", None).await
    {
        return error_response(status, message);
    }
    let base_url = payload
        .gitlab_base_url
        .trim()
        .trim_end_matches('/')
        .to_string();
    if !base_url.starts_with("http://") && !base_url.starts_with("https://") {
        return error_response(
            StatusCode::BAD_REQUEST,
            "GitLab 地址必须以 http:// 或 https:// 开头。",
        );
    }
    let slug = if payload.slug.trim().is_empty() {
        format!("sync-{}", Uuid::now_v7().simple())
    } else {
        payload.slug.trim().to_string()
    };
    let encrypted_access_token = match state.encrypt_secret(&payload.access_token).await {
        Ok(value) => value,
        Err((status, message)) => return error_response(status, message),
    };
    let inserted_id: i64 = match sqlx::query_scalar(
        "INSERT INTO public.k8s_k8sgitlabsyncsource
         (name, slug, gitlab_base_url, repository_path, branch, file_path, encrypted_access_token,
          verify_ssl, context_include, context_exclude, missing_context_policy,
          auto_test_connection, default_verify_cluster_ssl, last_commit_sha, last_content_sha256,
          last_sync_status, last_sync_summary, last_sync_error, last_synced_at, enabled,
          created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, '', '', 'idle', '', '',
                 NULL, $14, NOW(), NOW())
         RETURNING id::bigint",
    )
    .bind(payload.name.trim())
    .bind(&slug)
    .bind(&base_url)
    .bind(payload.repository_path.trim())
    .bind(payload.branch.trim())
    .bind(payload.file_path.trim())
    .bind(&encrypted_access_token)
    .bind(payload.verify_ssl)
    .bind(json!(payload.context_include))
    .bind(json!(payload.context_exclude))
    .bind(payload.missing_context_policy.trim())
    .bind(payload.auto_test_connection)
    .bind(payload.default_verify_cluster_ssl)
    .bind(payload.enabled)
    .fetch_one(&state.pool)
    .await
    {
        Ok(id) => id,
        Err(error) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                format!("创建 GitLab 同步源失败：{error}"),
            );
        }
    };
    state
        .record_audit(
            None,
            None,
            Some(caller.id),
            "console",
            None,
            "",
            "K8sGitLabSyncSource",
            &slug,
            "gitlab_sync.create",
            &format!(
                "新增 GitLab 集群同步源 {}（{}@{}）",
                payload.name.trim(),
                payload.repository_path.trim(),
                payload.branch.trim()
            ),
            "",
            "",
            true,
            "",
        )
        .await;
    match fetch_sync_source_json(&state.pool, inserted_id).await {
        Ok(item) => (StatusCode::CREATED, Json(item)).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

async fn update_sync_source(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(source_id): Path<i64>,
    Json(payload): Json<Value>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.manage", None).await
    {
        return error_response(status, message);
    }
    if let Some(base_url) = payload.get("gitlab_base_url").and_then(Value::as_str) {
        let trimmed = base_url.trim();
        if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
            return error_response(
                StatusCode::BAD_REQUEST,
                "GitLab 地址必须以 http:// 或 https:// 开头。",
            );
        }
    }
    let encrypted_access_token = match payload.get("access_token").and_then(Value::as_str) {
        Some(raw) if !raw.is_empty() => match state.encrypt_secret(raw).await {
            Ok(value) => Some(value),
            Err((status, message)) => return error_response(status, message),
        },
        _ => None,
    };
    let affected = match sqlx::query(
        "UPDATE public.k8s_k8sgitlabsyncsource
         SET name = COALESCE($2, name),
             gitlab_base_url = COALESCE($3, gitlab_base_url),
             repository_path = COALESCE($4, repository_path),
             branch = COALESCE($5, branch),
             file_path = COALESCE($6, file_path),
             encrypted_access_token = COALESCE($7, encrypted_access_token),
             verify_ssl = COALESCE($8, verify_ssl),
             context_include = COALESCE($9, context_include),
             context_exclude = COALESCE($10, context_exclude),
             missing_context_policy = COALESCE($11, missing_context_policy),
             auto_test_connection = COALESCE($12, auto_test_connection),
             default_verify_cluster_ssl = COALESCE($13, default_verify_cluster_ssl),
             enabled = COALESCE($14, enabled),
             updated_at = NOW()
         WHERE id = $1",
    )
    .bind(source_id)
    .bind(payload.get("name").and_then(Value::as_str))
    .bind(
        payload
            .get("gitlab_base_url")
            .and_then(Value::as_str)
            .map(|value| value.trim().trim_end_matches('/')),
    )
    .bind(payload.get("repository_path").and_then(Value::as_str))
    .bind(payload.get("branch").and_then(Value::as_str))
    .bind(payload.get("file_path").and_then(Value::as_str))
    .bind(encrypted_access_token.as_deref())
    .bind(payload.get("verify_ssl").and_then(Value::as_bool))
    .bind(payload.get("context_include").cloned())
    .bind(payload.get("context_exclude").cloned())
    .bind(payload.get("missing_context_policy").and_then(Value::as_str))
    .bind(payload.get("auto_test_connection").and_then(Value::as_bool))
    .bind(
        payload
            .get("default_verify_cluster_ssl")
            .and_then(Value::as_bool),
    )
    .bind(payload.get("enabled").and_then(Value::as_bool))
    .execute(&state.pool)
    .await
    {
        Ok(result) => result.rows_affected(),
        Err(error) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                format!("更新 GitLab 同步源失败：{error}"),
            );
        }
    };
    if affected == 0 {
        return error_response(StatusCode::NOT_FOUND, "指定的 GitLab 同步源不存在。");
    }
    match fetch_sync_source_json(&state.pool, source_id).await {
        Ok(item) => {
            let slug = item["slug"].as_str().unwrap_or("");
            let name = item["name"].as_str().unwrap_or("");
            state
                .record_audit(
                    None,
                    None,
                    Some(caller.id),
                    "console",
                    None,
                    "",
                    "K8sGitLabSyncSource",
                    slug,
                    "gitlab_sync.update",
                    &format!("更新 GitLab 同步源 {name}"),
                    "",
                    "",
                    true,
                    "",
                )
                .await;
            Json(item).into_response()
        }
        Err((status, message)) => error_response(status, message),
    }
}

async fn delete_sync_source(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(source_id): Path<i64>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.manage", None).await
    {
        return error_response(status, message);
    }
    let existing = match fetch_sync_source_json(&state.pool, source_id).await {
        Ok(item) => item,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err(error) = sqlx::query("DELETE FROM public.k8s_k8sgitlabsyncsource WHERE id = $1")
        .bind(source_id)
        .execute(&state.pool)
        .await
    {
        return error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("删除 GitLab 同步源失败：{error}"),
        );
    }
    state
        .record_audit(
            None,
            None,
            Some(caller.id),
            "console",
            None,
            "",
            "K8sGitLabSyncSource",
            existing["slug"].as_str().unwrap_or(""),
            "gitlab_sync.delete",
            &format!("移除 GitLab 同步源 {}", existing["name"].as_str().unwrap_or("")),
            "",
            "",
            true,
            "",
        )
        .await;
    StatusCode::NO_CONTENT.into_response()
}

async fn trigger_sync_source(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(source_id): Path<i64>,
    body_bytes: Bytes,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.manage", None).await
    {
        return error_response(status, message);
    }
    let body = match parse_optional_json_body(&body_bytes) {
        Ok(parsed) => parsed,
        Err((status, message)) => return error_response(status, message),
    };
    let force = body
        .as_ref()
        .and_then(|value| value.get("force"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    match sync_gitlab_source(&state, source_id, Some(caller.id), force).await {
        Ok(result) => Json(result).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

fn format_binding_row(row: &sqlx::postgres::PgRow) -> Value {
    json!({
        "id": row.try_get::<i64, _>("id").unwrap_or_default(),
        "project": row.try_get::<i64, _>("project_id").unwrap_or_default(),
        "project_name": row.try_get::<String, _>("project_name").unwrap_or_default(),
        "cluster": row.try_get::<i64, _>("cluster_id").unwrap_or_default(),
        "cluster_name": row.try_get::<String, _>("cluster_name").unwrap_or_default(),
        "cluster_slug": row.try_get::<String, _>("cluster_slug").unwrap_or_default(),
        "cluster_environment": row.try_get::<String, _>("cluster_environment").unwrap_or_default(),
        "allowed_namespaces": row.try_get::<Value, _>("allowed_namespaces").unwrap_or_else(|_| json!([])),
        "default_namespace": row.try_get::<String, _>("default_namespace").unwrap_or_default(),
        "allow_exec": row.try_get::<bool, _>("allow_exec").unwrap_or(true),
        "allow_ai_write": row.try_get::<bool, _>("allow_ai_write").unwrap_or(false),
        "created_at": row.try_get::<DateTime<Utc>, _>("created_at").ok(),
        "updated_at": row.try_get::<DateTime<Utc>, _>("updated_at").ok()
    })
}

async fn fetch_binding_json(pool: &PgPool, binding_id: i64) -> Result<Value, (StatusCode, String)> {
    let row = sqlx::query(
        "SELECT b.id::bigint AS id,
                b.project_id::bigint AS project_id,
                COALESCE(p.name, '') AS project_name,
                b.cluster_id::bigint AS cluster_id,
                COALESCE(c.name, '') AS cluster_name,
                COALESCE(c.slug, '') AS cluster_slug,
                COALESCE(c.environment, '') AS cluster_environment,
                b.allowed_namespaces, b.default_namespace, b.allow_exec, b.allow_ai_write,
                b.created_at, b.updated_at
         FROM public.k8s_k8sprojectnamespacebinding b
         LEFT JOIN public.projects_project p ON p.id = b.project_id
         LEFT JOIN public.k8s_k8scluster c ON c.id = b.cluster_id
         WHERE b.id = $1",
    )
    .bind(binding_id)
    .fetch_optional(pool)
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("查询集群绑定失败：{error}"),
        )
    })?
    .ok_or_else(|| (StatusCode::NOT_FOUND, "项目命名空间授权记录不存在。".to_string()))?;
    Ok(format_binding_row(&row))
}

#[derive(Deserialize, Default)]
struct BindingListQuery {
    project_id: Option<i64>,
    cluster_id: Option<i64>,
}

async fn list_bindings(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Query(query): Query<BindingListQuery>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, None) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.view", project_id).await
    {
        return error_response(status, message);
    }
    query_bindings_response(&state.pool, project_id, query.cluster_id).await
}

async fn query_bindings_response(
    pool: &PgPool,
    project_id: Option<i64>,
    cluster_id: Option<i64>,
) -> Response {
    let rows = match sqlx::query(
        "SELECT b.id::bigint AS id,
                b.project_id::bigint AS project_id,
                COALESCE(p.name, '') AS project_name,
                b.cluster_id::bigint AS cluster_id,
                COALESCE(c.name, '') AS cluster_name,
                COALESCE(c.slug, '') AS cluster_slug,
                COALESCE(c.environment, '') AS cluster_environment,
                b.allowed_namespaces, b.default_namespace, b.allow_exec, b.allow_ai_write,
                b.created_at, b.updated_at
         FROM public.k8s_k8sprojectnamespacebinding b
         LEFT JOIN public.projects_project p ON p.id = b.project_id
         LEFT JOIN public.k8s_k8scluster c ON c.id = b.cluster_id
         WHERE ($1::bigint IS NULL OR b.project_id = $1)
           AND ($2::bigint IS NULL OR b.cluster_id = $2)
         ORDER BY b.project_id ASC, b.cluster_id ASC",
    )
    .bind(project_id)
    .bind(cluster_id)
    .fetch_all(pool)
    .await
    {
        Ok(items) => items,
        Err(error) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("查询 K8s 项目命名空间绑定失败：{error}"),
            );
        }
    };
    let items: Vec<Value> = rows.iter().map(format_binding_row).collect();
    Json(Value::Array(items)).into_response()
}

#[derive(Deserialize)]
struct CreateBindingPayload {
    project: i64,
    cluster: i64,
    allowed_namespaces: Vec<String>,
    #[serde(default)]
    default_namespace: String,
    #[serde(default = "default_true")]
    allow_exec: bool,
    #[serde(default)]
    allow_ai_write: bool,
}

async fn create_binding(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Json(payload): Json<CreateBindingPayload>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.manage", None).await
    {
        return error_response(status, message);
    }
    let mut cleaned = Vec::new();
    for item in payload.allowed_namespaces {
        let trimmed = item.trim().to_string();
        if !trimmed.is_empty() && !cleaned.contains(&trimmed) {
            cleaned.push(trimmed);
        }
    }
    if cleaned.is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "请至少授权一个命名空间或匹配前缀。",
        );
    }
    let inserted_id: i64 = match sqlx::query_scalar(
        "INSERT INTO public.k8s_k8sprojectnamespacebinding
         (project_id, cluster_id, allowed_namespaces, default_namespace, allow_exec,
          allow_ai_write, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, NOW(), NOW())
         RETURNING id::bigint",
    )
    .bind(payload.project)
    .bind(payload.cluster)
    .bind(json!(&cleaned))
    .bind(payload.default_namespace.trim())
    .bind(payload.allow_exec)
    .bind(payload.allow_ai_write)
    .fetch_one(&state.pool)
    .await
    {
        Ok(id) => id,
        Err(error) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                format!("创建 K8s 项目绑定失败：{error}"),
            );
        }
    };
    match fetch_binding_json(&state.pool, inserted_id).await {
        Ok(item) => {
            let cluster = fetch_cluster_by_id(&state.pool, payload.cluster).await.ok();
            let cluster_slug = item["cluster_slug"].as_str().unwrap_or("");
            let project_name = item["project_name"].as_str().unwrap_or("");
            state
                .record_audit(
                    cluster.as_ref(),
                    Some(payload.project),
                    Some(caller.id),
                    "console",
                    None,
                    "",
                    "K8sProjectNamespaceBinding",
                    &format!("{}:{cluster_slug}", payload.project),
                    "binding.create",
                    &format!(
                        "授权项目 {project_name} 访问命名空间 {}",
                        cleaned.join(", ")
                    ),
                    "",
                    "",
                    true,
                    "",
                )
                .await;
            (StatusCode::CREATED, Json(item)).into_response()
        }
        Err((status, message)) => error_response(status, message),
    }
}

async fn update_binding(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(binding_id): Path<i64>,
    Json(payload): Json<Value>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.manage", None).await
    {
        return error_response(status, message);
    }
    let normalized_namespaces = if let Some(raw_ns) = payload.get("allowed_namespaces") {
        let Some(items) = raw_ns.as_array() else {
            return error_response(StatusCode::BAD_REQUEST, "允许的命名空间列表必须是数组。");
        };
        let mut cleaned = Vec::new();
        for item in items {
            let trimmed = item.as_str().unwrap_or("").trim().to_string();
            if !trimmed.is_empty() && !cleaned.contains(&trimmed) {
                cleaned.push(trimmed);
            }
        }
        if cleaned.is_empty() {
            return error_response(
                StatusCode::BAD_REQUEST,
                "请至少授权一个命名空间或匹配前缀。",
            );
        }
        Some(json!(cleaned))
    } else {
        None
    };

    let affected = match sqlx::query(
        "UPDATE public.k8s_k8sprojectnamespacebinding
         SET allowed_namespaces = COALESCE($2, allowed_namespaces),
             default_namespace = COALESCE($3, default_namespace),
             allow_exec = COALESCE($4, allow_exec),
             allow_ai_write = COALESCE($5, allow_ai_write),
             updated_at = NOW()
         WHERE id = $1",
    )
    .bind(binding_id)
    .bind(normalized_namespaces)
    .bind(payload.get("default_namespace").and_then(Value::as_str))
    .bind(payload.get("allow_exec").and_then(Value::as_bool))
    .bind(payload.get("allow_ai_write").and_then(Value::as_bool))
    .execute(&state.pool)
    .await
    {
        Ok(result) => result.rows_affected(),
        Err(error) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                format!("更新 K8s 项目绑定失败：{error}"),
            );
        }
    };
    if affected == 0 {
        return error_response(StatusCode::NOT_FOUND, "项目命名空间授权记录不存在。");
    }
    match fetch_binding_json(&state.pool, binding_id).await {
        Ok(item) => {
            let project_id = item["project"].as_i64();
            let cluster_id = item["cluster"].as_i64().unwrap_or_default();
            let cluster = fetch_cluster_by_id(&state.pool, cluster_id).await.ok();
            let namespaces: Vec<String> = item["allowed_namespaces"]
                .as_array()
                .map(|entries| {
                    entries
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            state
                .record_audit(
                    cluster.as_ref(),
                    project_id,
                    Some(caller.id),
                    "console",
                    None,
                    "",
                    "K8sProjectNamespaceBinding",
                    &format!(
                        "{}:{}",
                        project_id.unwrap_or_default(),
                        item["cluster_slug"].as_str().unwrap_or("")
                    ),
                    "binding.update",
                    &format!(
                        "更新项目 {} 命名空间授权为 {}",
                        item["project_name"].as_str().unwrap_or(""),
                        namespaces.join(", ")
                    ),
                    "",
                    "",
                    true,
                    "",
                )
                .await;
            Json(item).into_response()
        }
        Err((status, message)) => error_response(status, message),
    }
}

async fn delete_binding(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(binding_id): Path<i64>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.manage", None).await
    {
        return error_response(status, message);
    }
    let existing = match fetch_binding_json(&state.pool, binding_id).await {
        Ok(item) => item,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err(error) =
        sqlx::query("DELETE FROM public.k8s_k8sprojectnamespacebinding WHERE id = $1")
            .bind(binding_id)
            .execute(&state.pool)
            .await
    {
        return error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("删除 K8s 项目绑定失败：{error}"),
        );
    }
    let project_id = existing["project"].as_i64();
    let cluster_id = existing["cluster"].as_i64().unwrap_or_default();
    let cluster = fetch_cluster_by_id(&state.pool, cluster_id).await.ok();
    state
        .record_audit(
            cluster.as_ref(),
            project_id,
            Some(caller.id),
            "console",
            None,
            "",
            "K8sProjectNamespaceBinding",
            &format!(
                "{}:{}",
                project_id.unwrap_or_default(),
                existing["cluster_slug"].as_str().unwrap_or("")
            ),
            "binding.delete",
            &format!(
                "撤销项目 {} 对集群 {} 的访问授权",
                existing["project_name"].as_str().unwrap_or(""),
                existing["cluster_name"].as_str().unwrap_or("")
            ),
            "",
            "",
            true,
            "",
        )
        .await;
    StatusCode::NO_CONTENT.into_response()
}

async fn list_project_bindings(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(project_id): Path<i64>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.view", Some(project_id)).await
    {
        return error_response(status, message);
    }
    query_bindings_response(&state.pool, Some(project_id), None).await
}

async fn replace_project_bindings(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(project_id): Path<i64>,
    Json(payload): Json<Value>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) = verify_project_exists(&state.pool, project_id).await {
        return error_response(status, message);
    }
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.manage", None).await
    {
        return error_response(status, message);
    }
    let Some(raw_items) = payload.get("bindings").and_then(Value::as_array) else {
        return error_response(StatusCode::BAD_REQUEST, "请求体必须包含 bindings 数组。");
    };
    let mut kept_ids = Vec::new();
    for item in raw_items {
        let Some(cluster_id) = item.get("cluster").and_then(Value::as_i64) else {
            return error_response(StatusCode::BAD_REQUEST, "每条绑定记录必须指定 cluster ID。");
        };
        let allowed_namespaces: Vec<String> = item
            .get("allowed_namespaces")
            .and_then(Value::as_array)
            .map(|entries| {
                let mut deduped = Vec::new();
                for entry in entries {
                    let trimmed = entry.as_str().unwrap_or("").trim().to_string();
                    if !trimmed.is_empty() && !deduped.contains(&trimmed) {
                        deduped.push(trimmed);
                    }
                }
                deduped
            })
            .unwrap_or_default();
        if allowed_namespaces.is_empty() {
            return error_response(
                StatusCode::BAD_REQUEST,
                "请至少授权一个命名空间或匹配前缀。",
            );
        }
        let default_namespace = item
            .get("default_namespace")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let allow_exec = item
            .get("allow_exec")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let allow_ai_write = item
            .get("allow_ai_write")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let saved_id: i64 = match sqlx::query_scalar(
            "INSERT INTO public.k8s_k8sprojectnamespacebinding
             (project_id, cluster_id, allowed_namespaces, default_namespace, allow_exec,
              allow_ai_write, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, NOW(), NOW())
             ON CONFLICT (project_id, cluster_id)
             DO UPDATE SET allowed_namespaces = EXCLUDED.allowed_namespaces,
                           default_namespace = EXCLUDED.default_namespace,
                           allow_exec = EXCLUDED.allow_exec,
                           allow_ai_write = EXCLUDED.allow_ai_write,
                           updated_at = NOW()
             RETURNING id::bigint",
        )
        .bind(project_id)
        .bind(cluster_id)
        .bind(json!(&allowed_namespaces))
        .bind(default_namespace)
        .bind(allow_exec)
        .bind(allow_ai_write)
        .fetch_one(&state.pool)
        .await
        {
            Ok(id) => id,
            Err(error) => {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    format!("保存项目 K8s 绑定失败：{error}"),
                );
            }
        };
        kept_ids.push(saved_id);
    }
    let _ = sqlx::query(
        "DELETE FROM public.k8s_k8sprojectnamespacebinding
         WHERE project_id = $1 AND NOT (id = ANY($2))",
    )
    .bind(project_id)
    .bind(&kept_ids)
    .execute(&state.pool)
    .await;
    query_bindings_response(&state.pool, Some(project_id), None).await
}

#[derive(Deserialize, Default)]
struct AuditLogQuery {
    project_id: Option<i64>,
    cluster_id: Option<i64>,
    namespace: Option<String>,
    action: Option<String>,
    page: Option<i64>,
    page_size: Option<i64>,
}

async fn list_audit_logs(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Query(query): Query<AuditLogQuery>,
) -> Response {
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = match parse_optional_project_id(query.project_id, None) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_k8s_permission(&state.pool, &caller, "k8s.view", project_id).await
    {
        return error_response(status, message);
    }
    let page = query.page.unwrap_or(1).max(1);
    let page_size = query.page_size.unwrap_or(20).clamp(1, 100);
    let offset = (page - 1) * page_size;
    let namespace_filter = query
        .namespace
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let action_filter = query
        .action
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());

    let total: i64 = match sqlx::query_scalar(
        "SELECT COUNT(*)
         FROM public.k8s_k8sauditlog
         WHERE ($1::bigint IS NULL OR project_id = $1)
           AND ($2::bigint IS NULL OR cluster_id = $2)
           AND ($3::text IS NULL OR namespace = $3)
           AND ($4::text IS NULL OR action ILIKE '%' || $4 || '%')",
    )
    .bind(project_id)
    .bind(query.cluster_id)
    .bind(namespace_filter)
    .bind(action_filter)
    .fetch_one(&state.pool)
    .await
    {
        Ok(count) => count,
        Err(error) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("统计 K8s 审计日志失败：{error}"),
            );
        }
    };

    let rows = match sqlx::query(
        "SELECT l.id::bigint AS id,
                l.cluster_id::bigint AS cluster_id,
                l.cluster_slug,
                l.project_id::bigint AS project_id,
                COALESCE(p.name, '') AS project_name,
                l.operator_id::bigint AS operator_id,
                COALESCE(u.first_name, '') AS operator_first_name,
                COALESCE(u.username, '') AS operator_username,
                COALESCE(u.avatar_file, '') AS operator_avatar_file,
                l.source, l.task_id, l.namespace, l.resource_kind, l.resource_name,
                l.action, l.summary, l.before_snapshot, l.after_snapshot,
                l.succeeded, l.error_message, l.created_at
         FROM public.k8s_k8sauditlog l
         LEFT JOIN public.projects_project p ON p.id = l.project_id
         LEFT JOIN public.users_user u ON u.id = l.operator_id
         WHERE ($1::bigint IS NULL OR l.project_id = $1)
           AND ($2::bigint IS NULL OR l.cluster_id = $2)
           AND ($3::text IS NULL OR l.namespace = $3)
           AND ($4::text IS NULL OR l.action ILIKE '%' || $4 || '%')
         ORDER BY l.created_at DESC, l.id DESC
         LIMIT $5 OFFSET $6",
    )
    .bind(project_id)
    .bind(query.cluster_id)
    .bind(namespace_filter)
    .bind(action_filter)
    .bind(page_size)
    .bind(offset)
    .fetch_all(&state.pool)
    .await
    {
        Ok(items) => items,
        Err(error) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("查询 K8s 审计日志失败：{error}"),
            );
        }
    };

    let results: Vec<Value> = rows
        .into_iter()
        .map(|row| {
            let operator_id: Option<i64> = row.try_get("operator_id").ok().flatten();
            let first_name: String = row.try_get("operator_first_name").unwrap_or_default();
            let username: String = row.try_get("operator_username").unwrap_or_default();
            let avatar_file: String = row.try_get("operator_avatar_file").unwrap_or_default();
            let operator_name = if operator_id.is_some() {
                format_user_display_name(&first_name, &username, "系统")
            } else {
                "系统".to_string()
            };
            json!({
                "id": row.try_get::<i64, _>("id").unwrap_or_default(),
                "cluster": row.try_get::<Option<i64>, _>("cluster_id").ok().flatten(),
                "cluster_slug": row.try_get::<String, _>("cluster_slug").unwrap_or_default(),
                "project": row.try_get::<Option<i64>, _>("project_id").ok().flatten(),
                "project_name": row.try_get::<String, _>("project_name").unwrap_or_default(),
                "operator": operator_id,
                "operator_name": operator_name,
                "operator_avatar_url": format_user_avatar_url(operator_id, &avatar_file),
                "source": row.try_get::<String, _>("source").unwrap_or_default(),
                "task_id": row.try_get::<Option<i32>, _>("task_id").ok().flatten(),
                "namespace": row.try_get::<String, _>("namespace").unwrap_or_default(),
                "resource_kind": row.try_get::<String, _>("resource_kind").unwrap_or_default(),
                "resource_name": row.try_get::<String, _>("resource_name").unwrap_or_default(),
                "action": row.try_get::<String, _>("action").unwrap_or_default(),
                "summary": row.try_get::<String, _>("summary").unwrap_or_default(),
                "before_snapshot": row.try_get::<String, _>("before_snapshot").unwrap_or_default(),
                "after_snapshot": row.try_get::<String, _>("after_snapshot").unwrap_or_default(),
                "succeeded": row.try_get::<bool, _>("succeeded").unwrap_or(true),
                "error_message": row.try_get::<String, _>("error_message").unwrap_or_default(),
                "created_at": row.try_get::<DateTime<Utc>, _>("created_at").ok()
            })
        })
        .collect();

    let next = if offset + (results.len() as i64) < total {
        Some(format!(
            "/api/k8s/audit-logs/?page={}&page_size={page_size}",
            page + 1
        ))
    } else {
        None
    };
    let previous = if page > 1 {
        Some(format!(
            "/api/k8s/audit-logs/?page={}&page_size={page_size}",
            page - 1
        ))
    } else {
        None
    };
    Json(json!({
        "count": total,
        "next": next,
        "previous": previous,
        "results": results
    }))
    .into_response()
}
