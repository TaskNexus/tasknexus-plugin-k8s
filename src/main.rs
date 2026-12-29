use std::net::SocketAddr;
use std::sync::Arc;

use axum::ServiceExt;
use sqlx::postgres::PgPoolOptions;
use tasknexus_plugin_k8s::{K8sPluginState, build_service, ensure_rustls_crypto_provider};
use tracing::info;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    ensure_rustls_crypto_provider();
    tracing_subscriber::fmt().init();
    let bind_address: SocketAddr = std::env::var("PLUGIN_BIND_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:18104".to_string())
        .parse()?;
    let database_url = std::env::var("TASKNEXUS_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))
        .unwrap_or_else(|_| "postgres://tasknexus:tasknexus@127.0.0.1:5432/tasknexus".to_string());
    let host_url = std::env::var("TASKNEXUS_HOST_URL").unwrap_or_default();
    let internal_token = std::env::var("PLUGIN_INTERNAL_TOKEN").unwrap_or_default();
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(&database_url)
        .await?;
    let state = Arc::new(K8sPluginState::new(pool, host_url, internal_token));
    let service = build_service(state);
    let listener = tokio::net::TcpListener::bind(bind_address).await?;
    info!("TaskNexus Kubernetes 插件 Worker 已启动：{bind_address}");
    axum::serve(
        listener,
        ServiceExt::<axum::extract::Request>::into_make_service(service),
    )
    .await?;
    Ok(())
}
