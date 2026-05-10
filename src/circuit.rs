//! The `Circuit` itself — a mux that fans an event out to multiple
//! sinks under a quorum rule.

use thiserror::Error;

use crate::{sink::SinkError, CircuitEvent, CircuitSink};

/// A configured set of sinks plus the delivery policy. Construct via
/// [`CircuitBuilder`] (`Circuit::builder()`).
pub struct Circuit {
    sinks: Vec<Box<dyn CircuitSink>>,
    min_acks: usize,
    require_user_facing: bool,
}

impl Circuit {
    pub fn builder() -> CircuitBuilder {
        CircuitBuilder::default()
    }

    /// Report an event. Fans out to every sink in declaration order
    /// and collects per-sink results. Returns a `Delivery` describing
    /// success/failure breakdown, OR a `DeliveryError` if the
    /// quorum/user-facing rules were not satisfied.
    pub fn report(&self, event: &CircuitEvent) -> Result<Delivery, DeliveryError> {
        let mut succeeded = Vec::with_capacity(self.sinks.len());
        let mut failed = Vec::with_capacity(self.sinks.len());
        let mut user_facing_succeeded = false;

        for sink in &self.sinks {
            match sink.emit(event) {
                Ok(()) => {
                    if sink.is_user_facing() {
                        user_facing_succeeded = true;
                    }
                    succeeded.push(sink.name().to_string());
                }
                Err(e) => failed.push((sink.name().to_string(), e)),
            }
        }

        if self.require_user_facing && !user_facing_succeeded {
            return Err(DeliveryError::UserFacingMissing {
                succeeded,
                failed,
            });
        }
        if succeeded.len() < self.min_acks {
            return Err(DeliveryError::BelowQuorum {
                min_acks: self.min_acks,
                succeeded,
                failed,
            });
        }
        Ok(Delivery { succeeded, failed })
    }

    /// Names of sinks registered with this circuit, in declaration
    /// order. Useful for dashboards.
    pub fn sink_names(&self) -> Vec<&str> {
        self.sinks.iter().map(|s| s.name()).collect()
    }
}

/// Builder for `Circuit`. Forces the user-facing-mandatory + quorum
/// decisions to be explicit. Defaults: quorum 1, user-facing required.
#[derive(Default)]
pub struct CircuitBuilder {
    sinks: Vec<Box<dyn CircuitSink>>,
    min_acks: Option<usize>,
    require_user_facing: Option<bool>,
}

impl CircuitBuilder {
    pub fn sink(mut self, sink: impl CircuitSink + 'static) -> Self {
        self.sinks.push(Box::new(sink));
        self
    }

    /// How many sinks must accept the event for delivery to count as
    /// successful. Default 1.
    pub fn min_acks(mut self, n: usize) -> Self {
        self.min_acks = Some(n);
        self
    }

    /// Require at least one user-facing sink to succeed. Default
    /// true. The cybernetic rule: the user is the loop-closer of
    /// last resort; events that don't reach a user-facing sink are
    /// missing their most important consumer.
    pub fn require_user_facing(mut self, required: bool) -> Self {
        self.require_user_facing = Some(required);
        self
    }

    pub fn build(self) -> Circuit {
        Circuit {
            sinks: self.sinks,
            min_acks: self.min_acks.unwrap_or(1),
            require_user_facing: self.require_user_facing.unwrap_or(true),
        }
    }
}

/// Result of a successful delivery.
#[derive(Debug)]
pub struct Delivery {
    pub succeeded: Vec<String>,
    pub failed: Vec<(String, SinkError)>,
}

#[derive(Debug, Error)]
pub enum DeliveryError {
    #[error("below_quorum: needed {min_acks}, got {} sink acks ({succeeded:?}); failed: {failed:?}", succeeded.len())]
    BelowQuorum {
        min_acks: usize,
        succeeded: Vec<String>,
        failed: Vec<(String, SinkError)>,
    },
    #[error("user_facing_missing: no user-facing sink accepted the event; succeeded: {succeeded:?}, failed: {failed:?}")]
    UserFacingMissing {
        succeeded: Vec<String>,
        failed: Vec<(String, SinkError)>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{sink::InMemorySink, CircuitEventKind, Severity, ValueUnavailableReason};
    use googletest::prelude::*;

    fn dummy_event() -> CircuitEvent {
        CircuitEvent::new(
            CircuitEventKind::ValueUnavailable {
                what: "rate".into(),
                reason: ValueUnavailableReason::NotYetComputed,
            },
            Severity::Warn,
        )
    }

    #[test]
    fn requires_user_facing_by_default() {
        let circuit = Circuit::builder()
            .sink(InMemorySink::new("ops")) // not user-facing
            .build();
        let res = circuit.report(&dummy_event());
        assert_that!(matches!(res, Err(DeliveryError::UserFacingMissing { .. })), eq(true));
    }

    #[test]
    fn satisfied_when_a_user_facing_sink_succeeds() {
        let circuit = Circuit::builder()
            .sink(InMemorySink::new("ops"))
            .sink(InMemorySink::new("user-banner").user_facing())
            .build();
        let res = circuit.report(&dummy_event());
        assert_that!(res.is_ok(), eq(true));
    }

    #[test]
    fn min_acks_blocks_partial_delivery_even_with_user_facing() {
        let circuit = Circuit::builder()
            .sink(InMemorySink::new("user-banner").user_facing())
            .min_acks(3)
            .build();
        let res = circuit.report(&dummy_event());
        assert_that!(matches!(res, Err(DeliveryError::BelowQuorum { .. })), eq(true));
    }

    #[test]
    fn allows_disabling_user_facing_rule_explicitly() {
        let circuit = Circuit::builder()
            .sink(InMemorySink::new("ops"))
            .require_user_facing(false)
            .build();
        let res = circuit.report(&dummy_event());
        assert_that!(res.is_ok(), eq(true));
    }
}
