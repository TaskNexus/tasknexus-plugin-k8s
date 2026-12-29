use std::collections::{HashMap, HashSet};

use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode};
use percent_encoding::percent_decode_str;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row};

use crate::K8sClusterRow;

pub const PROTECTED_NAMESPACES: [&str; 4] = [
    "default",
    "kube-system",
    "kube-public",
    "kube-node-lease",
];

pub const DJANGO_PAT_PREFIX: &str = "tnpat_";
pub const ALT_PAT_PREFIX: &str = "tn_pat_";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedCaller {
    pub id: i64,
    pub username: String,
    pub platform_role: String,
    pub is_superuser: bool,
}

impl AuthenticatedCaller {
    pub fn is_platform_owner(&self) -> bool {
        self.is_superuser
            || matches!(
                self.platform_role.trim().to_ascii_uppercase().as_str(),
                "OWNER" | "SUPER_ADMIN"
            )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamespaceBindingRecord {
    pub id: i64,
    pub project_id: i64,
    pub cluster_id: i64,
    pub allowed_namespaces: Vec<String>,
    pub default_namespace: String,
    pub allow_exec: bool,
    pub allow_ai_write: bool,
}

#[derive(Debug, Clone, Default)]
pub struct PluginActionRule {
    pub allowed_roles: Vec<String>,
    pub allowed_user_ids: HashSet<i64>,
}

impl PluginActionRule {
    pub fn is_configured(&self) -> bool {
        !self.allowed_roles.is_empty() || !self.allowed_user_ids.is_empty()
    }
}

#[derive(Debug, Clone, Default)]
pub struct PluginAccessPolicyRow {
    pub allowed_roles: Vec<String>,
    pub allowed_user_ids: HashSet<i64>,
    pub action_permissions: HashMap<String, PluginActionRule>,
}

#[derive(Debug, Clone, Deserialize)]
struct AccessTokenClaims {
    pub token_type: String,
    #[serde(deserialize_with = "deserialize_claim_user_id")]
    pub user_id: i64,
}

fn deserialize_claim_user_id<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    match value {
        Value::Number(number) => number
            .as_i64()
            .ok_or_else(|| serde::de::Error::custom("令牌 user_id 必须是整数")),
        Value::String(text) => text
            .trim()
            .parse::<i64>()
            .map_err(|_| serde::de::Error::custom("令牌 user_id 格式无效")),
        _ => Err(serde::de::Error::custom("令牌 user_id 字段格式无效")),
    }
}

pub fn decode_header_value(raw: &str) -> String {
    percent_decode_str(raw.trim()).decode_utf8_lossy().into_owned()
}

pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&left_byte, &right_byte) in left.iter().zip(right.iter()) {
        diff |= left_byte ^ right_byte;
    }
    diff == 0
}

pub fn verify_internal_token(
    headers: &HeaderMap,
    expected_token: &str,
) -> Result<(), (StatusCode, String)> {
    let expected = expected_token.trim();
    if expected.is_empty() {
        return Err((
            StatusCode::UNAUTHORIZED,
            "未配置插件内部鉴权令牌，拒绝访问内部接口。".to_string(),
        ));
    }
    let provided = headers
        .get("x-tasknexus-plugin-token")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    if provided.is_empty() || !constant_time_eq(provided.as_bytes(), expected.as_bytes()) {
        return Err((
            StatusCode::UNAUTHORIZED,
            "插件内部鉴权令牌缺失或校验失败。".to_string(),
        ));
    }
    Ok(())
}

pub fn extract_header_user_id(headers: &HeaderMap) -> Option<i64> {
    headers
        .get("x-tasknexus-user-id")
        .and_then(|value| value.to_str().ok())
        .and_then(|text| text.trim().parse::<i64>().ok())
        .filter(|user_id| *user_id > 0)
}

pub fn extract_header_username(headers: &HeaderMap) -> String {
    headers
        .get("x-tasknexus-username")
        .and_then(|value| value.to_str().ok())
        .map(decode_header_value)
        .unwrap_or_default()
}

