//! AggregatingSink — wraps another sink, buffers incoming events by
//! kind, and flushes a summary periodically or when a count
//! threshold is hit.
//!
//! Use this in front of any sink that you don't want flooded —
//! a Discord `circuit-loads` channel, a paging service, a SMS gateway.
//! The events that flow through the *inner* sink are summaries of
//! the form *"N events of kind K in the last T minutes"*, not the
//! raw underlying events.
//!
//! The buffer key is the event-kind discriminator (`value_unavailable`,
//! `batch_failed`, etc.). Different fields within the same kind
//! aggregate together. If you want finer grouping, wrap multiple
//! AggregatingSinks with different inners and route by severity or
//! kind upstream.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};

use crate::{
    sink::{CircuitSink, SinkError},
    CircuitEvent, CircuitEventKind, Severity,
};

/// A sink that buffers events by kind and emits aggregated summaries
/// through an inner sink. Cheap to clone (uses `Arc` internally).
pub struct AggregatingSink<S: CircuitSink + 'static> {
    name: String,
    inner: Arc<S>,
    flush_threshold: usize,
    flush_interval: Duration,
    user_facing: bool,
    state: Arc<Mutex<AggregatorState>>,
}

#[derive(Debug)]
struct AggregatorState {
    buckets: BTreeMap<String, Bucket>,
    last_flush: Instant,
}

#[derive(Debug, Clone)]
struct Bucket {
    count: u32,
    first_seen: DateTime<Utc>,
    last_seen: DateTime<Utc>,
    max_severity: Severity,
    /// One representative event so the summary can show what the
    /// users actually saw.
    sample_fields: BTreeMap<String, String>,
}

impl<S: CircuitSink + 'static> AggregatingSink<S> {
    /// Build a new aggregating sink that wraps `inner`. The sink
    /// will flush when either:
    ///  - any bucket reaches `flush_threshold` events, or
    ///  - `flush_interval` has elapsed since the last flush AND at
    ///    least one bucket is non-empty.
    ///
    /// `flush_interval` is checked on each `emit` call. Callers who
    /// want strict time-based flushing should also call `flush()`
    /// on a timer (e.g. a tokio task or a launchd-style cron).
    pub fn new(
        name: impl Into<String>,
        inner: S,
        flush_threshold: usize,
        flush_interval: Duration,
    ) -> Self {
        Self {
            name: name.into(),
            inner: Arc::new(inner),
            flush_threshold,
            flush_interval,
            user_facing: false,
            state: Arc::new(Mutex::new(AggregatorState {
                buckets: BTreeMap::new(),
                last_flush: Instant::now(),
            })),
        }
    }

    /// Mark this sink as user-facing. Whether an aggregating sink
    /// counts as user-facing is application-specific — usually it
    /// does NOT (aggregates are for ops); set to true only if you
    /// route summaries to a user-visible surface.
    pub fn user_facing(mut self) -> Self {
        self.user_facing = true;
        self
    }

    /// Force-flush all buckets through the inner sink right now.
    /// Returns the number of summary events emitted.
    pub fn flush(&self) -> usize {
        let mut state = self.state.lock().unwrap();
        let buckets = std::mem::take(&mut state.buckets);
        state.last_flush = Instant::now();
        drop(state);

        let count = buckets.len();
        for (kind_label, bucket) in buckets {
            let _ = self.inner.emit(&summary_event(&kind_label, &bucket));
        }
        count
    }

    /// Snapshot of current bucket sizes — useful for diagnostics.
    pub fn bucket_sizes(&self) -> BTreeMap<String, u32> {
        let state = self.state.lock().unwrap();
        state.buckets.iter().map(|(k, b)| (k.clone(), b.count)).collect()
    }
}

impl<S: CircuitSink + 'static> CircuitSink for AggregatingSink<S> {
    fn name(&self) -> &str {
        &self.name
    }

    fn is_user_facing(&self) -> bool {
        self.user_facing
    }

    fn emit(&self, event: &CircuitEvent) -> Result<(), SinkError> {
        let kind_label = kind_label(&event.kind).to_string();

        let needs_flush_now = {
            let mut state = self.state.lock().unwrap();
            let bucket = state.buckets.entry(kind_label.clone()).or_insert(Bucket {
                count: 0,
                first_seen: event.at,
                last_seen: event.at,
                max_severity: event.severity,
                sample_fields: event.fields.clone(),
            });
            bucket.count += 1;
            bucket.last_seen = event.at;
            if severity_rank(event.severity) > severity_rank(bucket.max_severity) {
                bucket.max_severity = event.severity;
            }
            // Keep the most-recent fields as the sample
            bucket.sample_fields = event.fields.clone();

            let by_count = bucket.count >= self.flush_threshold as u32;
            let by_time = state.last_flush.elapsed() >= self.flush_interval
                && !state.buckets.is_empty();
            by_count || by_time
        };

        if needs_flush_now {
            self.flush();
        }
        Ok(())
    }
}

