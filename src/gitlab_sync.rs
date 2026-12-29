use std::collections::{HashMap, HashSet};
use std::time::Duration;

use axum::http::StatusCode;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row};

use crate::k8s_client::{encode_path_segment, test_cluster_connection};
use crate::kubeconfig::split_kubeconfig_by_context;
use crate::{K8sClusterRow, K8sPluginState, fetch_cluster_by_id, fetch_sync_source_json};

#[derive(Debug, Clone)]
pub struct GitLabSyncSourceRow {
    pub id: i64,
    pub name: String,
    pub slug: String,
    pub gitlab_base_url: String,
    pub repository_path: String,
    pub branch: String,
    pub file_path: String,
    pub encrypted_access_token: String,
    pub verify_ssl: bool,
    pub context_include: Vec<String>,
    pub context_exclude: Vec<String>,
    pub missing_context_policy: String,
    pub auto_test_connection: bool,
    pub default_verify_cluster_ssl: bool,
    pub last_content_sha256: String,
}

#[derive(Debug, Clone)]
struct FetchedGitLabFile {
    content: String,
    commit_sha: String,
    content_sha256: String,
}

pub fn normalize_cluster_slug(raw_value: &str) -> String {
    let mut cleaned = String::new();
    let mut last_hyphen = false;
    for character in raw_value.trim().to_ascii_lowercase().chars() {
        if character.is_ascii_lowercase() || character.is_ascii_digit() {
            cleaned.push(character);
            last_hyphen = false;
        } else if !last_hyphen {
            cleaned.push('-');
            last_hyphen = true;
        }
    }
    let trimmed = cleaned.trim_matches('-');
    let base = if trimmed.is_empty() {
        "cluster"
    } else {
        trimmed
    };
    base.chars().take(64).collect()
}

async fn allocate_unique_slug(
    pool: &PgPool,
    base_value: &str,
) -> Result<String, (StatusCode, String)> {
    let base_slug = normalize_cluster_slug(base_value);
    let mut candidate = base_slug.clone();
    let mut counter = 2usize;
    loop {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM public.k8s_k8scluster WHERE slug = $1)",
        )
        .bind(&candidate)
        .fetch_one(pool)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("分配集群唯一标识失败：{error}"),
            )
        })?;
        if !exists {
            return Ok(candidate);
        }
        let suffix = format!("-{counter}");
        let max_base_length = 64usize.saturating_sub(suffix.len());
        let prefix: String = base_slug.chars().take(max_base_length).collect();
        candidate = format!("{prefix}{suffix}");
        counter += 1;
    }
}

