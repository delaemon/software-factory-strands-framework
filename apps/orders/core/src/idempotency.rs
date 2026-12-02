//! Idempotency-Key handling.
//!
//! The first request with a key reserves it (in progress). Completing stores
//! the response; a later request with the same key and the same body gets that
//! response back. The same key with a different body is a client bug and is
//! refused rather than silently answered with someone else's order.

use std::collections::HashMap;

use serde_json::Value;

use crate::canonical::canonical_json;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdempotencyOutcome<R> {
    New,
    Replay(R),
    Mismatch,
    InProgress,
}

#[derive(Debug, Clone)]
struct Entry<R> {
    fingerprint: String,
    response: Option<R>,
    expires_at: i64,
}

pub const KEY_MAX_LENGTH: usize = 255;

/// `None` when valid, otherwise a reason. Printable ASCII only.
pub fn check_idempotency_key(key: Option<&str>) -> Option<String> {
    let key = match key {
        None | Some("") => return Some("Idempotency-Key header is required".into()),
        Some(k) => k,
    };
    if key.len() > KEY_MAX_LENGTH {
        return Some(format!("Idempotency-Key must be at most {KEY_MAX_LENGTH} characters"));
    }
    if !key.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        return Some("Idempotency-Key must be printable ASCII without spaces".into());
    }
    None
}

pub fn fingerprint(body: &Value) -> String {
    canonical_json(body)
}

#[derive(Debug, Clone)]
pub struct IdempotencyLedger<R> {
    entries: HashMap<String, Entry<R>>,
    ttl_ms: i64,
}

impl<R: Clone> IdempotencyLedger<R> {
    pub fn new(ttl_ms: i64) -> Self {
        Self { entries: HashMap::new(), ttl_ms }
    }

    pub fn begin(&mut self, key: &str, fp: &str, now: i64) -> IdempotencyOutcome<R> {
        if let Some(entry) = self.entries.get(key)
            && entry.expires_at > now
        {
            if entry.fingerprint != fp {
                return IdempotencyOutcome::Mismatch;
            }
            return match &entry.response {
                None => IdempotencyOutcome::InProgress,
                Some(r) => IdempotencyOutcome::Replay(r.clone()),
            };
        }
        self.entries.insert(
            key.to_string(),
            Entry { fingerprint: fp.to_string(), response: None, expires_at: now + self.ttl_ms },
        );
        IdempotencyOutcome::New
    }

    /// Stores the response for a key that was begun. A key never begun is a bug
    /// in the caller and is reported, not silently created.
    pub fn complete(&mut self, key: &str, response: R, now: i64) -> Result<(), String> {
        let entry = self.entries.get_mut(key).ok_or_else(|| format!("complete() for a key never begun: {key}"))?;
        entry.response = Some(response);
        entry.expires_at = now + self.ttl_ms;
        Ok(())
    }

    /// Forget a key whose request failed, so the client may retry with it.
    pub fn abort(&mut self, key: &str) {
        self.entries.remove(key);
    }

    /// Drop expired entries. Returns how many were removed.
    pub fn sweep(&mut self, now: i64) -> usize {
        let before = self.entries.len();
        self.entries.retain(|_, e| e.expires_at > now);
        before - self.entries.len()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn same_key_same_body_replays() {
        let mut l = IdempotencyLedger::new(1000);
        let fp = fingerprint(&json!({"a": 1}));
        assert_eq!(l.begin("k", &fp, 0), IdempotencyOutcome::New);
        assert_eq!(l.begin("k", &fp, 1), IdempotencyOutcome::<u32>::InProgress);
        l.complete("k", 7, 2).unwrap();
        assert_eq!(l.begin("k", &fp, 3), IdempotencyOutcome::Replay(7));
    }

    #[test]
    fn same_key_different_body_is_refused() {
        let mut l: IdempotencyLedger<u32> = IdempotencyLedger::new(1000);
        l.begin("k", &fingerprint(&json!({"a": 1})), 0);
        l.complete("k", 7, 0).unwrap();
        assert_eq!(l.begin("k", &fingerprint(&json!({"a": 2})), 1), IdempotencyOutcome::Mismatch);
    }

    #[test]
    fn key_order_is_the_same_body() {
        let mut l: IdempotencyLedger<u32> = IdempotencyLedger::new(1000);
        l.begin("k", &fingerprint(&json!({"a": 1, "b": 2})), 0);
        l.complete("k", 7, 0).unwrap();
        assert_eq!(l.begin("k", &fingerprint(&json!({"b": 2, "a": 1})), 1), IdempotencyOutcome::Replay(7));
    }

    #[test]
    fn expiry_and_abort_free_the_key() {
        let mut l: IdempotencyLedger<u32> = IdempotencyLedger::new(10);
        l.begin("k", "x", 0);
        l.complete("k", 1, 0).unwrap();
        assert_eq!(l.begin("k", "y", 10), IdempotencyOutcome::New, "expired at ttl");
        l.abort("k");
        assert!(l.is_empty());
        l.begin("a", "x", 0);
        l.begin("b", "x", 5);
        assert_eq!(l.sweep(12), 1);
        assert_eq!(l.len(), 1);
    }

    #[test]
    fn complete_without_begin_is_an_error() {
        let mut l: IdempotencyLedger<u32> = IdempotencyLedger::new(10);
        assert!(l.complete("never", 1, 0).is_err());
    }

    #[test]
    fn key_rules() {
        assert!(check_idempotency_key(None).is_some());
        assert!(check_idempotency_key(Some("")).is_some());
        assert!(check_idempotency_key(Some("has space")).is_some());
        assert!(check_idempotency_key(Some(&"x".repeat(256))).is_some());
        assert!(check_idempotency_key(Some("ok-123_ABC")).is_none());
    }
}
