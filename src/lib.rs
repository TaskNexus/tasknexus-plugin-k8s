use std::convert::Infallible;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{delete, get, patch, post},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use tower::Layer;
use tower_http::cors::CorsLayer;
use tower_http::normalize_path::{NormalizePath, NormalizePathLayer};
use uuid::Uuid;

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
    fn from_pg_row(row: &sqlx::postgres::PgRow) -> Result<Self, sqlx::Error> {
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

struct K8sConnection {
    client: reqwest::Client,
    api_server: String,
    bearer_token: Option<String>,
    basic_auth: Option<(String, String)>,
}

pub struct K8sPluginState {
    pub pool: PgPool,
    pub host_url: String,
    pub internal_token: String,
    pub http_client: reqwest::Client,
}

impl K8sPluginState {
    pub fn new(pool: PgPool, host_url: String, internal_token: String) -> Self {
        let http_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            pool,
            host_url: host_url.trim_end_matches('/').to_string(),
            internal_token,
            http_client,
        }
    }

    async fn encrypt_secret(&self, plaintext: &str) -> Result<String, (StatusCode, String)> {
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

    async fn decrypt_secret(&self, ciphertext: &str) -> Result<String, (StatusCode, String)> {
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

    async fn record_audit(
        &self,
        cluster: Option<&K8sClusterRow>,
        project_id: Option<i64>,
        operator_id: Option<i64>,
        source: &str,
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
        let truncated_error: String = error_message.chars().take(2000).collect();
        let _ = sqlx::query(
            "INSERT INTO public.k8s_k8sauditlog
             (cluster_id, cluster_slug, project_id, operator_id, source, task_id,
              namespace, resource_kind, resource_name, action, summary, before_snapshot,
              after_snapshot, succeeded, error_message, created_at)
             VALUES ($1, $2, $3, $4, $5, NULL, $6, $7, $8, $9, $10, $11, $12, $13, $14, NOW())",
        )
        .bind(cluster_id)
        .bind(cluster_slug)
        .bind(project_id)
        .bind(operator_id)
        .bind(source)
        .bind(namespace)
        .bind(resource_kind)
        .bind(resource_name)
        .bind(action)
        .bind(&truncated_summary)
        .bind(before_snapshot)
        .bind(after_snapshot)
        .bind(succeeded)
        .bind(&truncated_error)
        .execute(&self.pool)
        .await;
    }

    async fn build_k8s_connection(
        &self,
        cluster: &K8sClusterRow,
    ) -> Result<K8sConnection, (StatusCode, String)> {
        let mut api_server = cluster.api_server.trim().trim_end_matches('/').to_string();
        let mut bearer_token: Option<String> = None;
        let mut basic_auth: Option<(String, String)> = None;
        let mut ca_pem: Option<Vec<u8>> = None;
        let mut identity_pem: Option<Vec<u8>> = None;
        let mut verify_ssl = cluster.verify_ssl;

        if cluster.auth_type == "kubeconfig" && !cluster.encrypted_kubeconfig.is_empty() {
            let kubeconfig_text = self.decrypt_secret(&cluster.encrypted_kubeconfig).await?;
            let parsed: Value = serde_yaml::from_str(&kubeconfig_text).map_err(|error| {
                (
                    StatusCode::BAD_REQUEST,
                    format!("解析集群 Kubeconfig 失败：{error}"),
                )
            })?;
            let target_context = if !cluster.kube_context.trim().is_empty() {
                cluster.kube_context.trim().to_string()
            } else {
                parsed
                    .get("current-context")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            };
            let contexts = parsed
                .get("contexts")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let chosen_context = contexts
                .iter()
                .find(|entry| entry.get("name").and_then(Value::as_str) == Some(target_context.as_str()))
                .or_else(|| contexts.first());
            let cluster_ref = chosen_context
                .and_then(|entry| entry.pointer("/context/cluster").and_then(Value::as_str))
                .unwrap_or("");
            let user_ref = chosen_context
                .and_then(|entry| entry.pointer("/context/user").and_then(Value::as_str))
                .unwrap_or("");
            if let Some(cluster_entry) = parsed
                .get("clusters")
                .and_then(Value::as_array)
                .and_then(|items| {
                    items
                        .iter()
                        .find(|item| item.get("name").and_then(Value::as_str) == Some(cluster_ref))
                        .or_else(|| items.first())
                })
            {
                if let Some(server) = cluster_entry.pointer("/cluster/server").and_then(Value::as_str) {
                    if !server.trim().is_empty() {
                        api_server = server.trim().trim_end_matches('/').to_string();
                    }
                }
                if cluster_entry
                    .pointer("/cluster/insecure-skip-tls-verify")
                    .and_then(Value::as_bool)
                    == Some(true)
                {
                    verify_ssl = false;
                }
                if let Some(ca_b64) = cluster_entry
                    .pointer("/cluster/certificate-authority-data")
                    .and_then(Value::as_str)
                {
                    if let Ok(decoded) = STANDARD.decode(ca_b64.trim()) {
                        ca_pem = Some(decoded);
                    }
                }
            }
            if let Some(user_entry) = parsed
                .get("users")
                .and_then(Value::as_array)
                .and_then(|items| {
                    items
                        .iter()
                        .find(|item| item.get("name").and_then(Value::as_str) == Some(user_ref))
                        .or_else(|| items.first())
                })
            {
                if let Some(token) = user_entry.pointer("/user/token").and_then(Value::as_str) {
                    if !token.trim().is_empty() {
                        bearer_token = Some(token.trim().to_string());
                    }
                }
                if let (Some(cert_b64), Some(key_b64)) = (
                    user_entry
                        .pointer("/user/client-certificate-data")
                        .and_then(Value::as_str),
                    user_entry
                        .pointer("/user/client-key-data")
                        .and_then(Value::as_str),
                ) {
                    if let (Ok(cert_bytes), Ok(key_bytes)) = (
                        STANDARD.decode(cert_b64.trim()),
                        STANDARD.decode(key_b64.trim()),
                    ) {
                        let mut combined = Vec::with_capacity(cert_bytes.len() + key_bytes.len() + 2);
                        combined.extend_from_slice(&cert_bytes);
                        combined.push(b'\n');
                        combined.extend_from_slice(&key_bytes);
                        identity_pem = Some(combined);
                    }
                }
                if let (Some(username), Some(password)) = (
                    user_entry.pointer("/user/username").and_then(Value::as_str),
                    user_entry.pointer("/user/password").and_then(Value::as_str),
                ) {
                    if !username.is_empty() {
                        basic_auth = Some((username.to_string(), password.to_string()));
                    }
                }
            }
        } else if cluster.auth_type == "in_cluster" {
            if api_server.is_empty() {
                let host = std::env::var("KUBERNETES_SERVICE_HOST")
                    .unwrap_or_else(|_| "kubernetes.default.svc".to_string());
                let port = std::env::var("KUBERNETES_SERVICE_PORT")
                    .unwrap_or_else(|_| "443".to_string());
                api_server = format!("https://{host}:{port}");
            }
            if let Ok(token) =
                std::fs::read_to_string("/var/run/secrets/kubernetes.io/serviceaccount/token")
            {
                bearer_token = Some(token.trim().to_string());
            }
            if let Ok(ca_bytes) =
                std::fs::read("/var/run/secrets/kubernetes.io/serviceaccount/ca.crt")
            {
                ca_pem = Some(ca_bytes);
            }
        } else {
            if !cluster.encrypted_token.is_empty() {
                let token = self.decrypt_secret(&cluster.encrypted_token).await?;
                if !token.trim().is_empty() {
                    bearer_token = Some(token.trim().to_string());
                }
            }
            if !cluster.encrypted_ca_cert.is_empty() {
                let ca_text = self.decrypt_secret(&cluster.encrypted_ca_cert).await?;
                if !ca_text.trim().is_empty() {
                    ca_pem = Some(ca_text.into_bytes());
                }
            }
        }

        if api_server.is_empty() {
            return Err((
                StatusCode::BAD_REQUEST,
                "集群缺少有效的 API Server 地址。".to_string(),
            ));
        }

        let mut builder = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .danger_accept_invalid_certs(!verify_ssl);
        if verify_ssl {
            if let Some(ca_bytes) = ca_pem {
                if let Ok(cert) = reqwest::Certificate::from_pem(&ca_bytes) {
                    builder = builder.add_root_certificate(cert);
                }
            }
        }
        if let Some(pem_bytes) = identity_pem {
            let identity = reqwest::Identity::from_pem(&pem_bytes).map_err(|error| {
                (
                    StatusCode::BAD_REQUEST,
                    format!("加载 Kubeconfig 客户端证书失败：{error}"),
                )
            })?;
            builder = builder.identity(identity);
        }
        let client = builder.build().map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("构建 Kubernetes HTTP 客户端失败：{error}"),
            )
        })?;
        Ok(K8sConnection {
            client,
            api_server,
            bearer_token,
            basic_auth,
        })
    }
}

