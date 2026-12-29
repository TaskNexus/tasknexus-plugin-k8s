use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::Utc;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::auth::assert_deletable_namespace;
use crate::kubeconfig::{ResolvedK8sEndpoint, build_reqwest_client};
use crate::{K8sClusterRow, K8sPluginState, fetch_enabled_clusters};

const SENSITIVE_METADATA_FIELDS: [&str; 5] = [
    "managedFields",
    "resourceVersion",
    "uid",
    "generation",
    "selfLink",
];

pub struct K8sConnection {
    pub client: reqwest::Client,
    pub endpoint: ResolvedK8sEndpoint,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedResourceRoute {
    pub collection_path: String,
    pub item_path: String,
    pub namespaced: bool,
    pub strategic_merge: bool,
    pub canonical_kind: String,
}

#[derive(Debug, Clone, Default)]
pub struct RunJobOptions {
    pub job_prefix: String,
    pub manifest_yaml: String,
    pub source_deployment_name: String,
    pub source_container: String,
    pub image: String,
    pub command: Option<Vec<String>>,
    pub args: Option<Vec<String>>,
    pub run_mode: String,
    pub watch_hash: String,
    pub state_annotation: String,
    pub backoff_limit: i64,
    pub ttl_seconds_after_finished: i64,
    pub wait_timeout: u64,
}

const RFC3986_UNRESERVED_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

pub fn encode_query_component(raw: &str) -> String {
    utf8_percent_encode(raw, RFC3986_UNRESERVED_ENCODE_SET).to_string()
}

pub fn encode_path_segment(raw: &str) -> String {
    utf8_percent_encode(raw, RFC3986_UNRESERVED_ENCODE_SET).to_string()
}

fn translate_k8s_error(
    status: reqwest::StatusCode,
    body_text: &str,
    action_label: &str,
) -> (StatusCode, String) {
    let detail = serde_json::from_str::<Value>(body_text)
        .ok()
        .and_then(|parsed| {
            parsed
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .filter(|text| !text.trim().is_empty())
        .unwrap_or_else(|| {
            let trimmed = body_text.trim();
            if trimmed.is_empty() {
                status.canonical_reason().unwrap_or("未知错误").to_string()
            } else {
                trimmed.chars().take(300).collect()
            }
        });

    let mapped_status = match status.as_u16() {
        400 => StatusCode::BAD_REQUEST,
        401 => StatusCode::UNAUTHORIZED,
        403 => StatusCode::FORBIDDEN,
        404 => StatusCode::NOT_FOUND,
        409 => StatusCode::CONFLICT,
        422 => StatusCode::UNPROCESSABLE_ENTITY,
        code if (400..600).contains(&code) => {
            StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_GATEWAY)
        }
        _ => StatusCode::BAD_GATEWAY,
    };

    let message = match mapped_status {
        StatusCode::UNAUTHORIZED => {
            format!("{action_label}失败：集群认证失败，请检查凭据或令牌是否过期（{detail}）。")
        }
        StatusCode::FORBIDDEN => {
            format!("{action_label}失败：目标集群 RBAC 权限不足（{detail}）。")
        }
        StatusCode::NOT_FOUND => {
            format!("{action_label}失败：目标资源不存在（{detail}）。")
        }
        StatusCode::CONFLICT => {
            format!("{action_label}失败：资源版本冲突（{detail}）。")
        }
        _ => format!("{action_label}失败：{detail}"),
    };
    (mapped_status, message)
}

impl K8sConnection {
    pub fn from_endpoint(endpoint: ResolvedK8sEndpoint) -> Result<Self, (StatusCode, String)> {
        let client = build_reqwest_client(&endpoint, Some(Duration::from_secs(20)))?;
        Ok(Self { client, endpoint })
    }

    pub fn build_streaming_client(&self) -> Result<reqwest::Client, (StatusCode, String)> {
        build_reqwest_client(&self.endpoint, None)
    }

    pub fn apply_auth(&self, mut request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if let Some(token) = &self.endpoint.bearer_token {
            request = request.bearer_auth(token);
        } else if let Some((username, password)) = &self.endpoint.basic_auth {
            request = request.basic_auth(username, Some(password));
        }
        request
    }

    pub async fn get_json(&self, path: &str) -> Result<Value, (StatusCode, String)> {
        self.get_json_labeled(path, "请求 Kubernetes 资源").await
    }

    pub async fn get_json_labeled(
        &self,
        path: &str,
        action_label: &str,
    ) -> Result<Value, (StatusCode, String)> {
        let url = format!("{}{path}", self.endpoint.api_server);
        let response = self
            .apply_auth(self.client.get(&url))
            .send()
            .await
            .map_err(|error| {
                (
                    StatusCode::BAD_GATEWAY,
                    format!("{action_label}失败：无法连接集群 API Server（{error}）。"),
                )
            })?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            return Err(translate_k8s_error(status, &text, action_label));
        }
        response.json::<Value>().await.map_err(|error| {
            (
                StatusCode::BAD_GATEWAY,
                format!("{action_label}失败：解析 Kubernetes 响应失败（{error}）。"),
            )
        })
    }

    pub async fn get_text_labeled(
        &self,
        path: &str,
        action_label: &str,
    ) -> Result<String, (StatusCode, String)> {
        let url = format!("{}{path}", self.endpoint.api_server);
        let response = self
            .apply_auth(self.client.get(&url))
            .send()
            .await
            .map_err(|error| {
                (
                    StatusCode::BAD_GATEWAY,
                    format!("{action_label}失败：无法连接集群 API Server（{error}）。"),
                )
            })?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            return Err(translate_k8s_error(status, &text, action_label));
        }
        response.text().await.map_err(|error| {
            (
                StatusCode::BAD_GATEWAY,
                format!("{action_label}失败：读取 Kubernetes 文本响应失败（{error}）。"),
            )
        })
    }

    pub async fn open_pod_log_stream(
        &self,
        namespace: &str,
        pod_name: &str,
        container: &str,
        tail_lines: i64,
        previous: bool,
        timestamps: bool,
        follow: bool,
    ) -> Result<reqwest::Response, (StatusCode, String)> {
        let streaming_client = self.build_streaming_client()?;
        let clamped_tail = tail_lines.clamp(1, 5000);
        let follow_effective = follow && !previous;
        let mut path = format!(
            "/api/v1/namespaces/{}/pods/{}/log?tailLines={clamped_tail}&timestamps={timestamps}&previous={previous}&follow={follow_effective}",
            encode_path_segment(namespace),
            encode_path_segment(pod_name),
        );
        if !container.trim().is_empty() {
            path.push_str(&format!(
                "&container={}",
                encode_query_component(container.trim())
            ));
        }
        let url = format!("{}{path}", self.endpoint.api_server);
        let response = self
            .apply_auth(streaming_client.get(&url))
            .send()
            .await
            .map_err(|error| {
                (
                    StatusCode::BAD_GATEWAY,
                    format!("订阅 Pod {pod_name} 实时日志失败：无法连接 API Server（{error}）。"),
                )
            })?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            return Err(translate_k8s_error(
                status,
                &text,
                &format!("订阅 Pod {pod_name} 实时日志"),
            ));
        }
        Ok(response)
    }

    pub async fn post_json_labeled(
        &self,
        path: &str,
        body: &Value,
        action_label: &str,
    ) -> Result<Value, (StatusCode, String)> {
        let url = format!("{}{path}", self.endpoint.api_server);
        let response = self
            .apply_auth(self.client.post(&url).json(body))
            .send()
            .await
            .map_err(|error| {
                (
                    StatusCode::BAD_GATEWAY,
                    format!("{action_label}失败：提交 Kubernetes 资源失败（{error}）。"),
                )
            })?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            return Err(translate_k8s_error(status, &text, action_label));
        }
        response.json::<Value>().await.map_err(|error| {
            (
                StatusCode::BAD_GATEWAY,
                format!("{action_label}失败：解析响应失败（{error}）。"),
            )
        })
    }

    pub async fn patch_json_labeled(
        &self,
        path: &str,
        content_type: &str,
        patch_body: &Value,
        action_label: &str,
    ) -> Result<Value, (StatusCode, String)> {
        let url = format!("{}{path}", self.endpoint.api_server);
        let response = self
            .apply_auth(
                self.client
                    .patch(&url)
                    .header("Content-Type", content_type)
                    .json(patch_body),
            )
            .send()
            .await
            .map_err(|error| {
                (
                    StatusCode::BAD_GATEWAY,
                    format!("{action_label}失败：提交 Kubernetes 补丁失败（{error}）。"),
                )
            })?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            return Err(translate_k8s_error(status, &text, action_label));
        }
        response.json::<Value>().await.map_err(|error| {
            (
                StatusCode::BAD_GATEWAY,
                format!("{action_label}失败：解析补丁响应失败（{error}）。"),
            )
        })
    }

    pub async fn delete_json_labeled(
        &self,
        path: &str,
        body: Option<&Value>,
        action_label: &str,
    ) -> Result<Value, (StatusCode, String)> {
        let url = format!("{}{path}", self.endpoint.api_server);
        let mut request = self.apply_auth(self.client.delete(&url));
        if let Some(payload) = body {
            request = request.json(payload);
        }
        let response = request.send().await.map_err(|error| {
            (
                StatusCode::BAD_GATEWAY,
                format!("{action_label}失败：删除 Kubernetes 资源失败（{error}）。"),
            )
        })?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            return Err(translate_k8s_error(status, &text, action_label));
        }
        Ok(response
            .json::<Value>()
            .await
            .unwrap_or_else(|_| json!({ "deleted": true })))
    }
}

pub fn sanitize_k8s_object(raw_object: &Value) -> Value {
    let mut cleaned = raw_object.clone();
    if let Some(root) = cleaned.as_object_mut() {
        root.remove("status");
        if let Some(metadata) = root.get_mut("metadata").and_then(Value::as_object_mut) {
            for field_name in SENSITIVE_METADATA_FIELDS {
                metadata.remove(field_name);
            }
        }
    }
    cleaned
}

pub fn resolve_builtin_resource_route(
    api_version: Option<&str>,
    kind: &str,
    namespace: &str,
    name: &str,
) -> Option<ResolvedResourceRoute> {
    let normalized_kind = kind.trim().to_ascii_lowercase();
    let trimmed_api_version = api_version.map(str::trim).unwrap_or("");
    let encoded_namespace = encode_path_segment(namespace);
    let encoded_name = encode_path_segment(name);

    let (default_base, plural, namespaced, strategic_merge, canonical_kind) =
        match normalized_kind.as_str() {
            "pod" | "pods" | "po" => ("/api/v1", "pods", true, true, "Pod"),
            "service" | "services" | "svc" => ("/api/v1", "services", true, true, "Service"),
            "configmap" | "configmaps" | "cm" => ("/api/v1", "configmaps", true, true, "ConfigMap"),
            "secret" | "secrets" => ("/api/v1", "secrets", true, true, "Secret"),
            "serviceaccount" | "serviceaccounts" | "sa" => {
                ("/api/v1", "serviceaccounts", true, true, "ServiceAccount")
            }
            "persistentvolumeclaim" | "persistentvolumeclaims" | "pvc" => (
                "/api/v1",
                "persistentvolumeclaims",
                true,
                true,
                "PersistentVolumeClaim",
            ),
            "endpoints" | "ep" => ("/api/v1", "endpoints", true, true, "Endpoints"),
            "event" | "events" | "ev" => ("/api/v1", "events", true, true, "Event"),
            "resourcequota" | "resourcequotas" => {
                ("/api/v1", "resourcequotas", true, true, "ResourceQuota")
            }
            "limitrange" | "limitranges" => ("/api/v1", "limitranges", true, true, "LimitRange"),
            "replicationcontroller" | "replicationcontrollers" | "rc" => (
                "/api/v1",
                "replicationcontrollers",
                true,
                true,
                "ReplicationController",
            ),
            "namespace" | "namespaces" | "ns" => {
                ("/api/v1", "namespaces", false, true, "Namespace")
            }
            "node" | "nodes" | "no" => ("/api/v1", "nodes", false, true, "Node"),
            "persistentvolume" | "persistentvolumes" | "pv" => {
                ("/api/v1", "persistentvolumes", false, true, "PersistentVolume")
            }
            "deployment" | "deployments" | "deploy" => {
                ("/apis/apps/v1", "deployments", true, true, "Deployment")
            }
            "statefulset" | "statefulsets" | "sts" => {
                ("/apis/apps/v1", "statefulsets", true, true, "StatefulSet")
            }
            "daemonset" | "daemonsets" | "ds" => {
                ("/apis/apps/v1", "daemonsets", true, true, "DaemonSet")
            }
            "replicaset" | "replicasets" | "rs" => {
                ("/apis/apps/v1", "replicasets", true, true, "ReplicaSet")
            }
            "controllerrevision" | "controllerrevisions" => (
                "/apis/apps/v1",
                "controllerrevisions",
                true,
                true,
                "ControllerRevision",
            ),
            "job" | "jobs" => ("/apis/batch/v1", "jobs", true, true, "Job"),
            "cronjob" | "cronjobs" | "cj" => {
                ("/apis/batch/v1", "cronjobs", true, true, "CronJob")
            }
            "ingress" | "ingresses" | "ing" => {
                ("/apis/networking.k8s.io/v1", "ingresses", true, true, "Ingress")
            }
            "networkpolicy" | "networkpolicies" | "netpol" => (
                "/apis/networking.k8s.io/v1",
                "networkpolicies",
                true,
                true,
                "NetworkPolicy",
            ),
            "ingressclass" | "ingressclasses" => (
                "/apis/networking.k8s.io/v1",
                "ingressclasses",
                false,
                true,
                "IngressClass",
            ),
            "horizontalpodautoscaler" | "horizontalpodautoscalers" | "hpa" => (
                "/apis/autoscaling/v2",
                "horizontalpodautoscalers",
                true,
                true,
                "HorizontalPodAutoscaler",
            ),
            "poddisruptionbudget" | "poddisruptionbudgets" | "pdb" => (
                "/apis/policy/v1",
                "poddisruptionbudgets",
                true,
                true,
                "PodDisruptionBudget",
            ),
            "role" | "roles" => ("/apis/rbac.authorization.k8s.io/v1", "roles", true, true, "Role"),
            "rolebinding" | "rolebindings" => (
                "/apis/rbac.authorization.k8s.io/v1",
                "rolebindings",
                true,
                true,
                "RoleBinding",
            ),
            "clusterrole" | "clusterroles" => (
                "/apis/rbac.authorization.k8s.io/v1",
                "clusterroles",
                false,
                true,
                "ClusterRole",
            ),
            "clusterrolebinding" | "clusterrolebindings" => (
                "/apis/rbac.authorization.k8s.io/v1",
                "clusterrolebindings",
                false,
                true,
                "ClusterRoleBinding",
            ),
            "storageclass" | "storageclasses" | "sc" => (
                "/apis/storage.k8s.io/v1",
                "storageclasses",
                false,
                true,
                "StorageClass",
            ),
            "customresourcedefinition" | "customresourcedefinitions" | "crd" => (
                "/apis/apiextensions.k8s.io/v1",
                "customresourcedefinitions",
                false,
                false,
                "CustomResourceDefinition",
            ),
            _ => return None,
        };

    let base_prefix = if trimmed_api_version.is_empty() {
        default_base.to_string()
    } else if trimmed_api_version == "v1" {
        "/api/v1".to_string()
    } else if trimmed_api_version.contains('/') {
        format!("/apis/{trimmed_api_version}")
    } else {
        default_base.to_string()
    };

    let collection_path = if namespaced {
        format!("{base_prefix}/namespaces/{encoded_namespace}/{plural}")
    } else {
        format!("{base_prefix}/{plural}")
    };
    let item_path = if name.trim().is_empty() {
        collection_path.clone()
    } else {
        format!("{collection_path}/{encoded_name}")
    };

    Some(ResolvedResourceRoute {
        collection_path,
        item_path,
        namespaced,
        strategic_merge,
        canonical_kind: canonical_kind.to_string(),
    })
}

