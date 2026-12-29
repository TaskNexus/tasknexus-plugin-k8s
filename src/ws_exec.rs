use std::sync::Arc;

use axum::{
    extract::{
        Path, Query, State,
        ws::{CloseFrame, Message as AxumMessage, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode},
    response::Response,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_tungstenite::{
    Connector, connect_async_tls_with_config,
    tungstenite::{
        Message as TungsteniteMessage,
        client::IntoClientRequest,
        http::HeaderValue,
    },
};

use crate::auth::{
    assert_namespace_allowed, authenticate_websocket_caller, parse_optional_project_id,
    require_k8s_permission, resolve_effective_namespace,
};
use crate::k8s_client::{encode_path_segment, encode_query_component};
use crate::kubeconfig::{ResolvedK8sEndpoint, build_rustls_client_config};
use crate::{K8sPluginState, fetch_cluster_by_id};

const STDIN_CHANNEL: u8 = 0;
const STDOUT_CHANNEL: u8 = 1;
const STDERR_CHANNEL: u8 = 2;
const ERROR_CHANNEL: u8 = 3;
const RESIZE_CHANNEL: u8 = 4;

const DEFAULT_SHELL_SCRIPT: &str =
    "if command -v bash >/dev/null 2>&1; then exec bash; else exec sh; fi";

#[derive(Debug, Deserialize, Default)]
pub struct ExecWebSocketQuery {
    pub namespace: Option<String>,
    pub container: Option<String>,
    pub project_id: Option<i64>,
    pub token: Option<String>,
}

pub fn build_k8s_exec_ws_url(
    api_server: &str,
    namespace: &str,
    pod_name: &str,
    container: &str,
) -> Result<String, (StatusCode, String)> {
    let trimmed = api_server.trim().trim_end_matches('/');
    let ws_base = if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("集群 API Server 地址协议无效：{trimmed}"),
        ));
    };
    let mut url = format!(
        "{ws_base}/api/v1/namespaces/{}/pods/{}/exec?stdin=true&stdout=true&stderr=true&tty=true&command={}&command=-c&command={}",
        encode_path_segment(namespace),
        encode_path_segment(pod_name),
        encode_query_component("/bin/sh"),
        encode_query_component(DEFAULT_SHELL_SCRIPT),
    );
    if !container.trim().is_empty() {
        url.push_str(&format!(
            "&container={}",
            encode_query_component(container.trim())
        ));
    }
    Ok(url)
}

pub fn encode_k8s_channel_frame(channel: u8, payload: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(payload.len() + 1);
    frame.push(channel);
    frame.extend_from_slice(payload);
    frame
}

pub fn parse_browser_exec_message(text: &str) -> Vec<u8> {
    match serde_json::from_str::<Value>(text) {
        Ok(payload) if payload.is_object() => {
            let message_type = payload.get("type").and_then(Value::as_str).unwrap_or("");
            if message_type == "resize" {
                let cols = payload
                    .get("cols")
                    .and_then(Value::as_i64)
                    .unwrap_or(80)
                    .max(20);
                let rows = payload
                    .get("rows")
                    .and_then(Value::as_i64)
                    .unwrap_or(24)
                    .max(5);
                let resize_json = json!({ "Width": cols, "Height": rows }).to_string();
                encode_k8s_channel_frame(RESIZE_CHANNEL, resize_json.as_bytes())
            } else {
                let data = payload.get("data").and_then(Value::as_str).unwrap_or("");
                encode_k8s_channel_frame(STDIN_CHANNEL, data.as_bytes())
            }
        }
        _ => encode_k8s_channel_frame(STDIN_CHANNEL, text.as_bytes()),
    }
}