pub async fn load_active_caller(
    pool: &PgPool,
    user_id: i64,
    fallback_username: &str,
) -> Result<AuthenticatedCaller, (StatusCode, String)> {
    let row = sqlx::query(
        "SELECT id::bigint AS id, username, platform_role, is_superuser, is_active
         FROM public.users_user
         WHERE id = $1
         LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("查询用户身份信息失败：{error}"),
        )
    })?
    .ok_or_else(|| (StatusCode::UNAUTHORIZED, "认证用户不存在。".to_string()))?;

    let is_active: bool = row.try_get("is_active").unwrap_or(false);
    if !is_active {
        return Err((StatusCode::UNAUTHORIZED, "当前用户已被禁用。".to_string()));
    }

    let db_username: String = row.try_get("username").unwrap_or_default();
    let username = if !fallback_username.trim().is_empty() {
        fallback_username.trim().to_string()
    } else {
        db_username
    };
    let platform_role: String = row
        .try_get("platform_role")
        .unwrap_or_else(|_| "REPORTER".to_string());
    let is_superuser: bool = row.try_get("is_superuser").unwrap_or(false);

    Ok(AuthenticatedCaller {
        id: row.try_get("id").unwrap_or(user_id),
        username,
        platform_role: platform_role.trim().to_ascii_uppercase(),
        is_superuser,
    })
}

pub async fn authenticate_request(
    pool: &PgPool,
    headers: &HeaderMap,
) -> Result<AuthenticatedCaller, (StatusCode, String)> {
    let user_id = extract_header_user_id(headers).ok_or_else(|| {
        (
            StatusCode::UNAUTHORIZED,
            "未认证或缺少用户身份请求头 x-tasknexus-user-id。".to_string(),
        )
    })?;
    let header_username = extract_header_username(headers);
    load_active_caller(pool, user_id, &header_username).await
}

pub async fn authenticate_websocket_caller(
    pool: &PgPool,
    jwt_secret: &str,
    headers: &HeaderMap,
    query_token: Option<&str>,
) -> Result<AuthenticatedCaller, (StatusCode, String)> {
    if let Some(user_id) = extract_header_user_id(headers) {
        let header_username = extract_header_username(headers);
        return load_active_caller(pool, user_id, &header_username).await;
    }
    let raw_token = query_token
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .and_then(|raw| {
                    raw.trim()
                        .strip_prefix("Bearer ")
                        .or_else(|| raw.trim().strip_prefix("bearer "))
                })
                .map(str::trim)
        })
        .ok_or_else(|| (StatusCode::UNAUTHORIZED, "未认证或缺少访问令牌。".to_string()))?;

    if raw_token.starts_with(DJANGO_PAT_PREFIX) || raw_token.starts_with(ALT_PAT_PREFIX) {
        let digest = hex::encode(Sha256::digest(raw_token.as_bytes()));
        let row = sqlx::query(
            "SELECT user_id::bigint AS user_id, expires_at
             FROM public.users_personalaccesstoken
             WHERE token_hash = $1
             LIMIT 1",
        )
        .bind(&digest)
        .fetch_optional(pool)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("校验个人访问令牌失败：{error}"),
            )
        })?
        .ok_or_else(|| (StatusCode::UNAUTHORIZED, "个人访问令牌无效。".to_string()))?;

        let expires_at: Option<DateTime<Utc>> = row.try_get("expires_at").ok().flatten();
        if let Some(expiration) = expires_at {
            if expiration <= Utc::now() {
                return Err((StatusCode::UNAUTHORIZED, "个人访问令牌已过期。".to_string()));
            }
        }
        let user_id: i64 = row.try_get("user_id").unwrap_or_default();
        return load_active_caller(pool, user_id, "").await;
    }

    if jwt_secret.trim().is_empty() {
        return Err((
            StatusCode::UNAUTHORIZED,
            "未配置 JWT_SECRET，无法校验 WebSocket 访问令牌。".to_string(),
        ));
    }
    let mut validation = Validation::new(Algorithm::HS256);
    validation.validate_exp = true;
    let decoded = decode::<AccessTokenClaims>(
        raw_token,
        &DecodingKey::from_secret(jwt_secret.as_bytes()),
        &validation,
    )
    .map_err(|_| (StatusCode::UNAUTHORIZED, "访问令牌无效或已过期。".to_string()))?;
    if decoded.claims.token_type != "access" {
        return Err((StatusCode::UNAUTHORIZED, "访问令牌类型不匹配。".to_string()));
    }
    load_active_caller(pool, decoded.claims.user_id, "").await
}

