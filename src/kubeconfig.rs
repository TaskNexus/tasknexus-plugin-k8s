use std::collections::HashMap;
use std::io::Cursor;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::http::StatusCode;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{
    ClientConfig, DigitallySignedStruct, Error as RustlsError, RootCertStore, SignatureScheme,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::auth::glob_match;

static CRYPTO_PROVIDER_INIT: OnceLock<()> = OnceLock::new();

#[allow(deprecated)]
fn ring_crypto_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

pub fn ensure_rustls_crypto_provider() {
    CRYPTO_PROVIDER_INIT.get_or_init(|| {
        let _ = ring_crypto_provider().install_default();
    });
}

#[derive(Debug, Clone)]
pub struct KubeconfigMetadata {
    pub contexts: Vec<String>,
    pub current_context: String,
    pub api_server: String,
}

impl KubeconfigMetadata {
    pub fn to_json(&self) -> Value {
        json!({
            "contexts": self.contexts,
            "current_context": self.current_context,
            "api_server": self.api_server
        })
    }
}

#[derive(Debug, Clone)]
pub struct SyncedContextEntry {
    pub context_name: String,
    pub cluster_name: String,
    pub api_server: String,
    pub default_namespace: String,
    pub is_current_context: bool,
    pub kubeconfig_yaml: String,
    pub content_sha256: String,
}

#[derive(Debug, Clone)]
pub struct ResolvedK8sEndpoint {
    pub api_server: String,
    pub bearer_token: Option<String>,
    pub basic_auth: Option<(String, String)>,
    pub ca_pem: Option<Vec<u8>>,
    pub client_cert_pem: Option<Vec<u8>>,
    pub client_key_pem: Option<Vec<u8>>,
    pub verify_ssl: bool,
}

pub fn extract_kubeconfig_metadata(kubeconfig_text: &str) -> Result<KubeconfigMetadata, String> {
    let parsed: Value = serde_yaml::from_str(kubeconfig_text)
        .map_err(|error| format!("解析 Kubeconfig YAML 失败：{error}"))?;
    if !parsed.is_object() {
        return Err("Kubeconfig 格式无效，必须是有效的 YAML 对象。".to_string());
    }
    let contexts: Vec<String> = parsed
        .get("contexts")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("name").and_then(Value::as_str))
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    let current_context = parsed
        .get("current-context")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .or_else(|| contexts.first().cloned())
        .unwrap_or_default();

    let cluster_name_for_current = parsed
        .get("contexts")
        .and_then(Value::as_array)
        .and_then(|items| {
            items.iter().find(|entry| {
                entry.get("name").and_then(Value::as_str).map(str::trim)
                    == Some(current_context.as_str())
            })
        })
        .and_then(|entry| entry.pointer("/context/cluster").and_then(Value::as_str))
        .map(str::trim)
        .unwrap_or("");

    let clusters = parsed
        .get("clusters")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let api_server = clusters
        .iter()
        .find(|entry| {
            !cluster_name_for_current.is_empty()
                && entry.get("name").and_then(Value::as_str).map(str::trim)
                    == Some(cluster_name_for_current)
        })
        .or_else(|| clusters.first())
        .and_then(|entry| entry.pointer("/cluster/server").and_then(Value::as_str))
        .map(str::trim)
        .unwrap_or("")
        .to_string();

    Ok(KubeconfigMetadata {
        contexts,
        current_context,
        api_server,
    })
}