pub async fn resolve_resource_route(
    connection: &K8sConnection,
    api_version: Option<&str>,
    kind: &str,
    namespace: &str,
    name: &str,
) -> Result<ResolvedResourceRoute, (StatusCode, String)> {
    let trimmed_kind = kind.trim();
    if trimmed_kind.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "必须指定 Kubernetes 资源类型 kind。".to_string()));
    }
    if let Some(route) = resolve_builtin_resource_route(api_version, trimmed_kind, namespace, name) {
        return Ok(route);
    }
    let version_spec = api_version
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                format!("暂不支持未声明 apiVersion 的资源类型：{trimmed_kind}"),
            )
        })?;
    let discovery_path = if version_spec == "v1" {
        "/api/v1".to_string()
    } else {
        format!("/apis/{version_spec}")
    };
    let discovery = connection
        .get_json_labeled(&discovery_path, &format!("查询 API 组 {version_spec} 资源定义"))
        .await?;
    let resources = discovery
        .get("resources")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                format!("集群 API 组 {version_spec} 未返回有效资源目录。"),
            )
        })?;

    let matched = resources
        .iter()
        .find(|entry| {
            let resource_name = entry.get("name").and_then(Value::as_str).unwrap_or("");
            !resource_name.contains('/')
                && entry
                    .get("kind")
                    .and_then(Value::as_str)
                    .is_some_and(|entry_kind| entry_kind.eq_ignore_ascii_case(trimmed_kind))
        })
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                format!("集群 API 组 {version_spec} 中未找到资源类型 {trimmed_kind}。"),
            )
        })?;

    let plural = matched
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let namespaced = matched
        .get("namespaced")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let canonical_kind = matched
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or(trimmed_kind)
        .to_string();
    let collection_path = if namespaced {
        format!(
            "{discovery_path}/namespaces/{}/{plural}",
            encode_path_segment(namespace)
        )
    } else {
        format!("{discovery_path}/{plural}")
    };
    let item_path = if name.trim().is_empty() {
        collection_path.clone()
    } else {
        format!("{collection_path}/{}", encode_path_segment(name))
    };

    Ok(ResolvedResourceRoute {
        collection_path,
        item_path,
        namespaced,
        strategic_merge: false,
        canonical_kind,
    })
}