pub fn default_required_role(action: &str) -> Option<&'static str> {
    match action {
        "k8s.view" => Some("REPORTER"),
        "k8s.logs" => Some("REPORTER"),
        "k8s.exec" => Some("MAINTAINER"),
        "k8s.operate" => Some("DEVELOPER"),
        "k8s.apply" => Some("MAINTAINER"),
        "k8s.delete" => Some("MAINTAINER"),
        "k8s.manage" => Some("OWNER"),
        _ => None,
    }
}

pub fn role_rank(role: &str) -> i32 {
    match role.trim().to_ascii_uppercase().as_str() {
        "REPORTER" => 0,
        "DEVELOPER" => 1,
        "MAINTAINER" => 2,
        "OWNER" | "SUPER_ADMIN" => 3,
        _ => -1,
    }
}

pub fn parse_role_list(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(|role| role.trim().to_ascii_uppercase())
                .filter(|role| !role.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_user_id_set(value: &Value) -> HashSet<i64> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|entry| {
                    entry
                        .as_i64()
                        .or_else(|| entry.as_str().and_then(|text| text.trim().parse::<i64>().ok()))
                })
                .filter(|user_id| *user_id > 0)
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_access_policy(
    allowed_roles: &Value,
    allowed_user_ids: &Value,
    action_permissions: &Value,
) -> PluginAccessPolicyRow {
    let mut rules = HashMap::new();
    if let Some(entries) = action_permissions.as_object() {
        for (action_key, rule_value) in entries {
            if let Some(rule_object) = rule_value.as_object() {
                let rule = PluginActionRule {
                    allowed_roles: rule_object
                        .get("allowed_roles")
                        .map(parse_role_list)
                        .unwrap_or_default(),
                    allowed_user_ids: rule_object
                        .get("allowed_user_ids")
                        .map(parse_user_id_set)
                        .unwrap_or_default(),
                };
                if rule.is_configured() {
                    rules.insert(action_key.trim().to_string(), rule);
                }
            }
        }
    }
    PluginAccessPolicyRow {
        allowed_roles: parse_role_list(allowed_roles),
        allowed_user_ids: parse_user_id_set(allowed_user_ids),
        action_permissions: rules,
    }
}

pub fn evaluate_permission_decision(
    caller: &AuthenticatedCaller,
    effective_role: &str,
    action: &str,
    policy: &PluginAccessPolicyRow,
    platform_matrix_override: Option<&str>,
) -> Result<(), (StatusCode, String)> {
    if caller.is_platform_owner() {
        return Ok(());
    }

    let plugin_restricted =
        !policy.allowed_roles.is_empty() || !policy.allowed_user_ids.is_empty();
    if plugin_restricted {
        let user_allowed = policy.allowed_user_ids.contains(&caller.id);
        let role_allowed = policy
            .allowed_roles
            .iter()
            .any(|role| role.eq_ignore_ascii_case(&caller.platform_role));
        if !user_allowed && !role_allowed {
            return Err((
                StatusCode::FORBIDDEN,
                "当前用户无权访问 Kubernetes 插件。".to_string(),
            ));
        }
    }

    if let Some(action_rule) = policy.action_permissions.get(action) {
        if action_rule.is_configured() {
            let user_allowed = action_rule.allowed_user_ids.contains(&caller.id);
            let role_allowed = action_rule
                .allowed_roles
                .iter()
                .any(|role| role.eq_ignore_ascii_case(effective_role));
            if user_allowed || role_allowed {
                return Ok(());
            }
            return Err((
                StatusCode::FORBIDDEN,
                format!("无权执行操作：{action}。"),
            ));
        }
    }

    let required_role = platform_matrix_override
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| default_required_role(action))
        .ok_or_else(|| {
            (
                StatusCode::FORBIDDEN,
                format!("未知的 Kubernetes 操作权限：{action}。"),
            )
        })?;

    if role_rank(effective_role) >= role_rank(required_role) {
        return Ok(());
    }

    Err((
        StatusCode::FORBIDDEN,
        format!("权限不足，执行 {action} 需要至少 {required_role} 角色。"),
    ))
}

