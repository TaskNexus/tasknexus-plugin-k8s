use std::sync::Arc;

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::auth::verify_internal_token;
use crate::{K8sPluginState, error_response};

pub const AUDIT_LOGS_PROVIDER_KEY: &str = "audit_logs";

pub fn cleanup_provider_descriptors() -> Value {
    json!([
        {
            "key": AUDIT_LOGS_PROVIDER_KEY,
            "name_zh": "Kubernetes 操作审计日志",
            "name_en": "Kubernetes Audit Logs",
            "description_zh": "清理超过保留天数的集群变更、扩缩容、YAML 应用与终端操作审计日志。",
            "description_en": "Delete Kubernetes cluster operation audit logs past retention.",
            "default_enabled": true,
            "default_retention_days": 90,
            "min_retention_days": 7,
            "max_retention_days": 3650,
            "supports_keep_min": false,
            "default_keep_min": 0,
            "min_keep_min": 0,
            "max_keep_min": 10000,
            "guard_note_zh": "仅清理历史审计日志，不影响集群凭据、命名空间授权与线上工作负载。",
            "guard_note_en": "Only deletes historical audit logs; clusters and workloads remain untouched."
        }
    ])
}

#[derive(Debug, Deserialize, Default)]
pub struct CleanupPreviewPayload {
    #[serde(default)]
    pub provider_key: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub retention_days: Option<i64>,
    #[serde(default)]
    pub keep_min: Option<i64>,
    #[serde(default)]
    pub max_items: Option<i64>,
}

#[derive(Debug, Deserialize, Default)]
pub struct CleanupRunPayload {
    #[serde(default)]
    pub provider_key: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub retention_days: Option<i64>,
    #[serde(default)]
    pub keep_min: Option<i64>,
    #[serde(default)]
    pub batch_size: Option<i64>,
    #[serde(default)]
    pub max_items: Option<i64>,
}

fn resolve_provider_key(
    provider_key: Option<&str>,
    key: Option<&str>,
) -> Result<&'static str, (StatusCode, String)> {
    let selected = provider_key
        .or(key)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(AUDIT_LOGS_PROVIDER_KEY);
    if selected != AUDIT_LOGS_PROVIDER_KEY {
        return Err((
            StatusCode::NOT_FOUND,
            format!("未知的 Kubernetes 数据清理提供器：{selected}"),
        ));
    }
    Ok(AUDIT_LOGS_PROVIDER_KEY)
}

async fn select_expired_audit_log_ids(
    pool: &PgPool,
    retention_days: i64,
    keep_minimum: i64,
    maximum_items: i64,
) -> Result<Vec<i64>, (StatusCode, String)> {
    let effective_days = retention_days.clamp(7, 3650) as i32;
    let effective_keep_minimum = keep_minimum.max(0);
    let effective_maximum_items = maximum_items.clamp(1, 100_000);

    let candidate_ids: Vec<i64> = if effective_keep_minimum > 0 {
        sqlx::query_scalar(
            "WITH kept AS (
                SELECT id FROM public.k8s_k8sauditlog
                ORDER BY created_at DESC, id DESC
                LIMIT $2
             )
             SELECT l.id::bigint
             FROM public.k8s_k8sauditlog l
             WHERE l.created_at < NOW() - make_interval(days => $1)
               AND NOT EXISTS (SELECT 1 FROM kept k WHERE k.id = l.id)
             ORDER BY l.created_at ASC, l.id ASC
             LIMIT $3",
        )
        .bind(effective_days)
        .bind(effective_keep_minimum)
        .bind(effective_maximum_items)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_scalar(
            "SELECT id::bigint
             FROM public.k8s_k8sauditlog
             WHERE created_at < NOW() - make_interval(days => $1)
             ORDER BY created_at ASC, id ASC
             LIMIT $2",
        )
        .bind(effective_days)
        .bind(effective_maximum_items)
        .fetch_all(pool)
        .await
    }
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("查询待清理的 K8s 审计日志失败：{error}"),
        )
    })?;
    Ok(candidate_ids)
}