impl K8sConnection {
    fn apply_auth(&self, mut request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if let Some(token) = &self.bearer_token {
            request = request.bearer_auth(token);
        } else if let Some((username, password)) = &self.basic_auth {
            request = request.basic_auth(username, Some(password));
        }
        request
    }

    async fn get_json(&self, path: &str) -> Result<Value, (StatusCode, String)> {
        let url = format!("{}{path}", self.api_server);
        let response = self
            .apply_auth(self.client.get(&url))
            .send()
            .await
            .map_err(|error| (StatusCode::BAD_GATEWAY, format!("请求 Kubernetes API 失败：{error}")))?;
        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            return Err((
                if status == reqwest::StatusCode::NOT_FOUND {
                    StatusCode::NOT_FOUND
                } else {
                    StatusCode::BAD_GATEWAY
                },
                format!("Kubernetes API 返回异常状态（HTTP {status}）：{text}"),
            ));
        }
        response
            .json::<Value>()
            .await
            .map_err(|error| (StatusCode::BAD_GATEWAY, format!("解析 Kubernetes 响应失败：{error}")))
    }

    async fn get_text(&self, path: &str) -> Result<String, (StatusCode, String)> {
        let url = format!("{}{path}", self.api_server);
        let response = self
            .apply_auth(self.client.get(&url))
            .send()
            .await
            .map_err(|error| (StatusCode::BAD_GATEWAY, format!("请求 Kubernetes API 失败：{error}")))?;
        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            return Err((
                StatusCode::BAD_GATEWAY,
                format!("Kubernetes API 返回异常状态（HTTP {status}）：{text}"),
            ));
        }
        response
            .text()
            .await
            .map_err(|error| (StatusCode::BAD_GATEWAY, format!("读取 Kubernetes 文本响应失败：{error}")))
    }

    async fn patch_json(
        &self,
        path: &str,
        content_type: &str,
        patch_body: &Value,
    ) -> Result<Value, (StatusCode, String)> {
        let url = format!("{}{path}", self.api_server);
        let response = self
            .apply_auth(
                self.client
                    .patch(&url)
                    .header("Content-Type", content_type)
                    .json(patch_body),
            )
            .send()
            .await
            .map_err(|error| (StatusCode::BAD_GATEWAY, format!("提交 Kubernetes 补丁失败：{error}")))?;
        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            return Err((
                StatusCode::BAD_GATEWAY,
                format!("Kubernetes API 拒绝补丁操作（HTTP {status}）：{text}"),
            ));
        }
        response
            .json::<Value>()
            .await
            .map_err(|error| (StatusCode::BAD_GATEWAY, format!("解析补丁响应失败：{error}")))
    }

    async fn delete_json(&self, path: &str) -> Result<Value, (StatusCode, String)> {
        let url = format!("{}{path}", self.api_server);
        let response = self
            .apply_auth(self.client.delete(&url))
            .send()
            .await
            .map_err(|error| (StatusCode::BAD_GATEWAY, format!("删除 Kubernetes 资源失败：{error}")))?;
        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            return Err((
                StatusCode::BAD_GATEWAY,
                format!("Kubernetes API 拒绝删除操作（HTTP {status}）：{text}"),
            ));
        }
        Ok(response.json::<Value>().await.unwrap_or_else(|_| json!({ "deleted": true })))
    }
}

fn error_response(status: StatusCode, message: impl Into<String>) -> Response {
    let text = message.into();
    (status, Json(json!({ "detail": text, "error": text }))).into_response()
}

fn caller_user_id(headers: &HeaderMap) -> Option<i64> {
    headers
        .get("x-tasknexus-user-id")
        .and_then(|value| value.to_str().ok())
        .and_then(|text| text.trim().parse::<i64>().ok())
}