async fn load_sync_source_row(
    pool: &PgPool,
    source_id: i64,
) -> Result<GitLabSyncSourceRow, (StatusCode, String)> {
    let row = sqlx::query(
        "SELECT id::bigint AS id, name, slug, gitlab_base_url, repository_path, branch,
                file_path, encrypted_access_token, verify_ssl, context_include,
                context_exclude, missing_context_policy, auto_test_connection,
                default_verify_cluster_ssl, last_content_sha256
         FROM public.k8s_k8sgitlabsyncsource
         WHERE id = $1
         LIMIT 1",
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

    let parse_patterns = |column: &str| -> Vec<String> {
        row.try_get::<Value, _>(column)
            .ok()
            .and_then(|value| value.as_array().cloned())
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|item| item.trim().to_string())
                    .filter(|item| !item.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    };

    Ok(GitLabSyncSourceRow {
        id: row.try_get("id").unwrap_or(source_id),
        name: row.try_get("name").unwrap_or_default(),
        slug: row.try_get("slug").unwrap_or_default(),
        gitlab_base_url: row.try_get("gitlab_base_url").unwrap_or_default(),
        repository_path: row.try_get("repository_path").unwrap_or_default(),
        branch: row.try_get("branch").unwrap_or_default(),
        file_path: row.try_get("file_path").unwrap_or_default(),
        encrypted_access_token: row.try_get("encrypted_access_token").unwrap_or_default(),
        verify_ssl: row.try_get("verify_ssl").unwrap_or(true),
        context_include: parse_patterns("context_include"),
        context_exclude: parse_patterns("context_exclude"),
        missing_context_policy: row.try_get("missing_context_policy").unwrap_or_default(),
        auto_test_connection: row.try_get("auto_test_connection").unwrap_or(true),
        default_verify_cluster_ssl: row.try_get("default_verify_cluster_ssl").unwrap_or(true),
        last_content_sha256: row.try_get("last_content_sha256").unwrap_or_default(),
    })
}

async fn fetch_gitlab_kubeconfig(
    state: &K8sPluginState,
    source: &GitLabSyncSourceRow,
) -> Result<FetchedGitLabFile, (StatusCode, String)> {
    let base_url = source.gitlab_base_url.trim().trim_end_matches('/');
    let repository_path = source.repository_path.trim().trim_matches('/');
    let file_path = source.file_path.trim().trim_start_matches('/');
    let branch = if source.branch.trim().is_empty() {
        "main"
    } else {
        source.branch.trim()
    };
    if base_url.is_empty() || repository_path.is_empty() || file_path.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "GitLab 同步源缺少地址、仓库路径或文件路径配置。".to_string(),
        ));
    }

    let access_token = if !source.encrypted_access_token.trim().is_empty() {
        state
            .decrypt_secret(&source.encrypted_access_token)
            .await?
            .trim()
            .to_string()
    } else {
        String::new()
    };

    let encoded_project = encode_path_segment(repository_path);
    let encoded_file = encode_path_segment(file_path);
    let request_url = format!(
        "{base_url}/api/v4/projects/{encoded_project}/repository/files/{encoded_file}"
    );

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .danger_accept_invalid_certs(!source.verify_ssl)
        .build()
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("构建 GitLab HTTP 客户端失败：{error}"),
            )
        })?;

    let mut request = client.get(&request_url).query(&[("ref", branch)]);
    if !access_token.is_empty() {
        request = request.header("PRIVATE-TOKEN", &access_token);
    }

    let response = request.send().await.map_err(|error| {
        (
            StatusCode::BAD_GATEWAY,
            format!("连接 GitLab 拉取 kubeconfig 失败：{error}"),
        )
    })?;

    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        let mapped = StatusCode::from_u16(status.as_u16()).unwrap_or(StatusCode::FORBIDDEN);
        return Err((
            mapped,
            "GitLab 凭据认证失败或缺少仓库读取权限（read_repository / read_api）。".to_string(),
        ));
    }
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err((
            StatusCode::NOT_FOUND,
            format!("未在 GitLab 仓库 {repository_path}（分支 {branch}）中找到文件 {file_path}。"),
        ));
    }
    if !status.is_success() {
        return Err((
            StatusCode::BAD_GATEWAY,
            format!("从 GitLab 获取文件失败（HTTP {}）。", status.as_u16()),
        ));
    }

    let payload: Value = response.json().await.map_err(|error| {
        (
            StatusCode::BAD_GATEWAY,
            format!("解析 GitLab 文件响应失败：{error}"),
        )
    })?;
    let raw_content = payload
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("");
    let encoding_name = payload
        .get("encoding")
        .and_then(Value::as_str)
        .unwrap_or("base64")
        .to_ascii_lowercase();
    let decoded_text = if encoding_name == "base64" {
        let compact: String = raw_content
            .chars()
            .filter(|character| !character.is_whitespace())
            .collect();
        let bytes = STANDARD.decode(compact.as_bytes()).map_err(|error| {
            (
                StatusCode::BAD_REQUEST,
                format!("解码 GitLab kubeconfig 文件失败：{error}"),
            )
        })?;
        String::from_utf8(bytes).map_err(|error| {
            (
                StatusCode::BAD_REQUEST,
                format!("解码 GitLab kubeconfig UTF-8 文本失败：{error}"),
            )
        })?
    } else {
        raw_content.to_string()
    };

    let commit_sha = payload
        .get("last_commit_id")
        .or_else(|| payload.get("commit_id"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let content_sha256 = hex::encode(Sha256::digest(decoded_text.as_bytes()));
    Ok(FetchedGitLabFile {
        content: decoded_text,
        commit_sha,
        content_sha256,
    })
}

async fn mark_sync_failed(
    state: &K8sPluginState,
    source: &GitLabSyncSourceRow,
    operator_id: Option<i64>,
    error_message: &str,
) {
    let summary: String = error_message.chars().take(512).collect();
    let _ = sqlx::query(
        "UPDATE public.k8s_k8sgitlabsyncsource
         SET last_sync_status = 'failed',
             last_sync_error = $2,
             last_sync_summary = $3,
             last_synced_at = NOW(),
             updated_at = NOW()
         WHERE id = $1",
    )
    .bind(source.id)
    .bind(error_message)
    .bind(&summary)
    .execute(&state.pool)
    .await;
    state
        .record_audit(
            None,
            None,
            operator_id,
            "console",
            None,
            "",
            "K8sGitLabSyncSource",
            &source.slug,
            "gitlab_sync.run",
            &format!("GitLab 同步源 {} 同步失败", source.name),
            "",
            "",
            false,
            error_message,
        )
        .await;
}

pub async fn sync_gitlab_source(
    state: &K8sPluginState,
    source_id: i64,
    operator_id: Option<i64>,
    force: bool,
) -> Result<Value, (StatusCode, String)> {
    let source = load_sync_source_row(&state.pool, source_id).await?;
    let fetched = match fetch_gitlab_kubeconfig(state, &source).await {
        Ok(file) => file,
        Err((status, message)) => {
            mark_sync_failed(state, &source, operator_id, &message).await;
            return Err((status, message));
        }
    };
    let entries = match split_kubeconfig_by_context(
        &fetched.content,
        &source.context_include,
        &source.context_exclude,
    ) {
        Ok(items) => items,
        Err((status, message)) => {
            mark_sync_failed(state, &source, operator_id, &message).await;
            return Err((status, message));
        }
    };

    let existing_rows = sqlx::query(
        "SELECT id::bigint AS id, synced_context, synced_content_sha256, enabled, sync_source_id::bigint AS sync_source_id
         FROM public.k8s_k8scluster
         WHERE sync_source_id = $1 AND synced_context <> ''",
    )
    .bind(source.id)
    .fetch_all(&state.pool)
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("查询同步源已有集群失败：{error}"),
        )
    })?;

    struct ExistingLinkedCluster {
        id: i64,
        synced_content_sha256: String,
        enabled: bool,
        sync_source_id: Option<i64>,
    }

    let mut existing_by_context: HashMap<String, ExistingLinkedCluster> = HashMap::new();
    for row in existing_rows {
        let context_name: String = row.try_get("synced_context").unwrap_or_default();
        if !context_name.is_empty() {
            existing_by_context.insert(
                context_name,
                ExistingLinkedCluster {
                    id: row.try_get("id").unwrap_or_default(),
                    synced_content_sha256: row.try_get("synced_content_sha256").unwrap_or_default(),
                    enabled: row.try_get("enabled").unwrap_or(true),
                    sync_source_id: row.try_get("sync_source_id").ok().flatten(),
                },
            );
        }
    }

    let remote_contexts: HashSet<String> = entries
        .iter()
        .map(|entry| entry.context_name.clone())
        .collect();

    let all_remote_present = remote_contexts
        .iter()
        .all(|context_name| existing_by_context.contains_key(context_name));

    if !force && source.last_content_sha256 == fetched.content_sha256 && all_remote_present {
        let summary = format!("远端配置无变更（{} 个集群均为最新）", entries.len());
        let _ = sqlx::query(
            "UPDATE public.k8s_k8sgitlabsyncsource
             SET last_commit_sha = $2,
                 last_sync_status = 'skipped',
                 last_sync_summary = $3,
                 last_sync_error = '',
                 last_synced_at = NOW(),
                 updated_at = NOW()
             WHERE id = $1",
        )
        .bind(source.id)
        .bind(&fetched.commit_sha)
        .bind(&summary)
        .execute(&state.pool)
        .await;
        let mut unchanged: Vec<String> = remote_contexts.into_iter().collect();
        unchanged.sort();
        let source_json = fetch_sync_source_json(&state.pool, source.id).await?;
        return Ok(json!({
            "source": source_json,
            "result": {
                "status": "skipped",
                "commit_sha": fetched.commit_sha,
                "created": [],
                "updated": [],
                "unchanged": unchanged,
                "disabled": [],
                "deleted": [],
                "connection_checks": [],
                "summary": summary
            }
        }));
    }

    let mut has_default_cluster: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.k8s_k8scluster WHERE is_default = TRUE)",
    )
    .fetch_one(&state.pool)
    .await
    .unwrap_or(false);

    let mut created_names = Vec::new();
    let mut updated_names = Vec::new();
    let mut unchanged_names = Vec::new();
    let mut disabled_names = Vec::new();
    let mut deleted_names = Vec::new();
    let mut changed_cluster_ids = Vec::new();

    for entry in &entries {
        let matched_existing = match existing_by_context.get(&entry.context_name) {
            Some(linked) => Some((
                linked.id,
                linked.synced_content_sha256.clone(),
                linked.enabled,
                linked.sync_source_id,
            )),
            None => {
                let candidate_slug = normalize_cluster_slug(&entry.context_name);
                let row = sqlx::query(
                    "SELECT id::bigint AS id, synced_content_sha256, enabled, sync_source_id::bigint AS sync_source_id
                     FROM public.k8s_k8scluster
                     WHERE slug = $1
                     LIMIT 1",
                )
                .bind(&candidate_slug)
                .fetch_optional(&state.pool)
                .await
                .ok()
                .flatten();
                row.map(|record| {
                    (
                        record.try_get("id").unwrap_or_default(),
                        record.try_get("synced_content_sha256").unwrap_or_default(),
                        record.try_get("enabled").unwrap_or(true),
                        record.try_get("sync_source_id").ok().flatten(),
                    )
                })
            }
        };

        match matched_existing {
            None => {
                let slug = allocate_unique_slug(&state.pool, &entry.context_name).await?;
                let encrypted_kubeconfig = state.encrypt_secret(&entry.kubeconfig_yaml).await?;
                let should_be_default = !has_default_cluster && entry.is_current_context;
                let inserted_id: i64 = sqlx::query_scalar(
                    "INSERT INTO public.k8s_k8scluster
                     (name, slug, environment, auth_type, api_server, kube_context,
                      encrypted_kubeconfig, encrypted_token, encrypted_ca_cert, verify_ssl,
                      default_namespace, require_prod_confirm, allow_ai_write, is_default,
                      enabled, description, last_version, last_node_count, last_latency_ms,
                      last_checked_at, sync_source_id, synced_context, synced_content_sha256,
                      last_synced_at, created_at, updated_at)
                     VALUES ($1, $2, '', 'kubeconfig', $3, $4, $5, '', '', $6, $7, TRUE, FALSE,
                             $8, TRUE, '', '', 0, NULL, NULL, $9, $10, $11, NOW(), NOW(), NOW())
                     RETURNING id::bigint",
                )
                .bind(&entry.context_name)
                .bind(&slug)
                .bind(&entry.api_server)
                .bind(&entry.context_name)
                .bind(&encrypted_kubeconfig)
                .bind(source.default_verify_cluster_ssl)
                .bind(&entry.default_namespace)
                .bind(should_be_default)
                .bind(source.id)
                .bind(&entry.context_name)
                .bind(&entry.content_sha256)
                .fetch_one(&state.pool)
                .await
                .map_err(|error| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("同步创建集群 {} 失败：{error}", entry.context_name),
                    )
                })?;
                if should_be_default {
                    has_default_cluster = true;
                }
                created_names.push(entry.context_name.clone());
                changed_cluster_ids.push(inserted_id);
            }
            Some((cluster_id, previous_sha, previous_enabled, previous_source_id)) => {
                if force
                    || previous_sha != entry.content_sha256
                    || previous_source_id != Some(source.id)
                    || !previous_enabled
                {
                    let encrypted_kubeconfig =
                        state.encrypt_secret(&entry.kubeconfig_yaml).await?;
                    sqlx::query(
                        "UPDATE public.k8s_k8scluster
                         SET auth_type = 'kubeconfig',
                             api_server = $2,
                             kube_context = $3,
                             encrypted_kubeconfig = $4,
                             enabled = TRUE,
                             sync_source_id = $5,
                             synced_context = $6,
                             synced_content_sha256 = $7,
                             last_synced_at = NOW(),
                             updated_at = NOW()
                         WHERE id = $1",
                    )
                    .bind(cluster_id)
                    .bind(&entry.api_server)
                    .bind(&entry.context_name)
                    .bind(&encrypted_kubeconfig)
                    .bind(source.id)
                    .bind(&entry.context_name)
                    .bind(&entry.content_sha256)
                    .execute(&state.pool)
                    .await
                    .map_err(|error| {
                        (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            format!("同步更新集群 {} 失败：{error}", entry.context_name),
                        )
                    })?;
                    updated_names.push(entry.context_name.clone());
                    changed_cluster_ids.push(cluster_id);
                } else {
                    let _ = sqlx::query(
                        "UPDATE public.k8s_k8scluster
                         SET last_synced_at = NOW(), updated_at = NOW()
                         WHERE id = $1",
                    )
                    .bind(cluster_id)
                    .execute(&state.pool)
                    .await;
                    unchanged_names.push(entry.context_name.clone());
                }
            }
        }
    }

    for (context_name, stale_cluster) in &existing_by_context {
        if remote_contexts.contains(context_name) {
            continue;
        }
        if source.missing_context_policy == "delete" {
            let _ = sqlx::query("DELETE FROM public.k8s_k8scluster WHERE id = $1")
                .bind(stale_cluster.id)
                .execute(&state.pool)
                .await;
            deleted_names.push(context_name.clone());
        } else if source.missing_context_policy == "disable" && stale_cluster.enabled {
            let _ = sqlx::query(
                "UPDATE public.k8s_k8scluster
                 SET enabled = FALSE, updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(stale_cluster.id)
            .execute(&state.pool)
            .await;
            disabled_names.push(context_name.clone());
        }
    }

    let mut connection_checks = Vec::new();
    if source.auto_test_connection {
        for cluster_id in changed_cluster_ids {
            let Ok(cluster): Result<K8sClusterRow, _> =
                fetch_cluster_by_id(&state.pool, cluster_id).await
            else {
                continue;
            };
            match test_cluster_connection(state, &cluster).await {
                Ok(probe) => {
                    connection_checks.push(json!({
                        "cluster": cluster.slug,
                        "connected": true,
                        "version": probe["version"],
                        "node_count": probe["node_count"],
                        "latency_ms": probe["latency_ms"]
                    }));
                }
                Err((_, error_message)) => {
                    connection_checks.push(json!({
                        "cluster": cluster.slug,
                        "connected": false,
                        "error": error_message
                    }));
                }
            }
        }
    }

    let mut summary_parts = vec![
        format!("新增 {}", created_names.len()),
        format!("更新 {}", updated_names.len()),
        format!("未变 {}", unchanged_names.len()),
    ];
    if !disabled_names.is_empty() {
        summary_parts.push(format!("停用 {}", disabled_names.len()));
    }
    if !deleted_names.is_empty() {
        summary_parts.push(format!("删除 {}", deleted_names.len()));
    }
    let summary = summary_parts.join("，");

    sqlx::query(
        "UPDATE public.k8s_k8sgitlabsyncsource
         SET last_commit_sha = $2,
             last_content_sha256 = $3,
             last_sync_status = 'succeeded',
             last_sync_summary = $4,
             last_sync_error = '',
             last_synced_at = NOW(),
             updated_at = NOW()
         WHERE id = $1",
    )
    .bind(source.id)
    .bind(&fetched.commit_sha)
    .bind(&fetched.content_sha256)
    .bind(&summary)
    .execute(&state.pool)
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("保存 GitLab 同步源状态失败：{error}"),
        )
    })?;

    state
        .record_audit(
            None,
            None,
            operator_id,
            "console",
            None,
            "",
            "K8sGitLabSyncSource",
            &source.slug,
            "gitlab_sync.run",
            &format!("GitLab 同步源 {}：{summary}", source.name),
            "",
            "",
            true,
            "",
        )
        .await;

    let source_json = fetch_sync_source_json(&state.pool, source.id).await?;
    Ok(json!({
        "source": source_json,
        "result": {
            "status": "succeeded",
            "commit_sha": fetched.commit_sha,
            "created": created_names,
            "updated": updated_names,
            "unchanged": unchanged_names,
            "disabled": disabled_names,
            "deleted": deleted_names,
            "connection_checks": connection_checks,
            "summary": summary
        }
    }))
}
