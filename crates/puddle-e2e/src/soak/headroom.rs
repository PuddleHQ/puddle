// SPDX-License-Identifier: AGPL-3.0-or-later
//! How close the run's fixed limits came to firing. A limit that is never measured cannot be
//! tuned: each step that has one notes how long it took, and the run log ends with the longest
//! time against the limit for every step.

use std::sync::Mutex;
use std::time::Duration;

/// One limit: what it bounds, its value, the longest time seen and how many times it was seen.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    name: &'static str,
    limit: Duration,
    longest: Duration,
    count: u32,
}

/// The longest time of each limited step of a run.
#[derive(Debug, Default)]
pub struct Headroom(Mutex<Vec<Entry>>);

impl Headroom {
    /// Notes that the step `name`, bounded by `limit`, took `took` this time.
    pub fn note(&self, name: &'static str, limit: Duration, took: Duration) {
        let mut entries = self.0.lock().unwrap();
        if let Some(e) = entries.iter_mut().find(|e| e.name == name) {
            e.longest = e.longest.max(took);
            e.count += 1;
        } else {
            entries.push(Entry {
                name,
                limit,
                longest: took,
                count: 1,
            });
        }
    }

    /// One run-log line per step, in the order the steps were first noted.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .map(|e| {
                let used = e.longest.as_millis() * 100 / e.limit.as_millis().max(1);
                format!(
                    "limit {}: longest {:.1} s of {} s ({used} % used), {} time(s)",
                    e.name,
                    e.longest.as_secs_f64(),
                    e.limit.as_secs(),
                    e.count
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