fn kind_label(kind: &CircuitEventKind) -> &'static str {
    use CircuitEventKind::*;
    match kind {
        ValueUnavailable { .. } => "value_unavailable",
        BatchFailed { .. } => "batch_failed",
        ServiceQuotaExceeded { .. } => "service_quota_exceeded",
        StateMachineStuck { .. } => "state_machine_stuck",
        ContractViolated { .. } => "contract_violated",
        ContextLost { .. } => "context_lost",
        Other { .. } => "other",
    }
}

fn severity_rank(s: Severity) -> u8 {
    match s {
        Severity::Info => 0,
        Severity::Warn => 1,
        Severity::Error => 2,
        Severity::Critical => 3,
    }
}

fn summary_event(kind_label: &str, bucket: &Bucket) -> CircuitEvent {
    let mut ev = CircuitEvent::new(
        CircuitEventKind::Other {
            event: format!("aggregated:{kind_label}"),
        },
        bucket.max_severity,
    )
    .field("count", bucket.count.to_string())
    .field("kind", kind_label.to_string())
    .field("first_seen", bucket.first_seen.to_rfc3339())
    .field("last_seen", bucket.last_seen.to_rfc3339())
    .field(
        "window_seconds",
        bucket
            .last_seen
            .signed_duration_since(bucket.first_seen)
            .num_seconds()
            .to_string(),
    );
    // Bubble up the sample fields as `sample.<key>`
    for (k, v) in &bucket.sample_fields {
        ev = ev.field(format!("sample.{k}"), v.clone());
    }
    ev
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sink::InMemorySink;
    use crate::{CircuitEvent, CircuitEventKind, ValueUnavailableReason};
    use googletest::prelude::*;

    fn mk_event(what: &str) -> CircuitEvent {
        CircuitEvent::new(
            CircuitEventKind::ValueUnavailable {
                what: what.into(),
                reason: ValueUnavailableReason::NotYetComputed,
            },
            Severity::Warn,
        )
    }

    #[test]
    fn aggregates_until_threshold_then_flushes_one_summary() {
        let inner = InMemorySink::new("inner");
        let agg = AggregatingSink::new(
            "agg",
            inner.clone(),
            3, // flush after 3 events
            Duration::from_secs(3600),
        );

        agg.emit(&mk_event("rate")).unwrap();
        agg.emit(&mk_event("rate")).unwrap();
        assert_that!(inner.events().len(), eq(0));
        // 3rd event triggers flush
        agg.emit(&mk_event("rate")).unwrap();

        let inner_events = inner.events();
        assert_that!(inner_events.len(), eq(1));
        let summary = &inner_events[0];
        assert_that!(
            summary.fields.get("count").map(String::as_str),
            eq(Some("3"))
        );
    }

    #[test]
    fn manual_flush_emits_pending() {
        let inner = InMemorySink::new("inner");
        let agg = AggregatingSink::new("agg", inner.clone(), 1000, Duration::from_secs(3600));
        agg.emit(&mk_event("rate")).unwrap();
        agg.emit(&mk_event("rate")).unwrap();
        assert_that!(inner.events().len(), eq(0));
        let flushed = agg.flush();
        assert_that!(flushed, eq(1));
        assert_that!(inner.events().len(), eq(1));
    }

    #[test]
    fn separate_kinds_get_separate_buckets() {
        let inner = InMemorySink::new("inner");
        let agg = AggregatingSink::new("agg", inner.clone(), 1000, Duration::from_secs(3600));
        agg.emit(&mk_event("rate")).unwrap();
        agg.emit(&CircuitEvent::new(
            CircuitEventKind::BatchFailed {
                operation: "cloudkit_modify_records".into(),
                batches_succeeded: 0,
                batches_failed: 1,
                batches_total: 1,
            },
            Severity::Error,
        ))
        .unwrap();
        let sizes = agg.bucket_sizes();
        assert_that!(sizes.len(), eq(2));
        assert_that!(sizes.get("value_unavailable").copied(), eq(Some(1)));
        assert_that!(sizes.get("batch_failed").copied(), eq(Some(1)));
    }
}