pub async fn internal_cleanup_providers(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
) -> Response {
    if let Err((status, message)) = verify_internal_token(&headers, &state.internal_token) {
        return error_response(status, message);
    }
    Json(json!({
        "plugin_id": "k8s",
        "providers": cleanup_provider_descriptors()
    }))
    .into_response()
}

pub async fn internal_cleanup_preview(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Json(payload): Json<CleanupPreviewPayload>,
) -> Response {
    if let Err((status, message)) = verify_internal_token(&headers, &state.internal_token) {
        return error_response(status, message);
    }
    let provider_key = match resolve_provider_key(
        payload.provider_key.as_deref(),
        payload.key.as_deref(),
    ) {
        Ok(key) => key,
        Err((status, message)) => return error_response(status, message),
    };
    let retention_days = payload.retention_days.unwrap_or(90).clamp(7, 3650);
    let keep_min = payload.keep_min.unwrap_or(0).max(0);
    let max_items = payload.max_items.unwrap_or(5000).clamp(1, 100_000);
    let candidate_ids = match select_expired_audit_log_ids(
        &state.pool,
        retention_days,
        keep_min,
        max_items,
    )
    .await
    {
        Ok(ids) => ids,
        Err((status, message)) => return error_response(status, message),
    };
    Json(json!({
        "provider_key": provider_key,
        "deleted_count": candidate_ids.len(),
        "freed_bytes": 0,
        "skipped_count": 0,
        "detail": {
            "retention_days": retention_days,
            "keep_min": keep_min,
            "max_items": max_items
        }
    }))
    .into_response()
}

pub async fn internal_cleanup_run(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Json(payload): Json<CleanupRunPayload>,
) -> Response {
    if let Err((status, message)) = verify_internal_token(&headers, &state.internal_token) {
        return error_response(status, message);
    }
    let provider_key = match resolve_provider_key(
        payload.provider_key.as_deref(),
        payload.key.as_deref(),
    ) {
        Ok(key) => key,
        Err((status, message)) => return error_response(status, message),
    };
    let retention_days = payload.retention_days.unwrap_or(90).clamp(7, 3650);
    let keep_min = payload.keep_min.unwrap_or(0).max(0);
    let batch_size = payload.batch_size.unwrap_or(200).clamp(1, 5000) as usize;
    let max_items = payload.max_items.unwrap_or(5000).clamp(1, 100_000);
    let candidate_ids = match select_expired_audit_log_ids(
        &state.pool,
        retention_days,
        keep_min,
        max_items,
    )
    .await
    {
        Ok(ids) => ids,
        Err((status, message)) => return error_response(status, message),
    };
    let mut deleted_count = 0usize;
    for chunk in candidate_ids.chunks(batch_size) {
        let mut transaction = match state.pool.begin().await {
            Ok(active_transaction) => active_transaction,
            Err(error) => {
                return error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("开启审计日志清理事务失败：{error}"),
                );
            }
        };
        let result = match sqlx::query("DELETE FROM public.k8s_k8sauditlog WHERE id = ANY($1)")
            .bind(chunk)
            .execute(&mut *transaction)
            .await
        {
            Ok(done) => done,
            Err(error) => {
                return error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("批量删除过期 K8s 审计日志失败：{error}"),
                );
            }
        };
        if let Err(error) = transaction.commit().await {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("提交审计日志清理事务失败：{error}"),
            );
        }
        deleted_count += result.rows_affected() as usize;
    }
    Json(json!({
        "provider_key": provider_key,
        "deleted_count": deleted_count,
        "freed_bytes": 0,
        "skipped_count": 0,
        "detail": {
            "retention_days": retention_days,
            "keep_min": keep_min,
            "batch_size": batch_size,
            "max_items": max_items
        }
    }))
    .into_response()
}
