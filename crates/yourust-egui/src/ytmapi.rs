//! Shared account epoch, identity scope, and rate-limit state for UI and transfer sync.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[derive(Default)]
pub struct Api {
    epoch: AtomicU64,
    limited: AtomicBool,
    scope: Mutex<Option<(String, String)>>,
}

impl Api {
    pub fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::Relaxed)
    }

    pub fn bump_epoch(&self) -> u64 {
        self.epoch.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub fn limited(&self) -> bool {
        self.limited.load(Ordering::Relaxed)
    }

    pub fn set_limited(&self, limited: bool) {
        self.limited.store(limited, Ordering::Relaxed);
    }

    pub fn account_scope(&self) -> Option<(String, String)> {
        self.scope.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_account_scope(&self, scope: Option<(String, String)>) {
        *self.scope.lock().unwrap_or_else(|e| e.into_inner()) = scope;
    }
}
