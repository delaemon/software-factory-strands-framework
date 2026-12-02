//! orders-queue: an at-least-once message queue.
//!
//! `broker` is pure (time is passed in); `http` serves it; `client` is what the
//! API and the worker use to talk to it.

pub mod broker;
pub mod client;
pub mod http;

use std::sync::Arc;

/// Milliseconds since some epoch. Injected so tests control time.
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// The real clock. Only `main.rs` files and tests call this.
pub fn system_clock() -> Clock {
    Arc::new(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64))
}

/// Unique-enough ids for one process: a prefix, the start time and a counter.
pub fn id_generator(prefix: &'static str) -> impl FnMut() -> String + Send + 'static {
    let start = (system_clock())();
    let mut n: u64 = 0;
    move || {
        n += 1;
        format!("{prefix}-{start:x}-{n}")
    }
}