pub fn decode_k8s_channel_frame(bytes: &[u8]) -> Option<Value> {
    if bytes.len() <= 1 {
        return None;
    }
    let channel = bytes[0];
    let text = String::from_utf8_lossy(&bytes[1..]).into_owned();
    match channel {
        STDOUT_CHANNEL | STDERR_CHANNEL => Some(json!({ "type": "output", "data": text })),
        ERROR_CHANNEL => {
            if let Ok(status_object) = serde_json::from_str::<Value>(&text) {
                if status_object.get("status").and_then(Value::as_str) == Some("Success") {
                    return None;
                }
                let detail = status_object
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or(&text);
                return Some(json!({ "type": "error", "detail": detail }));
            }
            Some(json!({ "type": "error", "detail": text }))
        }
        _ => None,
    }
}

async fn send_error_and_close(socket: &mut WebSocket, close_code: u16, detail: &str) {
    let payload = json!({ "type": "error", "detail": detail }).to_string();
    let _ = socket.send(AxumMessage::Text(payload.into())).await;
    let _ = socket
        .send(AxumMessage::Close(Some(CloseFrame {
            code: close_code,
            reason: detail.chars().take(120).collect::<String>().into(),
        })))
        .await;
}

async fn connect_k8s_exec_upstream(
    endpoint: &ResolvedK8sEndpoint,
    namespace: &str,
    pod_name: &str,
    container: &str,
) -> Result<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    (StatusCode, String),
> {
    let ws_url = build_k8s_exec_ws_url(&endpoint.api_server, namespace, pod_name, container)?;
    let mut request = ws_url.into_client_request().map_err(|error| {
        (
            StatusCode::BAD_REQUEST,
            format!("构建 Pod Exec WebSocket 请求失败：{error}"),
        )
    })?;
    request.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_static("v4.channel.k8s.io"),
    );
    if let Some(token) = &endpoint.bearer_token {
        let header_value = HeaderValue::from_str(&format!("Bearer {token}")).map_err(|error| {
            (
                StatusCode::BAD_REQUEST,
                format!("构建集群认证请求头失败：{error}"),
            )
        })?;
        request.headers_mut().insert("Authorization", header_value);
    } else if let Some((username, password)) = &endpoint.basic_auth {
        let encoded = STANDARD.encode(format!("{username}:{password}"));
        let header_value = HeaderValue::from_str(&format!("Basic {encoded}")).map_err(|error| {
            (
                StatusCode::BAD_REQUEST,
                format!("构建集群基本认证请求头失败：{error}"),
            )
        })?;
        request.headers_mut().insert("Authorization", header_value);
    }

    let tls_config = build_rustls_client_config(endpoint)?;
    let (upstream_stream, _) = connect_async_tls_with_config(
        request,
        None,
        false,
        Some(Connector::Rustls(tls_config)),
    )
    .await
    .map_err(|error| {
        (
            StatusCode::BAD_GATEWAY,
            format!("打开容器终端连接失败：{error}"),
        )
    })?;
    Ok(upstream_stream)
}

