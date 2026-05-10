//! The circuit-event taxonomy.
//!
//! A `CircuitEvent` is what flows through the circuit. It has a typed
//! `kind`, a free-form `fields` map for context, an optional
//! `caused_by` pointer to another event (the causal chain), and a
//! timestamp.
//!
//! Nesting is the key move: real-world failures are layered. A user's
//! restored history is empty because a CloudKit batch failed because
//! the request size exceeded a hard quota. The top of the chain is
//! the user-visible contract violation; the leaf is the technical
//! cause. Sinks render either the top only or the whole tree.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::Severity;

/// The structured event flowing through a circuit. Self-contained;
/// can be serialized, posted to Discord, written to disk, or replayed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CircuitEvent {
    /// Typed event class. Drives how sinks render and how intratom
    /// (or any other consumer) groups, counts, and reasons.
    pub kind: CircuitEventKind,

    /// Severity controls sink routing and surfacing.
    pub severity: Severity,

    /// Free-form contextual fields. Build version, user installation
    /// hash, FSM phase, etc. Sorted alphabetically when rendered so
    /// the same event always looks the same.
    #[serde(default)]
    pub fields: BTreeMap<String, String>,

    /// The immediately-preceding cause, if known. Walking `caused_by`
    /// reaches the leaf — the most-specific technical reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caused_by: Option<Box<CircuitEvent>>,

    /// When the event was emitted (UTC).
    pub at: DateTime<Utc>,
}

impl CircuitEvent {
    /// Build a circuit event with the given kind, severity, and
    /// timestamp = now. Use the chaining methods below to attach
    /// fields and a caused_by.
    pub fn new(kind: CircuitEventKind, severity: Severity) -> Self {
        Self {
            kind,
            severity,
            fields: BTreeMap::new(),
            caused_by: None,
            at: Utc::now(),
        }
    }

    /// Add a context field.
    pub fn field(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.fields.insert(key.into(), value.into());
        self
    }

    /// Attach an upstream cause.
    pub fn caused_by(mut self, cause: CircuitEvent) -> Self {
        self.caused_by = Some(Box::new(cause));
        self
    }

    /// Walk the causal chain from this event to its leaf, returning
    /// each event in order. Useful for log rendering and intratom
    /// trace-graph aggregation.
    pub fn chain(&self) -> Vec<&CircuitEvent> {
        let mut out = vec![self];
        let mut current = self.caused_by.as_deref();
        while let Some(next) = current {
            out.push(next);
            current = next.caused_by.as_deref();
        }
        out
    }
}

/// Typed event classes. Adding a new variant should be a deliberate
/// move — that's the point of typed taxonomy. New code paths that
/// reach for `Other` are a code-smell intratom should flag.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CircuitEventKind {
    /// A computation that should produce a value couldn't. The most
    /// common bug class in interactive apps — the surface keeps
    /// showing the last value, the model has stopped producing new
    /// ones.
    ValueUnavailable {
        what: String,
        reason: ValueUnavailableReason,
    },

    /// A bulk operation completed with one or more failed batches.
    /// The success/failure breakdown drives whether the surface
    /// should advise the user to retry, contact support, etc.
    BatchFailed {
        operation: String,
        batches_succeeded: u32,
        batches_failed: u32,
        batches_total: u32,
    },

    /// An external service refused a request because we exceeded one
    /// of its hard limits. The surface should know how to recover
    /// (chunking, throttling, queuing).
    ServiceQuotaExceeded {
        service: String,
        requested: u64,
        limit: u64,
    },

    /// A state machine got stuck or transitioned to a dead state
    /// where no further useful transitions are reachable.
    StateMachineStuck {
        fsm: String,
        phase: String,
    },

    /// The user-visible contract is being violated *right now* —
    /// the surface promises X, the model is delivering not-X. This
    /// is always the top of a causal chain; the technical reasons
    /// hang underneath.
    ContractViolated {
        contract: String,
        expected: String,
        actual: String,
    },

    /// Context the model was depending on was lost — usually by the
    /// OS suspending the app, a network drop, or a permissions
    /// revocation. Distinct from `ValueUnavailable` in that the
    /// loss is environmental, not computational.
    ContextLost {
        operation: String,
        what: String,
    },

    /// Escape hatch — for events that don't yet have a typed
    /// variant. Adding a new use of `Other` should be reviewed;
    /// in steady state most reports should fit a typed variant.
    Other {
        event: String,
    },
}

/// Why a value the system wanted to compute couldn't be produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueUnavailableReason {
    /// An async dependency hasn't landed yet. The retry-after-a-moment
    /// case. Common during resume/cold-start races.
    NotYetComputed,
    /// A computation was attempted and failed. FFI returned error,
    /// formula produced NaN, network call refused.
    ComputationFailed,
    /// The value exists but is too old to trust.
    Stale,
    /// The value exists but lies outside the range we accept.
    OutOfRange,
    /// A precondition was not met (missing permission, missing
    /// profile field, etc.).
    PreconditionMissing,
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    #[test]
    fn chain_walks_nested_events_root_first() {
        let leaf = CircuitEvent::new(
            CircuitEventKind::ServiceQuotaExceeded {
                service: "cloudkit".into(),
                requested: 859,
                limit: 400,
            },
            Severity::Error,
        );
        let middle = CircuitEvent::new(
            CircuitEventKind::BatchFailed {
                operation: "cloudkit_modify_records".into(),
                batches_succeeded: 0,
                batches_failed: 1,
                batches_total: 1,
            },
            Severity::Error,
        )
        .caused_by(leaf);
        let top = CircuitEvent::new(
            CircuitEventKind::ContractViolated {
                contract: "all-sessions-restored-from-icloud".into(),
                expected: "859 sessions".into(),
                actual: "3 sessions".into(),
            },
            Severity::Critical,
        )
        .caused_by(middle);

        let chain = top.chain();
        assert_that!(chain.len(), eq(3));
        // root is top; leaf is last.
        assert_that!(
            matches!(chain[0].kind, CircuitEventKind::ContractViolated { .. }),
            eq(true)
        );
        assert_that!(
            matches!(chain[2].kind, CircuitEventKind::ServiceQuotaExceeded { .. }),
            eq(true)
        );
    }

    #[test]
    fn fields_round_trip_through_serde() {
        let ev = CircuitEvent::new(
            CircuitEventKind::ValueUnavailable {
                what: "vitamin_d_rate".into(),
                reason: ValueUnavailableReason::NotYetComputed,
            },
            Severity::Warn,
        )
        .field("build", "606")
        .field("phase", "running");

        let json = serde_json::to_string(&ev).expect("serialize");
        let back: CircuitEvent = serde_json::from_str(&json).expect("deserialize");
        assert_that!(back.fields.get("build").map(String::as_str), eq(Some("606")));
        assert_that!(back.fields.get("phase").map(String::as_str), eq(Some("running")));
    }
}