pub fn serialize_pod(pod: &Value) -> Value {
    let name = pod.pointer("/metadata/name").and_then(Value::as_str).unwrap_or("");
    let namespace = pod
        .pointer("/metadata/namespace")
        .and_then(Value::as_str)
        .unwrap_or("");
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
    let phase = pod
        .pointer("/status/phase")
        .and_then(Value::as_str)
        .unwrap_or("Unknown");
    let mut reason = pod
        .pointer("/status/reason")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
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
        if let Some(status_object) = status_item {
            if status_object.pointer("/state/running").is_some() {
                state_name = "Running";
            } else if let Some(waiting) = status_object.pointer("/state/waiting") {
                state_name = "Waiting";
                state_reason = waiting
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if !state_reason.is_empty() && reason.is_empty() {
                    reason = state_reason.clone();
                }
            } else if let Some(terminated) = status_object.pointer("/state/terminated") {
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
            if let Some(last_terminated) = status_object.pointer("/lastState/terminated") {
                last_termination = json!({
                    "container": container_name,
                    "reason": last_terminated.get("reason").and_then(Value::as_str).unwrap_or(""),
                    "exit_code": last_terminated.get("exitCode").and_then(Value::as_i64),
                    "finished_at": last_terminated.get("finishedAt").and_then(Value::as_str).unwrap_or("")
                });
            }
        }
        containers_info.push(json!({
            "name": container_name,
            "image": container_image,
            "ready": status_item.and_then(|status| status.get("ready").and_then(Value::as_bool)).unwrap_or(false),
            "restart_count": status_item.and_then(|status| status.get("restartCount").and_then(Value::as_i64)).unwrap_or(0),
            "state": state_name,
            "reason": state_reason,
            "exit_code": exit_code,
            "cpu_request": container.pointer("/resources/requests/cpu").and_then(Value::as_str).unwrap_or(""),
            "memory_request": container.pointer("/resources/requests/memory").and_then(Value::as_str).unwrap_or(""),
            "cpu_limit": container.pointer("/resources/limits/cpu").and_then(Value::as_str).unwrap_or(""),
            "memory_limit": container.pointer("/resources/limits/memory").and_then(Value::as_str).unwrap_or("")
        }));
    }
    let display_status = if reason.is_empty() {
        phase
    } else {
        reason.as_str()
    };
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

pub fn serialize_workload(item: &Value, kind: &str) -> Value {
    let name = item.pointer("/metadata/name").and_then(Value::as_str).unwrap_or("");
    let namespace = item
        .pointer("/metadata/namespace")
        .and_then(Value::as_str)
        .unwrap_or("");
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

pub fn serialize_node(node: &Value) -> Value {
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

pub fn serialize_job(job: &Value) -> Value {
    let conditions = job
        .pointer("/status/conditions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let state = if conditions.iter().any(|condition| {
        condition.get("type").and_then(Value::as_str) == Some("Complete")
            && condition.get("status").and_then(Value::as_str) == Some("True")
    }) {
        "Complete"
    } else if conditions.iter().any(|condition| {
        condition.get("type").and_then(Value::as_str) == Some("Failed")
            && condition.get("status").and_then(Value::as_str) == Some("True")
    }) {
        "Failed"
    } else {
        "Running"
    };
    let images: Vec<String> = job
        .pointer("/spec/template/spec/containers")
        .and_then(Value::as_array)
        .map(|containers| {
            containers
                .iter()
                .filter_map(|container| container.get("image").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    json!({
        "name": job.pointer("/metadata/name").and_then(Value::as_str).unwrap_or(""),
        "namespace": job.pointer("/metadata/namespace").and_then(Value::as_str).unwrap_or(""),
        "status": state,
        "active": job.pointer("/status/active").and_then(Value::as_i64).unwrap_or(0),
        "succeeded": job.pointer("/status/succeeded").and_then(Value::as_i64).unwrap_or(0),
        "failed": job.pointer("/status/failed").and_then(Value::as_i64).unwrap_or(0),
        "completions": job.pointer("/spec/completions").and_then(Value::as_i64).unwrap_or(1),
        "images": images,
        "start_time": job.pointer("/status/startTime").and_then(Value::as_str).unwrap_or(""),
        "completion_time": job.pointer("/status/completionTime").and_then(Value::as_str).unwrap_or(""),
        "created_at": job.pointer("/metadata/creationTimestamp").and_then(Value::as_str).unwrap_or("")
    })
}

pub fn serialize_cronjob(cronjob: &Value) -> Value {
    let images: Vec<String> = cronjob
        .pointer("/spec/jobTemplate/spec/template/spec/containers")
        .and_then(Value::as_array)
        .map(|containers| {
            containers
                .iter()
                .filter_map(|container| container.get("image").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let active_count = cronjob
        .pointer("/status/active")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    json!({
        "name": cronjob.pointer("/metadata/name").and_then(Value::as_str).unwrap_or(""),
        "namespace": cronjob.pointer("/metadata/namespace").and_then(Value::as_str).unwrap_or(""),
        "schedule": cronjob.pointer("/spec/schedule").and_then(Value::as_str).unwrap_or(""),
        "suspend": cronjob.pointer("/spec/suspend").and_then(Value::as_bool).unwrap_or(false),
        "active_count": active_count,
        "last_schedule_time": cronjob.pointer("/status/lastScheduleTime").and_then(Value::as_str).unwrap_or(""),
        "images": images,
        "created_at": cronjob.pointer("/metadata/creationTimestamp").and_then(Value::as_str).unwrap_or("")
    })
}

pub fn serialize_service(service: &Value) -> Value {
    let ports: Vec<String> = service
        .pointer("/spec/ports")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .map(|port| {
                    let port_number = port.get("port").and_then(Value::as_i64).unwrap_or(0);
                    let target_port = match port.get("targetPort") {
                        Some(Value::Number(number)) => number.to_string(),
                        Some(Value::String(text)) => text.clone(),
                        _ => port_number.to_string(),
                    };
                    let protocol = port
                        .get("protocol")
                        .and_then(Value::as_str)
                        .unwrap_or("TCP");
                    let mut formatted = format!("{port_number}:{target_port}/{protocol}");
                    if let Some(node_port) = port.get("nodePort").and_then(Value::as_i64) {
                        if node_port > 0 {
                            formatted.push_str(&format!(" (NodePort {node_port})"));
                        }
                    }
                    formatted
                })
                .collect()
        })
        .unwrap_or_default();
    json!({
        "name": service.pointer("/metadata/name").and_then(Value::as_str).unwrap_or(""),
        "namespace": service.pointer("/metadata/namespace").and_then(Value::as_str).unwrap_or(""),
        "type": service.pointer("/spec/type").and_then(Value::as_str).unwrap_or("ClusterIP"),
        "cluster_ip": service.pointer("/spec/clusterIP").and_then(Value::as_str).unwrap_or(""),
        "ports": ports,
        "selector": service.pointer("/spec/selector").cloned().unwrap_or_else(|| json!({})),
        "created_at": service.pointer("/metadata/creationTimestamp").and_then(Value::as_str).unwrap_or("")
    })
}

pub fn serialize_ingress(ingress: &Value) -> Value {
    let hosts: Vec<String> = ingress
        .pointer("/spec/rules")
        .and_then(Value::as_array)
        .map(|rules| {
            rules
                .iter()
                .filter_map(|rule| rule.get("host").and_then(Value::as_str))
                .filter(|host| !host.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let has_tls = ingress
        .pointer("/spec/tls")
        .and_then(Value::as_array)
        .map(|entries| {
            entries.iter().any(|tls_entry| {
                tls_entry
                    .get("hosts")
                    .and_then(Value::as_array)
                    .is_some_and(|tls_hosts| !tls_hosts.is_empty())
            })
        })
        .unwrap_or(false);
    json!({
        "name": ingress.pointer("/metadata/name").and_then(Value::as_str).unwrap_or(""),
        "namespace": ingress.pointer("/metadata/namespace").and_then(Value::as_str).unwrap_or(""),
        "ingress_class": ingress.pointer("/spec/ingressClassName").and_then(Value::as_str).unwrap_or(""),
        "hosts": hosts,
        "tls": has_tls,
        "created_at": ingress.pointer("/metadata/creationTimestamp").and_then(Value::as_str).unwrap_or("")
    })
}

pub fn serialize_configmap(configmap: &Value) -> Value {
    let data_map = configmap
        .get("data")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut keys: Vec<String> = data_map.keys().cloned().collect();
    keys.sort();
    json!({
        "name": configmap.pointer("/metadata/name").and_then(Value::as_str).unwrap_or(""),
        "namespace": configmap.pointer("/metadata/namespace").and_then(Value::as_str).unwrap_or(""),
        "keys": keys,
        "data": Value::Object(data_map),
        "created_at": configmap.pointer("/metadata/creationTimestamp").and_then(Value::as_str).unwrap_or("")
    })
}

pub fn serialize_secret(secret: &Value, reveal_values: bool) -> Value {
    let raw_data = secret
        .get("data")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut keys: Vec<String> = raw_data.keys().cloned().collect();
    keys.sort();
    let mut decoded_data = Map::new();
    for (key, value) in raw_data {
        let formatted_value = if reveal_values {
            let encoded = value.as_str().unwrap_or("");
            match STANDARD.decode(encoded.trim()) {
                Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                Err(_) => "<二进制数据>".to_string(),
            }
        } else {
            "••••••••".to_string()
        };
        decoded_data.insert(key, Value::String(formatted_value));
    }
    json!({
        "name": secret.pointer("/metadata/name").and_then(Value::as_str).unwrap_or(""),
        "namespace": secret.pointer("/metadata/namespace").and_then(Value::as_str).unwrap_or(""),
        "type": secret.get("type").and_then(Value::as_str).unwrap_or("Opaque"),
        "keys": keys,
        "data": Value::Object(decoded_data),
        "created_at": secret.pointer("/metadata/creationTimestamp").and_then(Value::as_str).unwrap_or("")
    })
}

pub fn serialize_event(event: &Value) -> Value {
    let last_timestamp = event
        .get("lastTimestamp")
        .or_else(|| event.get("eventTime"))
        .or_else(|| event.pointer("/metadata/creationTimestamp"))
        .and_then(Value::as_str)
        .unwrap_or("");
    json!({
        "name": event.pointer("/metadata/name").and_then(Value::as_str).unwrap_or(""),
        "type": event.get("type").and_then(Value::as_str).unwrap_or(""),
        "reason": event.get("reason").and_then(Value::as_str).unwrap_or(""),
        "message": event.get("message").and_then(Value::as_str).unwrap_or(""),
        "count": event.get("count").and_then(Value::as_i64).unwrap_or(1),
        "involved_kind": event.pointer("/involvedObject/kind").and_then(Value::as_str).unwrap_or(""),
        "involved_name": event.pointer("/involvedObject/name").and_then(Value::as_str).unwrap_or(""),
        "last_timestamp": last_timestamp
    })
}

fn label_selector_from_map(selector: &Value) -> String {
    selector
        .as_object()
        .map(|entries| {
            entries
                .iter()
                .filter_map(|(key, value)| value.as_str().map(|text| format!("{key}={text}")))
                .collect::<Vec<String>>()
                .join(",")
        })
        .unwrap_or_default()
}

pub fn canonical_workload_kind(raw_kind: &str) -> Result<&'static str, (StatusCode, String)> {
    match raw_kind.trim().to_ascii_lowercase().as_str() {
        "deployment" | "deployments" | "deploy" => Ok("Deployment"),
        "statefulset" | "statefulsets" | "sts" => Ok("StatefulSet"),
        "daemonset" | "daemonsets" | "ds" => Ok("DaemonSet"),
        other => Err((
            StatusCode::BAD_REQUEST,
            format!("不支持的工作负载类型：{other}"),
        )),
    }
}

pub fn parse_workload_target(
    raw_kind: &str,
    raw_name: &str,
) -> Result<(String, String), (StatusCode, String)> {
    let trimmed_name = raw_name.trim();
    let mut effective_kind = if raw_kind.trim().is_empty() {
        "Deployment".to_string()
    } else {
        raw_kind.trim().to_string()
    };
    let effective_name = if let Some((prefix, remainder)) = trimmed_name.split_once('/') {
        if let Ok(canonical) = canonical_workload_kind(prefix) {
            effective_kind = canonical.to_string();
        }
        remainder.trim()
    } else {
        trimmed_name
    };
    if effective_name.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "必须指定目标工作负载名称。".to_string(),
        ));
    }
    let normalized_kind = canonical_workload_kind(&effective_kind)?;
    Ok((normalized_kind.to_string(), effective_name.to_string()))
}

fn workload_item_path(namespace: &str, kind: &str, name: &str) -> Result<String, (StatusCode, String)> {
    let canonical = canonical_workload_kind(kind)?;
    let plural = match canonical {
        "Deployment" => "deployments",
        "StatefulSet" => "statefulsets",
        "DaemonSet" => "daemonsets",
        _ => unreachable!(),
    };
    Ok(format!(
        "/apis/apps/v1/namespaces/{}/{plural}/{}",
        encode_path_segment(namespace),
        encode_path_segment(name)
    ))
}

fn workload_collection_path(namespace: &str, kind: &str) -> Result<String, (StatusCode, String)> {
    let canonical = canonical_workload_kind(kind)?;
    let plural = match canonical {
        "Deployment" => "deployments",
        "StatefulSet" => "statefulsets",
        "DaemonSet" => "daemonsets",
        _ => unreachable!(),
    };
    Ok(format!(
        "/apis/apps/v1/namespaces/{}/{plural}",
        encode_path_segment(namespace)
    ))
}

pub fn build_unified_diff(
    before_text: &str,
    after_text: &str,
    from_label: &str,
    to_label: &str,
) -> String {
    let before_lines: Vec<&str> = before_text.lines().collect();
    let after_lines: Vec<&str> = after_text.lines().collect();
    if before_lines == after_lines {
        return String::new();
    }

    let before_count = before_lines.len();
    let after_count = after_lines.len();
    let mut table = vec![vec![0usize; after_count + 1]; before_count + 1];
    for before_index in (0..before_count).rev() {
        for after_index in (0..after_count).rev() {
            if before_lines[before_index] == after_lines[after_index] {
                table[before_index][after_index] = table[before_index + 1][after_index + 1] + 1;
            } else {
                table[before_index][after_index] =
                    table[before_index + 1][after_index].max(table[before_index][after_index + 1]);
            }
        }
    }

    #[derive(Clone, Copy)]
    enum DiffOperation {
        Context(usize, usize),
        Remove(usize),
        Add(usize),
    }

    let mut operations = Vec::new();
    let mut before_index = 0usize;
    let mut after_index = 0usize;
    while before_index < before_count && after_index < after_count {
        if before_lines[before_index] == after_lines[after_index] {
            operations.push(DiffOperation::Context(before_index, after_index));
            before_index += 1;
            after_index += 1;
        } else if table[before_index + 1][after_index] >= table[before_index][after_index + 1] {
            operations.push(DiffOperation::Remove(before_index));
            before_index += 1;
        } else {
            operations.push(DiffOperation::Add(after_index));
            after_index += 1;
        }
    }
    while before_index < before_count {
        operations.push(DiffOperation::Remove(before_index));
        before_index += 1;
    }
    while after_index < after_count {
        operations.push(DiffOperation::Add(after_index));
        after_index += 1;
    }

    let context_radius = 3usize;
    let mut change_indices = Vec::new();
    for (position, operation) in operations.iter().enumerate() {
        if !matches!(operation, DiffOperation::Context(_, _)) {
            change_indices.push(position);
        }
    }
    if change_indices.is_empty() {
        return String::new();
    }

    let mut hunk_ranges: Vec<(usize, usize)> = Vec::new();
    for change_index in change_indices {
        let start = change_index.saturating_sub(context_radius);
        let end = (change_index + context_radius + 1).min(operations.len());
        if let Some(last) = hunk_ranges.last_mut() {
            if start <= last.1 {
                last.1 = last.1.max(end);
                continue;
            }
        }
        hunk_ranges.push((start, end));
    }

    let mut output_lines = vec![format!("--- {from_label}"), format!("+++ {to_label}")];
    for (start, end) in hunk_ranges {
        let mut old_start = None;
        let mut new_start = None;
        let mut old_len = 0usize;
        let mut new_len = 0usize;
        let mut body = Vec::new();
        for operation in &operations[start..end] {
            match *operation {
                DiffOperation::Context(old_line, new_line) => {
                    if old_start.is_none() {
                        old_start = Some(old_line + 1);
                    }
                    if new_start.is_none() {
                        new_start = Some(new_line + 1);
                    }
                    old_len += 1;
                    new_len += 1;
                    body.push(format!(" {}", before_lines[old_line]));
                }
                DiffOperation::Remove(old_line) => {
                    if old_start.is_none() {
                        old_start = Some(old_line + 1);
                    }
                    old_len += 1;
                    body.push(format!("-{}", before_lines[old_line]));
                }
                DiffOperation::Add(new_line) => {
                    if new_start.is_none() {
                        new_start = Some(new_line + 1);
                    }
                    new_len += 1;
                    body.push(format!("+{}", after_lines[new_line]));
                }
            }
        }
        let header_old_start = old_start.unwrap_or(0);
        let header_new_start = new_start.unwrap_or(0);
        output_lines.push(format!(
            "@@ -{header_old_start},{old_len} +{header_new_start},{new_len} @@"
        ));
        output_lines.extend(body);
    }
    output_lines.join("\n")
}

pub fn build_rfc1123_job_name(prefix: &str, timestamp: Option<&str>) -> String {
    let suffix = match timestamp.filter(|value| !value.is_empty()) {
        Some(value) => value.to_string(),
        None => Utc::now().format("%Y%m%d-%H%M%S").to_string(),
    };
    let mut cleaned = String::new();
    let mut last_hyphen = false;
    for character in prefix.to_ascii_lowercase().chars() {
        if character.is_ascii_lowercase() || character.is_ascii_digit() {
            cleaned.push(character);
            last_hyphen = false;
        } else if !last_hyphen {
            cleaned.push('-');
            last_hyphen = true;
        }
    }
    let normalized = cleaned.trim_matches('-');
    let base = if normalized.is_empty() {
        "job"
    } else {
        normalized
    };
    let max_prefix_length = 63usize.saturating_sub(suffix.len() + 1).max(1);
    let trimmed: String = base.chars().take(max_prefix_length).collect();
    let final_prefix = trimmed.trim_end_matches('-');
    let safe_prefix = if final_prefix.is_empty() {
        "job"
    } else {
        final_prefix
    };
    format!("{safe_prefix}-{suffix}")
}

pub fn build_derived_job_manifest(
    source_deployment: &Value,
    job_name: &str,
    namespace: &str,
    image: &str,
    command: Option<&[String]>,
    args: Option<&[String]>,
    source_container: &str,
    backoff_limit: i64,
    ttl_seconds_after_finished: i64,
) -> Result<Value, (StatusCode, String)> {
    let mut template = source_deployment
        .pointer("/spec/template")
        .cloned()
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                "源 Deployment 缺少 spec.template 定义。".to_string(),
            )
        })?;
    let pod_spec = template
        .get_mut("spec")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                "源 Deployment 缺少 spec.template.spec 定义。".to_string(),
            )
        })?;
    let containers = pod_spec
        .get("containers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let selected = if !source_container.trim().is_empty() {
        containers
            .iter()
            .find(|item| item.get("name").and_then(Value::as_str) == Some(source_container.trim()))
            .cloned()
            .ok_or_else(|| {
                (
                    StatusCode::BAD_REQUEST,
                    format!("源 Deployment 中未找到容器 {source_container}。"),
                )
            })?
    } else {
        containers.first().cloned().ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                "源 Deployment 模板中不包含任何容器。".to_string(),
            )
        })?
    };

    let mut job_container = selected;
    if let Some(container_object) = job_container.as_object_mut() {
        container_object.insert("name".to_string(), Value::String("job".to_string()));
        if !image.trim().is_empty() {
            container_object.insert("image".to_string(), Value::String(image.trim().to_string()));
        }
        if let Some(command_items) = command {
            container_object.insert("command".to_string(), json!(command_items));
        } else {
            container_object.remove("command");
        }
        if let Some(args_items) = args {
            container_object.insert("args".to_string(), json!(args_items));
        }
        for probe_key in ["livenessProbe", "readinessProbe", "startupProbe", "ports"] {
            container_object.remove(probe_key);
        }
    }

    pod_spec.insert(
        "restartPolicy".to_string(),
        Value::String("Never".to_string()),
    );
    pod_spec.insert("containers".to_string(), Value::Array(vec![job_container]));
    let source_labels = source_deployment
        .pointer("/metadata/labels")
        .cloned()
        .unwrap_or_else(|| json!({}));

    Ok(json!({
        "apiVersion": "batch/v1",
        "kind": "Job",
        "metadata": {
            "name": job_name,
            "namespace": namespace,
            "labels": source_labels
        },
        "spec": {
            "backoffLimit": backoff_limit,
            "ttlSecondsAfterFinished": ttl_seconds_after_finished,
            "template": {
                "metadata": { "labels": source_labels },
                "spec": Value::Object(pod_spec.clone())
            }
        }
    }))
}

pub fn parse_yaml_documents(manifest_yaml: &str) -> Result<Vec<Value>, (StatusCode, String)> {
    let mut documents = Vec::new();
    for document in serde_yaml::Deserializer::from_str(manifest_yaml) {
        let value = Value::deserialize(document).map_err(|error| {
            (
                StatusCode::BAD_REQUEST,
                format!("YAML 语法解析失败：{error}"),
            )
        })?;
        if value.is_null() {
            continue;
        }
        if !value.is_object() {
            return Err((
                StatusCode::BAD_REQUEST,
                "YAML 清单包含无效的非对象文档。".to_string(),
            ));
        }
        documents.push(value);
    }
    if documents.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "YAML 清单为空，请至少提供一个有效的 Kubernetes 资源对象。".to_string(),
        ));
    }
    Ok(documents)
}

pub fn parse_cpu_millicores(quantity: &str) -> i64 {
    let raw = quantity.trim();
    if raw.is_empty() {
        return 0;
    }
    let split_index = raw
        .find(|character: char| !character.is_ascii_digit() && character != '.')
        .unwrap_or(raw.len());
    let Ok(value) = raw[..split_index].parse::<f64>() else {
        return 0;
    };
    let unit = &raw[split_index..];
    let result = match unit {
        "n" => value / 1_000_000.0,
        "u" => value / 1_000.0,
        "m" => value,
        "k" => value * 1_000_000.0,
        "M" => value * 1_000_000_000.0,
        "G" => value * 1_000_000_000_000.0,
        "T" => value * 1_000_000_000_000_000.0,
        "" => value * 1_000.0,
        _ => return 0,
    };
    result.round() as i64
}

pub fn parse_memory_mib(quantity: &str) -> i64 {
    let raw = quantity.trim();
    if raw.is_empty() {
        return 0;
    }
    let split_index = raw
        .find(|character: char| !character.is_ascii_digit() && character != '.')
        .unwrap_or(raw.len());
    let Ok(value) = raw[..split_index].parse::<f64>() else {
        return 0;
    };
    let unit = &raw[split_index..];
    let mib_bytes = 1024.0 * 1024.0;
    let result = match unit {
        "Ki" => value / 1024.0,
        "Mi" => value,
        "Gi" => value * 1024.0,
        "Ti" => value * 1024.0 * 1024.0,
        "Pi" => value * 1024.0 * 1024.0 * 1024.0,
        "Ei" => value * 1024.0 * 1024.0 * 1024.0 * 1024.0,
        "k" | "K" => value * 1_000.0 / mib_bytes,
        "M" => value * 1_000_000.0 / mib_bytes,
        "G" => value * 1_000_000_000.0 / mib_bytes,
        "T" => value * 1_000_000_000_000.0 / mib_bytes,
        "P" => value * 1_000_000_000_000_000.0 / mib_bytes,
        "E" => value * 1_000_000_000_000_000_000.0 / mib_bytes,
        "m" => value / (1_000.0 * mib_bytes),
        "" => value / mib_bytes,
        _ => return 0,
    };
    result.round() as i64
}