pub fn resolve_kubeconfig_endpoint(
    kubeconfig_text: &str,
    requested_context: &str,
    fallback_api_server: &str,
    cluster_verify_ssl: bool,
) -> Result<ResolvedK8sEndpoint, (StatusCode, String)> {
    let parsed: Value = serde_yaml::from_str(kubeconfig_text).map_err(|error| {
        (
            StatusCode::BAD_REQUEST,
            format!("解析集群 Kubeconfig 失败：{error}"),
        )
    })?;
    if !parsed.is_object() {
        return Err((
            StatusCode::BAD_REQUEST,
            "集群 Kubeconfig 内容无效。".to_string(),
        ));
    }

    let contexts = parsed
        .get("contexts")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                "集群 Kubeconfig 缺少有效的 contexts 定义。".to_string(),
            )
        })?;
    if contexts.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "集群 Kubeconfig 不包含任何 Context。".to_string(),
        ));
    }

    let explicit_context = requested_context.trim();
    let current_context = parsed
        .get("current-context")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let target_context = if !explicit_context.is_empty() {
        explicit_context
    } else {
        current_context
    };

    let chosen_context = if !target_context.is_empty() {
        contexts
            .iter()
            .find(|entry| entry.get("name").and_then(Value::as_str).map(str::trim) == Some(target_context))
            .ok_or_else(|| {
                (
                    StatusCode::BAD_REQUEST,
                    format!("Kubeconfig 中未找到指定的 Context：{target_context}。"),
                )
            })?
    } else {
        contexts.first().ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                "Kubeconfig 中不包含可用的 Context。".to_string(),
            )
        })?
    };

    let context_name = chosen_context
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(target_context);
    let cluster_reference = chosen_context
        .pointer("/context/cluster")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let user_reference = chosen_context
        .pointer("/context/user")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");

    let clusters = parsed
        .get("clusters")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                "集群 Kubeconfig 缺少有效的 clusters 定义。".to_string(),
            )
        })?;
    let cluster_entry = clusters
        .iter()
        .find(|entry| {
            entry.get("name").and_then(Value::as_str).map(str::trim) == Some(cluster_reference)
        })
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                format!("Context {context_name} 引用的集群 {cluster_reference} 不存在。"),
            )
        })?;

    let mut api_server = cluster_entry
        .pointer("/cluster/server")
        .and_then(Value::as_str)
        .map(|value| value.trim().trim_end_matches('/').to_string())
        .unwrap_or_default();
    if api_server.is_empty() {
        api_server = fallback_api_server.trim().trim_end_matches('/').to_string();
    }
    if api_server.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "集群缺少有效的 API Server 地址。".to_string(),
        ));
    }

    let mut verify_ssl = cluster_verify_ssl;
    if cluster_entry
        .pointer("/cluster/insecure-skip-tls-verify")
        .and_then(Value::as_bool)
        == Some(true)
    {
        verify_ssl = false;
    }

    let ca_pem = if let Some(encoded_ca) = cluster_entry
        .pointer("/cluster/certificate-authority-data")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let decoded = STANDARD.decode(encoded_ca).map_err(|error| {
            (
                StatusCode::BAD_REQUEST,
                format!("解码 Kubeconfig certificate-authority-data 失败：{error}"),
            )
        })?;
        Some(decoded)
    } else if let Some(ca_path) = cluster_entry
        .pointer("/cluster/certificate-authority")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let file_bytes = std::fs::read(ca_path).map_err(|error| {
            (
                StatusCode::BAD_REQUEST,
                format!("读取 Kubeconfig CA 证书文件失败：{error}"),
            )
        })?;
        Some(file_bytes)
    } else {
        None
    };

    let mut bearer_token = None;
    let mut basic_auth = None;
    let mut client_cert_pem = None;
    let mut client_key_pem = None;

    if !user_reference.is_empty() {
        let users = parsed
            .get("users")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                (
                    StatusCode::BAD_REQUEST,
                    format!("Context {context_name} 引用的用户凭据 {user_reference} 不存在。"),
                )
            })?;
        let user_entry = users
            .iter()
            .find(|entry| {
                entry.get("name").and_then(Value::as_str).map(str::trim) == Some(user_reference)
            })
            .ok_or_else(|| {
                (
                    StatusCode::BAD_REQUEST,
                    format!("Context {context_name} 引用的用户凭据 {user_reference} 不存在。"),
                )
            })?;

        if let Some(token) = user_entry
            .pointer("/user/token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            bearer_token = Some(token.to_string());
        }
        if let (Some(cert_encoded), Some(key_encoded)) = (
            user_entry
                .pointer("/user/client-certificate-data")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty()),
            user_entry
                .pointer("/user/client-key-data")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty()),
        ) {
            let cert_bytes = STANDARD.decode(cert_encoded).map_err(|error| {
                (
                    StatusCode::BAD_REQUEST,
                    format!("解码 Kubeconfig 客户端证书失败：{error}"),
                )
            })?;
            let key_bytes = STANDARD.decode(key_encoded).map_err(|error| {
                (
                    StatusCode::BAD_REQUEST,
                    format!("解码 Kubeconfig 客户端私钥失败：{error}"),
                )
            })?;
            client_cert_pem = Some(cert_bytes);
            client_key_pem = Some(key_bytes);
        } else if let (Some(cert_path), Some(key_path)) = (
            user_entry
                .pointer("/user/client-certificate")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty()),
            user_entry
                .pointer("/user/client-key")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty()),
        ) {
            let cert_bytes = std::fs::read(cert_path).map_err(|error| {
                (
                    StatusCode::BAD_REQUEST,
                    format!("读取 Kubeconfig 客户端证书文件失败：{error}"),
                )
            })?;
            let key_bytes = std::fs::read(key_path).map_err(|error| {
                (
                    StatusCode::BAD_REQUEST,
                    format!("读取 Kubeconfig 客户端私钥文件失败：{error}"),
                )
            })?;
            client_cert_pem = Some(cert_bytes);
            client_key_pem = Some(key_bytes);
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

    Ok(ResolvedK8sEndpoint {
        api_server,
        bearer_token,
        basic_auth,
        ca_pem,
        client_cert_pem,
        client_key_pem,
        verify_ssl,
    })
}

