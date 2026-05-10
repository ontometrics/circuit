//! Sinks — the receivers at the far end of a circuit.
//!
//! A sink takes a circuit event and gets it to somewhere a controller
//! (developer, ops team, user) can see it. The trait is intentionally
//! minimal: name, user-facing flag, emit. Anything more — buffering,
//! throttling, deduplication — is a wrapping sink.
//!
//! Built-in sinks:
//! - [`InMemorySink`] — for tests and live introspection
//! - [`ConsoleSink`] — stdout / stderr, useful for CLIs and dev
//! - [`DiscordWebhookSink`] — POSTs to a Discord channel webhook
//!   (feature-gated under `discord`)
//!
//! Platform sinks (iOS notifications, Android toasts, in-app banners)
//! live in their own crates and conform to the same trait via FFI.

use std::sync::{Arc, Mutex};

use thiserror::Error;

use crate::CircuitEvent;

#[cfg(feature = "discord")]
pub mod discord;

#[cfg(feature = "discord")]
pub use discord::DiscordWebhookSink;

pub mod aggregating;
pub use aggregating::AggregatingSink;

/// Anything that can receive a circuit event. Implementations should
/// be `Send + Sync` so a `Circuit` can hold a collection of them
/// behind trait objects.
pub trait CircuitSink: Send + Sync {
    /// A short identifier used in diagnostics. Should be unique per
    /// sink in a given circuit so delivery reports are unambiguous.
    fn name(&self) -> &str;

    /// Whether this sink presents the event to the user (in-app
    /// banner, system notification, etc.) as opposed to a developer-
    /// or ops-facing channel (log file, dashboard, chat room).
    ///
    /// The user-facing-mandatory rule on `Circuit` requires at least
    /// one sink in the set to return `true` here. The user is the
    /// loop-closer of last resort — every other sink can be silenced.
    fn is_user_facing(&self) -> bool {
        false
    }

    /// Emit. Should return promptly; sinks that need to fan out to
    /// the network should spawn the IO work and return without
    /// awaiting it. Errors here are diagnostic — they tell the
    /// Circuit whether the event was delivered. A sink that always
    /// returns `Ok(())` is fine for fire-and-forget transports.
    fn emit(&self, event: &CircuitEvent) -> Result<(), SinkError>;
}

#[derive(Debug, Error)]
pub enum SinkError {
    #[error("transport: {0}")]
    Transport(String),
    #[error("config: {0}")]
    Config(String),
    #[error("rate_limited")]
    RateLimited,
}

// ---------- InMemorySink ----------

/// Stores every emitted event in a `Vec`. Cheap, deterministic, ideal
/// for tests. Holds events behind a `Mutex` so it can be shared
/// across threads.
#[derive(Debug, Default, Clone)]
pub struct InMemorySink {
    name: String,
    user_facing: bool,
    events: Arc<Mutex<Vec<CircuitEvent>>>,
}

impl InMemorySink {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            user_facing: false,
            events: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Mark this sink as user-facing. Test fixture that wants to
    /// satisfy the user-facing-mandatory rule.
    pub fn user_facing(mut self) -> Self {
        self.user_facing = true;
        self
    }

    /// Take a snapshot of recorded events.
    pub fn events(&self) -> Vec<CircuitEvent> {
        self.events.lock().unwrap().clone()
    }
}

impl CircuitSink for InMemorySink {
    fn name(&self) -> &str {
        &self.name
    }

    fn is_user_facing(&self) -> bool {
        self.user_facing
    }

    fn emit(&self, event: &CircuitEvent) -> Result<(), SinkError> {
        self.events.lock().unwrap().push(event.clone());
        Ok(())
    }
}

// ---------- ConsoleSink ----------

/// Writes events to stderr as a single line. Format-stable.
pub struct ConsoleSink {
    name: String,
}

impl ConsoleSink {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
        }
    }
}

impl CircuitSink for ConsoleSink {
    fn name(&self) -> &str {
        &self.name
    }

    fn emit(&self, event: &CircuitEvent) -> Result<(), SinkError> {
        let mut chain_summary = String::new();
        for (i, ev) in event.chain().iter().enumerate() {
            if i > 0 {
                chain_summary.push_str(" ← ");
            }
            chain_summary.push_str(&format!("{:?}", ev.kind));
        }
        eprintln!(
            "[circuit][{}][{}] {} {}",
            event.severity.label(),
            event.at.format("%Y-%m-%dT%H:%M:%SZ"),
            chain_summary,
            event
                .fields
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(" ")
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CircuitEventKind, Severity, ValueUnavailableReason};
    use googletest::prelude::*;

    #[test]
    fn in_memory_sink_records_events() {
        let sink = InMemorySink::new("test");
        let ev = CircuitEvent::new(
            CircuitEventKind::ValueUnavailable {
                what: "rate".into(),
                reason: ValueUnavailableReason::NotYetComputed,
            },
            Severity::Warn,
        );
        sink.emit(&ev).unwrap();
        sink.emit(&ev).unwrap();
        assert_that!(sink.events().len(), eq(2));
    }

    #[test]
    fn user_facing_default_is_false() {
        let sink = InMemorySink::new("test");
        assert_that!(sink.is_user_facing(), eq(false));
    }

    #[test]
    fn user_facing_can_be_marked() {
        let sink = InMemorySink::new("test").user_facing();
        assert_that!(sink.is_user_facing(), eq(true));
    }
}