pub async fn verify_project_exists(
    pool: &PgPool,
    project_id: i64,
) -> Result<(), (StatusCode, String)> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.projects_project WHERE id = $1)",
    )
    .bind(project_id)
    .fetch_one(pool)
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("校验项目存在性失败：{error}"),
        )
    })?;
    if !exists {
        return Err((StatusCode::NOT_FOUND, "指定的项目不存在。".to_string()));
    }
    Ok(())
}

pub async fn load_plugin_access_policy(pool: &PgPool) -> PluginAccessPolicyRow {
    let row = sqlx::query(
        "SELECT allowed_roles, allowed_user_ids, action_permissions
         FROM public.plugin_system_installedplugin
         WHERE plugin_id = 'k8s'
         LIMIT 1",
    )
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    match row {
        Some(record) => {
            let allowed_roles: Value = record
                .try_get("allowed_roles")
                .unwrap_or_else(|_| Value::Array(Vec::new()));
            let allowed_user_ids: Value = record
                .try_get("allowed_user_ids")
                .unwrap_or_else(|_| Value::Array(Vec::new()));
            let action_permissions: Value = record
                .try_get("action_permissions")
                .unwrap_or_else(|_| Value::Object(Default::default()));
            parse_access_policy(&allowed_roles, &allowed_user_ids, &action_permissions)
        }
        None => PluginAccessPolicyRow::default(),
    }
}

async fn load_platform_matrix_override(pool: &PgPool, action: &str) -> Option<String> {
    let config: Option<Value> = sqlx::query_scalar(
        "SELECT config FROM public.platform_config_platformconfig ORDER BY id ASC LIMIT 1",
    )
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    config
        .as_ref()
        .and_then(|value| value.pointer(&format!("/permission_matrix/{action}")))
        .and_then(Value::as_str)
        .map(|role| role.trim().to_ascii_uppercase())
        .filter(|role| !role.is_empty())
}

pub async fn require_k8s_permission(
    pool: &PgPool,
    caller: &AuthenticatedCaller,
    action: &str,
    project_id: Option<i64>,
) -> Result<(), (StatusCode, String)> {
    let effective_role = if let Some(target_project_id) = project_id {
        verify_project_exists(pool, target_project_id).await?;
        if caller.is_platform_owner() {
            "OWNER".to_string()
        } else {
            let member_role: Option<String> = sqlx::query_scalar(
                "SELECT role FROM public.projects_projectmember WHERE project_id = $1 AND user_id = $2 LIMIT 1",
            )
            .bind(target_project_id)
            .bind(caller.id)
            .fetch_optional(pool)
            .await
            .map_err(|error| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("查询项目成员权限失败：{error}"),
                )
            })?;
            match member_role {
                Some(role) => role.trim().to_ascii_uppercase(),
                None => {
                    return Err((
                        StatusCode::FORBIDDEN,
                        "当前用户不是目标项目的成员，无权访问。".to_string(),
                    ));
                }
            }
        }
    } else {
        caller.platform_role.clone()
    };

    let policy = load_plugin_access_policy(pool).await;
    let matrix_override = load_platform_matrix_override(pool, action).await;
    evaluate_permission_decision(
        caller,
        &effective_role,
        action,
        &policy,
        matrix_override.as_deref(),
    )
}

pub fn glob_match(pattern: &str, value: &str) -> bool {
    let pattern_chars: Vec<char> = pattern.chars().collect();
    let value_chars: Vec<char> = value.chars().collect();
    let mut table = vec![vec![false; value_chars.len() + 1]; pattern_chars.len() + 1];
    table[0][0] = true;
    for row in 1..=pattern_chars.len() {
        if pattern_chars[row - 1] == '*' {
            table[row][0] = table[row - 1][0];
        }
    }
    for row in 1..=pattern_chars.len() {
        for column in 1..=value_chars.len() {
            if pattern_chars[row - 1] == '*' {
                table[row][column] = table[row - 1][column] || table[row][column - 1];
            } else if pattern_chars[row - 1] == '?'
                || pattern_chars[row - 1] == value_chars[column - 1]
            {
                table[row][column] = table[row - 1][column - 1];
            }
        }
    }
    table[pattern_chars.len()][value_chars.len()]
}