pub fn parse_pem_certificates(pem_bytes: &[u8]) -> Result<Vec<CertificateDer<'static>>, (StatusCode, String)> {
    let mut cursor = Cursor::new(pem_bytes);
    let mut certificates = Vec::new();
    for item in rustls_pemfile::certs(&mut cursor) {
        let cert = item.map_err(|error| {
            (
                StatusCode::BAD_REQUEST,
                format!("解析 PEM 证书链失败：{error}"),
            )
        })?;
        certificates.push(cert);
    }
    if certificates.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "解析集群 CA 证书链失败：未包含有效的 PEM 证书。".to_string(),
        ));
    }
    Ok(certificates)
}

pub fn parse_pem_private_key(pem_bytes: &[u8]) -> Result<PrivateKeyDer<'static>, (StatusCode, String)> {
    let mut cursor = Cursor::new(pem_bytes);
    rustls_pemfile::private_key(&mut cursor)
        .map_err(|error| {
            (
                StatusCode::BAD_REQUEST,
                format!("解析客户端私钥 PEM 失败：{error}"),
            )
        })?
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                "客户端私钥 PEM 中未找到有效的私钥对象。".to_string(),
            )
        })
}

pub fn build_reqwest_client(
    endpoint: &ResolvedK8sEndpoint,
    request_timeout: Option<Duration>,
) -> Result<reqwest::Client, (StatusCode, String)> {
    ensure_rustls_crypto_provider();
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .danger_accept_invalid_certs(!endpoint.verify_ssl);
    if let Some(timeout) = request_timeout {
        builder = builder.timeout(timeout);
    }
    if endpoint.verify_ssl {
        if let Some(ca_bytes) = &endpoint.ca_pem {
            let certificates = parse_pem_certificates(ca_bytes)?;
            for certificate_der in certificates {
                let certificate =
                    reqwest::Certificate::from_der(certificate_der.as_ref()).map_err(|error| {
                        (
                            StatusCode::BAD_REQUEST,
                            format!("加载 CA 证书链失败：{error}"),
                        )
                    })?;
                builder = builder.add_root_certificate(certificate);
            }
        }
    }
    if let (Some(cert_bytes), Some(key_bytes)) = (&endpoint.client_cert_pem, &endpoint.client_key_pem) {
        let mut combined = Vec::with_capacity(cert_bytes.len() + key_bytes.len() + 2);
        combined.extend_from_slice(cert_bytes);
        combined.push(b'\n');
        combined.extend_from_slice(key_bytes);
        let identity = reqwest::Identity::from_pem(&combined).map_err(|error| {
            (
                StatusCode::BAD_REQUEST,
                format!("加载 Kubeconfig 客户端证书失败：{error}"),
            )
        })?;
        builder = builder.identity(identity);
    }
    builder.build().map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("构建 Kubernetes HTTP 客户端失败：{error}"),
        )
    })
}

#[derive(Debug)]
struct InsecureServerCertVerifier;

impl ServerCertVerifier for InsecureServerCertVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, RustlsError> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _certificate: &CertificateDer<'_>,
        _signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _certificate: &CertificateDer<'_>,
        _signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        ring_crypto_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

pub fn build_rustls_client_config(
    endpoint: &ResolvedK8sEndpoint,
) -> Result<Arc<ClientConfig>, (StatusCode, String)> {
    ensure_rustls_crypto_provider();
    let base_builder = ClientConfig::builder_with_provider(Arc::new(ring_crypto_provider()))
    .with_safe_default_protocol_versions()
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("初始化 TLS 协议配置失败：{error}"),
        )
    })?;

    let client_auth_builder = if endpoint.verify_ssl {
        let mut root_store = RootCertStore::empty();
        root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        if let Some(ca_bytes) = &endpoint.ca_pem {
            let certificates = parse_pem_certificates(ca_bytes)?;
            for certificate_der in certificates {
                root_store.add(certificate_der).map_err(|error| {
                    (
                        StatusCode::BAD_REQUEST,
                        format!("添加 CA 证书至 TLS 信任库失败：{error}"),
                    )
                })?;
            }
        }
        base_builder.with_root_certificates(root_store)
    } else {
        base_builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(InsecureServerCertVerifier))
    };

    let config = if let (Some(cert_bytes), Some(key_bytes)) =
        (&endpoint.client_cert_pem, &endpoint.client_key_pem)
    {
        let cert_chain = parse_pem_certificates(cert_bytes)?;
        let private_key = parse_pem_private_key(key_bytes)?;
        client_auth_builder
            .with_client_auth_cert(cert_chain, private_key)
            .map_err(|error| {
                (
                    StatusCode::BAD_REQUEST,
                    format!("配置 WebSocket 客户端证书失败：{error}"),
                )
            })?
    } else {
        client_auth_builder.with_no_client_auth()
    };

    Ok(Arc::new(config))
}

