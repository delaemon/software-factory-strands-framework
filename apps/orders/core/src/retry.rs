//! Retry schedule, computed from the attempt number alone. No timers here: the
//! caller decides when "later" is.

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Jitter {
    None,
    /// Uniform in [0, delay). Needs a random value.
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BackoffPolicy {
    pub base_ms: u64,
    pub factor: u64,
    pub max_ms: u64,
    pub jitter: Jitter,
}

impl Default for BackoffPolicy {
    fn default() -> Self {
        Self { base_ms: 100, factor: 2, max_ms: 10_000, jitter: Jitter::None }
    }
}

/// Delay before retry number `attempt` (1 = the first retry). `random` is a
/// value in [0, 1), required for full jitter.
pub fn backoff_ms(attempt: u32, policy: &BackoffPolicy, random: Option<f64>) -> Result<u64, String> {
    if attempt < 1 {
        return Err(format!("attempt must be >= 1, got {attempt}"));
    }
    let raw = policy.factor.checked_pow(attempt - 1).and_then(|m| policy.base_ms.checked_mul(m)).unwrap_or(u64::MAX);
    let capped = raw.min(policy.max_ms);
    match policy.jitter {
        Jitter::None => Ok(capped),
        Jitter::Full => {
            let r = random.ok_or("full jitter needs a random value")?;
            Ok((r * capped as f64) as u64)
        }
    }
}

/// True once a message has been delivered `max_attempts` times without success.
pub fn should_dead_letter(attempts: u32, max_attempts: u32) -> bool {
    attempts >= max_attempts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exponential_and_capped() {
        let p = BackoffPolicy::default();
        let got: Vec<u64> = (1..=9).map(|a| backoff_ms(a, &p, None).unwrap()).collect();
        assert_eq!(got, vec![100, 200, 400, 800, 1600, 3200, 6400, 10_000, 10_000]);
        assert_eq!(backoff_ms(200, &p, None).unwrap(), 10_000, "no overflow");
    }

    #[test]
    fn attempt_zero_is_rejected() {
        assert!(backoff_ms(0, &BackoffPolicy::default(), None).is_err());
    }

    #[test]
    fn full_jitter() {
        let p = BackoffPolicy { jitter: Jitter::Full, ..BackoffPolicy::default() };
        assert!(backoff_ms(1, &p, None).is_err());
        assert_eq!(backoff_ms(2, &p, Some(0.5)).unwrap(), 100);
        assert!(backoff_ms(3, &p, Some(0.999)).unwrap() < 400);
    }

    #[test]
    fn dead_letter_threshold() {
        assert!(!should_dead_letter(4, 5));
        assert!(should_dead_letter(5, 5));
    }
}