pub async fn test_cluster_connection(
    state: &K8sPluginState,
    cluster: &K8sClusterRow,
) -> Result<Value, (StatusCode, String)> {
    let connection = state.build_k8s_connection(cluster).await?;
    let started = Instant::now();
    let version_json = connection
        .get_json_labeled("/version", "集群连通性探测")
        .await?;
    let nodes_json = connection
        .get_json_labeled("/api/v1/nodes", "集群连通性探测")
        .await?;
    let latency_ms = started.elapsed().as_millis() as i32;
    let git_version = version_json
        .get("gitVersion")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let node_count = nodes_json
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0) as i32;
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
    Ok(json!({
        "connected": true,
        "ok": true,
        "version": git_version,
        "node_count": node_count,
        "latency_ms": latency_ms
    }))
}

pub async fn list_namespaces(connection: &K8sConnection) -> Result<Vec<String>, (StatusCode, String)> {
    let data = connection
        .get_json_labeled("/api/v1/namespaces", "获取命名空间列表")
        .await?;
    let mut namespaces: Vec<String> = data
        .get("items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.pointer("/metadata/name").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    namespaces.sort();
    Ok(namespaces)
}

pub async fn list_nodes(connection: &K8sConnection) -> Result<Vec<Value>, (StatusCode, String)> {
    let data = connection
        .get_json_labeled("/api/v1/nodes", "获取节点列表")
        .await?;
    Ok(data
        .get("items")
        .and_then(Value::as_array)
        .map(|items| items.iter().map(serialize_node).collect())
        .unwrap_or_default())
}

pub async fn cordon_node(
    connection: &K8sConnection,
    node_name: &str,
    unschedulable: bool,
) -> Result<Value, (StatusCode, String)> {
    connection
        .patch_json_labeled(
            &format!("/api/v1/nodes/{}", encode_path_segment(node_name)),
            "application/strategic-merge-patch+json",
            &json!({ "spec": { "unschedulable": unschedulable } }),
            "调整节点调度状态",
        )
        .await?;
    Ok(json!({ "node_name": node_name, "unschedulable": unschedulable }))
}

pub async fn list_workloads(
    connection: &K8sConnection,
    namespace: &str,
    kind: &str,
) -> Result<Vec<Value>, (StatusCode, String)> {
    let canonical = canonical_workload_kind(kind)?;
    let path = workload_collection_path(namespace, canonical)?;
    let data = connection
        .get_json_labeled(&path, &format!("获取 {canonical} 列表"))
        .await?;
    Ok(data
        .get("items")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .map(|entry| serialize_workload(entry, canonical))
                .collect()
        })
        .unwrap_or_default())
}

async fn list_deployment_revisions(
    connection: &K8sConnection,
    namespace: &str,
    deployment_object: &Value,
) -> Result<Vec<Value>, (StatusCode, String)> {
    let deployment_uid = deployment_object
        .pointer("/metadata/uid")
        .and_then(Value::as_str)
        .unwrap_or("");
    let selector = label_selector_from_map(
        deployment_object
            .pointer("/spec/selector/matchLabels")
            .unwrap_or(&Value::Null),
    );
    let mut path = format!(
        "/apis/apps/v1/namespaces/{}/replicasets",
        encode_path_segment(namespace)
    );
    if !selector.is_empty() {
        path.push_str(&format!(
            "?labelSelector={}",
            encode_query_component(&selector)
        ));
    }
    let data = connection
        .get_json_labeled(&path, "获取 Deployment 历史版本")
        .await?;
    let mut revisions = Vec::new();
    if let Some(items) = data.get("items").and_then(Value::as_array) {
        for replica_set in items {
            let owned = replica_set
                .pointer("/metadata/ownerReferences")
                .and_then(Value::as_array)
                .is_some_and(|owners| {
                    owners
                        .iter()
                        .any(|owner| owner.get("uid").and_then(Value::as_str) == Some(deployment_uid))
                });
            if !owned {
                continue;
            }
            let Some(revision_number) = replica_set
                .pointer("/metadata/annotations/deployment.kubernetes.io~1revision")
                .and_then(Value::as_str)
                .and_then(|text| text.trim().parse::<i64>().ok())
            else {
                continue;
            };
            let images: Vec<String> = replica_set
                .pointer("/spec/template/spec/containers")
                .and_then(Value::as_array)
                .map(|containers| {
                    containers
                        .iter()
                        .filter_map(|container| container.get("image").and_then(Value::as_str))
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let change_cause = replica_set
                .pointer("/metadata/annotations/kubernetes.io~1change-cause")
                .and_then(Value::as_str)
                .unwrap_or("");
            revisions.push(json!({
                "revision": revision_number,
                "replica_set": replica_set.pointer("/metadata/name").and_then(Value::as_str).unwrap_or(""),
                "replicas": replica_set.pointer("/spec/replicas").and_then(Value::as_i64).unwrap_or(0),
                "ready_replicas": replica_set.pointer("/status/readyReplicas").and_then(Value::as_i64).unwrap_or(0),
                "images": images,
                "change_cause": change_cause,
                "created_at": replica_set.pointer("/metadata/creationTimestamp").and_then(Value::as_str).unwrap_or("")
            }));
        }
    }
    revisions.sort_by(|left, right| {
        right["revision"]
            .as_i64()
            .unwrap_or(0)
            .cmp(&left["revision"].as_i64().unwrap_or(0))
    });
    Ok(revisions)
}

async fn list_controller_revisions(
    connection: &K8sConnection,
    namespace: &str,
    workload_object: &Value,
) -> Result<Vec<Value>, (StatusCode, String)> {
    let owner_uid = workload_object
        .pointer("/metadata/uid")
        .and_then(Value::as_str)
        .unwrap_or("");
    let path = format!(
        "/apis/apps/v1/namespaces/{}/controllerrevisions",
        encode_path_segment(namespace)
    );
    let data = connection
        .get_json_labeled(&path, "获取 ControllerRevision 历史版本")
        .await?;
    let mut revisions = Vec::new();
    if let Some(items) = data.get("items").and_then(Value::as_array) {
        for revision_item in items {
            let owned = revision_item
                .pointer("/metadata/ownerReferences")
                .and_then(Value::as_array)
                .is_some_and(|owners| {
                    owners
                        .iter()
                        .any(|owner| owner.get("uid").and_then(Value::as_str) == Some(owner_uid))
                });
            if !owned {
                continue;
            }
            let Some(revision_number) = revision_item.get("revision").and_then(Value::as_i64) else {
                continue;
            };
            let images: Vec<String> = revision_item
                .pointer("/data/spec/template/spec/containers")
                .and_then(Value::as_array)
                .map(|containers| {
                    containers
                        .iter()
                        .filter_map(|container| container.get("image").and_then(Value::as_str))
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let change_cause = revision_item
                .pointer("/metadata/annotations/kubernetes.io~1change-cause")
                .and_then(Value::as_str)
                .unwrap_or("");
            revisions.push(json!({
                "revision": revision_number,
                "replica_set": revision_item.pointer("/metadata/name").and_then(Value::as_str).unwrap_or(""),
                "replicas": 0,
                "ready_replicas": 0,
                "images": images,
                "change_cause": change_cause,
                "created_at": revision_item.pointer("/metadata/creationTimestamp").and_then(Value::as_str).unwrap_or("")
            }));
        }
    }
    revisions.sort_by(|left, right| {
        right["revision"]
            .as_i64()
            .unwrap_or(0)
            .cmp(&left["revision"].as_i64().unwrap_or(0))
    });
    Ok(revisions)
}

pub async fn get_workload_detail(
    connection: &K8sConnection,
    namespace: &str,
    kind: &str,
    name: &str,
) -> Result<Value, (StatusCode, String)> {
    let canonical = canonical_workload_kind(kind)?;
    let path = workload_item_path(namespace, canonical, name)?;
    let workload_object = connection
        .get_json_labeled(&path, &format!("获取 {canonical}/{name} 详情"))
        .await?;
    let summary = serialize_workload(&workload_object, canonical);
    let selector = label_selector_from_map(&summary["selector"]);
    let pods = if !selector.is_empty() {
        list_pods(connection, namespace, &selector).await?
    } else {
        Vec::new()
    };
    let pod_names: HashSet<String> = pods
        .iter()
        .filter_map(|pod| pod.get("name").and_then(Value::as_str).map(str::to_string))
        .collect();
    let all_events = list_events(connection, namespace, "").await?;
    let related_events: Vec<Value> = all_events
        .into_iter()
        .filter(|event| {
            let involved = event
                .get("involved_name")
                .and_then(Value::as_str)
                .unwrap_or("");
            involved == name || pod_names.contains(involved)
        })
        .take(50)
        .collect();
    let revisions = if canonical == "Deployment" {
        list_deployment_revisions(connection, namespace, &workload_object).await?
    } else {
        list_controller_revisions(connection, namespace, &workload_object)
            .await
            .unwrap_or_default()
    };
    let sanitized = sanitize_k8s_object(&workload_object);
    let yaml_text = serde_yaml::to_string(&sanitized).unwrap_or_default();
    Ok(json!({
        "workload": summary,
        "pods": pods,
        "events": related_events,
        "revisions": revisions,
        "yaml": yaml_text
    }))
}

pub async fn scale_workload(
    connection: &K8sConnection,
    namespace: &str,
    kind: &str,
    name: &str,
    replicas: i64,
) -> Result<Value, (StatusCode, String)> {
    if replicas < 0 {
        return Err((StatusCode::BAD_REQUEST, "目标副本数不能小于 0。".to_string()));
    }
    if replicas > 5000 {
        return Err((StatusCode::BAD_REQUEST, "副本数超出安全上限 5000。".to_string()));
    }
    let canonical = canonical_workload_kind(kind)?;
    if canonical != "Deployment" && canonical != "StatefulSet" {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("{canonical} 不支持手动调整副本数。"),
        ));
    }
    let item_path = workload_item_path(namespace, canonical, name)?;
    let before_object = connection
        .get_json_labeled(&item_path, &format!("扩缩容 {canonical}/{name}"))
        .await?;
    let previous_replicas = before_object
        .pointer("/spec/replicas")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    connection
        .patch_json_labeled(
            &format!("{item_path}/scale"),
            "application/merge-patch+json",
            &json!({ "spec": { "replicas": replicas } }),
            &format!("扩缩容 {canonical}/{name}"),
        )
        .await?;
    Ok(json!({
        "kind": canonical,
        "name": name,
        "namespace": namespace,
        "previous_replicas": previous_replicas,
        "replicas": replicas
    }))
}

pub async fn restart_workload(
    connection: &K8sConnection,
    namespace: &str,
    kind: &str,
    name: &str,
) -> Result<Value, (StatusCode, String)> {
    let canonical = canonical_workload_kind(kind)?;
    let item_path = workload_item_path(namespace, canonical, name)?;
    let restarted_at = Utc::now().to_rfc3339();
    let patch_body = json!({
        "spec": {
            "template": {
                "metadata": {
                    "annotations": {
                        "kubectl.kubernetes.io/restartedAt": restarted_at
                    }
                }
            }
        }
    });
    connection
        .patch_json_labeled(
            &item_path,
            "application/strategic-merge-patch+json",
            &patch_body,
            &format!("滚动重启 {canonical}/{name}"),
        )
        .await?;
    Ok(json!({
        "kind": canonical,
        "name": name,
        "namespace": namespace,
        "restarted_at": restarted_at
    }))
}

pub async fn set_workload_images(
    connection: &K8sConnection,
    namespace: &str,
    kind: &str,
    name: &str,
    container_images: &BTreeMap<String, String>,
    change_cause: &str,
) -> Result<Value, (StatusCode, String)> {
    if container_images.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "请至少指定一个容器及其目标镜像。".to_string(),
        ));
    }
    let canonical = canonical_workload_kind(kind)?;
    let item_path = workload_item_path(namespace, canonical, name)?;
    let before_object = connection
        .get_json_labeled(&item_path, &format!("更新 {canonical}/{name} 镜像"))
        .await?;
    let mut existing_containers = HashMap::new();
    if let Some(containers) = before_object
        .pointer("/spec/template/spec/containers")
        .and_then(Value::as_array)
    {
        for container in containers {
            if let Some(container_name) = container.get("name").and_then(Value::as_str) {
                let current_image = container
                    .get("image")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                existing_containers.insert(container_name.to_string(), current_image);
            }
        }
    }
    let mut previous_images = Map::new();
    let mut patch_containers = Vec::new();
    for (container_name, image_value) in container_images {
        let Some(existing_image) = existing_containers.get(container_name) else {
            let mut available: Vec<&str> = existing_containers.keys().map(String::as_str).collect();
            available.sort();
            return Err((
                StatusCode::BAD_REQUEST,
                format!(
                    "工作负载 {canonical}/{name} 中不存在容器 {container_name}（可用容器：{}）。",
                    available.join(", ")
                ),
            ));
        };
        if image_value.trim().is_empty() {
            return Err((StatusCode::BAD_REQUEST, "容器镜像地址不能为空。".to_string()));
        }
        previous_images.insert(
            container_name.clone(),
            Value::String(existing_image.clone()),
        );
        patch_containers.push(json!({
            "name": container_name,
            "image": image_value.trim()
        }));
    }

    let mut patch_body = json!({
        "spec": {
            "template": {
                "spec": {
                    "containers": patch_containers
                }
            }
        }
    });
    if !change_cause.trim().is_empty() {
        patch_body["metadata"] = json!({
            "annotations": {
                "kubernetes.io/change-cause": change_cause.trim()
            }
        });
    }

    let updated_object = connection
        .patch_json_labeled(
            &item_path,
            "application/strategic-merge-patch+json",
            &patch_body,
            &format!("更新 {canonical}/{name} 镜像"),
        )
        .await?;
    let new_revision = updated_object
        .pointer("/metadata/annotations/deployment.kubernetes.io~1revision")
        .and_then(Value::as_str)
        .unwrap_or("");
    Ok(json!({
        "kind": canonical,
        "name": name,
        "namespace": namespace,
        "previous_images": Value::Object(previous_images),
        "updated_images": container_images,
        "revision": new_revision
    }))
}

