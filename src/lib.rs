//! circuit — closed-loop failure reporting for software systems.
//!
//! Norbert Wiener's *Cybernetics* (1948) makes a sharp claim:
//! **effective control of a system requires the controlled system to
//! feed information back to the controller.** A signal emitted into
//! a void is not feedback; it is noise. Feedback exists only when it
//! *changes the controller's behavior*.
//!
//! Apps shipping today are full of one-way signals. We log an error
//! to Crashlytics; we emit a telemetry event; we record a metric.
//! Then we ship code that depends on those signals being received,
//! understood, and acted on — without ever proving the loop closed.
//! When it doesn't close, the symptom is the canonical software
//! failure of our era: the app *appears* to work while the underlying
//! state has stopped advancing, and the user only finds out from
//! lost data, missed alarms, or a friend asking why their photo
//! looks wrong.
//!
//! A `Circuit` is the loop-closer. It bundles:
//!
//! - a typed [`CircuitEvent`] taxonomy with nested causal chains,
//! - a set of [`CircuitSink`]s — Discord webhooks, on-disk records,
//!   in-app banners, user notifications — each declared user-facing
//!   or not,
//! - a quorum policy and a user-facing-mandatory rule (at least one
//!   sink in the set MUST be user-facing; the user is the controller
//!   of last resort).
//!
//! Reporting an event through a circuit either succeeds (with a
//! breakdown of which sinks accepted) or fails *loudly* — never
//! silently. A circuit that cannot deliver to a user-facing sink
//! returns `DeliveryError::UserFacingMissing`; the caller has to
//! decide what to do, but the void is gone.
//!
//! # Example
//!
//! ```rust
//! use circuit::{Circuit, CircuitEvent, CircuitEventKind, Severity,
//!                ValueUnavailableReason};
//! use circuit::sink::InMemorySink;
//!
//! let circuit = Circuit::builder()
//!     .sink(InMemorySink::new("ops"))
//!     .sink(InMemorySink::new("user-banner").user_facing())
//!     .build();
//!
//! let event = CircuitEvent::new(
//!     CircuitEventKind::ValueUnavailable {
//!         what: "vitamin_d_rate".into(),
//!         reason: ValueUnavailableReason::NotYetComputed,
//!     },
//!     Severity::Warn,
//! )
//! .field("build", "606")
//! .field("phase", "running");
//!
//! let delivery = circuit.report(&event).expect("delivered");
//! assert!(!delivery.succeeded.is_empty());
//! ```

pub mod circuit;
pub mod event;
pub mod severity;
pub mod sink;

pub use circuit::{Circuit, CircuitBuilder, Delivery, DeliveryError};
pub use event::{CircuitEvent, CircuitEventKind, ValueUnavailableReason};
pub use severity::Severity;
pub use sink::{AggregatingSink, CircuitSink, ConsoleSink, InMemorySink, SinkError};

#[cfg(feature = "discord")]
pub use sink::DiscordWebhookSink;
