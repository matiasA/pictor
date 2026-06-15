//! The payment-provider seam (Stripe in production).
//!
//! The metered core never talks to Stripe directly. A payment webhook is
//! translated into a [`BillingEvent`] and a [`Billing`] implementation applies
//! it to [`Accounts`] (e.g. granting a period's credits on renewal). The real
//! impl verifies the Stripe signature and maps price IDs → plans; [`MockBilling`]
//! is the offline stand-in used in tests.

use crate::accounts::{Accounts, Plan};

#[derive(Debug, Clone)]
pub enum BillingEvent {
    /// A subscription period started/renewed: grant the plan's credits.
    SubscriptionRenewed { api_key: String, plan: Plan },
    /// A one-off credit purchase.
    TopUp { api_key: String, credits: i64 },
}

pub trait Billing: Send + Sync {
    fn handle(&self, event: BillingEvent, accounts: &Accounts);
}

/// Offline stand-in: applies events directly. The Stripe impl would first verify
/// the webhook signature and resolve the customer → api_key mapping.
pub struct MockBilling;

impl Billing for MockBilling {
    fn handle(&self, event: BillingEvent, accounts: &Accounts) {
        match event {
            BillingEvent::SubscriptionRenewed { api_key, plan } => {
                accounts.grant(&api_key, plan.monthly_credits);
            }
            BillingEvent::TopUp { api_key, credits } => {
                accounts.grant(&api_key, credits);
            }
        }
    }
}