pub async fn undo_workload_rollout(
    connection: &K8sConnection,
    namespace: &str,
    kind: &str,
    name: &str,
    target_revision: Option<i64>,
) -> Result<Value, (StatusCode, String)> {
    let canonical = canonical_workload_kind(kind)?;
    let item_path = workload_item_path(namespace, canonical, name)?;
    let workload_object = connection
        .get_json_labeled(&item_path, &format!("回滚 {canonical}/{name}"))
        .await?;

    if canonical == "Deployment" {
        let revisions = list_deployment_revisions(connection, namespace, &workload_object).await?;
        if revisions.len() < 2 && target_revision.is_none() {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("Deployment {name} 没有可回滚的历史版本。"),
            ));
        }
        let chosen = if let Some(requested_revision) = target_revision {
            revisions
                .iter()
                .find(|item| item["revision"].as_i64() == Some(requested_revision))
                .ok_or_else(|| {
                    (
                        StatusCode::NOT_FOUND,
                        format!("未找到 Revision #{requested_revision} 对应的历史记录。"),
                    )
                })?
        } else {
            &revisions[1]
        };
        let replica_set_name = chosen["replica_set"].as_str().unwrap_or("");
        let replica_set = connection
            .get_json_labeled(
                &format!(
                    "/apis/apps/v1/namespaces/{}/replicasets/{}",
                    encode_path_segment(namespace),
                    encode_path_segment(replica_set_name)
                ),
                &format!("读取历史 ReplicaSet {replica_set_name}"),
            )
            .await?;
        let mut template = replica_set
            .pointer("/spec/template")
            .cloned()
            .ok_or_else(|| {
                (
                    StatusCode::BAD_REQUEST,
                    format!("ReplicaSet {replica_set_name} 缺少 Pod 模板定义。"),
                )
            })?;
        if let Some(labels) = template
            .pointer_mut("/metadata/labels")
            .and_then(Value::as_object_mut)
        {
            labels.remove("pod-template-hash");
        }
        let chosen_revision = chosen["revision"].as_i64().unwrap_or(0);
        let patch_body = json!({
            "metadata": {
                "annotations": {
                    "kubernetes.io/change-cause": format!("Rollback to revision #{chosen_revision}")
                }
            },
            "spec": {
                "template": template
            }
        });
        connection
            .patch_json_labeled(
                &item_path,
                "application/strategic-merge-patch+json",
                &patch_body,
                &format!("回滚 {canonical}/{name}"),
            )
            .await?;
        return Ok(json!({
            "kind": canonical,
            "name": name,
            "namespace": namespace,
            "rolled_back_to_revision": chosen_revision,
            "images": chosen["images"]
        }));
    }

    let revisions = list_controller_revisions(connection, namespace, &workload_object).await?;
    if revisions.len() < 2 && target_revision.is_none() {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("{canonical} {name} 没有可回滚的历史版本。"),
        ));
    }
    let chosen = if let Some(requested_revision) = target_revision {
        revisions
            .iter()
            .find(|item| item["revision"].as_i64() == Some(requested_revision))
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    format!("未找到 Revision #{requested_revision} 对应的历史记录。"),
                )
            })?
    } else {
        &revisions[1]
    };
    let revision_name = chosen["replica_set"].as_str().unwrap_or("");
    let revision_object = connection
        .get_json_labeled(
            &format!(
                "/apis/apps/v1/namespaces/{}/controllerrevisions/{}",
                encode_path_segment(namespace),
                encode_path_segment(revision_name)
            ),
            &format!("读取历史 ControllerRevision {revision_name}"),
        )
        .await?;
    let template = revision_object
        .pointer("/data/spec/template")
        .cloned()
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                format!("ControllerRevision {revision_name} 缺少 Pod 模板快照。"),
            )
        })?;
    let chosen_revision = chosen["revision"].as_i64().unwrap_or(0);
    let patch_body = json!({
        "metadata": {
            "annotations": {
                "kubernetes.io/change-cause": format!("Rollback to revision #{chosen_revision}")
            }
        },
        "spec": {
            "template": template
        }
    });
    connection
        .patch_json_labeled(
            &item_path,
            "application/strategic-merge-patch+json",
            &patch_body,
            &format!("回滚 {canonical}/{name}"),
        )
        .await?;
    Ok(json!({
        "kind": canonical,
        "name": name,
        "namespace": namespace,
        "rolled_back_to_revision": chosen_revision,
        "images": chosen["images"]
    }))
}

pub async fn wait_workload_ready(
    connection: &K8sConnection,
    namespace: &str,
    kind: &str,
    name: &str,
    timeout_seconds: u64,
    poll_interval_seconds: u64,
) -> Result<Value, (StatusCode, String)> {
    let canonical = canonical_workload_kind(kind)?;
    let item_path = workload_item_path(namespace, canonical, name)?;
    let effective_timeout = timeout_seconds.max(5);
    let deadline = Instant::now() + Duration::from_secs(effective_timeout);
    loop {
        let workload_object = connection
            .get_json_labeled(&item_path, &format!("等待 {canonical}/{name} 就绪"))
            .await?;
        let summary = serialize_workload(&workload_object, canonical);
        let health = summary["health"].as_str().unwrap_or("");
        if health == "healthy" || health == "scaled_zero" {
            return Ok(summary);
        }
        if Instant::now() >= deadline {
            let ready = summary["ready_replicas"].as_i64().unwrap_or(0);
            let desired = summary["desired_replicas"].as_i64().unwrap_or(0);
            return Err((
                StatusCode::GATEWAY_TIMEOUT,
                format!(
                    "等待 {canonical}/{name} 就绪超时（{effective_timeout}s），当前就绪副本 {ready}/{desired}。"
                ),
            ));
        }
        tokio::time::sleep(Duration::from_secs(poll_interval_seconds.max(1))).await;
    }
}

pub async fn list_pods(
    connection: &K8sConnection,
    namespace: &str,
    label_selector: &str,
) -> Result<Vec<Value>, (StatusCode, String)> {
    let mut path = format!("/api/v1/namespaces/{}/pods", encode_path_segment(namespace));
    if !label_selector.trim().is_empty() {
        path.push_str(&format!(
            "?labelSelector={}",
            encode_query_component(label_selector.trim())
        ));
    }
    let data = connection
        .get_json_labeled(&path, "获取 Pod 列表")
        .await?;
    Ok(data
        .get("items")
        .and_then(Value::as_array)
        .map(|entries| entries.iter().map(serialize_pod).collect())
        .unwrap_or_default())
}

pub async fn delete_pod(
    connection: &K8sConnection,
    namespace: &str,
    pod_name: &str,
) -> Result<Value, (StatusCode, String)> {
    connection
        .delete_json_labeled(
            &format!(
                "/api/v1/namespaces/{}/pods/{}",
                encode_path_segment(namespace),
                encode_path_segment(pod_name)
            ),
            None,
            &format!("删除 Pod {pod_name}"),
        )
        .await?;
    Ok(json!({
        "deleted": true,
        "namespace": namespace,
        "pod_name": pod_name,
        "pod": pod_name
    }))
}

pub async fn get_pod_logs(
    connection: &K8sConnection,
    namespace: &str,
    pod_name: &str,
    container: &str,
    tail_lines: i64,
    previous: bool,
    timestamps: bool,
) -> Result<String, (StatusCode, String)> {
    let clamped_tail = tail_lines.clamp(1, 5000);
    let mut path = format!(
        "/api/v1/namespaces/{}/pods/{}/log?tailLines={clamped_tail}&previous={previous}&timestamps={timestamps}",
        encode_path_segment(namespace),
        encode_path_segment(pod_name)
    );
    if !container.trim().is_empty() {
        path.push_str(&format!(
            "&container={}",
            encode_query_component(container.trim())
        ));
    }
    connection
        .get_text_labeled(&path, &format!("获取 Pod {pod_name} 日志"))
        .await
}

pub async fn list_jobs(
    connection: &K8sConnection,
    namespace: &str,
) -> Result<Vec<Value>, (StatusCode, String)> {
    let data = connection
        .get_json_labeled(
            &format!(
                "/apis/batch/v1/namespaces/{}/jobs",
                encode_path_segment(namespace)
            ),
            "获取 Job 列表",
        )
        .await?;
    let mut items: Vec<Value> = data
        .get("items")
        .and_then(Value::as_array)
        .map(|entries| entries.iter().map(serialize_job).collect())
        .unwrap_or_default();
    items.sort_by(|left, right| {
        right["created_at"]
            .as_str()
            .unwrap_or("")
            .cmp(left["created_at"].as_str().unwrap_or(""))
    });
    Ok(items)
}

pub async fn list_cronjobs(
    connection: &K8sConnection,
    namespace: &str,
) -> Result<Vec<Value>, (StatusCode, String)> {
    let data = connection
        .get_json_labeled(
            &format!(
                "/apis/batch/v1/namespaces/{}/cronjobs",
                encode_path_segment(namespace)
            ),
            "获取 CronJob 列表",
        )
        .await?;
    Ok(data
        .get("items")
        .and_then(Value::as_array)
        .map(|entries| entries.iter().map(serialize_cronjob).collect())
        .unwrap_or_default())
}

pub async fn trigger_cronjob(
    connection: &K8sConnection,
    namespace: &str,
    cronjob_name: &str,
) -> Result<Value, (StatusCode, String)> {
    let cronjob = connection
        .get_json_labeled(
            &format!(
                "/apis/batch/v1/namespaces/{}/cronjobs/{}",
                encode_path_segment(namespace),
                encode_path_segment(cronjob_name)
            ),
            &format!("手动触发 CronJob {cronjob_name}"),
        )
        .await?;
    let job_spec = cronjob
        .pointer("/spec/jobTemplate/spec")
        .cloned()
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                format!("CronJob {cronjob_name} 缺少 jobTemplate.spec 定义。"),
            )
        })?;
    let job_name = build_rfc1123_job_name(&format!("{cronjob_name}-manual"), None);
    let manifest = json!({
        "apiVersion": "batch/v1",
        "kind": "Job",
        "metadata": {
            "name": job_name,
            "namespace": namespace,
            "annotations": {
                "cronjob.kubernetes.io/instantiate": "manual"
            }
        },
        "spec": job_spec
    });
    connection
        .post_json_labeled(
            &format!(
                "/apis/batch/v1/namespaces/{}/jobs",
                encode_path_segment(namespace)
            ),
            &manifest,
            &format!("手动触发 CronJob {cronjob_name}"),
        )
        .await?;
    Ok(json!({
        "job_name": job_name,
        "namespace": namespace,
        "cronjob_name": cronjob_name
    }))
}

