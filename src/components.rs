use std::collections::BTreeMap;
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
    AuthenticatedCaller, assert_namespace_allowed, load_active_caller, verify_internal_token,
};
use crate::k8s_client::{
    RunJobOptions, apply_manifest_yaml, parse_workload_target, restart_workload, run_job,
    scale_workload, set_workload_images, undo_workload_rollout, wait_workload_ready,
};
use crate::{K8sPluginState, error_response, fetch_cluster_by_reference};

pub fn parse_component_bool(value: Option<&Value>, default_value: bool) -> bool {
    let Some(raw) = value else {
        return default_value;
    };
    match raw {
        Value::Null => default_value,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_i64().unwrap_or(0) != 0,
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                default_value
            } else {
                matches!(
                    trimmed.to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            }
        }
        _ => default_value,
    }
}

pub fn parse_component_int(
    value: Option<&Value>,
    default_value: i64,
    field_label: &str,
) -> Result<i64, (StatusCode, String)> {
    let Some(raw) = value else {
        return Ok(default_value);
    };
    match raw {
        Value::Null => Ok(default_value),
        Value::Number(number) => number.as_i64().ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                format!("参数 {field_label} 必须是有效整数。"),
            )
        }),
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                Ok(default_value)
            } else {
                trimmed.parse::<i64>().map_err(|_| {
                    (
                        StatusCode::BAD_REQUEST,
                        format!("参数 {field_label} 必须是有效整数。"),
                    )
                })
            }
        }
        _ => Err((
            StatusCode::BAD_REQUEST,
            format!("参数 {field_label} 必须是有效整数。"),
        )),
    }
}

pub fn split_shell_words(input: &str) -> Result<Vec<String>, (StatusCode, String)> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut single_quoted = false;
    let mut double_quoted = false;
    let mut escaped = false;

    for character in input.chars() {
        if escaped {
            current.push(character);
            in_token = true;
            escaped = false;
            continue;
        }
        if single_quoted {
            if character == '\'' {
                single_quoted = false;
            } else {
                current.push(character);
            }
            in_token = true;
            continue;
        }
        if double_quoted {
            match character {
                '"' => double_quoted = false,
                '\\' => escaped = true,
                _ => current.push(character),
            }
            in_token = true;
            continue;
        }
        match character {
            '\\' => {
                escaped = true;
                in_token = true;
            }
            '\'' => {
                single_quoted = true;
                in_token = true;
            }
            '"' => {
                double_quoted = true;
                in_token = true;
            }
            c if c.is_whitespace() => {
                if in_token {
                    words.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            _ => {
                current.push(character);
                in_token = true;
            }
        }
    }

    if single_quoted || double_quoted {
        return Err((StatusCode::BAD_REQUEST, "命令行参数存在未闭合的引号。".to_string()));
    }
    if escaped {
        current.push('\\');
    }
    if in_token {
        words.push(current);
    }
    Ok(words)
}

pub fn parse_component_string_list(
    value: Option<&Value>,
) -> Result<Option<Vec<String>>, (StatusCode, String)> {
    let Some(raw) = value else {
        return Ok(None);
    };
    match raw {
        Value::Null => Ok(None),
        Value::Array(items) => {
            let converted: Vec<String> = items
                .iter()
                .map(|item| match item {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                })
                .collect();
            Ok(Some(converted))
        }
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            if trimmed.starts_with('[') {
                let parsed: Value = serde_json::from_str(trimmed).map_err(|error| {
                    (
                        StatusCode::BAD_REQUEST,
                        format!("解析参数数组 JSON 失败：{error}"),
                    )
                })?;
                if let Some(items) = parsed.as_array() {
                    let converted: Vec<String> = items
                        .iter()
                        .map(|item| match item {
                            Value::String(entry) => entry.clone(),
                            other => other.to_string(),
                        })
                        .collect();
                    return Ok(Some(converted));
                }
            }
            Ok(Some(split_shell_words(trimmed)?))
        }
        other => Ok(Some(vec![other.to_string()])),
    }
}

struct TaskExecutionContext {
    task_id: Option<i64>,
    project_id: Option<i64>,
    operator: Option<AuthenticatedCaller>,
}

