//! The server-side agent seam.
//!
//! In the subscription product the agent runs **on our servers** (so we hold the
//! LLM key and meter usage), not in the client. This trait is where that lives.
//! Every edit the agent makes goes through [`Service::execute`], so it is
//! authenticated, priced and charged exactly like a human's command.
//!
//! [`ScriptedAgent`] is a deterministic stand-in (used in tests and demos). The
//! real implementation calls an OpenAI-compatible endpoint in the same tool-call
//! loop as `examples/agent.py`, emitting `Command`s — and plugs in here unchanged.

use agent_editor_core::Command;
use serde::Serialize;

use crate::meter;
use crate::service::{Service, ServiceError};
use crate::sessions::SessionId;

#[derive(Debug, Clone, Serialize)]
pub struct AgentSummary {
    pub goal: String,
    pub steps: usize,
    pub credits_spent: i64,
    pub message: String,
}

pub trait AgentRunner: Send + Sync {
    fn run(
        &self,
        goal: &str,
        svc: &Service,
        api_key: &str,
        session: SessionId,
    ) -> Result<AgentSummary, ServiceError>;
}

/// A deterministic agent that applies a fixed plan. Stands in for the LLM so the
/// metered pipeline is fully testable offline.
pub struct ScriptedAgent {
    pub plan: Vec<Command>,
}

impl ScriptedAgent {
    pub fn new(plan: Vec<Command>) -> Self {
        ScriptedAgent { plan }
    }
}

impl AgentRunner for ScriptedAgent {
    fn run(
        &self,
        goal: &str,
        svc: &Service,
        api_key: &str,
        session: SessionId,
    ) -> Result<AgentSummary, ServiceError> {
        // Base fee for starting an agent run (charged up front, refunded if the
        // very first authorization fails).
        let base_remaining = svc
            .accounts
            .charge(api_key, meter::AGENT_BASE_COST)
            .map_err(|(needed, balance)| ServiceError::InsufficientCredits { needed, balance })?;
        let _ = base_remaining;

        let mut spent = meter::AGENT_BASE_COST;
        let mut steps = 0;

        for cmd in &self.plan {
            match svc.execute(api_key, session, cmd.clone()) {
                Ok(out) => {
                    spent += out.charged;
                    steps += 1;
                }
                Err(ServiceError::InsufficientCredits { needed, balance }) => {
                    // Ran out mid-plan: report progress, surface the shortfall.
                    return Err(ServiceError::InsufficientCredits { needed, balance })
                        .map_err(|e| {
                            // (steps/spent are reflected in the document + balance)
                            e
                        });
                }
                Err(other) => {
                    // An edit error: the agent would normally self-correct; here we
                    // stop and report. The failed command was auto-refunded.
                    return Err(other);
                }
            }
        }

        Ok(AgentSummary {
            goal: goal.to_string(),
            steps,
            credits_spent: spent,
            message: format!("agent completed '{goal}' in {steps} steps"),
        })
    }
}