pub async fn run_job(
    connection: &K8sConnection,
    namespace: &str,
    options: RunJobOptions,
) -> Result<Value, (StatusCode, String)> {
    let run_mode = if options.run_mode.trim().is_empty() {
        "auto".to_string()
    } else {
        options.run_mode.trim().to_ascii_lowercase()
    };
    if run_mode == "skip" {
        return Ok(json!({
            "status": "skipped",
            "job_name": "",
            "watch_hash": options.watch_hash,
            "logs": ""
        }));
    }

    let mut source_deployment: Option<Value> = None;
    let clean_source_name = options
        .source_deployment_name
        .trim()
        .rsplit_once('/')
        .map(|(_, right)| right.trim())
        .unwrap_or(options.source_deployment_name.trim())
        .to_string();

    if !clean_source_name.is_empty() {
        let deployment_path = workload_item_path(namespace, "Deployment", &clean_source_name)?;
        let deployment_object = connection
            .get_json_labeled(&deployment_path, "读取源 Deployment 模板")
            .await?;
        if run_mode == "auto"
            && !options.watch_hash.trim().is_empty()
            && !options.state_annotation.trim().is_empty()
        {
            let existing_hash = deployment_object
                .pointer("/metadata/annotations")
                .and_then(Value::as_object)
                .and_then(|annotations| annotations.get(options.state_annotation.trim()))
                .and_then(Value::as_str)
                .unwrap_or("");
            if existing_hash == options.watch_hash.trim() {
                return Ok(json!({
                    "status": "skipped",
                    "job_name": "",
                    "watch_hash": options.watch_hash,
                    "logs": ""
                }));
            }
        }
        source_deployment = Some(deployment_object);
    }

    let job_prefix = if options.job_prefix.trim().is_empty() {
        "tasknexus-job"
    } else {
        options.job_prefix.trim()
    };

    let (job_name, manifest) = if !options.manifest_yaml.trim().is_empty() {
        let mut parsed: Value = serde_yaml::from_str(&options.manifest_yaml).map_err(|error| {
            (
                StatusCode::BAD_REQUEST,
                format!("解析自定义 Job YAML 失败：{error}"),
            )
        })?;
        if !parsed.is_object() || parsed.get("kind").and_then(Value::as_str) != Some("Job") {
            return Err((
                StatusCode::BAD_REQUEST,
                "自定义 Job 清单必须是有效的 batch/v1 Job YAML。".to_string(),
            ));
        }
        let metadata = parsed
            .as_object_mut()
            .unwrap()
            .entry("metadata".to_string())
            .or_insert_with(|| json!({}));
        let metadata_object = metadata.as_object_mut().ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                "Job 清单的 metadata 字段必须是对象。".to_string(),
            )
        })?;
        let resolved_name = metadata_object
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| build_rfc1123_job_name(job_prefix, None));
        metadata_object.insert("name".to_string(), Value::String(resolved_name.clone()));
        metadata_object.insert("namespace".to_string(), Value::String(namespace.to_string()));
        (resolved_name, parsed)
    } else if let Some(deployment_object) = &source_deployment {
        let generated_name = build_rfc1123_job_name(job_prefix, None);
        let derived = build_derived_job_manifest(
            deployment_object,
            &generated_name,
            namespace,
            &options.image,
            options.command.as_deref(),
            options.args.as_deref(),
            &options.source_container,
            options.backoff_limit,
            options.ttl_seconds_after_finished,
        )?;
        (generated_name, derived)
    } else {
        return Err((
            StatusCode::BAD_REQUEST,
            "请提供源 Deployment 名称或自定义 Job YAML 清单。".to_string(),
        ));
    };

    let jobs_collection_path = format!(
        "/apis/batch/v1/namespaces/{}/jobs",
        encode_path_segment(namespace)
    );
    connection
        .post_json_labeled(&jobs_collection_path, &manifest, "创建一次性 Job")
        .await?;

    let job_item_path = format!("{jobs_collection_path}/{}", encode_path_segment(&job_name));
    let deadline = Instant::now() + Duration::from_secs(options.wait_timeout.max(10));
    let final_status = loop {
        let job_object = connection
            .get_json_labeled(&job_item_path, &format!("查询 Job {job_name} 状态"))
            .await?;
        let conditions = job_object
            .pointer("/status/conditions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if conditions.iter().any(|condition| {
            condition.get("type").and_then(Value::as_str) == Some("Complete")
                && condition.get("status").and_then(Value::as_str) == Some("True")
        }) {
            break "succeeded";
        }
        if conditions.iter().any(|condition| {
            condition.get("type").and_then(Value::as_str) == Some("Failed")
                && condition.get("status").and_then(Value::as_str) == Some("True")
        }) {
            break "failed";
        }
        if Instant::now() >= deadline {
            break "timeout";
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    };

    let job_pods = list_pods(connection, namespace, &format!("job-name={job_name}"))
        .await
        .unwrap_or_default();
    let mut logs_chunks = Vec::new();
    for pod in &job_pods {
        let pod_name = pod.get("name").and_then(Value::as_str).unwrap_or("");
        if pod_name.is_empty() {
            continue;
        }
        if let Ok(pod_log) =
            get_pod_logs(connection, namespace, pod_name, "", 500, false, true).await
        {
            logs_chunks.push(format!("--- Pod: {pod_name} ---\n{pod_log}"));
        }
    }
    let combined_logs = logs_chunks.join("\n");

    if final_status != "succeeded" {
        let tail_chars: String = combined_logs
            .chars()
            .rev()
            .take(2000)
            .collect::<Vec<char>>()
            .into_iter()
            .rev()
            .collect();
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Job {job_name} 执行未成功（状态：{final_status}）。\n{tail_chars}"),
        ));
    }

    if !clean_source_name.is_empty()
        && !options.watch_hash.trim().is_empty()
        && !options.state_annotation.trim().is_empty()
    {
        let deployment_path = workload_item_path(namespace, "Deployment", &clean_source_name)?;
        let mut annotations = Map::new();
        annotations.insert(
            options.state_annotation.trim().to_string(),
            Value::String(options.watch_hash.trim().to_string()),
        );
        connection
            .patch_json_labeled(
                &deployment_path,
                "application/strategic-merge-patch+json",
                &json!({ "metadata": { "annotations": Value::Object(annotations) } }),
                "回写源 Deployment 状态指纹",
            )
            .await?;
    }

    Ok(json!({
        "status": "succeeded",
        "job_name": job_name,
        "watch_hash": options.watch_hash,
        "logs": combined_logs
    }))
}

pub async fn list_services(
    connection: &K8sConnection,
    namespace: &str,
) -> Result<Vec<Value>, (StatusCode, String)> {
    let data = connection
        .get_json_labeled(
            &format!("/api/v1/namespaces/{}/services", encode_path_segment(namespace)),
            "获取 Service 列表",
        )
        .await?;
    Ok(data
        .get("items")
        .and_then(Value::as_array)
        .map(|entries| entries.iter().map(serialize_service).collect())
        .unwrap_or_default())
}

pub async fn list_ingresses(
    connection: &K8sConnection,
    namespace: &str,
) -> Result<Vec<Value>, (StatusCode, String)> {
    let data = connection
        .get_json_labeled(
            &format!(
                "/apis/networking.k8s.io/v1/namespaces/{}/ingresses",
                encode_path_segment(namespace)
            ),
            "获取 Ingress 列表",
        )
        .await?;
    Ok(data
        .get("items")
        .and_then(Value::as_array)
        .map(|entries| entries.iter().map(serialize_ingress).collect())
        .unwrap_or_default())
}

pub async fn list_configmaps(
    connection: &K8sConnection,
    namespace: &str,
) -> Result<Vec<Value>, (StatusCode, String)> {
    let data = connection
        .get_json_labeled(
            &format!(
                "/api/v1/namespaces/{}/configmaps",
                encode_path_segment(namespace)
            ),
            "获取 ConfigMap 列表",
        )
        .await?;
    Ok(data
        .get("items")
        .and_then(Value::as_array)
        .map(|entries| entries.iter().map(serialize_configmap).collect())
        .unwrap_or_default())
}

pub async fn update_configmap(
    connection: &K8sConnection,
    namespace: &str,
    name: &str,
    data: &BTreeMap<String, String>,
) -> Result<Value, (StatusCode, String)> {
    connection
        .patch_json_labeled(
            &format!(
                "/api/v1/namespaces/{}/configmaps/{}",
                encode_path_segment(namespace),
                encode_path_segment(name)
            ),
            "application/strategic-merge-patch+json",
            &json!({ "data": data }),
            &format!("更新 ConfigMap {name}"),
        )
        .await?;
    let keys: Vec<String> = data.keys().cloned().collect();
    Ok(json!({
        "name": name,
        "namespace": namespace,
        "keys": keys,
        "data": data
    }))
}

pub async fn list_secrets(
    connection: &K8sConnection,
    namespace: &str,
    reveal_values: bool,
) -> Result<Vec<Value>, (StatusCode, String)> {
    let data = connection
        .get_json_labeled(
            &format!("/api/v1/namespaces/{}/secrets", encode_path_segment(namespace)),
            "获取 Secret 列表",
        )
        .await?;
    Ok(data
        .get("items")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .map(|entry| serialize_secret(entry, reveal_values))
                .collect()
        })
        .unwrap_or_default())
}

pub async fn list_events(
    connection: &K8sConnection,
    namespace: &str,
    involved_name: &str,
) -> Result<Vec<Value>, (StatusCode, String)> {
    let mut path = format!("/api/v1/namespaces/{}/events", encode_path_segment(namespace));
    let trimmed_involved = involved_name.trim();
    if !trimmed_involved.is_empty() {
        path.push_str(&format!(
            "?fieldSelector={}",
            encode_query_component(&format!("involvedObject.name={trimmed_involved}"))
        ));
    }
    let data = connection
        .get_json_labeled(&path, "获取事件列表")
        .await?;
    let mut items: Vec<Value> = data
        .get("items")
        .and_then(Value::as_array)
        .map(|entries| entries.iter().map(serialize_event).collect())
        .unwrap_or_default();
    items.sort_by(|left, right| {
        right["last_timestamp"]
            .as_str()
            .unwrap_or("")
            .cmp(left["last_timestamp"].as_str().unwrap_or(""))
    });
    items.truncate(200);
    Ok(items)
}

pub async fn get_cluster_overview(
    connection: &K8sConnection,
    namespace: &str,
) -> Result<Value, (StatusCode, String)> {
    let deployments = list_workloads(connection, namespace, "Deployment").await?;
    let statefulsets = list_workloads(connection, namespace, "StatefulSet").await?;
    let daemonsets = list_workloads(connection, namespace, "DaemonSet").await?;
    let pods = list_pods(connection, namespace, "").await?;
    let events = list_events(connection, namespace, "").await?;

    let deployment_healthy = deployments
        .iter()
        .filter(|item| item["health"] == "healthy")
        .count();
    let pod_ready = pods.iter().filter(|item| item["healthy"] == true).count();
    let abnormal_pods: Vec<Value> = pods
        .iter()
        .filter(|item| item["healthy"] == false && item["phase"] != "Succeeded")
        .take(20)
        .cloned()
        .collect();
    let warning_events: Vec<Value> = events
        .into_iter()
        .filter(|event| event["type"] == "Warning")
        .collect();
    let warning_event_count = warning_events.len();
    let recent_warnings: Vec<Value> = warning_events.iter().take(10).cloned().collect();
    let top_warning_events: Vec<Value> = warning_events.into_iter().take(20).collect();

    Ok(json!({
        "namespace": namespace,
        "deployment_total": deployments.len(),
        "deployment_healthy": deployment_healthy,
        "statefulset_total": statefulsets.len(),
        "daemonset_total": daemonsets.len(),
        "pod_total": pods.len(),
        "pod_ready": pod_ready,
        "abnormal_pods": abnormal_pods,
        "warning_event_count": warning_event_count,
        "recent_warnings": recent_warnings,
        "warning_events": top_warning_events
    }))
}

pub async fn get_resource_yaml(
    connection: &K8sConnection,
    namespace: &str,
    api_version: Option<&str>,
    kind: &str,
    name: &str,
) -> Result<String, (StatusCode, String)> {
    if name.trim().is_empty() {
        return Err((StatusCode::BAD_REQUEST, "必须提供目标资源名称 name。".to_string()));
    }
    let route = resolve_resource_route(connection, api_version, kind, namespace, name).await?;
    let raw = connection
        .get_json_labeled(&route.item_path, &format!("读取 {kind}/{name} YAML"))
        .await?;
    let sanitized = sanitize_k8s_object(&raw);
    serde_yaml::to_string(&sanitized).map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("序列化 {kind}/{name} YAML 失败：{error}"),
        )
    })
}

pub async fn apply_single_document(
    connection: &K8sConnection,
    document: &Value,
    default_namespace: &str,
    dry_run: bool,
) -> Result<Value, (StatusCode, String)> {
    let mut prepared = document.clone();
    let kind = prepared
        .get("kind")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let api_version = prepared
        .get("apiVersion")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let metadata = prepared
        .as_object_mut()
        .ok_or_else(|| (StatusCode::BAD_REQUEST, "YAML 清单必须是对象。".to_string()))?
        .entry("metadata".to_string())
        .or_insert_with(|| json!({}));
    let metadata_object = metadata.as_object_mut().ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            "YAML 清单 metadata 字段必须是对象。".to_string(),
        )
    })?;
    let name = metadata_object
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if kind.is_empty() || name.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "YAML 清单必须包含 kind 与 metadata.name 字段。".to_string(),
        ));
    }
    let declared_namespace = metadata_object
        .get("namespace")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let effective_namespace = declared_namespace.unwrap_or_else(|| default_namespace.to_string());

    let route = resolve_resource_route(
        connection,
        api_version.as_deref(),
        &kind,
        &effective_namespace,
        &name,
    )
    .await?;

    let applied_namespace = if route.namespaced {
        metadata_object.insert(
            "namespace".to_string(),
            Value::String(effective_namespace.clone()),
        );
        effective_namespace
    } else {
        String::new()
    };

    let (exists, before_yaml) = match connection
        .get_json_labeled(&route.item_path, &format!("预检 {kind}/{name}"))
        .await
    {
        Ok(existing) => {
            let sanitized_before = sanitize_k8s_object(&existing);
            let serialized = serde_yaml::to_string(&sanitized_before).unwrap_or_default();
            (true, serialized)
        }
        Err((StatusCode::NOT_FOUND, _)) => (false, String::new()),
        Err(error) => return Err(error),
    };

    let dry_run_suffix = if dry_run { "?dryRun=All" } else { "" };
    let result_object = if exists {
        let patch_content_type = if route.strategic_merge {
            "application/strategic-merge-patch+json"
        } else {
            "application/merge-patch+json"
        };
        connection
            .patch_json_labeled(
                &format!("{}{dry_run_suffix}", route.item_path),
                patch_content_type,
                &prepared,
                &format!("应用 {kind}/{name}"),
            )
            .await?
    } else {
        connection
            .post_json_labeled(
                &format!("{}{dry_run_suffix}", route.collection_path),
                &prepared,
                &format!("应用 {kind}/{name}"),
            )
            .await?
    };

    let sanitized_after = sanitize_k8s_object(&result_object);
    let after_yaml = serde_yaml::to_string(&sanitized_after).unwrap_or_default();
    let diff = build_unified_diff(
        &before_yaml,
        &after_yaml,
        &format!("{kind}/{name} (当前)"),
        &format!("{kind}/{name} (变更后)"),
    );

    Ok(json!({
        "kind": route.canonical_kind,
        "name": name,
        "namespace": applied_namespace,
        "operation": if exists { "update" } else { "create" },
        "dry_run": dry_run,
        "diff": diff,
        "before_yaml": before_yaml,
        "after_yaml": after_yaml
    }))
}

pub async fn apply_manifest_yaml(
    connection: &K8sConnection,
    default_namespace: &str,
    manifest_yaml: &str,
    dry_run: bool,
) -> Result<Vec<Value>, (StatusCode, String)> {
    let documents = parse_yaml_documents(manifest_yaml)?;
    let mut results = Vec::with_capacity(documents.len());
    for document in &documents {
        results.push(apply_single_document(connection, document, default_namespace, dry_run).await?);
    }
    Ok(results)
}