async fn resolve_task_context(
    state: &K8sPluginState,
    context: &Value,
) -> TaskExecutionContext {
    let pipeline_id = context
        .get("tn_pipeline_id")
        .or_else(|| context.get("root_pipeline_id"))
        .or_else(|| context.get("pipeline_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());

    let explicit_task_id = context.get("task_id").and_then(|value| {
        value
            .as_i64()
            .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
    });
    let explicit_project_id = context.get("project_id").and_then(|value| {
        value
            .as_i64()
            .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
    });
    let explicit_operator_id = context
        .get("operator_id")
        .or_else(|| context.get("created_by_id"))
        .or_else(|| context.get("user_id"))
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
        });

    let mut task_id = explicit_task_id;
    let mut project_id = explicit_project_id;
    let mut operator_id = explicit_operator_id;

    if let Some(pid) = pipeline_id {
        if let Ok(Some(row)) = sqlx::query(
            "SELECT t.id::bigint AS task_id,
                    w.project_id::bigint AS project_id,
                    t.created_by_id::bigint AS operator_id
             FROM public.tasks_taskinstance t
             LEFT JOIN public.workflows_workflowdefinition w ON w.id = t.workflow_id
             WHERE t.pipeline_id = $1
             LIMIT 1",
        )
        .bind(pid)
        .fetch_optional(&state.pool)
        .await
        {
            task_id = row.try_get("task_id").ok().or(task_id);
            project_id = row.try_get("project_id").ok().flatten().or(project_id);
            operator_id = row.try_get("operator_id").ok().flatten().or(operator_id);
        }
    } else if let Some(tid) = task_id {
        if project_id.is_none() || operator_id.is_none() {
            if let Ok(Some(row)) = sqlx::query(
                "SELECT w.project_id::bigint AS project_id,
                        t.created_by_id::bigint AS operator_id
                 FROM public.tasks_taskinstance t
                 LEFT JOIN public.workflows_workflowdefinition w ON w.id = t.workflow_id
                 WHERE t.id = $1
                 LIMIT 1",
            )
            .bind(tid)
            .fetch_optional(&state.pool)
            .await
            {
                project_id = row.try_get("project_id").ok().flatten().or(project_id);
                operator_id = row.try_get("operator_id").ok().flatten().or(operator_id);
            }
        }
    }

    let operator = match operator_id {
        Some(user_id) => load_active_caller(&state.pool, user_id, "").await.ok(),
        None => None,
    };

    TaskExecutionContext {
        task_id,
        project_id,
        operator,
    }
}

fn input_string(inputs: &Value, key: &str) -> String {
    inputs
        .get(key)
        .map(|value| match value {
            Value::String(text) => text.trim().to_string(),
            Value::Number(number) => number.to_string(),
            Value::Bool(flag) => flag.to_string(),
            _ => String::new(),
        })
        .unwrap_or_default()
}

async fn resolve_component_cluster(
    state: &K8sPluginState,
    inputs: &Value,
) -> Result<crate::K8sClusterRow, (StatusCode, String)> {
    let cluster_ref = input_string(inputs, "cluster");
    if cluster_ref.is_empty() && inputs.get("cluster_id").is_none() && inputs.get("cluster_slug").is_none() {
        return Err((
            StatusCode::BAD_REQUEST,
            "必须指定目标 Kubernetes 集群（slug 或 ID）。".to_string(),
        ));
    }
    fetch_cluster_by_reference(&state.pool, inputs).await
}