fn matches_context_patterns(value: &str, patterns: &[String]) -> bool {
    for pattern in patterns {
        let cleaned = pattern.trim();
        if cleaned.is_empty() {
            continue;
        }
        if cleaned == "*" || cleaned == value || glob_match(cleaned, value) {
            return true;
        }
    }
    false
}

pub fn split_kubeconfig_by_context(
    raw_yaml: &str,
    include_patterns: &[String],
    exclude_patterns: &[String],
) -> Result<Vec<SyncedContextEntry>, (StatusCode, String)> {
    let parsed: Value = serde_yaml::from_str(raw_yaml).map_err(|error| {
        (
            StatusCode::BAD_REQUEST,
            format!("远端 kubeconfig YAML 解析失败：{error}"),
        )
    })?;
    let Some(parsed_object) = parsed.as_object() else {
        return Err((
            StatusCode::BAD_REQUEST,
            "远端 kubeconfig 缺少有效的 contexts 定义。".to_string(),
        ));
    };
    let raw_contexts = parsed_object
        .get("contexts")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                "远端 kubeconfig 缺少有效的 contexts 定义。".to_string(),
            )
        })?;

    let mut clusters_by_name = HashMap::new();
    if let Some(clusters) = parsed_object.get("clusters").and_then(Value::as_array) {
        for item in clusters {
            if let Some(name) = item.get("name").and_then(Value::as_str).map(str::trim) {
                if !name.is_empty() {
                    clusters_by_name.insert(name.to_string(), item.clone());
                }
            }
        }
    }

    let mut users_by_name = HashMap::new();
    if let Some(users) = parsed_object.get("users").and_then(Value::as_array) {
        for item in users {
            if let Some(name) = item.get("name").and_then(Value::as_str).map(str::trim) {
                if !name.is_empty() {
                    users_by_name.insert(name.to_string(), item.clone());
                }
            }
        }
    }

    let current_context = parsed_object
        .get("current-context")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let api_version = parsed_object
        .get("apiVersion")
        .and_then(Value::as_str)
        .unwrap_or("v1");
    let preferences = parsed_object
        .get("preferences")
        .cloned()
        .unwrap_or_else(|| json!({}));

    let includes: Vec<String> = include_patterns
        .iter()
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .collect();
    let excludes: Vec<String> = exclude_patterns
        .iter()
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .collect();

    let mut entries = Vec::new();
    for raw_context in raw_contexts {
        let Some(context_name) = raw_context
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        if !includes.is_empty() && !matches_context_patterns(context_name, &includes) {
            continue;
        }
        if !excludes.is_empty() && matches_context_patterns(context_name, &excludes) {
            continue;
        }
        let Some(context_body) = raw_context.get("context").and_then(Value::as_object) else {
            continue;
        };
        let cluster_name = context_body
            .get("cluster")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let user_name = context_body
            .get("user")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let default_namespace = context_body
            .get("namespace")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("default")
            .to_string();

        let cluster_entry = clusters_by_name.get(cluster_name).ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                format!("Context {context_name} 引用的集群 {cluster_name} 不存在。"),
            )
        })?;
        let user_entry = users_by_name.get(user_name);
        let users_vec: Vec<Value> = user_entry.cloned().into_iter().collect();

        let single_document = json!({
            "apiVersion": api_version,
            "kind": "Config",
            "current-context": context_name,
            "preferences": preferences,
            "clusters": [cluster_entry],
            "contexts": [raw_context],
            "users": users_vec
        });
        let single_yaml = serde_yaml::to_string(&single_document).map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("序列化拆分后的 kubeconfig 失败：{error}"),
            )
        })?;
        let api_server = cluster_entry
            .pointer("/cluster/server")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        let content_sha256 = hex::encode(Sha256::digest(single_yaml.as_bytes()));

        entries.push(SyncedContextEntry {
            context_name: context_name.to_string(),
            cluster_name: cluster_name.to_string(),
            api_server,
            default_namespace,
            is_current_context: context_name == current_context,
            kubeconfig_yaml: single_yaml,
            content_sha256,
        });
    }

    if entries.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "过滤后没有可同步的 Kubernetes Context。".to_string(),
        ));
    }
    Ok(entries)
}
