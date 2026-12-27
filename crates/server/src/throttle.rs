//! Login failure budgets, in memory: per client address for the DAV door and
//! the web login, and per account for the web login and for confirming who
//! you are in the settings.
//!
//! The web takes an attempt from the budget *before* it checks a passphrase
//! or a code ([`Throttle::take`]) and gives it back when it was right.
//! Counting only afterwards would let any number of guesses sent at the same
//! moment through, since none has failed yet when the others are let in. The
//! DAV door counts afterwards: a client may open many connections at once
//! with the right password, and its passwords are 125 random bits, which no
//! number of guesses reaches.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const WINDOW: Duration = Duration::from_secs(15 * 60);
/// Bound on remembered keys; expired windows go first, then the oldest.
const MAX_TRACKED: usize = 10_000;

/// Failures in the window that began at the instant.
type Failures = HashMap<String, (u32, Instant)>;

#[derive(Default)]
pub struct Throttle {
    failures: Mutex<Failures>,
}

fn used_up(map: &Failures, key: &str, limit: u32, now: Instant) -> bool {
    map.get(key).is_some_and(|(n, since)| *n >= limit && now.duration_since(*since) < WINDOW)
}

fn count(map: &mut Failures, key: &str, now: Instant) {
    if map.len() >= MAX_TRACKED && !map.contains_key(key) {
        map.retain(|_, (_, since)| now.duration_since(*since) < WINDOW);
        if map.len() >= MAX_TRACKED
            && let Some(oldest) = map.iter().min_by_key(|(_, (_, since))| *since).map(|(k, _)| k.clone())
        {
            map.remove(&oldest);
        }
    }
    let entry = map.entry(key.to_string()).or_insert((0, now));
    if now.duration_since(entry.1) >= WINDOW {
        *entry = (0, now);
    }
    entry.0 += 1;
}

impl Throttle {
    fn map(&self) -> MutexGuard<'_, Failures> {
        self.failures.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether `key` used up `limit` failures in the current window.
    pub fn blocked(&self, key: &str, limit: u32, now: Instant) -> bool {
        used_up(&self.map(), key, limit, now)
    }

    /// Count a failure.
    pub fn fail(&self, key: &str, now: Instant) {
        count(&mut self.map(), key, now);
    }

    /// Take one attempt from every budget (key and limit), or from none:
    /// `false` when one of them is used up. The attempt counts as a failure
    /// until [`give_back`](Self::give_back) or [`clear`](Self::clear).
    pub fn take(&self, budgets: &[(&str, u32)], now: Instant) -> bool {
        let mut map = self.map();
        if budgets.iter().any(|(key, limit)| used_up(&map, key, *limit, now)) {
            return false;
        }
        for (key, _) in budgets {
            count(&mut map, key, now);
        }
        true
    }

    /// Return an attempt that was not a wrong guess.
    pub fn give_back(&self, key: &str) {
        let mut map = self.map();
        if let Some((n, _)) = map.get_mut(key) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                map.remove(key);
            }
        }
    }

    /// Forget a key (an account after a good login; never an address, so
    /// one right password does not reset a spray across many accounts).
    pub fn clear(&self, key: &str) {
        self.map().remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_after_budget_then_forgets() {
        let t = Throttle::default();
        let start = Instant::now();
        for _ in 0..10 {
            assert!(!t.blocked("a", 10, start));
            t.fail("a", start);
        }
        assert!(t.blocked("a", 10, start));
        assert!(!t.blocked("b", 10, start), "per key");
        assert!(!t.blocked("a", 10, start + WINDOW), "the window ends");
        t.fail("a", start + WINDOW);
        assert!(!t.blocked("a", 10, start + WINDOW), "a new window starts from zero");
        t.clear("a");
        assert!(!t.blocked("a", 1, start));
    }

    #[test]
    fn attempts_are_taken_from_every_budget_or_none() {
        let t = Throttle::default();
        let now = Instant::now();
        for _ in 0..5 {
            assert!(t.take(&[("address", 10), ("account", 5)], now));
        }
        assert!(!t.take(&[("address", 10), ("account", 5)], now), "the account's budget is used up");
        for _ in 0..5 {
            assert!(t.take(&[("address", 10), ("other", 5)], now), "a refused attempt cost the address nothing");
        }
        assert!(!t.take(&[("address", 10), ("third", 5)], now));
        t.give_back("address");
        assert!(t.take(&[("address", 10), ("third", 5)], now), "a right guess goes back");
        t.give_back("never seen");
        assert!(!t.blocked("never seen", 1, now));
    }

    #[test]
    fn remembers_a_bounded_number_of_keys() {
        let t = Throttle::default();
        let start = Instant::now();
        t.fail("first", start);
        for i in 0..MAX_TRACKED + 50 {
            t.fail(&format!("k{i}"), start + Duration::from_secs(1));
        }
        assert_eq!(t.map().len(), MAX_TRACKED);
        assert!(!t.map().contains_key("first"), "the oldest goes first");
    }
}