pub async fn ws_pod_exec(
    State(state): State<Arc<K8sPluginState>>,
    headers: HeaderMap,
    Path((cluster_id, pod_name)): Path<(i64, String)>,
    Query(query): Query<ExecWebSocketQuery>,
    upgrade: WebSocketUpgrade,
) -> Response {
    upgrade.on_upgrade(move |mut browser_socket| async move {
        let caller = match authenticate_websocket_caller(
            &state.pool,
            &state.jwt_secret,
            &headers,
            query.token.as_deref(),
        )
        .await
        {
            Ok(authenticated) => authenticated,
            Err((_, message)) => {
                send_error_and_close(&mut browser_socket, 4401, &message).await;
                return;
            }
        };

        let project_id = match parse_optional_project_id(query.project_id, None) {
            Ok(resolved) => resolved,
            Err((_, message)) => {
                send_error_and_close(&mut browser_socket, 4400, &message).await;
                return;
            }
        };

        if let Err((status, message)) =
            require_k8s_permission(&state.pool, &caller, "k8s.exec", project_id).await
        {
            let code = if status == StatusCode::NOT_FOUND { 4404 } else { 4403 };
            send_error_and_close(&mut browser_socket, code, &message).await;
            return;
        }

        let cluster = match fetch_cluster_by_id(&state.pool, cluster_id).await {
            Ok(record) => record,
            Err((_, message)) => {
                send_error_and_close(&mut browser_socket, 4404, &message).await;
                return;
            }
        };

        let effective_namespace = match resolve_effective_namespace(
            &state.pool,
            &cluster,
            query.namespace.as_deref(),
            project_id,
        )
        .await
        {
            Ok(namespace) => namespace,
            Err((_, message)) => {
                send_error_and_close(&mut browser_socket, 4403, &message).await;
                return;
            }
        };

        if let Err((_, message)) = assert_namespace_allowed(
            &state.pool,
            Some(&caller),
            &cluster,
            &effective_namespace,
            project_id,
            true,
            false,
        )
        .await
        {
            send_error_and_close(&mut browser_socket, 4403, &message).await;
            return;
        }

        let container = query.container.unwrap_or_default().trim().to_string();
        let endpoint = match state.resolve_k8s_endpoint(&cluster).await {
            Ok(resolved) => resolved,
            Err((_, message)) => {
                send_error_and_close(&mut browser_socket, 4500, &message).await;
                return;
            }
        };

        let upstream_stream = match connect_k8s_exec_upstream(
            &endpoint,
            &effective_namespace,
            &pod_name,
            &container,
        )
        .await
        {
            Ok(stream) => stream,
            Err((_, message)) => {
                send_error_and_close(&mut browser_socket, 4500, &message).await;
                return;
            }
        };

        let container_label = if container.is_empty() {
            "默认"
        } else {
            container.as_str()
        };
        state
            .record_audit(
                Some(&cluster),
                project_id,
                Some(caller.id),
                "console",
                None,
                &effective_namespace,
                "Pod",
                &pod_name,
                "pod.exec",
                &format!("进入容器 Web Exec 终端（容器：{container_label}）"),
                "",
                "",
                true,
                "",
            )
            .await;

        let (mut browser_sender, mut browser_receiver) = browser_socket.split();
        let (mut upstream_sender, mut upstream_receiver) = upstream_stream.split();

        let browser_to_upstream = async {
            while let Some(Ok(message)) = browser_receiver.next().await {
                match message {
                    AxumMessage::Text(text) => {
                        let frame = parse_browser_exec_message(text.as_str());
                        if upstream_sender
                            .send(TungsteniteMessage::Binary(frame.into()))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    AxumMessage::Binary(bytes) => {
                        let frame = encode_k8s_channel_frame(STDIN_CHANNEL, bytes.as_ref());
                        if upstream_sender
                            .send(TungsteniteMessage::Binary(frame.into()))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    AxumMessage::Close(_) => {
                        let _ = upstream_sender.send(TungsteniteMessage::Close(None)).await;
                        break;
                    }
                    AxumMessage::Ping(payload) => {
                        let _ = upstream_sender
                            .send(TungsteniteMessage::Ping(payload.to_vec().into()))
                            .await;
                    }
                    AxumMessage::Pong(_) => {}
                }
            }
        };

        let upstream_to_browser = async {
            while let Some(Ok(message)) = upstream_receiver.next().await {
                match message {
                    TungsteniteMessage::Binary(bytes) => {
                        if let Some(output_json) = decode_k8s_channel_frame(bytes.as_ref()) {
                            if browser_sender
                                .send(AxumMessage::Text(output_json.to_string().into()))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                    TungsteniteMessage::Text(text) => {
                        let output_json = json!({ "type": "output", "data": text.as_str() });
                        if browser_sender
                            .send(AxumMessage::Text(output_json.to_string().into()))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    TungsteniteMessage::Close(_) => {
                        let _ = browser_sender.send(AxumMessage::Close(None)).await;
                        break;
                    }
                    TungsteniteMessage::Ping(payload) => {
                        let _ = browser_sender
                            .send(AxumMessage::Pong(payload.to_vec().into()))
                            .await;
                    }
                    TungsteniteMessage::Pong(_) | TungsteniteMessage::Frame(_) => {}
                }
            }
        };

        tokio::select! {
            _ = browser_to_upstream => {}
            _ = upstream_to_browser => {}
        }
    })
}
