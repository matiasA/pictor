//! `imgedit-cloud` — the metered, multi-tenant subscription backend.
//!
//! Demo wiring: an in-memory [`Service`] + a [`ScriptedAgent`] so `/agent` does
//! something without an LLM key. In production, swap [`ScriptedAgent`] for the
//! OpenAI-backed runner and the account store for Postgres + Stripe.

use std::net::SocketAddr;
use std::sync::Arc;

use agent_editor_cloud::agent::ScriptedAgent;
use agent_editor_cloud::http::{router, CloudState};
use agent_editor_cloud::Service;
use agent_editor_core::command::LayerKindTag;
use agent_editor_core::{Command, Rgba};
use agent_editor_core::document::Rect;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let service = Arc::new(Service::new());
    let agent = Arc::new(ScriptedAgent::new(demo_plan()));
    let state = CloudState { service, agent };

    let addr: SocketAddr = std::env::var("BIND")
        .unwrap_or_else(|_| "127.0.0.1:7100".into())
        .parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    println!("imgedit-cloud listening on http://{addr}");
    println!("  POST /v1/signup   {{\"email\":\"you@x.com\",\"plan\":\"starter\"}}  → api_key");
    axum::serve(listener, router(state)).await?;
    Ok(())
}

/// What the stand-in agent "designs" when asked for a goal.
fn demo_plan() -> Vec<Command> {
    let raster = |name: &str, fill: Option<Rgba>| Command::AddLayer {
        name: name.into(),
        kind: LayerKindTag::Raster,
        fill,
        width: None,
        height: None,
        content: None,
        effects: vec![],
        index: None,
    };
    vec![
        raster("sky", Some(Rgba::new(250, 160, 90, 255))),
        raster("sun", None),
        Command::DrawRect {
            target: "sun".into(),
            rect: Rect::new(300, 160, 160, 160),
            color: Rgba::new(255, 240, 180, 255),
            fill: true,
        },
        raster("foreground", None),
        Command::DrawRect {
            target: "foreground".into(),
            rect: Rect::new(0, 560, 768, 208),
            color: Rgba::new(40, 30, 55, 255),
            fill: true,
        },
        Command::AddLayer {
            name: "mood".into(),
            kind: LayerKindTag::Adjustment,
            fill: None,
            width: None,
            height: None,
            content: None,
            effects: vec![agent_editor_core::AdjustmentEffect::Contrast(0.15)],
            index: None,
        },
    ]
}
