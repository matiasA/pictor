//! agent-editor-cloud
//!
//! Turns the single-user editor core into a **multi-tenant, metered service** —
//! the commercial spine of the subscription product ("the agent edits, you
//! supervise"). It adds three things the core deliberately does not know about:
//!
//!   - **accounts** with plans, API keys and a credit balance ([`accounts`]),
//!   - a **credit meter** that prices each operation ([`meter`]), and
//!   - a **per-user session store** of live [`Engine`]s ([`sessions`]).
//!
//! [`Service`] ties them together: every edit authenticates, is priced, charged,
//! and **refunded if the command is rejected** — so users never pay for errors.
//!
//! The LLM agent and the payment provider are trait *seams* ([`agent`],
//! [`billing`]) so the metered core is testable offline and the real
//! integrations (OpenAI-compatible endpoint, Stripe) plug in without touching it.

pub mod accounts;
pub mod agent;
pub mod billing;
pub mod meter;
pub mod service;
pub mod sessions;

pub mod http;

pub use accounts::{Account, AccountId, Accounts, Plan};
pub use agent::{AgentRunner, AgentSummary, ScriptedAgent};
pub use billing::{Billing, BillingEvent, MockBilling};
pub use service::{MeteredOutput, Service, ServiceError};
pub use sessions::{SessionId, Sessions};