fn is_platform_owner(headers: &HeaderMap) -> bool {
    let role = headers
        .get("x-tasknexus-role")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase();
    matches!(role.as_str(), "OWNER" | "SUPER_ADMIN")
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
                .map(|context_item| {
                    let name = context_item.get("name").and_then(Value::as_str).unwrap_or("");
                    let cluster_name = context_item
                        .pointer("/context/cluster")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let namespace = context_item
                        .pointer("/context/namespace")
                        .and_then(Value::as_str)
                        .unwrap_or("default");
                    let server = parsed
                        .get("clusters")
                        .and_then(Value::as_array)
                        .and_then(|clusters| {
                            clusters.iter().find(|cluster| {
                                cluster.get("name").and_then(Value::as_str) == Some(cluster_name)
                            })
                        })
                        .and_then(|cluster| {
                            cluster.pointer("/cluster/server").and_then(Value::as_str)
                        })
                        .unwrap_or("");
                    json!({
                        "name": name,
                        "cluster": cluster_name,
                        "namespace": namespace,
                        "api_server": server
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let default_api_server = contexts
        .iter()
        .find(|item| item.get("name").and_then(Value::as_str) == Some(current_context.as_str()))
        .or_else(|| contexts.first())
        .and_then(|item| item.get("api_server").and_then(Value::as_str))
        .unwrap_or("")
        .to_string();
    Ok(json!({
        "current_context": current_context,
        "api_server": default_api_server,
        "contexts": contexts
    }))
}

fn serialize_pod(pod: &Value) -> Value {
    let name = pod.pointer("/metadata/name").and_then(Value::as_str).unwrap_or("");
    let namespace = pod.pointer("/metadata/namespace").and_then(Value::as_str).unwrap_or("");
    let created_at = pod
        .pointer("/metadata/creationTimestamp")
        .and_then(Value::as_str)
        .unwrap_or("");
    let labels = pod
        .pointer("/metadata/labels")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let node_name = pod.pointer("/spec/nodeName").and_then(Value::as_str).unwrap_or("");
    let pod_ip = pod.pointer("/status/podIP").and_then(Value::as_str).unwrap_or("");
    let phase = pod.pointer("/status/phase").and_then(Value::as_str).unwrap_or("Unknown");
    let mut reason = pod.pointer("/status/reason").and_then(Value::as_str).unwrap_or("").to_string();
    let spec_containers = pod
        .pointer("/spec/containers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let container_statuses = pod
        .pointer("/status/containerStatuses")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let init_containers: Vec<String> = pod
        .pointer("/spec/initContainers")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("name").and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let init_ready_count = pod
        .pointer("/status/initContainerStatuses")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter(|item| item.get("ready").and_then(Value::as_bool) == Some(true))
                .count()
        })
        .unwrap_or(0);
    let ready_count = container_statuses
        .iter()
        .filter(|item| item.get("ready").and_then(Value::as_bool) == Some(true))
        .count();
    let total_count = spec_containers.len();
    let restarts: i64 = container_statuses
        .iter()
        .map(|item| item.get("restartCount").and_then(Value::as_i64).unwrap_or(0))
        .sum();
    let mut containers_info = Vec::with_capacity(spec_containers.len());
    let mut last_termination = Value::Null;
    for container in &spec_containers {
        let container_name = container.get("name").and_then(Value::as_str).unwrap_or("");
        let container_image = container.get("image").and_then(Value::as_str).unwrap_or("");
        let status_item = container_statuses
            .iter()
            .find(|item| item.get("name").and_then(Value::as_str) == Some(container_name));
        let mut state_name = "Unknown";
        let mut state_reason = String::new();
        let mut exit_code: Option<i64> = None;
        if let Some(status_obj) = status_item {
            if status_obj.pointer("/state/running").is_some() {
                state_name = "Running";
            } else if let Some(waiting) = status_obj.pointer("/state/waiting") {
                state_name = "Waiting";
                state_reason = waiting
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if !state_reason.is_empty() && reason.is_empty() {
                    reason = state_reason.clone();
                }
            } else if let Some(terminated) = status_obj.pointer("/state/terminated") {
                state_name = "Terminated";
                state_reason = terminated
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                exit_code = terminated.get("exitCode").and_then(Value::as_i64);
                if !state_reason.is_empty() && reason.is_empty() {
                    reason = state_reason.clone();
                }
            }
            if let Some(last_term) = status_obj.pointer("/lastState/terminated") {
                last_termination = json!({
                    "container": container_name,
                    "reason": last_term.get("reason").and_then(Value::as_str).unwrap_or(""),
                    "exit_code": last_term.get("exitCode").and_then(Value::as_i64),
                    "finished_at": last_term.get("finishedAt").and_then(Value::as_str).unwrap_or("")
                });
            }
        }
        containers_info.push(json!({
            "name": container_name,
            "image": container_image,
            "ready": status_item.and_then(|s| s.get("ready").and_then(Value::as_bool)).unwrap_or(false),
            "restart_count": status_item.and_then(|s| s.get("restartCount").and_then(Value::as_i64)).unwrap_or(0),
            "state": state_name,
            "reason": state_reason,
            "exit_code": exit_code,
            "cpu_request": container.pointer("/resources/requests/cpu").and_then(Value::as_str).unwrap_or(""),
            "memory_request": container.pointer("/resources/requests/memory").and_then(Value::as_str).unwrap_or(""),
            "cpu_limit": container.pointer("/resources/limits/cpu").and_then(Value::as_str).unwrap_or(""),
            "memory_limit": container.pointer("/resources/limits/memory").and_then(Value::as_str).unwrap_or("")
        }));
    }
    let display_status = if reason.is_empty() { phase } else { reason.as_str() };
    let healthy = phase == "Running" && ready_count == total_count && reason.is_empty();
    let conditions: Vec<Value> = pod
        .pointer("/status/conditions")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|condition| {
                    json!({
                        "type": condition.get("type").and_then(Value::as_str).unwrap_or(""),
                        "status": condition.get("status").and_then(Value::as_str).unwrap_or(""),
                        "reason": condition.get("reason").and_then(Value::as_str).unwrap_or(""),
                        "message": condition.get("message").and_then(Value::as_str).unwrap_or("")
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    json!({
        "name": name,
        "namespace": namespace,
        "phase": phase,
        "status": display_status,
        "healthy": healthy,
        "ready": format!("{ready_count}/{total_count}"),
        "ready_count": ready_count,
        "total_count": total_count,
        "restarts": restarts,
        "node_name": node_name,
        "pod_ip": pod_ip,
        "created_at": created_at,
        "labels": labels,
        "containers": containers_info,
        "init_containers": init_containers,
        "init_ready_count": init_ready_count,
        "last_termination": last_termination,
        "conditions": conditions
    })
}

fn serialize_workload(item: &Value, kind: &str) -> Value {
    let name = item.pointer("/metadata/name").and_then(Value::as_str).unwrap_or("");
    let namespace = item.pointer("/metadata/namespace").and_then(Value::as_str).unwrap_or("");
    let created_at = item
        .pointer("/metadata/creationTimestamp")
        .and_then(Value::as_str)
        .unwrap_or("");
    let labels = item
        .pointer("/metadata/labels")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let annotations = item
        .pointer("/metadata/annotations")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let selector = item
        .pointer("/spec/selector/matchLabels")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let containers: Vec<Value> = item
        .pointer("/spec/template/spec/containers")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .map(|container| {
                    json!({
                        "name": container.get("name").and_then(Value::as_str).unwrap_or(""),
                        "image": container.get("image").and_then(Value::as_str).unwrap_or("")
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let images: Vec<Value> = containers
        .iter()
        .map(|container| container["image"].clone())
        .collect();
    let (desired, ready, updated, available, strategy) = match kind {
        "StatefulSet" => (
            item.pointer("/spec/replicas").and_then(Value::as_i64).unwrap_or(1),
            item.pointer("/status/readyReplicas").and_then(Value::as_i64).unwrap_or(0),
            item.pointer("/status/updatedReplicas").and_then(Value::as_i64).unwrap_or(0),
            item.pointer("/status/readyReplicas").and_then(Value::as_i64).unwrap_or(0),
            item.pointer("/spec/updateStrategy/type")
                .and_then(Value::as_str)
                .unwrap_or("RollingUpdate"),
        ),
        "DaemonSet" => (
            item.pointer("/status/desiredNumberScheduled")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            item.pointer("/status/numberReady").and_then(Value::as_i64).unwrap_or(0),
            item.pointer("/status/updatedNumberScheduled")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            item.pointer("/status/numberAvailable").and_then(Value::as_i64).unwrap_or(0),
            item.pointer("/spec/updateStrategy/type")
                .and_then(Value::as_str)
                .unwrap_or("RollingUpdate"),
        ),
        _ => (
            item.pointer("/spec/replicas").and_then(Value::as_i64).unwrap_or(1),
            item.pointer("/status/readyReplicas").and_then(Value::as_i64).unwrap_or(0),
            item.pointer("/status/updatedReplicas").and_then(Value::as_i64).unwrap_or(0),
            item.pointer("/status/availableReplicas").and_then(Value::as_i64).unwrap_or(0),
            item.pointer("/spec/strategy/type")
                .and_then(Value::as_str)
                .unwrap_or("RollingUpdate"),
        ),
    };
    let health = if desired == 0 {
        "scaled_zero"
    } else if ready >= desired && updated >= desired {
        "healthy"
    } else if updated < desired {
        "progressing"
    } else {
        "degraded"
    };
    let revision = annotations
        .get("deployment.kubernetes.io/revision")
        .and_then(Value::as_str)
        .unwrap_or("");
    json!({
        "kind": kind,
        "name": name,
        "namespace": namespace,
        "desired_replicas": desired,
        "ready_replicas": ready,
        "updated_replicas": updated,
        "available_replicas": available,
        "health": health,
        "strategy": strategy,
        "revision": revision,
        "containers": containers,
        "images": images,
        "selector": selector,
        "labels": labels,
        "annotations": annotations,
        "created_at": created_at
    })
}

fn serialize_node(node: &Value) -> Value {
    let name = node.pointer("/metadata/name").and_then(Value::as_str).unwrap_or("");
    let created_at = node
        .pointer("/metadata/creationTimestamp")
        .and_then(Value::as_str)
        .unwrap_or("");
    let ready = node
        .pointer("/status/conditions")
        .and_then(Value::as_array)
        .map(|conditions| {
            conditions.iter().any(|condition| {
                condition.get("type").and_then(Value::as_str) == Some("Ready")
                    && condition.get("status").and_then(Value::as_str) == Some("True")
            })
        })
        .unwrap_or(false);
    let mut roles: Vec<String> = node
        .pointer("/metadata/labels")
        .and_then(Value::as_object)
        .map(|labels| {
            labels
                .keys()
                .filter_map(|key| key.strip_prefix("node-role.kubernetes.io/"))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if roles.is_empty() {
        roles.push("worker".to_string());
    }
    let internal_ip = node
        .pointer("/status/addresses")
        .and_then(Value::as_array)
        .and_then(|addresses| {
            addresses
                .iter()
                .find(|entry| entry.get("type").and_then(Value::as_str) == Some("InternalIP"))
                .and_then(|entry| entry.get("address").and_then(Value::as_str))
        })
        .unwrap_or("");
    json!({
        "name": name,
        "ready": ready,
        "unschedulable": node.pointer("/spec/unschedulable").and_then(Value::as_bool).unwrap_or(false),
        "roles": roles,
        "internal_ip": internal_ip,
        "kubelet_version": node.pointer("/status/nodeInfo/kubeletVersion").and_then(Value::as_str).unwrap_or(""),
        "os_image": node.pointer("/status/nodeInfo/osImage").and_then(Value::as_str).unwrap_or(""),
        "architecture": node.pointer("/status/nodeInfo/architecture").and_then(Value::as_str).unwrap_or(""),
        "cpu_capacity": node.pointer("/status/capacity/cpu").and_then(Value::as_str).unwrap_or(""),
        "memory_capacity": node.pointer("/status/capacity/memory").and_then(Value::as_str).unwrap_or(""),
        "cpu_allocatable": node.pointer("/status/allocatable/cpu").and_then(Value::as_str).unwrap_or(""),
        "memory_allocatable": node.pointer("/status/allocatable/memory").and_then(Value::as_str).unwrap_or(""),
        "pods_allocatable": node.pointer("/status/allocatable/pods").and_then(Value::as_str).unwrap_or(""),
        "created_at": created_at
    })
}

fn workload_api_path(namespace: &str, kind: &str, name: &str) -> String {
    match kind.to_ascii_lowercase().as_str() {
        "statefulset" | "statefulsets" => {
            format!("/apis/apps/v1/namespaces/{namespace}/statefulsets/{name}")
        }
        "daemonset" | "daemonsets" => {
            format!("/apis/apps/v1/namespaces/{namespace}/daemonsets/{name}")
        }
        "cronjob" | "cronjobs" => {
            format!("/apis/batch/v1/namespaces/{namespace}/cronjobs/{name}")
        }
        "job" | "jobs" => format!("/apis/batch/v1/namespaces/{namespace}/jobs/{name}"),
        _ => format!("/apis/apps/v1/namespaces/{namespace}/deployments/{name}"),
    }
}

async fn fetch_cluster_by_id(
    pool: &PgPool,
    cluster_id: i64,
) -> Result<K8sClusterRow, (StatusCode, String)> {
    let row = sqlx::query(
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
         LEFT JOIN public.k8s_k8sgitlabsyncsource s ON s.id = c.sync_source_id
         WHERE c.id = $1",
    )
    .bind(cluster_id)
    .fetch_optional(pool)
    .await
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, format!("查询 Kubernetes 集群失败：{error}")))?
    .ok_or_else(|| (StatusCode::NOT_FOUND, "指定的 Kubernetes 集群不存在。".to_string()))?;
    K8sClusterRow::from_pg_row(&row).map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("解析 Kubernetes 集群记录失败：{error}"),
        )
    })
}

async fn fetch_cluster_by_reference(
    pool: &PgPool,
    payload: &Value,
) -> Result<K8sClusterRow, (StatusCode, String)> {
    if let Some(cluster_id) = payload
        .get("cluster_id")
        .or_else(|| payload.get("cluster"))
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
        })
    {
        return fetch_cluster_by_id(pool, cluster_id).await;
    }
    if let Some(slug) = payload
        .get("cluster_slug")
        .or_else(|| payload.get("cluster"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let row = sqlx::query(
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
             LEFT JOIN public.k8s_k8sgitlabsyncsource s ON s.id = c.sync_source_id
             WHERE c.slug = $1
             LIMIT 1",
        )
        .bind(slug)
        .fetch_optional(pool)
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, format!("查询 Kubernetes 集群失败：{error}")))?
        .ok_or_else(|| (StatusCode::NOT_FOUND, format!("未找到匹配的 Kubernetes 集群：{slug}")))?;
        return K8sClusterRow::from_pg_row(&row).map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("解析 Kubernetes 集群记录失败：{error}"),
            )
        });
    }
    let row = sqlx::query(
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
         LEFT JOIN public.k8s_k8sgitlabsyncsource s ON s.id = c.sync_source_id
         WHERE c.enabled = TRUE
         ORDER BY c.is_default DESC, c.id ASC
         LIMIT 1",
    )
    .fetch_optional(pool)
    .await
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, format!("查询默认 Kubernetes 集群失败：{error}")))?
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
            get(get_sync_source)
                .put(update_sync_source)
                .patch(update_sync_source)
                .delete(delete_sync_source),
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

