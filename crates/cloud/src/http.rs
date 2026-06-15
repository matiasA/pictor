//! Authenticated, metered HTTP API for the subscription product.
//!
//! Auth is `Authorization: Bearer <api_key>`. Errors map to meaningful status
//! codes — notably **402 Payment Required** when an account is out of credits.

use std::sync::Arc;

use agent_editor_core::render::RenderOpts;
use agent_editor_core::Command;
use axum::async_trait;
use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderName, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use uuid::Uuid;

use crate::agent::AgentRunner;
use crate::accounts::Plan;
use crate::service::{Service, ServiceError};

/// Extractor for `Authorization: Bearer <api_key>`. Runs before the body, so a
/// missing key yields 401 (not a 415 from body parsing).
pub struct ApiKey(pub String);

#[async_trait]
impl<S: Send + Sync> FromRequestParts<S> for ApiKey {
    type Rejection = Response;
    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Response> {
        parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "))
            .map(|s| ApiKey(s.to_string()))
            .ok_or_else(|| err_response(ServiceError::Unauthorized))
    }
}

#[derive(Clone)]
pub struct CloudState {
    pub service: Arc<Service>,
    pub agent: Arc<dyn AgentRunner>,
}

pub fn router(state: CloudState) -> Router {
    Router::new()
        .route("/v1/signup", post(signup))
        .route("/v1/account", get(account))
        .route("/v1/sessions", post(create_session))
        .route("/v1/sessions/:id/command", post(command))
        .route("/v1/sessions/:id/batch", post(batch))
        .route("/v1/sessions/:id/agent", post(agent_run))
        .route("/v1/sessions/:id/document", get(document))
        .route("/v1/sessions/:id/render", get(render))
        .with_state(state)
}

fn err_response(e: ServiceError) -> Response {
    let code = match e {
        ServiceError::Unauthorized => StatusCode::UNAUTHORIZED,
        ServiceError::InsufficientCredits { .. } => StatusCode::PAYMENT_REQUIRED,
        ServiceError::SessionNotFound => StatusCode::NOT_FOUND,
        ServiceError::Edit(_) => StatusCode::BAD_REQUEST,
    };
    (code, Json(e.to_json())).into_response()
}

#[derive(Deserialize)]
struct SignupBody {
    email: String,
    #[serde(default)]
    plan: Option<String>,
}

/// Demo signup. In production this is created by the Stripe checkout webhook.
async fn signup(State(st): State<CloudState>, Json(body): Json<SignupBody>) -> Response {
    let plan = match body.plan.as_deref() {
        Some("starter") => Plan::starter(),
        Some("pro") => Plan::pro(),
        _ => Plan::free(),
    };
    let acc = st.service.accounts.create(body.email, &plan);
    Json(serde_json::json!({
        "api_key": acc.api_key,
        "plan": acc.plan,
        "credits": acc.credits,
    }))
    .into_response()
}

async fn account(State(st): State<CloudState>, ApiKey(key): ApiKey) -> Response {
    match st.service.accounts.by_key(&key) {
        Some(a) => Json(serde_json::json!({
            "email": a.email, "plan": a.plan, "credits": a.credits,
        }))
        .into_response(),
        None => err_response(ServiceError::Unauthorized),
    }
}

#[derive(Deserialize)]
struct CreateSession {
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

async fn create_session(
    State(st): State<CloudState>,
    ApiKey(key): ApiKey,
    Json(body): Json<CreateSession>,
) -> Response {
    match st.service.create_session(&key, &body.name, body.width, body.height) {
        Ok(id) => Json(serde_json::json!({ "session_id": id })).into_response(),
        Err(e) => err_response(e),
    }
}

async fn command(
    State(st): State<CloudState>,
    Path(id): Path<Uuid>,
    ApiKey(key): ApiKey,
    Json(cmd): Json<Command>,
) -> Response {
    match st.service.execute(&key, id, cmd) {
        Ok(out) => Json(out).into_response(),
        Err(e) => err_response(e),
    }
}

async fn batch(
    State(st): State<CloudState>,
    Path(id): Path<Uuid>,
    ApiKey(key): ApiKey,
    Json(cmds): Json<Vec<Command>>,
) -> Response {
    match st.service.execute_batch(&key, id, cmds) {
        Ok(out) => Json(out).into_response(),
        Err(e) => err_response(e),
    }
}

#[derive(Deserialize)]
struct AgentBody {
    goal: String,
}

async fn agent_run(
    State(st): State<CloudState>,
    Path(id): Path<Uuid>,
    ApiKey(key): ApiKey,
    Json(body): Json<AgentBody>,
) -> Response {
    match st.agent.run(&body.goal, &st.service, &key, id) {
        Ok(summary) => Json(summary).into_response(),
        Err(e) => err_response(e),
    }
}

async fn document(
    State(st): State<CloudState>,
    Path(id): Path<Uuid>,
    ApiKey(key): ApiKey,
) -> Response {
    match st.service.describe(&key, id) {
        Ok(d) => Json(d).into_response(),
        Err(e) => err_response(e),
    }
}

#[derive(Deserialize)]
struct RenderQuery {
    preview: Option<u32>,
}

async fn render(
    State(st): State<CloudState>,
    Path(id): Path<Uuid>,
    ApiKey(key): ApiKey,
    Query(q): Query<RenderQuery>,
) -> Response {
    let opts = match q.preview {
        Some(max_dim) => RenderOpts::Preview { max_dim },
        None => RenderOpts::Full,
    };
    match st.service.render_png(&key, id, opts) {
        Ok((bytes, remaining)) => (
            [
                (header::CONTENT_TYPE, "image/png".to_string()),
                (HeaderName::from_static("x-credits-remaining"), remaining.to_string()),
            ],
            bytes,
        )
            .into_response(),
        Err(e) => err_response(e),
    }
}