pub async fn internal_execute_component(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path(component_code): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    if let Err((status, message)) = verify_internal_token(&headers, &state.internal_token) {
        return error_response(status, message);
    }
    let inputs = body.get("inputs").cloned().unwrap_or_else(|| json!({}));
    let context = body.get("context").cloned().unwrap_or_else(|| json!({}));
    let task_context = resolve_task_context(&state, &context).await;

    let result = match component_code.as_str() {
        "k8s_set_image" => execute_set_image(&state, &inputs, &task_context).await,
        "k8s_rollout" => execute_rollout(&state, &inputs, &task_context).await,
        "k8s_run_job" => execute_run_job(&state, &inputs, &task_context).await,
        "k8s_apply_manifest" => execute_apply_manifest(&state, &inputs, &task_context).await,
        "k8s_wait_ready" => execute_wait_ready(&state, &inputs, &task_context).await,
        other => Err((StatusCode::NOT_FOUND, format!("未知 Kubernetes 组件：{other}"))),
    };

    match result {
        Ok(outputs) => Json(json!({ "ok": true, "outputs": outputs })).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

async fn execute_set_image(
    state: &K8sPluginState,
    inputs: &Value,
    task_context: &TaskExecutionContext,
) -> Result<Value, (StatusCode, String)> {
    let cluster = resolve_component_cluster(state, inputs).await?;
    let requested_namespace = input_string(inputs, "namespace");
    let namespace = if requested_namespace.is_empty() {
        cluster.default_namespace.clone()
    } else {
        requested_namespace
    };
    let (kind, name) = parse_workload_target(
        &input_string(inputs, "workload_kind"),
        &input_string(inputs, "workload_name"),
    )?;
    let container = input_string(inputs, "container");
    let image = input_string(inputs, "image");
    if container.is_empty() || image.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "必须提供容器名称与目标镜像地址。".to_string(),
        ));
    }
    let wait_ready = parse_component_bool(inputs.get("wait_ready"), true);
    let wait_timeout = parse_component_int(inputs.get("wait_timeout"), 300, "wait_timeout")?.max(5) as u64;
    let rollback_on_failure = parse_component_bool(inputs.get("rollback_on_failure"), false);

    assert_namespace_allowed(
        &state.pool,
        task_context.operator.as_ref(),
        &cluster,
        &namespace,
        task_context.project_id,
        false,
        false,
    )
    .await?;

    let connection = state.build_k8s_connection(&cluster).await?;
    let change_cause = match task_context.task_id {
        Some(task_id) => format!("TaskNexus Task #{task_id}"),
        None => "TaskNexus Workflow".to_string(),
    };
    let mut container_images = BTreeMap::new();
    container_images.insert(container.clone(), image.clone());
    let set_result = set_workload_images(
        &connection,
        &namespace,
        &kind,
        &name,
        &container_images,
        &change_cause,
    )
    .await?;

    let mut ready_replicas = 0i64;
    if wait_ready {
        match wait_workload_ready(&connection, &namespace, &kind, &name, wait_timeout, 3).await {
            Ok(summary) => {
                ready_replicas = summary["ready_replicas"].as_i64().unwrap_or(0);
            }
            Err((status, wait_message)) => {
                if rollback_on_failure && kind == "Deployment" {
                    let _ = undo_workload_rollout(&connection, &namespace, &kind, &name, None).await;
                    return Err((
                        status,
                        format!("{wait_message} 已自动触发回滚至上一版本。"),
                    ));
                }
                return Err((status, wait_message));
            }
        }
    }

    let previous_image = set_result["previous_images"]
        .get(&container)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let revision = set_result["revision"]
        .as_str()
        .unwrap_or("")
        .to_string();

    state
        .record_audit(
            Some(&cluster),
            task_context.project_id,
            task_context.operator.as_ref().map(|caller| caller.id),
            "workflow",
            task_context.task_id,
            &namespace,
            &kind,
            &name,
            "workflow.set_image",
            &format!("工作流更新 {kind}/{name} 容器 {container} 镜像为 {image}"),
            &previous_image,
            &image,
            true,
            "",
        )
        .await;

    Ok(json!({
        "previous_image": previous_image,
        "updated_image": image,
        "revision": revision,
        "ready_replicas": ready_replicas
    }))
}