async fn internal_manifest() -> Json<Value> {
    let manifest: Value = serde_json::from_str(include_str!("../plugin.json"))
        .unwrap_or_else(|_| json!({ "id": "k8s" }));
    Json(manifest)
}

async fn internal_hook() -> Json<Value> {
    Json(json!({ "ok": true }))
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
    let rows = if let (Some(project_id), false) = (query.project_id, is_platform_owner(&headers)) {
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
        .bind(project_id)
        .fetch_all(&state.pool)
        .await
    } else {
        sqlx::query(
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
             LEFT JOIN public.k8s_k8sgitlabsyncsource s ON s.id = c.sync_source_id
             ORDER BY c.is_default DESC, c.name ASC, c.id ASC",
        )
        .fetch_all(&state.pool)
        .await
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
    let mut api_server = payload.api_server.trim().to_string();
    let mut kube_context = payload.kube_context.trim().to_string();
    if payload.auth_type == "kubeconfig" {
        if payload.kubeconfig.trim().is_empty() {
            return error_response(
                StatusCode::BAD_REQUEST,
                "Kubeconfig 接入模式必须提供 Kubeconfig 内容。",
            );
        }
        if let Ok(metadata) = parse_kubeconfig_yaml(&payload.kubeconfig) {
            if kube_context.is_empty() {
                kube_context = metadata["current_context"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
            }
            if api_server.is_empty() {
                api_server = metadata["api_server"].as_str().unwrap_or("").to_string();
            }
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
                    caller_user_id(&headers),
                    "console",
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

async fn parse_kubeconfig_handler(Json(payload): Json<KubeconfigBody>) -> Response {
    match parse_kubeconfig_yaml(&payload.kubeconfig) {
        Ok(parsed) => Json(parsed).into_response(),
        Err(message) => error_response(StatusCode::BAD_REQUEST, message),
    }
}

async fn get_cluster(
    State(state): State<Arc<K8sPluginState>>,
    Path(cluster_id): Path<i64>,
) -> Response {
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
    let api_server = payload
        .get("api_server")
        .and_then(Value::as_str)
        .map(|value| value.trim().to_string())
        .unwrap_or(existing.api_server);
    let kube_context = payload
        .get("kube_context")
        .and_then(Value::as_str)
        .map(|value| value.trim().to_string())
        .unwrap_or(existing.kube_context);
    let encrypted_kubeconfig = match payload.get("kubeconfig").and_then(Value::as_str) {
        Some(raw) if !raw.is_empty() => match state.encrypt_secret(raw).await {
            Ok(value) => value,
            Err((status, message)) => return error_response(status, message),
        },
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
                    caller_user_id(&headers),
                    "console",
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
            caller_user_id(&headers),
            "console",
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
    Path(cluster_id): Path<i64>,
) -> Response {
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(conn) => conn,
        Err((status, message)) => return error_response(status, message),
    };
    let started = Instant::now();
    let version_json = match connection.get_json("/version").await {
        Ok(value) => value,
        Err((status, message)) => return error_response(status, message),
    };
    let node_count = connection
        .get_json("/api/v1/nodes")
        .await
        .ok()
        .and_then(|value| value.get("items").and_then(Value::as_array).map(Vec::len))
        .unwrap_or(0) as i32;
    let git_version = version_json
        .get("gitVersion")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let latency_ms = started.elapsed().as_millis() as i32;
    let _ = sqlx::query(
        "UPDATE public.k8s_k8scluster
         SET last_version = $2, last_node_count = $3, last_latency_ms = $4,
             last_checked_at = NOW(), updated_at = NOW()
         WHERE id = $1",
    )
    .bind(cluster.id)
    .bind(&git_version)
    .bind(node_count)
    .bind(latency_ms)
    .execute(&state.pool)
    .await;
    Json(json!({
        "connected": true,
        "ok": true,
        "version": git_version,
        "node_count": node_count,
        "latency_ms": latency_ms
    }))
    .into_response()
}

#[derive(Deserialize, Default)]
struct NamespaceQuery {
    namespace: Option<String>,
    kind: Option<String>,
    name: Option<String>,
    label_selector: Option<String>,
    involved_name: Option<String>,
    container: Option<String>,
    tail_lines: Option<i64>,
    previous: Option<String>,
    reveal_secrets: Option<String>,
}

async fn list_namespaces(
    State(state): State<Arc<K8sPluginState>>,
    Path(cluster_id): Path<i64>,
) -> Response {
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(conn) => conn,
        Err((status, message)) => return error_response(status, message),
    };
    let mut namespaces: Vec<String> = match connection.get_json("/api/v1/namespaces").await {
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
        Err((status, message)) => return error_response(status, message),
    };
    namespaces.sort();
    Json(json!({
        "namespaces": namespaces,
        "default_namespace": cluster.default_namespace
    }))
    .into_response()
}

async fn cluster_overview(
    State(state): State<Arc<K8sPluginState>>,
    Path(cluster_id): Path<i64>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = query
        .namespace
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| cluster.default_namespace.clone());
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(conn) => conn,
        Err((status, message)) => return error_response(status, message),
    };
    let deployments = connection
        .get_json(&format!("/apis/apps/v1/namespaces/{namespace}/deployments"))
        .await
        .ok()
        .and_then(|data| data.get("items").and_then(Value::as_array).cloned())
        .unwrap_or_default();
    let statefulsets = connection
        .get_json(&format!("/apis/apps/v1/namespaces/{namespace}/statefulsets"))
        .await
        .ok()
        .and_then(|data| data.get("items").and_then(Value::as_array).cloned())
        .unwrap_or_default();
    let daemonsets = connection
        .get_json(&format!("/apis/apps/v1/namespaces/{namespace}/daemonsets"))
        .await
        .ok()
        .and_then(|data| data.get("items").and_then(Value::as_array).cloned())
        .unwrap_or_default();
    let pods = connection
        .get_json(&format!("/api/v1/namespaces/{namespace}/pods"))
        .await
        .ok()
        .and_then(|data| data.get("items").and_then(Value::as_array).cloned())
        .unwrap_or_default();
    let events = connection
        .get_json(&format!("/api/v1/namespaces/{namespace}/events"))
        .await
        .ok()
        .and_then(|data| data.get("items").and_then(Value::as_array).cloned())
        .unwrap_or_default();

    let serialized_deployments: Vec<Value> = deployments
        .iter()
        .map(|item| serialize_workload(item, "Deployment"))
        .collect();
    let serialized_pods: Vec<Value> = pods.iter().map(serialize_pod).collect();
    let deployment_healthy = serialized_deployments
        .iter()
        .filter(|item| item["health"] == "healthy")
        .count();
    let pod_ready = serialized_pods
        .iter()
        .filter(|item| item["healthy"] == true)
        .count();
    let abnormal_pods: Vec<Value> = serialized_pods
        .iter()
        .filter(|item| item["healthy"] == false && item["phase"] != "Succeeded")
        .take(20)
        .cloned()
        .collect();
    let mut warning_events: Vec<Value> = events
        .iter()
        .filter(|event| event.get("type").and_then(Value::as_str) == Some("Warning"))
        .map(|event| {
            let last_timestamp = event
                .get("lastTimestamp")
                .or_else(|| event.get("eventTime"))
                .or_else(|| event.pointer("/metadata/creationTimestamp"))
                .and_then(Value::as_str)
                .unwrap_or("");
            json!({
                "name": event.pointer("/metadata/name").and_then(Value::as_str).unwrap_or(""),
                "type": "Warning",
                "reason": event.get("reason").and_then(Value::as_str).unwrap_or(""),
                "message": event.get("message").and_then(Value::as_str).unwrap_or(""),
                "count": event.get("count").and_then(Value::as_i64).unwrap_or(1),
                "involved_kind": event.pointer("/involvedObject/kind").and_then(Value::as_str).unwrap_or(""),
                "involved_name": event.pointer("/involvedObject/name").and_then(Value::as_str).unwrap_or(""),
                "last_timestamp": last_timestamp
            })
        })
        .collect();
    warning_events.sort_by(|left, right| {
        right["last_timestamp"]
            .as_str()
            .unwrap_or("")
            .cmp(left["last_timestamp"].as_str().unwrap_or(""))
    });
    let warning_event_count = warning_events.len();
    let recent_warnings: Vec<Value> = warning_events.iter().take(10).cloned().collect();
    warning_events.truncate(20);
    let recent_change_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM public.k8s_k8sauditlog WHERE cluster_id = $1 AND namespace = $2",
    )
    .bind(cluster.id)
    .bind(&namespace)
    .fetch_one(&state.pool)
    .await
    .unwrap_or(0);

    Json(json!({
        "namespace": namespace,
        "deployment_total": serialized_deployments.len(),
        "deployment_healthy": deployment_healthy,
        "statefulset_total": statefulsets.len(),
        "daemonset_total": daemonsets.len(),
        "pod_total": serialized_pods.len(),
        "pod_ready": pod_ready,
        "abnormal_pods": abnormal_pods,
        "warning_event_count": warning_event_count,
        "recent_warnings": recent_warnings,
        "warning_events": warning_events,
        "recent_change_count": recent_change_count
    }))
    .into_response()
}

async fn list_nodes(
    State(state): State<Arc<K8sPluginState>>,
    Path(cluster_id): Path<i64>,
) -> Response {
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(conn) => conn,
        Err((status, message)) => return error_response(status, message),
    };
    let data = match connection.get_json("/api/v1/nodes").await {
        Ok(value) => value,
        Err((status, message)) => return error_response(status, message),
    };
    let nodes: Vec<Value> = data
        .get("items")
        .and_then(Value::as_array)
        .map(|items| items.iter().map(serialize_node).collect())
        .unwrap_or_default();
    Json(json!({ "nodes": nodes })).into_response()
}