pub fn match_namespace_pattern(namespace: &str, patterns: &[String]) -> bool {
    for pattern in patterns {
        let cleaned = pattern.trim();
        if cleaned.is_empty() {
            continue;
        }
        if cleaned == "*" || cleaned == namespace || glob_match(cleaned, namespace) {
            return true;
        }
    }
    false
}

pub async fn fetch_project_binding(
    pool: &PgPool,
    project_id: i64,
    cluster_id: i64,
) -> Result<Option<NamespaceBindingRecord>, (StatusCode, String)> {
    let row = sqlx::query(
        "SELECT id::bigint AS id,
                project_id::bigint AS project_id,
                cluster_id::bigint AS cluster_id,
                allowed_namespaces,
                default_namespace,
                allow_exec,
                allow_ai_write
         FROM public.k8s_k8sprojectnamespacebinding
         WHERE project_id = $1 AND cluster_id = $2
         LIMIT 1",
    )
    .bind(project_id)
    .bind(cluster_id)
    .fetch_optional(pool)
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("查询项目命名空间绑定失败：{error}"),
        )
    })?;

    Ok(row.map(|record| {
        let raw_namespaces: Value = record
            .try_get("allowed_namespaces")
            .unwrap_or_else(|_| Value::Array(Vec::new()));
        let allowed_namespaces: Vec<String> = raw_namespaces
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|item| item.trim().to_string())
                    .filter(|item| !item.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        NamespaceBindingRecord {
            id: record.try_get("id").unwrap_or_default(),
            project_id: record.try_get("project_id").unwrap_or(project_id),
            cluster_id: record.try_get("cluster_id").unwrap_or(cluster_id),
            allowed_namespaces,
            default_namespace: record.try_get("default_namespace").unwrap_or_default(),
            allow_exec: record.try_get("allow_exec").unwrap_or(true),
            allow_ai_write: record.try_get("allow_ai_write").unwrap_or(false),
        }
    }))
}

pub fn check_namespace_policy(
    caller: Option<&AuthenticatedCaller>,
    cluster: &K8sClusterRow,
    namespace: &str,
    binding: Option<&NamespaceBindingRecord>,
    has_project_scope: bool,
    require_exec: bool,
    require_ai_write: bool,
) -> Result<(), (StatusCode, String)> {
    if !cluster.enabled {
        return Err((
            StatusCode::FORBIDDEN,
            "目标 Kubernetes 集群已停用。".to_string(),
        ));
    }
    if require_ai_write && !cluster.allow_ai_write {
        return Err((
            StatusCode::FORBIDDEN,
            format!("集群 {} 已禁用 AI MCP 写操作。", cluster.name),
        ));
    }
    if !has_project_scope {
        return Ok(());
    }
    let Some(active_binding) = binding else {
        if caller.is_some_and(AuthenticatedCaller::is_platform_owner) {
            return Ok(());
        }
        return Err((
            StatusCode::FORBIDDEN,
            format!("当前项目未获得集群 {} 的访问授权。", cluster.name),
        ));
    };
    if !namespace.trim().is_empty()
        && !match_namespace_pattern(namespace.trim(), &active_binding.allowed_namespaces)
    {
        return Err((
            StatusCode::FORBIDDEN,
            format!("命名空间 {namespace} 不在当前项目授权白名单内。"),
        ));
    }
    if require_exec && !active_binding.allow_exec {
        return Err((
            StatusCode::FORBIDDEN,
            format!(
                "当前项目在集群 {} 中未开启容器 Web Exec 终端权限。",
                cluster.name
            ),
        ));
    }
    if require_ai_write && !active_binding.allow_ai_write {
        return Err((
            StatusCode::FORBIDDEN,
            format!(
                "当前项目在集群 {} 中未开启 AI MCP 写操作权限。",
                cluster.name
            ),
        ));
    }
    Ok(())
}

pub async fn assert_namespace_allowed(
    pool: &PgPool,
    caller: Option<&AuthenticatedCaller>,
    cluster: &K8sClusterRow,
    namespace: &str,
    project_id: Option<i64>,
    require_exec: bool,
    require_ai_write: bool,
) -> Result<Option<NamespaceBindingRecord>, (StatusCode, String)> {
    let binding = match project_id {
        Some(target_project_id) => fetch_project_binding(pool, target_project_id, cluster.id).await?,
        None => None,
    };
    check_namespace_policy(
        caller,
        cluster,
        namespace,
        binding.as_ref(),
        project_id.is_some(),
        require_exec,
        require_ai_write,
    )?;
    Ok(binding)
}

