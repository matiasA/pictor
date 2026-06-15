//! Per-user session store: each session owns a live [`Engine`] (one document).
//!
//! Sessions are owned by an account; a caller may only touch sessions it owns.

use std::collections::HashMap;
use std::sync::{Mutex, RwLock};

use agent_editor_core::Engine;
use uuid::Uuid;

use crate::accounts::AccountId;

pub type SessionId = Uuid;

struct Session {
    owner: AccountId,
    engine: Mutex<Engine>,
}

#[derive(Default)]
pub struct Sessions {
    map: RwLock<HashMap<SessionId, Session>>,
}

impl Sessions {
    pub fn new() -> Self {
        Sessions::default()
    }

    pub fn create(&self, owner: AccountId, name: &str, w: u32, h: u32) -> SessionId {
        let id = Uuid::new_v4();
        self.map.write().unwrap().insert(
            id,
            Session { owner, engine: Mutex::new(Engine::new(name, w, h)) },
        );
        id
    }

    pub fn count(&self) -> usize {
        self.map.read().unwrap().len()
    }

    /// Run `f` against the session's engine if it exists and `owner` owns it.
    /// Returns `None` if the session is missing or owned by someone else
    /// (callers map that to "not found" — we don't leak existence).
    pub fn with<R>(
        &self,
        id: SessionId,
        owner: AccountId,
        f: impl FnOnce(&mut Engine) -> R,
    ) -> Option<R> {
        let map = self.map.read().unwrap();
        let session = map.get(&id)?;
        if session.owner != owner {
            return None;
        }
        let mut engine = session.engine.lock().unwrap();
        Some(f(&mut engine))
    }

    pub fn delete(&self, id: SessionId, owner: AccountId) -> bool {
        let mut map = self.map.write().unwrap();
        match map.get(&id) {
            Some(s) if s.owner == owner => {
                map.remove(&id);
                true
            }
            _ => false,
        }
    }
}
