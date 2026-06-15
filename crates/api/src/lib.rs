//! The HTTP face of the editor core, as a reusable library.
//!
//! Exposes an [`AppState`] (a shared live [`Engine`] session) and a [`router`]
//! that both the standalone `imgedit-api` binary and the desktop app mount. The
//! desktop app runs this server in-process so the native window *and* any
//! external agent (OpenAI harness, MCP) operate on the exact same document.

use std::sync::{Arc, Mutex};

use agent_editor_agent::{self as agent, AgentConfig};
use agent_editor_core::command::ImageSource;
use agent_editor_core::render::RenderOpts;
use agent_editor_core::{Command, Engine};
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use std::convert::Infallible;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::{Stream, StreamExt};
use tower_http::cors::CorsLayer;

#[derive(Clone)]
pub struct AppState {
    pub engine: Arc<Mutex<Engine>>,
    tx: tokio::sync::broadcast::Sender<String>,
}

impl AppState {
    pub fn new(engine: Engine) -> Self {
        let (tx, _rx) = tokio::sync::broadcast::channel::<String>(64);
        AppState { engine: Arc::new(Mutex::new(engine)), tx }
    }

    /// Share an already-wrapped engine (so another owner — e.g. Tauri state —
    /// can hold the same `Arc`).
    pub fn from_shared(engine: Arc<Mutex<Engine>>) -> Self {
        let (tx, _rx) = tokio::sync::broadcast::channel::<String>(64);
        AppState { engine, tx }
    }

    /// Build and broadcast the current descriptor so SSE subscribers update.
    pub fn broadcast(&self) {
        let desc = { self.engine.lock().unwrap().describe() };
        if let Ok(s) = serde_json::to_string(&desc) {
            let _ = self.tx.send(s);
        }
    }
}

/// The full editor router. CORS is permissive so a Tauri webview (origin
/// `tauri://localhost`) can call the localhost server.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/document", get(get_document))
        .route("/render", get(get_render))
        .route("/command", post(post_command))
        .route("/batch", post(post_batch))
        .route("/undo", post(post_undo))
        .route("/redo", post(post_redo))
        .route("/history", get(get_history))
        .route("/events", get(sse_events))
        .route("/new", post(post_new))
        .route("/upload", post(post_upload))
        .route("/agent", post(post_agent))
        .layer(CorsLayer::permissive())
        .with_state(state)
}

async fn get_document(State(state): State<AppState>) -> Response {
    let desc = state.engine.lock().unwrap().describe();
    Json(desc).into_response()
}

#[derive(Deserialize)]
struct RenderQuery {
    preview: Option<u32>,
}

async fn get_render(State(state): State<AppState>, Query(q): Query<RenderQuery>) -> Response {
    let opts = match q.preview {
        Some(max_dim) => RenderOpts::Preview { max_dim },
        None => RenderOpts::Full,
    };
    let png = { state.engine.lock().unwrap().render_png(opts) };
    match png {
        Ok(bytes) => ([(header::CONTENT_TYPE, "image/png")], bytes).into_response(),
        Err(e) => error_response(e),
    }
}

async fn post_command(State(state): State<AppState>, Json(cmd): Json<Command>) -> Response {
    let result = { state.engine.lock().unwrap().execute(cmd) };
    finish(&state, result)
}

async fn post_batch(State(state): State<AppState>, Json(cmds): Json<Vec<Command>>) -> Response {
    let result = { state.engine.lock().unwrap().execute_batch(cmds) };
    finish(&state, result)
}

async fn post_undo(State(state): State<AppState>) -> Response {
    let result = { state.engine.lock().unwrap().undo() };
    finish(&state, result)
}

async fn post_redo(State(state): State<AppState>) -> Response {
    let result = { state.engine.lock().unwrap().redo() };
    finish(&state, result)
}

fn finish(
    state: &AppState,
    result: agent_editor_core::Result<agent_editor_core::command::CommandOutput>,
) -> Response {
    match result {
        Ok(out) => {
            state.broadcast();
            let desc = state.engine.lock().unwrap().describe();
            Json(serde_json::json!({ "output": out, "document": desc })).into_response()
        }
        Err(e) => error_response(e),
    }
}