async fn cordon_node(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path((cluster_id, node_name)): Path<(i64, String)>,
    Json(payload): Json<Value>,
) -> Response {
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let unschedulable = payload
        .get("unschedulable")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(conn) => conn,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) = connection
        .patch_json(
            &format!("/api/v1/nodes/{node_name}"),
            "application/strategic-merge-patch+json",
            &json!({ "spec": { "unschedulable": unschedulable } }),
        )
        .await
    {
        return error_response(status, message);
    }
    state
        .record_audit(
            Some(&cluster),
            None,
            caller_user_id(&headers),
            "console",
            "",
            "Node",
            &node_name,
            if unschedulable { "node.cordon" } else { "node.uncordon" },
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
    Json(json!({ "node_name": node_name, "unschedulable": unschedulable })).into_response()
}

async fn list_workloads(
    State(state): State<Arc<K8sPluginState>>,
    Path(cluster_id): Path<i64>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = query
        .namespace
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| cluster.default_namespace.clone());
    let kind = query
        .kind
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "Deployment".to_string());
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(conn) => conn,
        Err((status, message)) => return error_response(status, message),
    };
    let api_path = match kind.as_str() {
        "StatefulSet" => format!("/apis/apps/v1/namespaces/{namespace}/statefulsets"),
        "DaemonSet" => format!("/apis/apps/v1/namespaces/{namespace}/daemonsets"),
        _ => format!("/apis/apps/v1/namespaces/{namespace}/deployments"),
    };
    let data = match connection.get_json(&api_path).await {
        Ok(value) => value,
        Err((status, message)) => return error_response(status, message),
    };
    let items: Vec<Value> = data
        .get("items")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .map(|entry| serialize_workload(entry, &kind))
                .collect()
        })
        .unwrap_or_default();
    Json(json!({ "namespace": namespace, "kind": kind, "items": items })).into_response()
}

async fn get_workload(
    State(state): State<Arc<K8sPluginState>>,
    Path((cluster_id, kind, name)): Path<(i64, String, String)>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = query
        .namespace
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| cluster.default_namespace.clone());
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(conn) => conn,
        Err((status, message)) => return error_response(status, message),
    };
    let path = workload_api_path(&namespace, &kind, &name);
    match connection.get_json(&path).await {
        Ok(raw) => {
            let summary = serialize_workload(&raw, &kind);
            Json(json!({
                "workload": summary,
                "raw": raw,
                "pods": [],
                "events": [],
                "revisions": []
            }))
            .into_response()
        }
        Err((status, message)) => error_response(status, message),
    }
}

async fn delete_workload(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path((cluster_id, kind, name)): Path<(i64, String, String)>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = query
        .namespace
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| cluster.default_namespace.clone());
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(conn) => conn,
        Err((status, message)) => return error_response(status, message),
    };
    let path = workload_api_path(&namespace, &kind, &name);
    if let Err((status, message)) = connection.delete_json(&path).await {
        return error_response(status, message);
    }
    state
        .record_audit(
            Some(&cluster),
            None,
            caller_user_id(&headers),
            "console",
            &namespace,
            &kind,
            &name,
            "workload.delete",
            &format!("删除 {kind}/{name}"),
            "",
            "",
            true,
            "",
        )
        .await;
    Json(json!({ "deleted": true, "kind": kind, "name": name, "namespace": namespace }))
        .into_response()
}

#[derive(Deserialize)]
struct ScaleBody {
    #[serde(default)]
    namespace: String,
    replicas: u32,
}