pub async fn delete_manifest_yaml(
    connection: &K8sConnection,
    default_namespace: &str,
    manifest_yaml: &str,
) -> Result<Vec<Value>, (StatusCode, String)> {
    let documents = parse_yaml_documents(manifest_yaml)?;
    let mut results = Vec::with_capacity(documents.len());
    for document in &documents {
        let kind = document
            .get("kind")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let api_version = document
            .get("apiVersion")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let name = document
            .pointer("/metadata/name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if kind.is_empty() || name.is_empty() {
            return Err((
                StatusCode::BAD_REQUEST,
                "YAML 清单必须包含 kind 与 metadata.name 字段。".to_string(),
            ));
        }
        let namespace = document
            .pointer("/metadata/namespace")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(default_namespace);
        let route = resolve_resource_route(connection, api_version, kind, namespace, name).await?;
        let delete_body = if route.canonical_kind == "Job" {
            Some(json!({ "propagationPolicy": "Background" }))
        } else {
            None
        };
        let deleted = match connection
            .delete_json_labeled(
                &route.item_path,
                delete_body.as_ref(),
                &format!("删除 {kind}/{name}"),
            )
            .await
        {
            Ok(_) => true,
            Err((StatusCode::NOT_FOUND, _)) => false,
            Err(error) => return Err(error),
        };
        results.push(json!({
            "kind": route.canonical_kind,
            "name": name,
            "namespace": if route.namespaced { namespace } else { "" },
            "deleted": deleted
        }));
    }
    Ok(results)
}

pub async fn delete_resource(
    connection: &K8sConnection,
    namespace: &str,
    api_version: Option<&str>,
    kind: &str,
    name: &str,
) -> Result<Value, (StatusCode, String)> {
    let route = resolve_resource_route(connection, api_version, kind, namespace, name).await?;
    let delete_body = if route.canonical_kind == "Job" {
        Some(json!({ "propagationPolicy": "Background" }))
    } else {
        None
    };
    connection
        .delete_json_labeled(
            &route.item_path,
            delete_body.as_ref(),
            &format!("删除 {kind}/{name}"),
        )
        .await?;
    Ok(json!({
        "deleted": true,
        "kind": route.canonical_kind,
        "name": name,
        "namespace": if route.namespaced { namespace } else { "" }
    }))
}

pub async fn diagnose_workload(
    connection: &K8sConnection,
    cluster_slug: &str,
    namespace: &str,
    kind: &str,
    name: &str,
) -> Result<Value, (StatusCode, String)> {
    let detail = get_workload_detail(connection, namespace, kind, name).await?;
    let workload = &detail["workload"];
    let pods = detail["pods"].as_array().cloned().unwrap_or_default();
    let events = detail["events"].as_array().cloned().unwrap_or_default();
    let revisions = detail["revisions"].as_array().cloned().unwrap_or_default();

    let warning_events: Vec<Value> = events
        .into_iter()
        .filter(|event| event.get("type").and_then(Value::as_str) == Some("Warning"))
        .take(15)
        .collect();
    let abnormal_pods: Vec<Value> = pods
        .into_iter()
        .filter(|pod| pod.get("healthy").and_then(Value::as_bool) != Some(true))
        .collect();

    let health = workload
        .get("health")
        .and_then(Value::as_str)
        .unwrap_or("degraded");
    let ready_replicas = workload
        .get("ready_replicas")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let desired_replicas = workload
        .get("desired_replicas")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let canonical = workload
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or(kind);

    let mut findings = Vec::new();
    let mut suggestions = Vec::new();
    let mut error_logs = Vec::new();

    if health == "healthy" {
        findings.push(format!(
            "工作负载 {canonical}/{name} 当前健康（{ready_replicas}/{desired_replicas} Ready）。"
        ));
    } else {
        findings.push(format!(
            "工作负载 {canonical}/{name} 处于异常或变更状态（{ready_replicas}/{desired_replicas} Ready）。"
        ));
    }

    for pod in abnormal_pods.iter().take(3) {
        let pod_name = pod.get("name").and_then(Value::as_str).unwrap_or("");
        let pod_status = pod.get("status").and_then(Value::as_str).unwrap_or("Unknown");
        let restarts = pod.get("restarts").and_then(Value::as_i64).unwrap_or(0);

        if let Some(last_term) = pod.get("last_termination").filter(|value| value.is_object()) {
            if last_term.get("reason").and_then(Value::as_str) == Some("OOMKilled") {
                let container = last_term
                    .get("container")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let exit_code = last_term
                    .get("exit_code")
                    .and_then(Value::as_i64)
                    .unwrap_or(137);
                findings.push(format!(
                    "Pod {pod_name} 容器 {container} 因内存超限触发 OOMKilled（Exit Code {exit_code}）。"
                ));
                suggestions.push(
                    "建议适当提高容器 limits.memory 配置，或回滚至上一个稳定 Revision。"
                        .to_string(),
                );
            } else {
                findings.push(format!(
                    "Pod {pod_name} 当前状态为 {pod_status}（累计重启 {restarts} 次）。"
                ));
            }
        } else if matches!(pod_status, "ImagePullBackOff" | "ErrImagePull") {
            findings.push(format!("Pod {pod_name} 拉取镜像失败（{pod_status}）。"));
            suggestions.push(
                "请核查目标镜像 Tag 是否存在、CPU 架构是否匹配以及命名空间下 imagePullSecrets 是否有效。"
                    .to_string(),
            );
        } else {
            findings.push(format!(
                "Pod {pod_name} 当前状态为 {pod_status}（累计重启 {restarts} 次）。"
            ));
        }

        if let Some(conditions) = pod.get("conditions").and_then(Value::as_array) {
            for condition in conditions {
                if condition.get("status").and_then(Value::as_str) == Some("False") {
                    let message = condition.get("message").and_then(Value::as_str).unwrap_or("");
                    let reason = condition.get("reason").and_then(Value::as_str).unwrap_or("");
                    if !message.is_empty() && matches!(reason, "Unschedulable" | "ContainersNotReady") {
                        findings.push(format!("Pod {pod_name} 条件异常（{reason}）：{message}"));
                    }
                }
            }
        }

        let first_container = pod
            .pointer("/containers/0/name")
            .and_then(Value::as_str)
            .unwrap_or("");
        if let Ok(log_text) = get_pod_logs(
            connection,
            namespace,
            pod_name,
            first_container,
            80,
            restarts > 0,
            true,
        )
        .await
        {
            let tail: String = log_text
                .chars()
                .rev()
                .take(2000)
                .collect::<Vec<char>>()
                .into_iter()
                .rev()
                .collect();
            error_logs.push(json!({
                "pod": pod_name,
                "container": first_container,
                "tail": tail
            }));
        }
    }

    if suggestions.is_empty() && !abnormal_pods.is_empty() {
        suggestions.push(
            "建议查看最新异常 Pod 日志与 Warning 事件，确认启动配置或依赖连通性。".to_string(),
        );
    }

    let mut deduped_suggestions = Vec::new();
    for suggestion in suggestions {
        if !deduped_suggestions.contains(&suggestion) {
            deduped_suggestions.push(suggestion);
        }
    }

    let rollback_candidate = revisions.get(1).cloned().unwrap_or(Value::Null);
    let summary = findings.first().cloned().unwrap_or_default();

    Ok(json!({
        "cluster": cluster_slug,
        "namespace": namespace,
        "kind": canonical,
        "name": name,
        "healthy": health == "healthy",
        "health": health,
        "ready": format!("{ready_replicas}/{desired_replicas}"),
        "summary": summary,
        "findings": findings,
        "suggestions": deduped_suggestions,
        "abnormal_pods": abnormal_pods,
        "warning_events": warning_events,
        "error_logs": error_logs,
        "rollback_candidate": rollback_candidate
    }))
}

pub async fn ensure_namespace(
    connection: &K8sConnection,
    namespace: &str,
    labels: Option<&BTreeMap<String, String>>,
    annotations: Option<&BTreeMap<String, String>>,
) -> Result<Value, (StatusCode, String)> {
    let target = namespace.trim();
    if target.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "命名空间名称不能为空。".to_string()));
    }
    let mut metadata = Map::new();
    metadata.insert("name".to_string(), Value::String(target.to_string()));
    if let Some(label_map) = labels.filter(|items| !items.is_empty()) {
        metadata.insert("labels".to_string(), json!(label_map));
    }
    if let Some(annotation_map) = annotations.filter(|items| !items.is_empty()) {
        metadata.insert("annotations".to_string(), json!(annotation_map));
    }
    let item_path = format!("/api/v1/namespaces/{}", encode_path_segment(target));
    let exists = match connection
        .get_json_labeled(&item_path, &format!("检查命名空间 {target}"))
        .await
    {
        Ok(_) => true,
        Err((StatusCode::NOT_FOUND, _)) => false,
        Err(error) => return Err(error),
    };
    let operation = if exists {
        if labels.is_some_and(|items| !items.is_empty())
            || annotations.is_some_and(|items| !items.is_empty())
        {
            connection
                .patch_json_labeled(
                    &item_path,
                    "application/strategic-merge-patch+json",
                    &json!({ "metadata": Value::Object(metadata) }),
                    &format!("更新命名空间 {target}"),
                )
                .await?;
        }
        "update"
    } else {
        connection
            .post_json_labeled(
                "/api/v1/namespaces",
                &json!({
                    "apiVersion": "v1",
                    "kind": "Namespace",
                    "metadata": Value::Object(metadata)
                }),
                &format!("创建命名空间 {target}"),
            )
            .await?;
        "create"
    };
    Ok(json!({ "namespace": target, "operation": operation }))
}

pub async fn delete_namespace(
    connection: &K8sConnection,
    namespace: &str,
) -> Result<Value, (StatusCode, String)> {
    let target = assert_deletable_namespace(namespace)?;
    let deleted = match connection
        .delete_json_labeled(
            &format!("/api/v1/namespaces/{}", encode_path_segment(&target)),
            None,
            &format!("删除命名空间 {target}"),
        )
        .await
    {
        Ok(_) => true,
        Err((StatusCode::NOT_FOUND, _)) => false,
        Err(error) => return Err(error),
    };
    Ok(json!({ "namespace": target, "deleted": deleted }))
}

pub async fn upsert_image_pull_secret(
    connection: &K8sConnection,
    cluster_slug: &str,
    namespace: &str,
    secret_name: &str,
    registry: &str,
    username: &str,
    password: &str,
) -> Result<Value, (StatusCode, String)> {
    let auth_token = STANDARD.encode(format!("{username}:{password}"));
    let docker_config = json!({
        "auths": {
            registry: {
                "username": username,
                "password": password,
                "auth": auth_token
            }
        }
    });
    let encoded_config = STANDARD.encode(docker_config.to_string().as_bytes());
    let body = json!({
        "apiVersion": "v1",
        "kind": "Secret",
        "metadata": { "name": secret_name, "namespace": namespace },
        "type": "kubernetes.io/dockerconfigjson",
        "data": { ".dockerconfigjson": encoded_config }
    });
    let collection_path = format!(
        "/api/v1/namespaces/{}/secrets",
        encode_path_segment(namespace)
    );
    let item_path = format!("{collection_path}/{}", encode_path_segment(secret_name));
    let exists = match connection
        .get_json_labeled(&item_path, &format!("检查镜像拉取密钥 {secret_name}"))
        .await
    {
        Ok(_) => true,
        Err((StatusCode::NOT_FOUND, _)) => false,
        Err(error) => return Err(error),
    };
    let operation = if exists {
        connection
            .patch_json_labeled(
                &item_path,
                "application/strategic-merge-patch+json",
                &body,
                &format!("更新镜像拉取密钥 {secret_name}"),
            )
            .await?;
        "updated"
    } else {
        connection
            .post_json_labeled(
                &collection_path,
                &body,
                &format!("创建镜像拉取密钥 {secret_name}"),
            )
            .await?;
        "created"
    };
    Ok(json!({
        "cluster": cluster_slug,
        "namespace": namespace,
        "secret_name": secret_name,
        "registry": registry,
        "operation": operation
    }))
}