async fn get_history(State(state): State<AppState>) -> Response {
    let h = state.engine.lock().unwrap().history_json();
    Json(h).into_response()
}

async fn sse_events(
    State(state): State<AppState>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = state.tx.subscribe();
    let stream = BroadcastStream::new(rx).filter_map(|msg| match msg {
        Ok(data) => Some(Ok(Event::default().data(data))),
        Err(_) => None,
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

#[derive(Deserialize)]
struct NewBody {
    #[serde(default = "default_name")]
    name: String,
    #[serde(default = "default_dim")]
    width: u32,
    #[serde(default = "default_dim")]
    height: u32,
}
fn default_name() -> String {
    "untitled".into()
}
fn default_dim() -> u32 {
    768
}

/// Replace the document with a fresh blank canvas ("create from scratch").
async fn post_new(State(state): State<AppState>, Json(body): Json<NewBody>) -> Response {
    {
        let mut eng = state.engine.lock().unwrap();
        *eng = Engine::new(body.name, body.width.max(1), body.height.max(1));
    }
    state.broadcast();
    let desc = state.engine.lock().unwrap().describe();
    Json(desc).into_response()
}

#[derive(Deserialize)]
struct UploadQuery {
    name: Option<String>,
    /// "canvas" (default): resize the canvas to fit the image. "none": leave the
    /// canvas as-is (the image may extend past it).
    fit: Option<String>,
}

/// Upload an image (raw PNG/JPEG body) and add it as a new raster layer. By
/// default the canvas is resized to the image so the whole picture is visible.
async fn post_upload(
    State(state): State<AppState>,
    Query(q): Query<UploadQuery>,
    body: Bytes,
) -> Response {
    let name = q.name.unwrap_or_else(|| "image".into());
    let fit_canvas = q.fit.as_deref() != Some("none");
    let result = {
        let mut eng = state.engine.lock().unwrap();
        match eng.assets.put(body.to_vec()) {
            Ok(asset) => {
                let r = eng.execute(Command::LoadImage {
                    source: ImageSource::Asset { asset },
                    name,
                    index: None,
                });
                // Fit the canvas to the just-loaded image (it sits at origin).
                if r.is_ok() && fit_canvas {
                    if let Some(l) = eng.document.layers.last() {
                        let (w, h) = (l.bounds.width.max(1), l.bounds.height.max(1));
                        eng.document.canvas.width = w;
                        eng.document.canvas.height = h;
                    }
                }
                r
            }
            Err(e) => Err(e),
        }
    };
    match result {
        Ok(out) => {
            state.broadcast();
            let desc = state.engine.lock().unwrap().describe();
            Json(serde_json::json!({ "output": out, "document": desc })).into_response()
        }
        Err(e) => error_response(e),
    }
}

#[derive(Deserialize)]
struct AgentBody {
    goal: String,
    #[serde(flatten)]
    config: AgentConfig,
}

/// Run the in-process AI agent on a task. Emits live preview updates (SSE) as it
/// edits. The agent config (endpoint/key/model) comes from the request body, so
/// the desktop app's settings panel supplies it.
async fn post_agent(State(state): State<AppState>, Json(body): Json<AgentBody>) -> Response {
    let st = state.clone();
    let on_change = move || st.broadcast();
    match agent::run(&body.config, &body.goal, state.engine.as_ref(), &on_change).await {
        Ok(run) => {
            state.broadcast();
            let desc = state.engine.lock().unwrap().describe();
            Json(serde_json::json!({
                "steps": run.steps,
                "message": run.message,
                "document": desc,
            }))
            .into_response()
        }
        Err(e) => {
            let code = match e {
                agent::AgentError::BadConfig(_) => StatusCode::BAD_REQUEST,
                _ => StatusCode::BAD_GATEWAY,
            };
            (code, Json(e.to_json())).into_response()
        }
    }
}

fn error_response(e: agent_editor_core::EditError) -> Response {
    (StatusCode::BAD_REQUEST, Json(e.to_json())).into_response()
}

async fn index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

pub const INDEX_HTML: &str = include_str!("index.html");