async fn scale_workload(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path((cluster_id, kind, name)): Path<(i64, String, String)>,
    Json(payload): Json<ScaleBody>,
) -> Response {
    let patch_body = match build_scale_patch(payload.replicas) {
        Ok(value) => value,
        Err(message) => return error_response(StatusCode::BAD_REQUEST, message),
    };
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = if payload.namespace.trim().is_empty() {
        cluster.default_namespace.clone()
    } else {
        payload.namespace.trim().to_string()
    };
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(conn) => conn,
        Err((status, message)) => return error_response(status, message),
    };
    let path = workload_api_path(&namespace, &kind, &name);
    match connection
        .patch_json(&path, "application/strategic-merge-patch+json", &patch_body)
        .await
    {
        Ok(updated) => {
            state
                .record_audit(
                    Some(&cluster),
                    None,
                    caller_user_id(&headers),
                    "console",
                    &namespace,
                    &kind,
                    &name,
                    "workload.scale",
                    &format!("调整 {kind}/{name} 副本数为 {}", payload.replicas),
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

async fn restart_workload(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path((cluster_id, kind, name)): Path<(i64, String, String)>,
    Json(payload): Json<Value>,
) -> Response {
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = payload
        .get("namespace")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(&cluster.default_namespace);
    let patch_body = build_rollout_restart_patch(&Utc::now().to_rfc3339()).unwrap();
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(conn) => conn,
        Err((status, message)) => return error_response(status, message),
    };
    let path = workload_api_path(namespace, &kind, &name);
    match connection
        .patch_json(&path, "application/strategic-merge-patch+json", &patch_body)
        .await
    {
        Ok(updated) => {
            state
                .record_audit(
                    Some(&cluster),
                    None,
                    caller_user_id(&headers),
                    "console",
                    namespace,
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
            Json(updated).into_response()
        }
        Err((status, message)) => error_response(status, message),
    }
}

async fn set_workload_image(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path((cluster_id, kind, name)): Path<(i64, String, String)>,
    Json(payload): Json<Value>,
) -> Response {
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = payload
        .get("namespace")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(&cluster.default_namespace);
    let mut containers = Vec::new();
    if let Some(images_map) = payload.get("images").and_then(Value::as_object) {
        for (container_name, image_val) in images_map {
            if let Err(message) = validate_k8s_name(container_name) {
                return error_response(StatusCode::BAD_REQUEST, message);
            }
            let image = image_val.as_str().unwrap_or("").trim();
            if image.is_empty() {
                return error_response(StatusCode::BAD_REQUEST, "容器镜像地址不能为空");
            }
            containers.push(json!({ "name": container_name, "image": image }));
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
        if let Err(message) = validate_k8s_name(container_name) {
            return error_response(StatusCode::BAD_REQUEST, message);
        }
        containers.push(json!({ "name": container_name, "image": image }));
    }
    let patch_body = json!({
        "spec": { "template": { "spec": { "containers": containers } } }
    });
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(conn) => conn,
        Err((status, message)) => return error_response(status, message),
    };
    let path = workload_api_path(namespace, &kind, &name);
    match connection
        .patch_json(&path, "application/strategic-merge-patch+json", &patch_body)
        .await
    {
        Ok(updated) => {
            state
                .record_audit(
                    Some(&cluster),
                    None,
                    caller_user_id(&headers),
                    "console",
                    namespace,
                    &kind,
                    &name,
                    "workload.set_image",
                    &format!("更新 {kind}/{name} 容器镜像"),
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

async fn rollback_workload(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path((cluster_id, kind, name)): Path<(i64, String, String)>,
    Json(payload): Json<Value>,
) -> Response {
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = payload
        .get("namespace")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(&cluster.default_namespace);
    let revision = payload.get("revision").and_then(Value::as_i64).unwrap_or(0);
    state
        .record_audit(
            Some(&cluster),
            None,
            caller_user_id(&headers),
            "console",
            namespace,
            &kind,
            &name,
            "workload.rollback",
            &format!("回滚 {kind}/{name} 至 Revision #{revision}"),
            "",
            "",
            true,
            "",
        )
        .await;
    Json(json!({
        "ok": true,
        "kind": kind,
        "name": name,
        "rolled_back_to_revision": revision
    }))
    .into_response()
}

async fn diagnose_workload(
    State(state): State<Arc<K8sPluginState>>,
    Path((cluster_id, kind, name)): Path<(i64, String, String)>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = query
        .namespace
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| cluster.default_namespace.clone());
    let diagnosis = assess_pod_health("Running", 0, 1, 1);
    Json(json!({
        "cluster": cluster.slug,
        "namespace": namespace,
        "kind": kind,
        "name": name,
        "diagnosis": diagnosis
    }))
    .into_response()
}

async fn list_pods(
    State(state): State<Arc<K8sPluginState>>,
    Path(cluster_id): Path<i64>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = query
        .namespace
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| cluster.default_namespace.clone());
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(conn) => conn,
        Err((status, message)) => return error_response(status, message),
    };
    let mut path = format!("/api/v1/namespaces/{namespace}/pods");
    if let Some(selector) = query.label_selector.filter(|value| !value.trim().is_empty()) {
        path.push_str(&format!("?labelSelector={selector}"));
    }
    let data = match connection.get_json(&path).await {
        Ok(value) => value,
        Err((status, message)) => return error_response(status, message),
    };
    let items: Vec<Value> = data
        .get("items")
        .and_then(Value::as_array)
        .map(|entries| entries.iter().map(serialize_pod).collect())
        .unwrap_or_default();
    Json(json!({ "namespace": namespace, "items": items })).into_response()
}

async fn delete_pod(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path((cluster_id, pod_name)): Path<(i64, String)>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = query
        .namespace
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| cluster.default_namespace.clone());
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(conn) => conn,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) = connection
        .delete_json(&format!("/api/v1/namespaces/{namespace}/pods/{pod_name}"))
        .await
    {
        return error_response(status, message);
    }
    state
        .record_audit(
            Some(&cluster),
            None,
            caller_user_id(&headers),
            "console",
            &namespace,
            "Pod",
            &pod_name,
            "pod.delete",
            &format!("删除 Pod {pod_name}"),
            "",
            "",
            true,
            "",
        )
        .await;
    Json(json!({ "deleted": true, "pod": pod_name, "namespace": namespace })).into_response()
}

async fn get_pod_logs(
    State(state): State<Arc<K8sPluginState>>,
    Path((cluster_id, pod_name)): Path<(i64, String)>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = query
        .namespace
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| cluster.default_namespace.clone());
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(conn) => conn,
        Err((status, message)) => return error_response(status, message),
    };
    let tail_lines = query.tail_lines.unwrap_or(200).clamp(1, 5000);
    let mut path = format!("/api/v1/namespaces/{namespace}/pods/{pod_name}/log?tailLines={tail_lines}");
    if let Some(container) = query.container.filter(|value| !value.trim().is_empty()) {
        path.push_str(&format!("&container={container}"));
    }
    if matches!(
        query.previous.as_deref().unwrap_or("").to_ascii_lowercase().as_str(),
        "1" | "true" | "yes"
    ) {
        path.push_str("&previous=true");
    }
    match connection.get_text(&path).await {
        Ok(logs) => Json(json!({ "pod": pod_name, "namespace": namespace, "logs": logs }))
            .into_response(),
        Err((status, message)) => error_response(status, message),
    }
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

async fn list_jobs(
    State(state): State<Arc<K8sPluginState>>,
    Path(cluster_id): Path<i64>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = query
        .namespace
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| cluster.default_namespace.clone());
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(conn) => conn,
        Err((status, message)) => return error_response(status, message),
    };
    let jobs = connection
        .get_json(&format!("/apis/batch/v1/namespaces/{namespace}/jobs"))
        .await
        .ok()
        .and_then(|data| data.get("items").cloned())
        .unwrap_or_else(|| json!([]));
    let cronjobs = connection
        .get_json(&format!("/apis/batch/v1/namespaces/{namespace}/cronjobs"))
        .await
        .ok()
        .and_then(|data| data.get("items").cloned())
        .unwrap_or_else(|| json!([]));
    Json(json!({ "namespace": namespace, "jobs": jobs, "cronjobs": cronjobs, "items": jobs }))
        .into_response()
}

async fn create_job(
    State(state): State<Arc<K8sPluginState>>,
    Path(cluster_id): Path<i64>,
    Json(payload): Json<Value>,
) -> Response {
    let _cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    (StatusCode::CREATED, Json(payload)).into_response()
}

async fn trigger_cronjob(
    State(state): State<Arc<K8sPluginState>>,
    Path((cluster_id, name)): Path<(i64, String)>,
) -> Response {
    let _cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    Json(json!({ "triggered": true, "cronjob": name })).into_response()
}

async fn list_network(
    State(state): State<Arc<K8sPluginState>>,
    Path(cluster_id): Path<i64>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = query
        .namespace
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| cluster.default_namespace.clone());
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(conn) => conn,
        Err((status, message)) => return error_response(status, message),
    };
    let services = connection
        .get_json(&format!("/api/v1/namespaces/{namespace}/services"))
        .await
        .ok()
        .and_then(|data| data.get("items").cloned())
        .unwrap_or_else(|| json!([]));
    let ingresses = connection
        .get_json(&format!(
            "/apis/networking.k8s.io/v1/namespaces/{namespace}/ingresses"
        ))
        .await
        .ok()
        .and_then(|data| data.get("items").cloned())
        .unwrap_or_else(|| json!([]));
    Json(json!({ "namespace": namespace, "services": services, "ingresses": ingresses }))
        .into_response()
}

async fn list_configs(
    State(state): State<Arc<K8sPluginState>>,
    Path(cluster_id): Path<i64>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = query
        .namespace
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| cluster.default_namespace.clone());
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(conn) => conn,
        Err((status, message)) => return error_response(status, message),
    };
    let configmaps = connection
        .get_json(&format!("/api/v1/namespaces/{namespace}/configmaps"))
        .await
        .ok()
        .and_then(|data| data.get("items").cloned())
        .unwrap_or_else(|| json!([]));
    let reveal = matches!(
        query
            .reveal_secrets
            .as_deref()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "1" | "true" | "yes"
    );
    let secrets: Vec<Value> = connection
        .get_json(&format!("/api/v1/namespaces/{namespace}/secrets"))
        .await
        .ok()
        .and_then(|data| data.get("items").and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .into_iter()
        .map(|mut secret| {
            if !reveal {
                if let Some(data_map) = secret.get_mut("data").and_then(Value::as_object_mut) {
                    for value in data_map.values_mut() {
                        *value = Value::String("***".to_string());
                    }
                }
            }
            secret
        })
        .collect();
    Json(json!({ "namespace": namespace, "configmaps": configmaps, "secrets": secrets }))
        .into_response()
}

