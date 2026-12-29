use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use crate::auth::{
    AuthenticatedCaller, assert_namespace_allowed, authenticate_request, filter_allowed_namespaces,
    parse_optional_project_id, require_k8s_permission, resolve_effective_namespace,
    verify_internal_token,
};
use crate::k8s_client::{
    diagnose_workload, get_pod_logs, get_resource_yaml, list_events, list_namespaces, list_pods,
    list_workloads, restart_workload, scale_workload,
};
use crate::{
    K8sPluginState, error_response, fetch_cluster_by_reference, fetch_visible_enabled_clusters,
};

fn argument_str(arguments: &Value, primary: &str, fallback: Option<&str>) -> String {
    arguments
        .get(primary)
        .or_else(|| fallback.and_then(|key| arguments.get(key)))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string()
}

fn argument_bool(arguments: &Value, key: &str, default_value: bool) -> bool {
    match arguments.get(key) {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(text)) => matches!(
            text.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Some(Value::Number(number)) => number.as_i64().unwrap_or(0) != 0,
        _ => default_value,
    }
}

pub async fn internal_call_mcp(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(tool_name): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    if let Err((status, message)) = verify_internal_token(&headers, &state.internal_token) {
        return error_response(status, message);
    }
    let caller = match authenticate_request(&state.pool, &headers).await {
        Ok(authenticated) => authenticated,
        Err((status, message)) => return error_response(status, message),
    };
    let arguments = body.get("arguments").cloned().unwrap_or_else(|| json!({}));
    let project_id = match parse_optional_project_id(None, Some(&arguments)) {
        Ok(resolved) => resolved,
        Err((status, message)) => return error_response(status, message),
    };

    let result = match tool_name.as_str() {
        "k8s_list_clusters" => mcp_list_clusters(&state, &caller, project_id).await,
        "k8s_list_namespaces" => mcp_list_namespaces(&state, &caller, project_id, &arguments).await,
        "k8s_list_workloads" => mcp_list_workloads(&state, &caller, project_id, &arguments).await,
        "k8s_list_pods" => mcp_list_pods(&state, &caller, project_id, &arguments).await,
        "k8s_get_pod_logs" => mcp_get_pod_logs(&state, &caller, project_id, &arguments).await,
        "k8s_describe_resource" => {
            mcp_describe_resource(&state, &caller, project_id, &arguments).await
        }
        "k8s_diagnose_workload" => {
            mcp_diagnose_workload(&state, &caller, project_id, &arguments).await
        }
        "k8s_rollout_restart" => {
            mcp_rollout_restart(&state, &caller, project_id, &arguments).await
        }
        "k8s_scale_workload" => mcp_scale_workload(&state, &caller, project_id, &arguments).await,
        other => Err((
            StatusCode::NOT_FOUND,
            format!("未知 Kubernetes MCP 工具：{other}"),
        )),
    };

    match result {
        Ok(payload) => Json(payload).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

async fn mcp_list_clusters(
    state: &K8sPluginState,
    caller: &AuthenticatedCaller,
    project_id: Option<i64>,
) -> Result<Value, (StatusCode, String)> {
    require_k8s_permission(&state.pool, caller, "k8s.view", project_id).await?;
    let clusters = fetch_visible_enabled_clusters(&state.pool, caller, project_id).await?;
    let serialized: Vec<Value> = clusters
        .into_iter()
        .map(|item| {
            json!({
                "id": item.id,
                "slug": item.slug,
                "name": item.name,
                "environment": item.environment,
                "default_namespace": item.default_namespace,
                "allow_ai_write": item.allow_ai_write,
                "version": item.last_version
            })
        })
        .collect();
    Ok(json!({ "clusters": serialized }))
}

async fn mcp_list_namespaces(
    state: &K8sPluginState,
    caller: &AuthenticatedCaller,
    project_id: Option<i64>,
    arguments: &Value,
) -> Result<Value, (StatusCode, String)> {
    require_k8s_permission(&state.pool, caller, "k8s.view", project_id).await?;
    let cluster = fetch_cluster_by_reference(&state.pool, arguments).await?;
    if !cluster.enabled {
        return Err((
            StatusCode::FORBIDDEN,
            "目标 Kubernetes 集群已停用。".to_string(),
        ));
    }
    let connection = state.build_k8s_connection(&cluster).await?;
    let all_namespaces = list_namespaces(&connection).await?;
    let allowed =
        filter_allowed_namespaces(&state.pool, caller, &cluster, all_namespaces, project_id)
            .await?;
    Ok(json!({
        "cluster": cluster.slug,
        "namespaces": allowed
    }))
}

async fn mcp_list_workloads(
    state: &K8sPluginState,
    caller: &AuthenticatedCaller,
    project_id: Option<i64>,
    arguments: &Value,
) -> Result<Value, (StatusCode, String)> {
    require_k8s_permission(&state.pool, caller, "k8s.view", project_id).await?;
    let cluster = fetch_cluster_by_reference(&state.pool, arguments).await?;
    let requested_ns = argument_str(arguments, "namespace", None);
    let namespace = resolve_effective_namespace(
        &state.pool,
        &cluster,
        (!requested_ns.is_empty()).then_some(requested_ns.as_str()),
        project_id,
    )
    .await?;
    let kind = {
        let raw = argument_str(arguments, "kind", None);
        if raw.is_empty() {
            "Deployment".to_string()
        } else {
            raw
        }
    };
    assert_namespace_allowed(
        &state.pool,
        Some(caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await?;
    let connection = state.build_k8s_connection(&cluster).await?;
    let items = list_workloads(&connection, &namespace, &kind).await?;
    Ok(json!({
        "cluster": cluster.slug,
        "namespace": namespace,
        "kind": kind,
        "items": items
    }))
}

async fn mcp_list_pods(
    state: &K8sPluginState,
    caller: &AuthenticatedCaller,
    project_id: Option<i64>,
    arguments: &Value,
) -> Result<Value, (StatusCode, String)> {
    require_k8s_permission(&state.pool, caller, "k8s.view", project_id).await?;
    let cluster = fetch_cluster_by_reference(&state.pool, arguments).await?;
    let requested_ns = argument_str(arguments, "namespace", None);
    let namespace = resolve_effective_namespace(
        &state.pool,
        &cluster,
        (!requested_ns.is_empty()).then_some(requested_ns.as_str()),
        project_id,
    )
    .await?;
    let label_selector = argument_str(arguments, "label_selector", None);
    assert_namespace_allowed(
        &state.pool,
        Some(caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await?;
    let connection = state.build_k8s_connection(&cluster).await?;
    let items = list_pods(&connection, &namespace, &label_selector).await?;
    Ok(json!({
        "cluster": cluster.slug,
        "namespace": namespace,
        "items": items
    }))
}

async fn mcp_get_pod_logs(
    state: &K8sPluginState,
    caller: &AuthenticatedCaller,
    project_id: Option<i64>,
    arguments: &Value,
) -> Result<Value, (StatusCode, String)> {
    require_k8s_permission(&state.pool, caller, "k8s.logs", project_id).await?;
    let cluster = fetch_cluster_by_reference(&state.pool, arguments).await?;
    let requested_ns = argument_str(arguments, "namespace", None);
    let namespace = resolve_effective_namespace(
        &state.pool,
        &cluster,
        (!requested_ns.is_empty()).then_some(requested_ns.as_str()),
        project_id,
    )
    .await?;
    let pod_name = argument_str(arguments, "pod_name", Some("pod"));
    if pod_name.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "必须提供 pod_name。".to_string()));
    }
    assert_namespace_allowed(
        &state.pool,
        Some(caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await?;
    let container = argument_str(arguments, "container", None);
    let tail_lines = arguments
        .get("tail_lines")
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
        })
        .unwrap_or(120);
    let previous = argument_bool(arguments, "previous", false);
    let timestamps = argument_bool(arguments, "timestamps", true);
    let connection = state.build_k8s_connection(&cluster).await?;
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
        "cluster": cluster.slug,
        "namespace": namespace,
        "pod": pod_name,
        "logs": logs
    }))
}

