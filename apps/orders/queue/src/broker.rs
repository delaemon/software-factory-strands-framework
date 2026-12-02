//! The broker's logic, with no I/O. Time arrives as `now` (milliseconds) and
//! ids from the injected `new_id`.
//!
//! At-least-once delivery: a leased message is invisible until its lease
//! expires, then becomes deliverable again with its attempt count kept. A
//! consumer must ack to remove it. After `max_attempts` deliveries that ended in
//! a nack or an expired lease, the message is dead-lettered.
//!
//! Expiry is evaluated lazily on every call ("sweep"), so there are no timers.

use std::collections::{BTreeMap, HashMap};

use orders_core::{BackoffPolicy, backoff_ms, should_dead_letter};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeadLetterReason {
    MaxAttempts,
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredMessage {
    pub id: String,
    pub topic: String,
    pub payload: Value,
    pub headers: BTreeMap<String, String>,
    /// Deliveries so far.
    pub attempts: u32,
    pub published_at: i64,
    pub visible_at: i64,
    pub lease_id: Option<String>,
    pub dead_letter_reason: Option<DeadLetterReason>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Delivery {
    pub lease_id: String,
    pub id: String,
    pub topic: String,
    pub payload: Value,
    pub headers: BTreeMap<String, String>,
    pub attempt: u32,
    pub lease_expires_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopicStats {
    pub ready: u64,
    pub delayed: u64,
    pub inflight: u64,
    pub dead_lettered: u64,
    pub published: u64,
    pub acked: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AckResult {
    Acked,
    UnknownLease,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NackResult {
    Requeued,
    DeadLettered,
    UnknownLease,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct NackOptions {
    #[serde(default, rename = "delayMs", skip_serializing_if = "Option::is_none")]
    pub delay_ms: Option<i64>,
    #[serde(default)]
    pub reject: bool,
}

pub struct BrokerOptions {
    pub new_id: Box<dyn FnMut() -> String + Send>,
    pub max_attempts: u32,
    pub backoff: BackoffPolicy,
    pub default_visibility_ms: i64,
}

impl BrokerOptions {
    pub fn new(new_id: impl FnMut() -> String + Send + 'static) -> Self {
        Self {
            new_id: Box::new(new_id),
            max_attempts: 5,
            backoff: BackoffPolicy::default(),
            default_visibility_ms: 30_000,
        }
    }
}

pub struct Broker {
    pub max_attempts: u32,
    pub default_visibility_ms: i64,
    new_id: Box<dyn FnMut() -> String + Send>,
    backoff: BackoffPolicy,
    /// Publish sequence -> message, so delivery follows publish order.
    live: BTreeMap<u64, StoredMessage>,
    next_seq: u64,
    by_lease: HashMap<String, u64>,
    dead: HashMap<String, Vec<StoredMessage>>,
    counters: HashMap<String, (u64, u64)>,
}

impl Broker {
    pub fn new(opts: BrokerOptions) -> Self {
        Self {
            max_attempts: opts.max_attempts,
            default_visibility_ms: opts.default_visibility_ms,
            new_id: opts.new_id,
            backoff: opts.backoff,
            live: BTreeMap::new(),
            next_seq: 0,
            by_lease: HashMap::new(),
            dead: HashMap::new(),
            counters: HashMap::new(),
        }
    }

    fn dead_letter(&mut self, seq: u64, reason: DeadLetterReason) {
        if let Some(mut m) = self.live.remove(&seq) {
            if let Some(lease) = m.lease_id.take() {
                self.by_lease.remove(&lease);
            }
            m.dead_letter_reason = Some(reason);
            self.dead.entry(m.topic.clone()).or_default().push(m);
        }
    }

    /// Expire leases whose visibility timeout has passed.
    fn sweep(&mut self, now: i64) {
        let mut to_dead = Vec::new();
        for (seq, m) in &mut self.live {
            if m.lease_id.is_some() && m.visible_at <= now {
                if let Some(lease) = m.lease_id.take() {
                    self.by_lease.remove(&lease);
                }
                if should_dead_letter(m.attempts, self.max_attempts) {
                    to_dead.push(*seq);
                }
            }
        }
        for seq in to_dead {
            self.dead_letter(seq, DeadLetterReason::MaxAttempts);
        }
    }

    pub fn publish(
        &mut self,
        topic: &str,
        payload: Value,
        headers: BTreeMap<String, String>,
        now: i64,
    ) -> StoredMessage {
        let m = StoredMessage {
            id: (self.new_id)(),
            topic: topic.to_string(),
            payload,
            headers,
            attempts: 0,
            published_at: now,
            visible_at: now,
            lease_id: None,
            dead_letter_reason: None,
        };
        self.live.insert(self.next_seq, m.clone());
        self.next_seq += 1;
        self.counters.entry(topic.to_string()).or_default().0 += 1;
        m
    }

    pub fn lease(&mut self, topic: &str, max: usize, visibility_ms: Option<i64>, now: i64) -> Vec<Delivery> {
        self.sweep(now);
        let visibility_ms = visibility_ms.unwrap_or(self.default_visibility_ms);
        let mut out = Vec::new();
        let seqs: Vec<u64> = self.live.keys().copied().collect();
        for seq in seqs {
            if out.len() >= max {
                break;
            }
            let lease_id = {
                let m = &self.live[&seq];
                if m.topic != topic || m.lease_id.is_some() || m.visible_at > now {
                    continue;
                }
                (self.new_id)()
            };
            let m = self.live.get_mut(&seq).expect("seq from keys");
            m.attempts += 1;
            m.lease_id = Some(lease_id.clone());
            m.visible_at = now + visibility_ms;
            self.by_lease.insert(lease_id.clone(), seq);
            out.push(Delivery {
                lease_id,
                id: m.id.clone(),
                topic: m.topic.clone(),
                payload: m.payload.clone(),
                headers: m.headers.clone(),
                attempt: m.attempts,
                lease_expires_at: m.visible_at,
            });
        }
        out
    }

    fn leased(&mut self, lease_id: &str, now: i64) -> Option<u64> {
        self.sweep(now);
        self.by_lease.get(lease_id).copied().filter(|seq| self.live.contains_key(seq))
    }

    /// An expired or superseded lease cannot ack: someone else may hold the message now.
    pub fn ack(&mut self, lease_id: &str, now: i64) -> AckResult {
        let Some(seq) = self.leased(lease_id, now) else {
            return AckResult::UnknownLease;
        };
        self.by_lease.remove(lease_id);
        if let Some(m) = self.live.remove(&seq) {
            self.counters.entry(m.topic).or_default().1 += 1;
        }
        AckResult::Acked
    }

    /// Give a message back. It becomes visible again after the backoff for its
    /// attempt number, or is dead-lettered once it has used up its attempts.
    /// `reject` dead-letters at once: for a message that can never succeed.
    pub fn nack(&mut self, lease_id: &str, opts: NackOptions, now: i64) -> NackResult {
        let Some(seq) = self.leased(lease_id, now) else {
            return NackResult::UnknownLease;
        };
        if opts.reject {
            self.dead_letter(seq, DeadLetterReason::Rejected);
            return NackResult::DeadLettered;
        }
        let attempts = self.live[&seq].attempts;
        if should_dead_letter(attempts, self.max_attempts) {
            self.dead_letter(seq, DeadLetterReason::MaxAttempts);
            return NackResult::DeadLettered;
        }
        self.by_lease.remove(lease_id);
        let delay = opts.delay_ms.unwrap_or_else(|| backoff_ms(attempts, &self.backoff, None).map_or(0, |d| d as i64));
        let m = self.live.get_mut(&seq).expect("leased seq is live");
        m.lease_id = None;
        m.visible_at = now + delay;
        NackResult::Requeued
    }

    pub fn dead_letters(&mut self, topic: &str, now: i64) -> Vec<StoredMessage> {
        self.sweep(now);
        self.dead.get(topic).cloned().unwrap_or_default()
    }

    pub fn stats(&mut self, topic: &str, now: i64) -> TopicStats {
        self.sweep(now);
        let (published, acked) = self.counters.get(topic).copied().unwrap_or_default();
        let mut s = TopicStats {
            dead_lettered: self.dead.get(topic).map_or(0, |d| d.len() as u64),
            published,
            acked,
            ..TopicStats::default()
        };
        for m in self.live.values().filter(|m| m.topic == topic) {
            if m.lease_id.is_some() {
                s.inflight += 1;
            } else if m.visible_at > now {
                s.delayed += 1;
            } else {
                s.ready += 1;
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn broker() -> Broker {
        let mut n = 0;
        let mut opts = BrokerOptions::new(move || {
            n += 1;
            format!("id-{n}")
        });
        opts.max_attempts = 3;
        Broker::new(opts)
    }

    #[test]
    fn publish_lease_ack() {
        let mut b = broker();
        b.publish("t", json!({"x": 1}), BTreeMap::new(), 0);
        let d = b.lease("t", 10, Some(100), 0);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].attempt, 1);
        assert!(b.lease("t", 10, Some(100), 50).is_empty(), "invisible while leased");
        assert_eq!(b.ack(&d[0].lease_id, 50), AckResult::Acked);
        assert_eq!(b.ack(&d[0].lease_id, 50), AckResult::UnknownLease);
        let s = b.stats("t", 50);
        assert_eq!((s.published, s.acked, s.ready, s.inflight), (1, 1, 0, 0));
    }

    #[test]
    fn expired_lease_is_redelivered_with_attempts_kept() {
        let mut b = broker();
        b.publish("t", json!(1), BTreeMap::new(), 0);
        let first = b.lease("t", 1, Some(100), 0);
        let again = b.lease("t", 1, Some(100), 100);
        assert_eq!(again.len(), 1, "a dead worker's message comes back");
        assert_eq!(again[0].attempt, 2);
        assert_eq!(b.ack(&first[0].lease_id, 100), AckResult::UnknownLease, "the old lease cannot ack");
    }

    #[test]
    fn expired_leases_dead_letter_after_max_attempts() {
        let mut b = broker();
        b.publish("t", json!(1), BTreeMap::new(), 0);
        for t in [0, 100, 200] {
            assert_eq!(b.lease("t", 1, Some(100), t).len(), 1);
        }
        assert!(b.lease("t", 1, Some(100), 300).is_empty());
        let dead = b.dead_letters("t", 300);
        assert_eq!(dead.len(), 1);
        assert_eq!(dead[0].dead_letter_reason, Some(DeadLetterReason::MaxAttempts));
    }

    #[test]
    fn nack_backs_off_then_dead_letters() {
        let mut b = broker();
        b.publish("t", json!(1), BTreeMap::new(), 0);
        let d = b.lease("t", 1, None, 0);
        assert_eq!(b.nack(&d[0].lease_id, NackOptions::default(), 0), NackResult::Requeued);
        assert!(b.lease("t", 1, None, 99).is_empty(), "first backoff is 100ms");
        let d = b.lease("t", 1, None, 100);
        assert_eq!(b.nack(&d[0].lease_id, NackOptions { delay_ms: Some(0), reject: false }, 100), NackResult::Requeued);
        let d = b.lease("t", 1, None, 100);
        assert_eq!(d[0].attempt, 3);
        assert_eq!(b.nack(&d[0].lease_id, NackOptions::default(), 100), NackResult::DeadLettered);
    }

    #[test]
    fn reject_dead_letters_at_once() {
        let mut b = broker();
        b.publish("t", json!(1), BTreeMap::new(), 0);
        let d = b.lease("t", 1, None, 0);
        assert_eq!(b.nack(&d[0].lease_id, NackOptions { delay_ms: None, reject: true }, 0), NackResult::DeadLettered);
        assert_eq!(b.dead_letters("t", 0)[0].dead_letter_reason, Some(DeadLetterReason::Rejected));
    }

    #[test]
    fn delivery_follows_publish_order_and_topic() {
        let mut b = broker();
        for i in 0..3 {
            b.publish("a", json!(i), BTreeMap::new(), 0);
        }
        b.publish("b", json!("other"), BTreeMap::new(), 0);
        let d = b.lease("a", 10, None, 0);
        assert_eq!(d.iter().map(|x| x.payload.clone()).collect::<Vec<_>>(), vec![json!(0), json!(1), json!(2)]);
    }
}