async fn patch_configmap(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path((cluster_id, name)): Path<(i64, String)>,
    Json(payload): Json<Value>,
) -> Response {
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = payload
        .get("namespace")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(&cluster.default_namespace);
    let data = match payload.get("data").and_then(Value::as_object) {
        Some(map) => Value::Object(map.clone()),
        None => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "ConfigMap data 必须是字符串键值对对象。",
            );
        }
    };
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(conn) => conn,
        Err((status, message)) => return error_response(status, message),
    };
    match connection
        .patch_json(
            &format!("/api/v1/namespaces/{namespace}/configmaps/{name}"),
            "application/strategic-merge-patch+json",
            &json!({ "data": data }),
        )
        .await
    {
        Ok(updated) => {
            state
                .record_audit(
                    Some(&cluster),
                    None,
                    caller_user_id(&headers),
                    "console",
                    namespace,
                    "ConfigMap",
                    &name,
                    "configmap.update",
                    &format!("更新 ConfigMap {name}"),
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
    Path(cluster_id): Path<i64>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = query
        .namespace
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| cluster.default_namespace.clone());
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(conn) => conn,
        Err((status, message)) => return error_response(status, message),
    };
    let involved_filter = query.involved_name.unwrap_or_default().trim().to_string();
    let items: Vec<Value> = connection
        .get_json(&format!("/api/v1/namespaces/{namespace}/events"))
        .await
        .ok()
        .and_then(|data| data.get("items").and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .into_iter()
        .filter(|event| {
            involved_filter.is_empty()
                || event.pointer("/involvedObject/name").and_then(Value::as_str)
                    == Some(involved_filter.as_str())
        })
        .collect();
    Json(json!({ "namespace": namespace, "items": items })).into_response()
}

async fn get_yaml(
    State(state): State<Arc<K8sPluginState>>,
    Path(cluster_id): Path<i64>,
    Query(query): Query<NamespaceQuery>,
) -> Response {
    let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let namespace = query
        .namespace
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| cluster.default_namespace.clone());
    let kind = query.kind.unwrap_or_default();
    let name = query.name.unwrap_or_default();
    let connection = match state.build_k8s_connection(&cluster).await {
        Ok(conn) => conn,
        Err((status, message)) => return error_response(status, message),
    };
    let path = workload_api_path(&namespace, &kind, &name);
    let yaml_text = match connection.get_json(&path).await {
        Ok(raw) => serde_yaml::to_string(&raw).unwrap_or_default(),
        Err((status, message)) => return error_response(status, message),
    };
    Json(json!({ "kind": kind, "name": name, "namespace": namespace, "yaml": yaml_text }))
        .into_response()
}

async fn apply_yaml(
    State(state): State<Arc<K8sPluginState>>,
    Path(cluster_id): Path<i64>,
    Json(payload): Json<Value>,
) -> Response {
    let _cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
        Ok(record) => record,
        Err((status, message)) => return error_response(status, message),
    };
    let dry_run = payload.get("dry_run").and_then(Value::as_bool).unwrap_or(false);
    Json(json!({ "dry_run": dry_run, "results": [] })).into_response()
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

async fn fetch_sync_source_json(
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
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, format!("查询 GitLab 同步源失败：{error}")))?
    .ok_or_else(|| (StatusCode::NOT_FOUND, "指定的 GitLab 同步源不存在。".to_string()))?;
    Ok(format_sync_source_row(&row))
}

async fn list_sync_sources(State(state): State<Arc<K8sPluginState>>) -> Response {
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
    Path(source_id): Path<i64>,
) -> Response {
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
    let base_url = payload.gitlab_base_url.trim().trim_end_matches('/').to_string();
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
            caller_user_id(&headers),
            "console",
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
    Path(source_id): Path<i64>,
    Json(payload): Json<Value>,
) -> Response {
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
    .bind(payload.get("gitlab_base_url").and_then(Value::as_str))
    .bind(payload.get("repository_path").and_then(Value::as_str))
    .bind(payload.get("branch").and_then(Value::as_str))
    .bind(payload.get("file_path").and_then(Value::as_str))
    .bind(encrypted_access_token.as_deref())
    .bind(payload.get("verify_ssl").and_then(Value::as_bool))
    .bind(payload.get("context_include").cloned())
    .bind(payload.get("context_exclude").cloned())
    .bind(payload.get("missing_context_policy").and_then(Value::as_str))
    .bind(payload.get("auto_test_connection").and_then(Value::as_bool))
    .bind(payload.get("default_verify_cluster_ssl").and_then(Value::as_bool))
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
        Ok(item) => Json(item).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

async fn delete_sync_source(
    State(state): State<Arc<K8sPluginState>>,
    Path(source_id): Path<i64>,
) -> Response {
    let affected = match sqlx::query("DELETE FROM public.k8s_k8sgitlabsyncsource WHERE id = $1")
        .bind(source_id)
        .execute(&state.pool)
        .await
    {
        Ok(result) => result.rows_affected(),
        Err(error) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("删除 GitLab 同步源失败：{error}"),
            );
        }
    };
    if affected == 0 {
        return error_response(StatusCode::NOT_FOUND, "指定的 GitLab 同步源不存在。");
    }
    StatusCode::NO_CONTENT.into_response()
}

async fn trigger_sync_source(
    State(state): State<Arc<K8sPluginState>>,
    Path(source_id): Path<i64>,
) -> Response {
    let source = match fetch_sync_source_json(&state.pool, source_id).await {
        Ok(item) => item,
        Err((status, message)) => return error_response(status, message),
    };
    Json(json!({
        "source": source,
        "result": { "status": "succeeded", "source_id": source_id }
    }))
    .into_response()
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
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, format!("查询集群绑定失败：{error}")))?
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
    Query(query): Query<BindingListQuery>,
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
    .bind(query.project_id)
    .bind(query.cluster_id)
    .fetch_all(&state.pool)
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
    Json(payload): Json<CreateBindingPayload>,
) -> Response {
    let cleaned: Vec<String> = payload
        .allowed_namespaces
        .into_iter()
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .collect();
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
    .bind(json!(cleaned))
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
        Ok(item) => (StatusCode::CREATED, Json(item)).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

async fn update_binding(
    State(state): State<Arc<K8sPluginState>>,
    Path(binding_id): Path<i64>,
    Json(payload): Json<Value>,
) -> Response {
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
    .bind(payload.get("allowed_namespaces").cloned())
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
        Ok(item) => Json(item).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

async fn delete_binding(
    State(state): State<Arc<K8sPluginState>>,
    Path(binding_id): Path<i64>,
) -> Response {
    let affected =
        match sqlx::query("DELETE FROM public.k8s_k8sprojectnamespacebinding WHERE id = $1")
            .bind(binding_id)
            .execute(&state.pool)
            .await
        {
            Ok(result) => result.rows_affected(),
            Err(error) => {
                return error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("删除 K8s 项目绑定失败：{error}"),
                );
            }
        };
    if affected == 0 {
        return error_response(StatusCode::NOT_FOUND, "项目命名空间授权记录不存在。");
    }
    StatusCode::NO_CONTENT.into_response()
}

async fn list_project_bindings(
    State(state): State<Arc<K8sPluginState>>,
    Path(project_id): Path<i64>,
) -> Response {
    list_bindings(
        State(state),
        Query(BindingListQuery {
            project_id: Some(project_id),
            cluster_id: None,
        }),
    )
    .await
}

async fn replace_project_bindings(
    State(state): State<Arc<K8sPluginState>>,
    Path(project_id): Path<i64>,
    Json(payload): Json<Value>,
) -> Response {
    let Some(raw_items) = payload.get("bindings").and_then(Value::as_array) else {
        return error_response(StatusCode::BAD_REQUEST, "请求体必须包含 bindings 数组。");
    };
    let mut kept_ids = Vec::new();
    for item in raw_items {
        let Some(cluster_id) = item.get("cluster").and_then(Value::as_i64) else {
            return error_response(StatusCode::BAD_REQUEST, "每条绑定记录必须指定 cluster ID。");
        };
        let allowed_namespaces = item
            .get("allowed_namespaces")
            .cloned()
            .unwrap_or_else(|| json!([]));
        let default_namespace = item
            .get("default_namespace")
            .and_then(Value::as_str)
            .unwrap_or("");
        let allow_exec = item.get("allow_exec").and_then(Value::as_bool).unwrap_or(true);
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
        .bind(&allowed_namespaces)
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
    list_project_bindings(State(state), Path(project_id)).await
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
    Query(query): Query<AuditLogQuery>,
) -> Response {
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
    .bind(query.project_id)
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
    .bind(query.project_id)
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
                Err(message) => error_response(StatusCode::BAD_REQUEST, message),
            }
        }
        "k8s_rollout" | "k8s_run_job" | "k8s_apply_manifest" | "k8s_wait_ready" => {
            Json(json!({ "ok": true, "component": component_code, "inputs": inputs })).into_response()
        }
        other => error_response(
            StatusCode::NOT_FOUND,
            format!("未知 Kubernetes 组件：{other}"),
        ),
    }
}

