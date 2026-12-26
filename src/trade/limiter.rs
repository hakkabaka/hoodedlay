//! Client-side rate limiting for the trade API.
//!
//! GGG sends the rules on every response:
//! `X-Rate-Limit-Ip: 5:10:60,15:60:300` = (max hits : period s : penalty s)
//! `X-Rate-Limit-Ip-State: 1:10:0,1:60:0` = (hits so far : period s : active penalty s)
//! Going over a rule locks the IP out for the penalty, so we never send a
//! request that would break one.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rule {
    pub max_hits: u32,
    pub period: Duration,
}

#[derive(Debug)]
pub struct Limiter {
    rules: Vec<Rule>,
    /// Send times, oldest first, kept for the longest rule period.
    history: VecDeque<Instant>,
    blocked_until: Option<Instant>,
}

impl Limiter {
    /// `defaults` apply until the server tells us the real rules.
    pub fn new(defaults: &[(u32, u64)]) -> Self {
        Self {
            rules: defaults
                .iter()
                .map(|&(max_hits, secs)| Rule {
                    max_hits,
                    period: Duration::from_secs(secs),
                })
                .collect(),
            history: VecDeque::new(),
            blocked_until: None,
        }
    }

    /// How long to wait before the next request is allowed. Zero = go.
    pub fn wait_time(&mut self, now: Instant) -> Duration {
        self.prune(now);
        let mut wait = self
            .blocked_until
            .map(|t| t.saturating_duration_since(now))
            .unwrap_or_default();
        for rule in &self.rules {
            let in_window: Vec<&Instant> = self
                .history
                .iter()
                .filter(|&&t| now.duration_since(t) < rule.period)
                .collect();
            if in_window.len() as u32 >= rule.max_hits {
                // Wait until enough old hits leave the window.
                let excess = in_window.len() + 1 - rule.max_hits as usize;
                let release = *in_window[excess - 1] + rule.period;
                wait = wait.max(release.saturating_duration_since(now));
            }
        }
        wait
    }

    pub fn record(&mut self, now: Instant) {
        self.history.push_back(now);
    }

    /// Applies the rule and state headers from a response.
    pub fn update(&mut self, rules: Option<&str>, state: Option<&str>, now: Instant) {
        if let Some(parsed) = rules.and_then(parse_triples) {
            self.rules = parsed
                .iter()
                .map(|&(max_hits, secs, _)| Rule {
                    max_hits,
                    period: Duration::from_secs(secs),
                })
                .collect();
        }
        let Some(state) = state.and_then(parse_triples) else {
            return;
        };
        for (hits, period, penalty) in state {
            if penalty > 0 {
                self.block_for(Duration::from_secs(penalty), now);
            }
            // The server counted more than we did (other tools, restarts):
            // add placeholder hits so we respect its count.
            let period = Duration::from_secs(period);
            let ours = self
                .history
                .iter()
                .filter(|&&t| now.duration_since(t) < period)
                .count() as u32;
            for _ in ours..hits {
                self.history.push_back(now);
            }
        }
        self.history.make_contiguous().sort();
    }

    pub fn block_for(&mut self, d: Duration, now: Instant) {
        let until = now + d;
        self.blocked_until = Some(self.blocked_until.map_or(until, |b| b.max(until)));
    }

    fn prune(&mut self, now: Instant) {
        let longest = self.rules.iter().map(|r| r.period).max().unwrap_or_default();
        while self
            .history
            .front()
            .is_some_and(|&t| now.duration_since(t) >= longest)
        {
            self.history.pop_front();
        }
        if self.blocked_until.is_some_and(|t| t <= now) {
            self.blocked_until = None;
        }
    }
}

fn parse_triples(header: &str) -> Option<Vec<(u32, u64, u64)>> {
    header
        .split(',')
        .map(|part| {
            let mut it = part.trim().split(':').map(|n| n.parse::<u64>().ok());
            Some((it.next()?? as u32, it.next()??, it.next()??))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_up_to_the_limit_then_waits() {
        let t0 = Instant::now();
        let mut l = Limiter::new(&[(2, 10)]);
        assert_eq!(l.wait_time(t0), Duration::ZERO);
        l.record(t0);
        l.record(t0 + Duration::from_secs(1));
        // Third hit must wait until the first leaves the 10 s window.
        assert_eq!(l.wait_time(t0 + Duration::from_secs(2)), Duration::from_secs(8));
        assert_eq!(l.wait_time(t0 + Duration::from_secs(10)), Duration::ZERO);
    }

    #[test]
    fn learns_rules_and_server_state() {
        let t0 = Instant::now();
        let mut l = Limiter::new(&[(100, 10)]);
        l.update(Some("5:10:60,15:60:300"), Some("5:10:0,5:60:0"), t0);
        // Server says 5 hits already in the 10 s window.
        assert!(l.wait_time(t0) > Duration::ZERO);
        assert_eq!(l.wait_time(t0 + Duration::from_secs(10)), Duration::ZERO);
    }

    #[test]
    fn active_penalty_blocks() {
        let t0 = Instant::now();
        let mut l = Limiter::new(&[(5, 10)]);
        l.update(None, Some("6:10:60"), t0);
        assert_eq!(l.wait_time(t0), Duration::from_secs(60));
    }

    #[test]
    fn ignores_malformed_headers() {
        let t0 = Instant::now();
        let mut l = Limiter::new(&[(5, 10)]);
        l.update(Some("garbage"), Some("1:x:0"), t0);
        assert_eq!(l.wait_time(t0), Duration::ZERO);
    }
}