async fn execute_rollout(
    state: &K8sPluginState,
    inputs: &Value,
    task_context: &TaskExecutionContext,
) -> Result<Value, (StatusCode, String)> {
    let cluster = resolve_component_cluster(state, inputs).await?;
    let requested_namespace = input_string(inputs, "namespace");
    let namespace = if requested_namespace.is_empty() {
        cluster.default_namespace.clone()
    } else {
        requested_namespace
    };
    let (kind, name) = parse_workload_target(
        &input_string(inputs, "workload_kind"),
        &input_string(inputs, "workload_name"),
    )?;
    let raw_action = input_string(inputs, "action");
    let action = if raw_action.is_empty() {
        "restart".to_string()
    } else {
        raw_action.to_ascii_lowercase()
    };
    let wait_ready = parse_component_bool(inputs.get("wait_ready"), true);
    let wait_timeout = parse_component_int(inputs.get("wait_timeout"), 300, "wait_timeout")?.max(5) as u64;

    assert_namespace_allowed(
        &state.pool,
        task_context.operator.as_ref(),
        &cluster,
        &namespace,
        task_context.project_id,
        false,
        false,
    )
    .await?;

    let connection = state.build_k8s_connection(&cluster).await?;
    let summary = match action.as_str() {
        "restart" => {
            restart_workload(&connection, &namespace, &kind, &name).await?;
            format!("已触发 {kind}/{name} 滚动重启")
        }
        "undo" => {
            let parsed_revision = parse_component_int(inputs.get("revision"), 0, "revision")?;
            let target_revision = if parsed_revision > 0 {
                Some(parsed_revision)
            } else {
                None
            };
            let undo_result =
                undo_workload_rollout(&connection, &namespace, &kind, &name, target_revision)
                    .await?;
            let rolled = undo_result["rolled_back_to_revision"].as_i64().unwrap_or(0);
            format!("已回滚 {kind}/{name} 至 Revision #{rolled}")
        }
        "scale" => {
            let replicas = parse_component_int(inputs.get("replicas"), 1, "replicas")?;
            scale_workload(&connection, &namespace, &kind, &name, replicas).await?;
            format!("已调整 {kind}/{name} 副本数为 {replicas}")
        }
        other => {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("不支持的 Rollout 动作：{other}（仅支持 restart / undo / scale）。"),
            ));
        }
    };

    if wait_ready {
        wait_workload_ready(&connection, &namespace, &kind, &name, wait_timeout, 3).await?;
    }

    state
        .record_audit(
            Some(&cluster),
            task_context.project_id,
            task_context.operator.as_ref().map(|caller| caller.id),
            "workflow",
            task_context.task_id,
            &namespace,
            &kind,
            &name,
            &format!("workflow.rollout_{action}"),
            &summary,
            "",
            "",
            true,
            "",
        )
        .await;

    Ok(json!({ "result_summary": summary }))
}

async fn execute_run_job(
    state: &K8sPluginState,
    inputs: &Value,
    task_context: &TaskExecutionContext,
) -> Result<Value, (StatusCode, String)> {
    let cluster = resolve_component_cluster(state, inputs).await?;
    let requested_namespace = input_string(inputs, "namespace");
    let namespace = if requested_namespace.is_empty() {
        cluster.default_namespace.clone()
    } else {
        requested_namespace
    };

    assert_namespace_allowed(
        &state.pool,
        task_context.operator.as_ref(),
        &cluster,
        &namespace,
        task_context.project_id,
        false,
        false,
    )
    .await?;

    let job_prefix = {
        let raw = input_string(inputs, "job_name");
        if raw.is_empty() {
            "tasknexus-job".to_string()
        } else {
            raw
        }
    };
    let options = RunJobOptions {
        job_prefix,
        manifest_yaml: input_string(inputs, "manifest_yaml"),
        source_deployment_name: input_string(inputs, "source_deployment"),
        source_container: input_string(inputs, "source_container"),
        image: input_string(inputs, "image"),
        command: parse_component_string_list(inputs.get("command"))?,
        args: parse_component_string_list(inputs.get("args"))?,
        run_mode: {
            let mode = input_string(inputs, "run_mode");
            if mode.is_empty() {
                "auto".to_string()
            } else {
                mode.to_ascii_lowercase()
            }
        },
        watch_hash: input_string(inputs, "watch_hash"),
        state_annotation: input_string(inputs, "state_annotation"),
        backoff_limit: parse_component_int(inputs.get("backoff_limit"), 1, "backoff_limit")?,
        ttl_seconds_after_finished: parse_component_int(
            inputs.get("ttl_seconds_after_finished"),
            3600,
            "ttl_seconds_after_finished",
        )?,
        wait_timeout: parse_component_int(inputs.get("wait_timeout"), 300, "wait_timeout")?.max(10)
            as u64,
    };

    let connection = state.build_k8s_connection(&cluster).await?;
    let result = run_job(&connection, &namespace, options).await?;

    let job_name = result["job_name"].as_str().unwrap_or("");
    let status = result["status"].as_str().unwrap_or("succeeded");
    state
        .record_audit(
            Some(&cluster),
            task_context.project_id,
            task_context.operator.as_ref().map(|caller| caller.id),
            "workflow",
            task_context.task_id,
            &namespace,
            "Job",
            job_name,
            "workflow.run_job",
            &format!("工作流执行 Job（状态：{status}）"),
            "",
            "",
            true,
            "",
        )
        .await;

    Ok(result)
}