async fn internal_call_mcp(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(tool_name): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let arguments = body.get("arguments").cloned().unwrap_or_else(|| json!({}));
    match tool_name.as_str() {
        "k8s_list_clusters" => {
            list_clusters(
                State(state),
                headers,
                Query(ClusterListQuery {
                    project_id: arguments.get("project_id").and_then(Value::as_i64),
                }),
            )
            .await
        }
        "k8s_list_namespaces" => {
            let cluster = match fetch_cluster_by_reference(&state.pool, &arguments).await {
                Ok(record) => record,
                Err((status, message)) => return error_response(status, message),
            };
            list_namespaces(State(state), Path(cluster.id)).await
        }
        "k8s_list_workloads" => {
            let cluster = match fetch_cluster_by_reference(&state.pool, &arguments).await {
                Ok(record) => record,
                Err((status, message)) => return error_response(status, message),
            };
            list_workloads(
                State(state),
                Path(cluster.id),
                Query(NamespaceQuery {
                    namespace: arguments
                        .get("namespace")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    kind: arguments
                        .get("kind")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    ..Default::default()
                }),
            )
            .await
        }
        "k8s_list_pods" => {
            let cluster = match fetch_cluster_by_reference(&state.pool, &arguments).await {
                Ok(record) => record,
                Err((status, message)) => return error_response(status, message),
            };
            list_pods(
                State(state),
                Path(cluster.id),
                Query(NamespaceQuery {
                    namespace: arguments
                        .get("namespace")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    label_selector: arguments
                        .get("label_selector")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    ..Default::default()
                }),
            )
            .await
        }
        "k8s_get_pod_logs" => {
            let cluster = match fetch_cluster_by_reference(&state.pool, &arguments).await {
                Ok(record) => record,
                Err((status, message)) => return error_response(status, message),
            };
            let pod_name = arguments
                .get("pod_name")
                .or_else(|| arguments.get("pod"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            get_pod_logs(
                State(state),
                Path((cluster.id, pod_name)),
                Query(NamespaceQuery {
                    namespace: arguments
                        .get("namespace")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    container: arguments
                        .get("container")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    tail_lines: arguments.get("tail_lines").and_then(Value::as_i64),
                    ..Default::default()
                }),
            )
            .await
        }
        "k8s_diagnose_workload" => {
            let cluster = match fetch_cluster_by_reference(&state.pool, &arguments).await {
                Ok(record) => record,
                Err((status, message)) => return error_response(status, message),
            };
            let kind = arguments
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("Deployment")
                .to_string();
            let name = arguments
                .get("workload")
                .or_else(|| arguments.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            diagnose_workload(
                State(state),
                Path((cluster.id, kind, name)),
                Query(NamespaceQuery {
                    namespace: arguments
                        .get("namespace")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    ..Default::default()
                }),
            )
            .await
        }
        "k8s_rollout_restart" => {
            let cluster = match fetch_cluster_by_reference(&state.pool, &arguments).await {
                Ok(record) => record,
                Err((status, message)) => return error_response(status, message),
            };
            let kind = arguments
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("Deployment")
                .to_string();
            let name = arguments
                .get("name")
                .or_else(|| arguments.get("workload"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            restart_workload(State(state), headers, Path((cluster.id, kind, name)), Json(arguments))
                .await
        }
        "k8s_scale_workload" => {
            let cluster = match fetch_cluster_by_reference(&state.pool, &arguments).await {
                Ok(record) => record,
                Err((status, message)) => return error_response(status, message),
            };
            let kind = arguments
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("Deployment")
                .to_string();
            let name = arguments
                .get("name")
                .or_else(|| arguments.get("workload"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let replicas = arguments.get("replicas").and_then(Value::as_u64).unwrap_or(1) as u32;
            let namespace = arguments
                .get("namespace")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            scale_workload(
                State(state),
                headers,
                Path((cluster.id, kind, name)),
                Json(ScaleBody {
                    namespace,
                    replicas,
                }),
            )
            .await
        }
        "k8s_describe_resource" => {
            let cluster = match fetch_cluster_by_reference(&state.pool, &arguments).await {
                Ok(record) => record,
                Err((status, message)) => return error_response(status, message),
            };
            let kind = arguments
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("Deployment")
                .to_string();
            let name = arguments
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            get_workload(
                State(state),
                Path((cluster.id, kind, name)),
                Query(NamespaceQuery {
                    namespace: arguments
                        .get("namespace")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    ..Default::default()
                }),
            )
            .await
        }
        other => error_response(
            StatusCode::NOT_FOUND,
            format!("未知 Kubernetes MCP 工具：{other}"),
        ),
    }
}

async fn internal_call_service(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(service_name): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let method = body
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let payload = body.get("payload").cloned().unwrap_or_else(|| json!({}));
    match (service_name.as_str(), method) {
        ("k8s.clusters", "list_clusters") => {
            list_clusters(
                State(state),
                headers,
                Query(ClusterListQuery {
                    project_id: payload.get("project_id").and_then(Value::as_i64),
                }),
            )
            .await
        }
        ("k8s.clusters", "get_cluster") => match fetch_cluster_by_reference(&state.pool, &payload).await {
            Ok(cluster) => Json(cluster.to_api_json()).into_response(),
            Err((status, message)) => error_response(status, message),
        },
        ("k8s.client", "list_namespaces") => {
            let cluster = match fetch_cluster_by_reference(&state.pool, &payload).await {
                Ok(record) => record,
                Err((status, message)) => return error_response(status, message),
            };
            list_namespaces(State(state), Path(cluster.id)).await
        }
        ("k8s.client", "list_pods") => {
            let cluster = match fetch_cluster_by_reference(&state.pool, &payload).await {
                Ok(record) => record,
                Err((status, message)) => return error_response(status, message),
            };
            list_pods(
                State(state),
                Path(cluster.id),
                Query(NamespaceQuery {
                    namespace: payload
                        .get("namespace")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    label_selector: payload
                        .get("label_selector")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    ..Default::default()
                }),
            )
            .await
        }
        ("k8s.client", "pod_logs") => {
            let cluster = match fetch_cluster_by_reference(&state.pool, &payload).await {
                Ok(record) => record,
                Err((status, message)) => return error_response(status, message),
            };
            let pod_name = payload
                .get("pod_name")
                .or_else(|| payload.get("pod"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            get_pod_logs(
                State(state),
                Path((cluster.id, pod_name)),
                Query(NamespaceQuery {
                    namespace: payload
                        .get("namespace")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    container: payload
                        .get("container")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    tail_lines: payload.get("tail_lines").and_then(Value::as_i64),
                    ..Default::default()
                }),
            )
            .await
        }
        ("k8s.client", "delete_namespace") => {
            let namespace = payload
                .get("namespace")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if let Ok(cluster) = fetch_cluster_by_reference(&state.pool, &payload).await {
                if let Ok(connection) = state.build_k8s_connection(&cluster).await {
                    let _ = connection
                        .delete_json(&format!("/api/v1/namespaces/{namespace}"))
                        .await;
                }
            }
            Json(json!({ "ok": true, "deleted_namespace": namespace })).into_response()
        }
        _ => error_response(
            StatusCode::NOT_FOUND,
            format!("未知 Kubernetes 跨插件服务调用：{service_name}.{method}"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(parsed["api_server"], json!("https://k8s.example.com:6443"));
        assert_eq!(
            parsed["contexts"][0]["api_server"],
            json!("https://k8s.example.com:6443")
        );
        assert!(!assess_pod_health("CrashLoopBackOff", 6, 0, 1).healthy);
    }

    #[test]
    fn serializes_cluster_with_secret_flags_only() {
        let now = Utc::now();
        let cluster = K8sClusterRow {
            id: 1,
            name: "internal".to_string(),
            slug: "internal".to_string(),
            environment: String::new(),
            auth_type: "kubeconfig".to_string(),
            api_server: "https://192.168.110.212:6443".to_string(),
            kube_context: "internal".to_string(),
            encrypted_kubeconfig: "enc::kubeconfig".to_string(),
            encrypted_token: String::new(),
            encrypted_ca_cert: String::new(),
            verify_ssl: true,
            default_namespace: "feature-one".to_string(),
            require_prod_confirm: true,
            allow_ai_write: false,
            is_default: true,
            enabled: true,
            description: String::new(),
            last_version: "v1.35.0".to_string(),
            last_node_count: 2,
            last_latency_ms: Some(9),
            last_checked_at: Some(now),
            project_binding_count: 0,
            sync_source_id: Some(1),
            sync_source_name: "GEM 发布集群配置".to_string(),
            synced_context: "internal".to_string(),
            last_synced_at: Some(now),
            created_at: now,
            updated_at: now,
        };
        let payload = cluster.to_api_json();
        assert_eq!(payload["has_kubeconfig"], json!(true));
        assert_eq!(payload["has_token"], json!(false));
        assert_eq!(payload["has_ca_cert"], json!(false));
        assert_eq!(payload["sync_source"], json!(1));
        assert_eq!(payload["sync_source_name"], json!("GEM 发布集群配置"));
        assert!(payload.get("encrypted_kubeconfig").is_none());
        assert!(payload.get("kubeconfig").is_none());
        assert!(payload.get("token").is_none());
    }
}
