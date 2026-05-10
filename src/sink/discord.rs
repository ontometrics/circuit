//! Discord webhook sink. POST-only; one channel per webhook URL.
//!
//! The URL is treated as a secret — anyone who has it can post to
//! that channel. Capability is *post-only*, so the worst-case leak is
//! channel spam, not data exfiltration. Callers should still keep
//! webhook URLs out of source control.

use serde_json::json;
use ureq::Agent;

use crate::{sink::SinkError, CircuitEvent, CircuitSink};

/// Posts circuit events to a Discord channel via webhook.
///
/// Renders the event as a single Discord message with severity glyph,
/// the event-kind name, key context fields, and the abbreviated
/// causal chain. Long causal chains are truncated to keep messages
/// readable.
pub struct DiscordWebhookSink {
    name: String,
    webhook_url: String,
    agent: Agent,
    username: String,
    user_facing: bool,
}

impl DiscordWebhookSink {
    /// Build a sink for the given Discord webhook URL.
    ///
    /// `name` is the sink's identifier inside a `Circuit`. `username`
    /// is the display name Discord shows on the message (e.g.
    /// "dminder-circuit").
    pub fn new(
        name: impl Into<String>,
        webhook_url: impl Into<String>,
        username: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            webhook_url: webhook_url.into(),
            agent: ureq::AgentBuilder::new()
                .timeout(std::time::Duration::from_secs(5))
                .build(),
            username: username.into(),
            user_facing: false,
        }
    }

    /// Mark this sink as user-facing. Defaults false — a Discord
    /// channel that only ops sees is NOT user-facing. A channel
    /// users have been told about IS. Caller's call.
    pub fn user_facing(mut self) -> Self {
        self.user_facing = true;
        self
    }

    fn render(&self, event: &CircuitEvent) -> String {
        let mut s = String::new();
        s.push_str(event.severity.glyph());
        s.push(' ');
        // Top-level kind label
        s.push_str(&format!(
            "`{}`",
            event_kind_label(event)
        ));
        s.push('\n');

        // Causal chain (one line each, max 5)
        let chain = event.chain();
        if chain.len() > 1 {
            for ev in chain.iter().skip(1).take(5) {
                s.push_str("  ↳ caused by `");
                s.push_str(event_kind_label(ev));
                s.push_str("`\n");
            }
            if chain.len() > 6 {
                s.push_str(&format!("  … (+{} more)\n", chain.len() - 6));
            }
        }

        // Fields (sorted, from root only)
        if !event.fields.is_empty() {
            for (k, v) in &event.fields {
                s.push_str(&format!("  **{k}**: {v}\n"));
            }
        }

        // Trim to Discord's 2000-char message limit, leaving headroom.
        if s.len() > 1900 {
            s.truncate(1900);
            s.push_str("…");
        }
        s
    }
}

impl CircuitSink for DiscordWebhookSink {
    fn name(&self) -> &str {
        &self.name
    }

    fn is_user_facing(&self) -> bool {
        self.user_facing
    }

    fn emit(&self, event: &CircuitEvent) -> Result<(), SinkError> {
        let body = json!({
            "username": self.username,
            "content": self.render(event),
        });
        match self.agent.post(&self.webhook_url).send_json(body) {
            Ok(resp) => {
                let status = resp.status();
                if (200..300).contains(&status) {
                    Ok(())
                } else if status == 429 {
                    Err(SinkError::RateLimited)
                } else {
                    Err(SinkError::Transport(format!("status {status}")))
                }
            }
            Err(ureq::Error::Status(429, _)) => Err(SinkError::RateLimited),
            Err(e) => Err(SinkError::Transport(e.to_string())),
        }
    }
}

fn event_kind_label(event: &CircuitEvent) -> &'static str {
    use crate::CircuitEventKind::*;
    match &event.kind {
        ValueUnavailable { .. } => "value_unavailable",
        BatchFailed { .. } => "batch_failed",
        ServiceQuotaExceeded { .. } => "service_quota_exceeded",
        StateMachineStuck { .. } => "state_machine_stuck",
        ContractViolated { .. } => "contract_violated",
        ContextLost { .. } => "context_lost",
        Other { .. } => "other",
    }
}