pub async fn filter_allowed_namespaces(
    pool: &PgPool,
    caller: &AuthenticatedCaller,
    cluster: &K8sClusterRow,
    namespaces: Vec<String>,
    project_id: Option<i64>,
) -> Result<Vec<String>, (StatusCode, String)> {
    let Some(target_project_id) = project_id else {
        return Ok(namespaces);
    };
    let binding = fetch_project_binding(pool, target_project_id, cluster.id).await?;
    let Some(active_binding) = binding else {
        return Ok(if caller.is_platform_owner() {
            namespaces
        } else {
            Vec::new()
        });
    };
    Ok(namespaces
        .into_iter()
        .filter(|namespace| match_namespace_pattern(namespace, &active_binding.allowed_namespaces))
        .collect())
}

pub async fn resolve_effective_namespace(
    pool: &PgPool,
    cluster: &K8sClusterRow,
    requested_namespace: Option<&str>,
    project_id: Option<i64>,
) -> Result<String, (StatusCode, String)> {
    if let Some(explicit) = requested_namespace
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return Ok(explicit.to_string());
    }
    if let Some(target_project_id) = project_id {
        if let Some(binding) = fetch_project_binding(pool, target_project_id, cluster.id).await? {
            if !binding.default_namespace.trim().is_empty() {
                return Ok(binding.default_namespace.trim().to_string());
            }
            if let Some(first_pattern) = binding.allowed_namespaces.first() {
                let cleaned = first_pattern.trim();
                if !cleaned.is_empty() && !cleaned.contains('*') && !cleaned.contains('?') {
                    return Ok(cleaned.to_string());
                }
            }
        }
    }
    let cluster_default = cluster.default_namespace.trim();
    if !cluster_default.is_empty() {
        Ok(cluster_default.to_string())
    } else {
        Ok("default".to_string())
    }
}

pub fn assert_production_confirmation(
    cluster: &K8sClusterRow,
    resource_name: &str,
    confirm_name: &str,
) -> Result<(), (StatusCode, String)> {
    if !cluster.environment.eq_ignore_ascii_case("prod") || !cluster.require_prod_confirm {
        return Ok(());
    }
    if confirm_name.trim() != resource_name.trim() {
        return Err((
            StatusCode::BAD_REQUEST,
            format!(
                "生产集群 {} 已启用高危操作保护，请准确输入目标资源名称「{}」以确认执行。",
                cluster.name, resource_name
            ),
        ));
    }
    Ok(())
}

pub fn assert_deletable_namespace(namespace: &str) -> Result<String, (StatusCode, String)> {
    let target = namespace.trim();
    if target.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "命名空间名称不能为空。".to_string()));
    }
    if PROTECTED_NAMESPACES.contains(&target) {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("禁止删除受保护的系统命名空间：{target}"),
        ));
    }
    Ok(target.to_string())
}

pub fn parse_optional_project_id(
    query_project_id: Option<i64>,
    body: Option<&Value>,
) -> Result<Option<i64>, (StatusCode, String)> {
    if let Some(project_id) = query_project_id {
        if project_id <= 0 {
            return Err((StatusCode::BAD_REQUEST, "项目 ID 格式不正确。".to_string()));
        }
        return Ok(Some(project_id));
    }
    let Some(raw) = body.and_then(|value| value.get("project_id")) else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    if let Some(text) = raw.as_str() {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let parsed = trimmed
            .parse::<i64>()
            .map_err(|_| (StatusCode::BAD_REQUEST, "项目 ID 格式不正确。".to_string()))?;
        if parsed <= 0 {
            return Err((StatusCode::BAD_REQUEST, "项目 ID 格式不正确。".to_string()));
        }
        return Ok(Some(parsed));
    }
    if let Some(number) = raw.as_i64() {
        if number <= 0 {
            return Err((StatusCode::BAD_REQUEST, "项目 ID 格式不正确。".to_string()));
        }
        return Ok(Some(number));
    }
    Err((StatusCode::BAD_REQUEST, "项目 ID 格式不正确。".to_string()))
}