async fn mcp_describe_resource(
    state: &K8sPluginState,
    caller: &AuthenticatedCaller,
    project_id: Option<i64>,
    arguments: &Value,
) -> Result<Value, (StatusCode, String)> {
    require_k8s_permission(&state.pool, caller, "k8s.view", project_id).await?;
    let cluster = fetch_cluster_by_reference(&state.pool, arguments).await?;
    let requested_ns = argument_str(arguments, "namespace", None);
    let namespace = resolve_effective_namespace(
        &state.pool,
        &cluster,
        (!requested_ns.is_empty()).then_some(requested_ns.as_str()),
        project_id,
    )
    .await?;
    let kind = {
        let raw = argument_str(arguments, "kind", None);
        if raw.is_empty() {
            "Deployment".to_string()
        } else {
            raw
        }
    };
    let name = argument_str(arguments, "name", None);
    if name.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "必须提供目标资源名称 name。".to_string()));
    }
    let api_version = argument_str(arguments, "api_version", Some("apiVersion"));
    assert_namespace_allowed(
        &state.pool,
        Some(caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await?;
    let connection = state.build_k8s_connection(&cluster).await?;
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

async fn mcp_diagnose_workload(
    state: &K8sPluginState,
    caller: &AuthenticatedCaller,
    project_id: Option<i64>,
    arguments: &Value,
) -> Result<Value, (StatusCode, String)> {
    require_k8s_permission(&state.pool, caller, "k8s.logs", project_id).await?;
    let cluster = fetch_cluster_by_reference(&state.pool, arguments).await?;
    let requested_ns = argument_str(arguments, "namespace", None);
    let namespace = resolve_effective_namespace(
        &state.pool,
        &cluster,
        (!requested_ns.is_empty()).then_some(requested_ns.as_str()),
        project_id,
    )
    .await?;
    let kind = {
        let raw = argument_str(arguments, "kind", None);
        if raw.is_empty() {
            "Deployment".to_string()
        } else {
            raw
        }
    };
    let name = argument_str(arguments, "name", Some("workload"));
    if name.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "必须提供目标工作负载名称 name。".to_string(),
        ));
    }
    assert_namespace_allowed(
        &state.pool,
        Some(caller),
        &cluster,
        &namespace,
        project_id,
        false,
        false,
    )
    .await?;
    let connection = state.build_k8s_connection(&cluster).await?;
    diagnose_workload(&connection, &cluster.slug, &namespace, &kind, &name).await
}

