//! The metered service facade — what every front-end (HTTP, future gRPC) calls.
//!
//! Each operation: authenticate → price → charge → run → **refund if rejected**.
//! Users are never charged for a command the editor turns down.

use agent_editor_core::command::CommandOutput;
use agent_editor_core::render::RenderOpts;
use agent_editor_core::{Command, DocumentDescriptor, EditError};
use serde::Serialize;

use crate::accounts::Accounts;
use crate::meter;
use crate::sessions::{SessionId, Sessions};

pub struct Service {
    pub accounts: Accounts,
    pub sessions: Sessions,
}

/// Result of a metered mutation: what happened + the credits left.
#[derive(Debug, Clone, Serialize)]
pub struct MeteredOutput {
    #[serde(flatten)]
    pub output: CommandOutput,
    pub charged: i64,
    pub credits_remaining: i64,
}

#[derive(Debug, Clone, Serialize, thiserror::Error)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum ServiceError {
    #[error("unauthorized: unknown or missing API key")]
    Unauthorized,

    #[error("insufficient credits: need {needed}, have {balance}")]
    InsufficientCredits { needed: i64, balance: i64 },

    #[error("session not found")]
    SessionNotFound,

    #[error(transparent)]
    Edit(#[from] EditError),
}

impl ServiceError {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or_else(|_| {
            serde_json::json!({ "error": "internal", "message": self.to_string() })
        })
    }
}

impl Service {
    pub fn new() -> Self {
        Service { accounts: Accounts::new(), sessions: Sessions::new() }
    }

    /// Create a new editing session for the authenticated account.
    pub fn create_session(
        &self,
        api_key: &str,
        name: &str,
        w: u32,
        h: u32,
    ) -> Result<SessionId, ServiceError> {
        let acc = self.accounts.by_key(api_key).ok_or(ServiceError::Unauthorized)?;
        Ok(self.sessions.create(acc.id, name, w, h))
    }

    /// Apply a command to a session, metered. Refunds on editor rejection.
    pub fn execute(
        &self,
        api_key: &str,
        session: SessionId,
        cmd: Command,
    ) -> Result<MeteredOutput, ServiceError> {
        let acc = self.accounts.by_key(api_key).ok_or(ServiceError::Unauthorized)?;
        let cost = meter::command_cost(&cmd);

        let remaining = self
            .accounts
            .charge(api_key, cost)
            .map_err(|(needed, balance)| ServiceError::InsufficientCredits { needed, balance })?;

        let result = self
            .sessions
            .with(session, acc.id, |engine| engine.execute(cmd))
            .ok_or(ServiceError::SessionNotFound);

        match result {
            Ok(Ok(output)) => Ok(MeteredOutput { output, charged: cost, credits_remaining: remaining }),
            // Editor rejected the command, or session missing: refund the charge.
            Ok(Err(edit_err)) => {
                self.accounts.refund(api_key, cost);
                Err(ServiceError::Edit(edit_err))
            }
            Err(not_found) => {
                self.accounts.refund(api_key, cost);
                Err(not_found)
            }
        }
    }

    /// Apply an atomic batch, metered as one charge.
    pub fn execute_batch(
        &self,
        api_key: &str,
        session: SessionId,
        commands: Vec<Command>,
    ) -> Result<MeteredOutput, ServiceError> {
        self.execute(api_key, session, Command::Batch { commands })
    }

    pub fn describe(
        &self,
        api_key: &str,
        session: SessionId,
    ) -> Result<DocumentDescriptor, ServiceError> {
        let acc = self.accounts.by_key(api_key).ok_or(ServiceError::Unauthorized)?;
        self.sessions
            .with(session, acc.id, |engine| engine.describe())
            .ok_or(ServiceError::SessionNotFound)
    }

    /// Render. A full-resolution render is charged; previews are free.
    pub fn render_png(
        &self,
        api_key: &str,
        session: SessionId,
        opts: RenderOpts,
    ) -> Result<(Vec<u8>, i64), ServiceError> {
        let acc = self.accounts.by_key(api_key).ok_or(ServiceError::Unauthorized)?;
        let cost = match opts {
            RenderOpts::Full => meter::FULL_RENDER_COST,
            RenderOpts::Preview { .. } => meter::PREVIEW_COST,
        };
        let remaining = if cost > 0 {
            self.accounts.charge(api_key, cost).map_err(|(needed, balance)| {
                ServiceError::InsufficientCredits { needed, balance }
            })?
        } else {
            self.accounts.balance(api_key).unwrap_or(0)
        };

        let png = self
            .sessions
            .with(session, acc.id, |engine| engine.render_png(opts))
            .ok_or(ServiceError::SessionNotFound);

        match png {
            Ok(Ok(bytes)) => Ok((bytes, remaining)),
            Ok(Err(e)) => {
                if cost > 0 {
                    self.accounts.refund(api_key, cost);
                }
                Err(ServiceError::Edit(e))
            }
            Err(nf) => {
                if cost > 0 {
                    self.accounts.refund(api_key, cost);
                }
                Err(nf)
            }
        }
    }
}

impl Default for Service {
    fn default() -> Self {
        Service::new()
    }
}