async fn execute_apply_manifest(
    state: &K8sPluginState,
    inputs: &Value,
    task_context: &TaskExecutionContext,
) -> Result<Value, (StatusCode, String)> {
    let cluster = resolve_component_cluster(state, inputs).await?;
    let requested_namespace = input_string(inputs, "namespace");
    let namespace = if requested_namespace.is_empty() {
        cluster.default_namespace.clone()
    } else {
        requested_namespace
    };
    let manifest_yaml = inputs
        .get("manifest_yaml")
        .or_else(|| inputs.get("yaml"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let dry_run = parse_component_bool(inputs.get("dry_run"), false);

    assert_namespace_allowed(
        &state.pool,
        task_context.operator.as_ref(),
        &cluster,
        &namespace,
        task_context.project_id,
        false,
        false,
    )
    .await?;

    let documents = crate::k8s_client::parse_yaml_documents(&manifest_yaml)?;
    for document in &documents {
        if let Some(doc_namespace) = document
            .pointer("/metadata/namespace")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            assert_namespace_allowed(
                &state.pool,
                task_context.operator.as_ref(),
                &cluster,
                doc_namespace,
                task_context.project_id,
                false,
                false,
            )
            .await?;
        }
    }

    let connection = state.build_k8s_connection(&cluster).await?;
    let results = apply_manifest_yaml(&connection, &namespace, &manifest_yaml, dry_run).await?;

    let summary_items: Vec<Value> = results
        .iter()
        .map(|item| {
            json!({
                "kind": item["kind"],
                "name": item["name"],
                "namespace": item["namespace"],
                "operation": item["operation"]
            })
        })
        .collect();
    let combined_diff = results
        .iter()
        .filter_map(|item| item.get("diff").and_then(Value::as_str))
        .filter(|diff| !diff.is_empty())
        .collect::<Vec<&str>>()
        .join("\n\n");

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
                    task_context.project_id,
                    task_context.operator.as_ref().map(|caller| caller.id),
                    "workflow",
                    task_context.task_id,
                    item_namespace,
                    item_kind,
                    item_name,
                    &format!("workflow.apply_{operation}"),
                    &format!("工作流应用 YAML {item_kind}/{item_name}"),
                    before_yaml,
                    after_yaml,
                    true,
                    "",
                )
                .await;
        }
    }

    let applied_resources = serde_json::to_string(&summary_items).unwrap_or_else(|_| "[]".to_string());
    Ok(json!({
        "applied_resources": applied_resources,
        "diff": combined_diff
    }))
}

async fn execute_wait_ready(
    state: &K8sPluginState,
    inputs: &Value,
    task_context: &TaskExecutionContext,
) -> Result<Value, (StatusCode, String)> {
    let cluster = resolve_component_cluster(state, inputs).await?;
    let requested_namespace = input_string(inputs, "namespace");
    let namespace = if requested_namespace.is_empty() {
        cluster.default_namespace.clone()
    } else {
        requested_namespace
    };
    let (kind, name) = parse_workload_target(
        &input_string(inputs, "workload_kind"),
        &input_string(inputs, "workload_name"),
    )?;
    let wait_timeout = parse_component_int(inputs.get("wait_timeout"), 300, "wait_timeout")?.max(5) as u64;

    assert_namespace_allowed(
        &state.pool,
        task_context.operator.as_ref(),
        &cluster,
        &namespace,
        task_context.project_id,
        false,
        false,
    )
    .await?;

    let connection = state.build_k8s_connection(&cluster).await?;
    let summary = wait_workload_ready(&connection, &namespace, &kind, &name, wait_timeout, 3).await?;
    Ok(json!({
        "ready_replicas": summary["ready_replicas"].as_i64().unwrap_or(0),
        "desired_replicas": summary["desired_replicas"].as_i64().unwrap_or(0)
    }))
}
