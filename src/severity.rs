//! Severity levels for circuit events.

use serde::{Deserialize, Serialize};

/// How urgently the controller (developer, ops team, user) needs to
/// know about this event. Sinks can filter by severity to decide
/// whether to surface immediately, batch, or quietly record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// A noteworthy state change. Routine telemetry.
    Info,
    /// Something is unexpected but the system is still doing its job.
    Warn,
    /// Something the system was supposed to do, it did not do.
    Error,
    /// The system is failing its user *right now*. Should reach a
    /// human watcher within minutes.
    Critical,
}

impl Severity {
    /// Single-character glyph for log lines and chat messages.
    pub fn glyph(self) -> &'static str {
        match self {
            Severity::Info => "ℹ️",
            Severity::Warn => "⚠️",
            Severity::Error => "🔥",
            Severity::Critical => "🚨",
        }
    }

    /// Lowercase label, useful for grouping in dashboards.
    pub fn label(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Warn => "warn",
            Severity::Error => "error",
            Severity::Critical => "critical",
        }
    }
}