pub async fn find_workloads_using_image(
    state: &K8sPluginState,
    image_query: &str,
) -> Result<Vec<Value>, (StatusCode, String)> {
    let needle = image_query.trim();
    if needle.is_empty() {
        return Ok(Vec::new());
    }
    let clusters = fetch_enabled_clusters(&state.pool).await?;
    let mut matches = Vec::new();
    for cluster in clusters {
        let Ok(connection) = state.build_k8s_connection(&cluster).await else {
            continue;
        };
        for (kind, path) in [
            ("Deployment", "/apis/apps/v1/deployments"),
            ("StatefulSet", "/apis/apps/v1/statefulsets"),
            ("DaemonSet", "/apis/apps/v1/daemonsets"),
        ] {
            let Ok(data) = connection.get_json(path).await else {
                continue;
            };
            let Some(items) = data.get("items").and_then(Value::as_array) else {
                continue;
            };
            for item in items {
                let summary = serialize_workload(item, kind);
                let matched_images: Vec<String> = summary["images"]
                    .as_array()
                    .map(|images| {
                        images
                            .iter()
                            .filter_map(Value::as_str)
                            .filter(|image| image.contains(needle))
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                if !matched_images.is_empty() {
                    matches.push(json!({
                        "cluster_id": cluster.id,
                        "cluster_slug": cluster.slug,
                        "cluster_name": cluster.name,
                        "environment": cluster.environment,
                        "namespace": summary["namespace"],
                        "kind": kind,
                        "name": summary["name"],
                        "ready": format!(
                            "{}/{}",
                            summary["ready_replicas"].as_i64().unwrap_or(0),
                            summary["desired_replicas"].as_i64().unwrap_or(0)
                        ),
                        "images": matched_images
                    }));
                }
            }
        }
    }
    Ok(matches)
}

pub async fn list_custom_objects(
    connection: &K8sConnection,
    namespace: &str,
    group: &str,
    version: &str,
    plural: &str,
    label_selector: &str,
    field_selector: &str,
) -> Result<Vec<Value>, (StatusCode, String)> {
    let mut path = format!(
        "/apis/{group}/{version}/namespaces/{}/{}",
        encode_path_segment(namespace),
        encode_path_segment(plural)
    );
    let mut params = Vec::new();
    if !label_selector.trim().is_empty() {
        params.push(format!(
            "labelSelector={}",
            encode_query_component(label_selector.trim())
        ));
    }
    if !field_selector.trim().is_empty() {
        params.push(format!(
            "fieldSelector={}",
            encode_query_component(field_selector.trim())
        ));
    }
    if !params.is_empty() {
        path.push('?');
        path.push_str(&params.join("&"));
    }
    let data = connection
        .get_json_labeled(
            &path,
            &format!("获取自定义资源 {group}/{version}/{plural} 列表"),
        )
        .await?;
    Ok(data
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

pub async fn get_custom_object(
    connection: &K8sConnection,
    namespace: &str,
    group: &str,
    version: &str,
    plural: &str,
    name: &str,
) -> Result<Value, (StatusCode, String)> {
    let path = format!(
        "/apis/{group}/{version}/namespaces/{}/{}/{}",
        encode_path_segment(namespace),
        encode_path_segment(plural),
        encode_path_segment(name)
    );
    connection
        .get_json_labeled(&path, &format!("获取自定义资源 {plural}/{name}"))
        .await
}

pub async fn apply_custom_object(
    connection: &K8sConnection,
    namespace: &str,
    group: &str,
    version: &str,
    plural: &str,
    name: &str,
    body: &Value,
) -> Result<Value, (StatusCode, String)> {
    let collection_path = format!(
        "/apis/{group}/{version}/namespaces/{}/{}",
        encode_path_segment(namespace),
        encode_path_segment(plural)
    );
    let item_path = format!("{collection_path}/{}", encode_path_segment(name));
    let exists = match connection
        .get_json_labeled(&item_path, &format!("预检自定义资源 {plural}/{name}"))
        .await
    {
        Ok(_) => true,
        Err((StatusCode::NOT_FOUND, _)) => false,
        Err(error) => return Err(error),
    };
    let (operation, object) = if exists {
        let updated = connection
            .patch_json_labeled(
                &item_path,
                "application/merge-patch+json",
                body,
                &format!("应用自定义资源 {plural}/{name}"),
            )
            .await?;
        ("update", updated)
    } else {
        let created = connection
            .post_json_labeled(
                &collection_path,
                body,
                &format!("应用自定义资源 {plural}/{name}"),
            )
            .await?;
        ("create", created)
    };
    Ok(json!({
        "group": group,
        "version": version,
        "plural": plural,
        "namespace": namespace,
        "name": name,
        "operation": operation,
        "object": object
    }))
}

pub async fn delete_custom_object(
    connection: &K8sConnection,
    namespace: &str,
    group: &str,
    version: &str,
    plural: &str,
    name: &str,
) -> Result<Value, (StatusCode, String)> {
    let item_path = format!(
        "/apis/{group}/{version}/namespaces/{}/{}/{}",
        encode_path_segment(namespace),
        encode_path_segment(plural),
        encode_path_segment(name)
    );
    let deleted = match connection
        .delete_json_labeled(&item_path, None, &format!("删除自定义资源 {plural}/{name}"))
        .await
    {
        Ok(_) => true,
        Err((StatusCode::NOT_FOUND, _)) => false,
        Err(error) => return Err(error),
    };
    Ok(json!({
        "group": group,
        "version": version,
        "plural": plural,
        "namespace": namespace,
        "name": name,
        "deleted": deleted
    }))
}

pub async fn has_crd(
    connection: &K8sConnection,
    group: &str,
    version: &str,
    plural: &str,
) -> Result<bool, (StatusCode, String)> {
    let path = format!("/apis/{group}/{version}/{plural}?limit=1");
    match connection
        .get_json_labeled(&path, &format!("检测自定义资源 {group}/{version}/{plural}"))
        .await
    {
        Ok(_) => Ok(true),
        Err((StatusCode::NOT_FOUND, _)) | Err((StatusCode::METHOD_NOT_ALLOWED, _)) => Ok(false),
        Err(error) => Err(error),
    }
}

pub async fn proxy_service_request(
    connection: &K8sConnection,
    namespace: &str,
    service_name: &str,
    port: &str,
    path: &str,
    scheme: &str,
    method: &str,
    query_parameters: Option<&Value>,
    headers: Option<&Map<String, Value>>,
    body: Option<&Value>,
    timeout_seconds: u64,
) -> Result<Value, (StatusCode, String)> {
    let normalized_scheme = if scheme.trim().is_empty() {
        "http".to_string()
    } else {
        scheme.trim().to_ascii_lowercase()
    };
    let normalized_path = path.trim_start_matches('/');
    let mut target_url = format!(
        "{}/api/v1/namespaces/{}/services/{}:{}:{}/proxy/{}",
        connection.endpoint.api_server,
        encode_path_segment(namespace),
        normalized_scheme,
        encode_path_segment(service_name),
        port.trim(),
        normalized_path
    );
    let mut query_pairs: Vec<(String, String)> = Vec::new();
    if let Some(raw_query) = query_parameters {
        if let Some(map) = raw_query.as_object() {
            for (key, value) in map {
                if value.is_null() {
                    continue;
                }
                if let Some(array) = value.as_array() {
                    for entry in array {
                        query_pairs.push((key.clone(), json_scalar_to_string(entry)));
                    }
                } else {
                    query_pairs.push((key.clone(), json_scalar_to_string(value)));
                }
            }
        } else if let Some(array) = raw_query.as_array() {
            for pair in array {
                if let Some(items) = pair.as_array() {
                    if items.len() == 2 {
                        query_pairs.push((
                            json_scalar_to_string(&items[0]),
                            json_scalar_to_string(&items[1]),
                        ));
                    }
                }
            }
        }
    }
    if !query_pairs.is_empty() {
        let encoded_query: Vec<String> = query_pairs
            .iter()
            .map(|(key, value)| {
                format!(
                    "{}={}",
                    encode_query_component(key),
                    encode_query_component(value)
                )
            })
            .collect();
        target_url.push('?');
        target_url.push_str(&encoded_query.join("&"));
    }

    let reqwest_method = reqwest::Method::from_bytes(method.trim().to_ascii_uppercase().as_bytes())
        .map_err(|_| {
            (
                StatusCode::BAD_REQUEST,
                format!("不支持的代理请求方法：{method}"),
            )
        })?;

    let mut request = connection
        .apply_auth(connection.client.request(reqwest_method, &target_url))
        .header("Accept", "application/json, text/plain, */*")
        .timeout(Duration::from_secs(timeout_seconds.clamp(1, 120)));

    if let Some(header_map) = headers {
        for (key, value) in header_map {
            if !value.is_null() {
                request = request.header(key.as_str(), json_scalar_to_string(value));
            }
        }
    }
    if let Some(body_value) = body.filter(|value| !value.is_null()) {
        if let Some(text) = body_value.as_str() {
            request = request.body(text.to_string());
        } else {
            request = request.json(body_value);
        }
    }

    let response = request.send().await.map_err(|error| {
        (
            StatusCode::BAD_GATEWAY,
            format!("代理访问服务 {namespace}/{service_name}:{port} 失败：{error}"),
        )
    })?;
    let status_code = response.status().as_u16();
    let mut response_headers = Map::new();
    for (name, value) in response.headers() {
        if let Ok(text) = value.to_str() {
            response_headers.insert(name.as_str().to_string(), Value::String(text.to_string()));
        }
    }
    let response_body = response.text().await.unwrap_or_default();
    Ok(json!({
        "status": status_code,
        "headers": Value::Object(response_headers),
        "body": response_body
    }))
}

fn json_scalar_to_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

pub async fn get_cluster_capacity_metrics(
    connection: &K8sConnection,
) -> Result<Value, (StatusCode, String)> {
    let nodes_response = connection
        .get_json_labeled("/api/v1/nodes", "采集集群容量与资源占用指标")
        .await?;
    let pods_response = connection
        .get_json_labeled("/api/v1/pods", "采集集群容量与资源占用指标")
        .await?;

    let mut metrics_by_node: HashMap<String, (i64, i64)> = HashMap::new();
    if let Ok(metrics_response) = connection
        .get_json("/apis/metrics.k8s.io/v1beta1/nodes")
        .await
    {
        if let Some(items) = metrics_response.get("items").and_then(Value::as_array) {
            for item in items {
                let node_name = item
                    .pointer("/metadata/name")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if !node_name.is_empty() {
                    let cpu_m = parse_cpu_millicores(
                        item.pointer("/usage/cpu").and_then(Value::as_str).unwrap_or(""),
                    );
                    let mem_mib = parse_memory_mib(
                        item.pointer("/usage/memory")
                            .and_then(Value::as_str)
                            .unwrap_or(""),
                    );
                    metrics_by_node.insert(node_name.to_string(), (cpu_m, mem_mib));
                }
            }
        }
    }
    let metrics_available = !metrics_by_node.is_empty();

    let mut nodes_summary = Vec::new();
    let mut total_cpu_millicores = 0i64;
    let mut total_memory_mib = 0i64;
    let mut total_pods_allocatable = 0i64;
    let mut actual_cpu_millicores = 0i64;
    let mut actual_memory_mib = 0i64;
    let mut ready_schedulable_nodes = 0i64;
    let mut architectures = BTreeSet::new();

    if let Some(nodes) = nodes_response.get("items").and_then(Value::as_array) {
        for node in nodes {
            let name = node
                .pointer("/metadata/name")
                .and_then(Value::as_str)
                .unwrap_or("");
            let ready = node
                .pointer("/status/conditions")
                .and_then(Value::as_array)
                .is_some_and(|conditions| {
                    conditions.iter().any(|condition| {
                        condition.get("type").and_then(Value::as_str) == Some("Ready")
                            && condition.get("status").and_then(Value::as_str) == Some("True")
                    })
                });
            let unschedulable = node
                .pointer("/spec/unschedulable")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let schedulable = ready && !unschedulable;
            let node_cpu_m = parse_cpu_millicores(
                node.pointer("/status/allocatable/cpu")
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            );
            let node_mem_mib = parse_memory_mib(
                node.pointer("/status/allocatable/memory")
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            );
            let node_pods = node
                .pointer("/status/allocatable/pods")
                .and_then(Value::as_str)
                .and_then(|text| text.trim().parse::<i64>().ok())
                .unwrap_or(0);
            let architecture = node
                .pointer("/status/nodeInfo/architecture")
                .and_then(Value::as_str)
                .unwrap_or("");
            if !architecture.is_empty() {
                architectures.insert(architecture.to_string());
            }
            let usage = metrics_by_node.get(name).copied();
            if schedulable {
                ready_schedulable_nodes += 1;
                total_cpu_millicores += node_cpu_m;
                total_memory_mib += node_mem_mib;
                total_pods_allocatable += node_pods;
                if let Some((used_cpu, used_mem)) = usage {
                    actual_cpu_millicores += used_cpu;
                    actual_memory_mib += used_mem;
                }
            }
            nodes_summary.push(json!({
                "name": name,
                "ready": ready,
                "schedulable": schedulable,
                "architecture": architecture,
                "cpu_allocatable_millicores": node_cpu_m,
                "memory_allocatable_mib": node_mem_mib,
                "pods_allocatable": node_pods,
                "cpu_usage_millicores": usage.map(|item| item.0),
                "memory_usage_mib": usage.map(|item| item.1)
            }));
        }
    }

    let mut requested_by_namespace: BTreeMap<String, (i64, i64, i64)> = BTreeMap::new();
    let mut total_requested_cpu = 0i64;
    let mut total_requested_mem = 0i64;
    let mut total_active_pods = 0i64;

    if let Some(pods) = pods_response.get("items").and_then(Value::as_array) {
        for pod in pods {
            let phase = pod
                .pointer("/status/phase")
                .and_then(Value::as_str)
                .unwrap_or("");
            if matches!(phase, "Succeeded" | "Failed") {
                continue;
            }
            let namespace = pod
                .pointer("/metadata/namespace")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .unwrap_or("default")
                .to_string();
            let mut pod_cpu_m = 0i64;
            let mut pod_mem_mib = 0i64;
            if let Some(containers) = pod.pointer("/spec/containers").and_then(Value::as_array) {
                for container in containers {
                    pod_cpu_m += parse_cpu_millicores(
                        container
                            .pointer("/resources/requests/cpu")
                            .and_then(Value::as_str)
                            .unwrap_or(""),
                    );
                    pod_mem_mib += parse_memory_mib(
                        container
                            .pointer("/resources/requests/memory")
                            .and_then(Value::as_str)
                            .unwrap_or(""),
                    );
                }
            }
            let entry = requested_by_namespace
                .entry(namespace)
                .or_insert((0, 0, 0));
            entry.0 += pod_cpu_m;
            entry.1 += pod_mem_mib;
            entry.2 += 1;
            total_requested_cpu += pod_cpu_m;
            total_requested_mem += pod_mem_mib;
            total_active_pods += 1;
        }
    }

    let mut namespace_map = Map::new();
    for (namespace, (cpu_m, mem_mib, pods_count)) in requested_by_namespace {
        namespace_map.insert(
            namespace,
            json!({
                "cpu_millicores": cpu_m,
                "memory_mib": mem_mib,
                "pods": pods_count
            }),
        );
    }

    Ok(json!({
        "node_count": nodes_summary.len(),
        "ready_schedulable_nodes": ready_schedulable_nodes,
        "architectures": architectures.into_iter().collect::<Vec<String>>(),
        "metrics_available": metrics_available,
        "total_cpu_millicores": total_cpu_millicores,
        "total_memory_mib": total_memory_mib,
        "total_pods_allocatable": total_pods_allocatable,
        "requested_cpu_millicores": total_requested_cpu,
        "requested_memory_mib": total_requested_mem,
        "active_pods": total_active_pods,
        "actual_cpu_millicores": if metrics_available { Value::from(actual_cpu_millicores) } else { Value::Null },
        "actual_memory_mib": if metrics_available { Value::from(actual_memory_mib) } else { Value::Null },
        "requested_by_namespace": Value::Object(namespace_map),
        "nodes": nodes_summary
    }))
}
