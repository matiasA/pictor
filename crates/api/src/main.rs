//! `imgedit-api` — thin binary over the [`agent_editor_api`] library.

use std::net::SocketAddr;

use agent_editor_api::{router, AppState};
use agent_editor_core::Engine;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let width: u32 = std::env::var("CANVAS_W").ok().and_then(|v| v.parse().ok()).unwrap_or(512);
    let height: u32 = std::env::var("CANVAS_H").ok().and_then(|v| v.parse().ok()).unwrap_or(512);

    let state = AppState::new(Engine::new("session", width, height));
    let app = router(state);

    let addr: SocketAddr = std::env::var("BIND")
        .unwrap_or_else(|_| "127.0.0.1:7000".into())
        .parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    println!("imgedit-api listening on http://{addr}  (open it to supervise)");
    axum::serve(listener, app).await?;
    Ok(())
}