async fn mcp_rollout_restart(
    state: &K8sPluginState,
    caller: &AuthenticatedCaller,
    project_id: Option<i64>,
    arguments: &Value,
) -> Result<Value, (StatusCode, String)> {
    require_k8s_permission(&state.pool, caller, "k8s.operate", project_id).await?;
    let cluster = fetch_cluster_by_reference(&state.pool, arguments).await?;
    let requested_ns = argument_str(arguments, "namespace", None);
    let namespace = resolve_effective_namespace(
        &state.pool,
        &cluster,
        (!requested_ns.is_empty()).then_some(requested_ns.as_str()),
        project_id,
    )
    .await?;
    let kind = {
        let raw = argument_str(arguments, "kind", None);
        if raw.is_empty() {
            "Deployment".to_string()
        } else {
            raw
        }
    };
    let name = argument_str(arguments, "name", Some("workload"));
    if name.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "必须提供目标工作负载名称 name。".to_string(),
        ));
    }
    assert_namespace_allowed(
        &state.pool,
        Some(caller),
        &cluster,
        &namespace,
        project_id,
        false,
        true,
    )
    .await?;
    let connection = state.build_k8s_connection(&cluster).await?;
    let result = restart_workload(&connection, &namespace, &kind, &name).await?;
    state
        .record_audit(
            Some(&cluster),
            project_id,
            Some(caller.id),
            "mcp",
            None,
            &namespace,
            &kind,
            &name,
            "mcp.restart",
            &format!("MCP 触发 {kind}/{name} 滚动重启"),
            "",
            "",
            true,
            "",
        )
        .await;
    Ok(result)
}

async fn mcp_scale_workload(
    state: &K8sPluginState,
    caller: &AuthenticatedCaller,
    project_id: Option<i64>,
    arguments: &Value,
) -> Result<Value, (StatusCode, String)> {
    require_k8s_permission(&state.pool, caller, "k8s.operate", project_id).await?;
    let cluster = fetch_cluster_by_reference(&state.pool, arguments).await?;
    let requested_ns = argument_str(arguments, "namespace", None);
    let namespace = resolve_effective_namespace(
        &state.pool,
        &cluster,
        (!requested_ns.is_empty()).then_some(requested_ns.as_str()),
        project_id,
    )
    .await?;
    let kind = {
        let raw = argument_str(arguments, "kind", None);
        if raw.is_empty() {
            "Deployment".to_string()
        } else {
            raw
        }
    };
    let name = argument_str(arguments, "name", Some("workload"));
    if name.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "必须提供目标工作负载名称 name。".to_string(),
        ));
    }
    let replicas = arguments
        .get("replicas")
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
        })
        .ok_or_else(|| (StatusCode::BAD_REQUEST, "副本数必须是有效整数。".to_string()))?;
    assert_namespace_allowed(
        &state.pool,
        Some(caller),
        &cluster,
        &namespace,
        project_id,
        false,
        true,
    )
    .await?;
    let connection = state.build_k8s_connection(&cluster).await?;
    let result = scale_workload(&connection, &namespace, &kind, &name, replicas).await?;
    state
        .record_audit(
            Some(&cluster),
            project_id,
            Some(caller.id),
            "mcp",
            None,
            &namespace,
            &kind,
            &name,
            "mcp.scale",
            &format!("MCP 调整 {kind}/{name} 副本数为 {replicas}"),
            "",
            "",
            true,
            "",
        )
        .await;
    Ok(result)
}
