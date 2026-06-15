//! Accounts, plans, API keys and credit balances.
//!
//! In-memory + optional JSON persistence for the MVP. Swap the store for
//! Postgres later without changing [`crate::Service`].

use std::collections::HashMap;
use std::sync::RwLock;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub type AccountId = Uuid;

/// A subscription tier. `monthly_credits` are granted each billing period.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plan {
    pub name: String,
    pub price_cents: u32,
    pub monthly_credits: i64,
}

impl Plan {
    pub fn free() -> Self {
        Plan { name: "free".into(), price_cents: 0, monthly_credits: 50 }
    }
    pub fn starter() -> Self {
        Plan { name: "starter".into(), price_cents: 900, monthly_credits: 1_000 }
    }
    pub fn pro() -> Self {
        Plan { name: "pro".into(), price_cents: 1900, monthly_credits: 5_000 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub id: AccountId,
    pub email: String,
    pub api_key: String,
    pub plan: String,
    /// Remaining credits in the current period.
    pub credits: i64,
}

/// Thread-safe account store, indexed by API key (the auth lookup path).
#[derive(Default)]
pub struct Accounts {
    by_key: RwLock<HashMap<String, Account>>,
}

impl Accounts {
    pub fn new() -> Self {
        Accounts::default()
    }

    /// Create an account on a plan, granting that plan's initial credits.
    pub fn create(&self, email: impl Into<String>, plan: &Plan) -> Account {
        let id = Uuid::new_v4();
        let account = Account {
            id,
            email: email.into(),
            api_key: format!("sk_live_{}", Uuid::new_v4().simple()),
            plan: plan.name.clone(),
            credits: plan.monthly_credits,
        };
        self.by_key.write().unwrap().insert(account.api_key.clone(), account.clone());
        account
    }

    pub fn by_key(&self, api_key: &str) -> Option<Account> {
        self.by_key.read().unwrap().get(api_key).cloned()
    }

    pub fn balance(&self, api_key: &str) -> Option<i64> {
        self.by_key.read().unwrap().get(api_key).map(|a| a.credits)
    }

    /// Atomically charge `cost` credits. Returns the new balance, or `Err(needed
    /// vs available)` if there aren't enough — the balance is left untouched.
    pub fn charge(&self, api_key: &str, cost: i64) -> Result<i64, (i64, i64)> {
        let mut map = self.by_key.write().unwrap();
        let acc = map.get_mut(api_key).ok_or((cost, 0))?;
        if acc.credits < cost {
            return Err((cost, acc.credits));
        }
        acc.credits -= cost;
        Ok(acc.credits)
    }

    /// Refund credits (used when a charged operation is then rejected).
    pub fn refund(&self, api_key: &str, amount: i64) {
        if let Some(acc) = self.by_key.write().unwrap().get_mut(api_key) {
            acc.credits += amount;
        }
    }

    /// Grant credits (billing-period renewal or a Stripe top-up).
    pub fn grant(&self, api_key: &str, amount: i64) {
        if let Some(acc) = self.by_key.write().unwrap().get_mut(api_key) {
            acc.credits += amount;
        }
    }
}
