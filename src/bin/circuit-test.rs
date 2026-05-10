//! circuit-test — small CLI that emits a sample event through a
//! Circuit configured with whatever sinks are reachable. Useful for
//! verifying a webhook URL works before wiring it into a real app.
//!
//! Usage:
//!   circuit-test [--discord-webhook URL]

use std::env;

use circuit::{Circuit, CircuitEvent, CircuitEventKind, ConsoleSink, Severity, ValueUnavailableReason};

#[cfg(feature = "discord")]
use circuit::DiscordWebhookSink;

fn main() {
    let args: Vec<String> = env::args().collect();
    let mut discord_url: Option<String> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--discord-webhook" => {
                i += 1;
                if i < args.len() {
                    discord_url = Some(args[i].clone());
                }
            }
            _ => {}
        }
        i += 1;
    }

    let mut builder = Circuit::builder()
        .sink(ConsoleSink::new("console"));

    #[cfg(feature = "discord")]
    if let Some(url) = discord_url {
        builder = builder.sink(
            DiscordWebhookSink::new("discord-events", url, "circuit-test")
                .user_facing(), // Discord channel humans watch — counts.
        );
    } else {
        builder = builder.require_user_facing(false);
    }

    #[cfg(not(feature = "discord"))]
    {
        let _ = discord_url;
        builder = builder.require_user_facing(false);
    }

    let circuit = builder.build();

    let event = CircuitEvent::new(
        CircuitEventKind::ValueUnavailable {
            what: "vitamin_d_rate".into(),
            reason: ValueUnavailableReason::NotYetComputed,
        },
        Severity::Warn,
    )
    .field("source", "circuit-test")
    .field("note", "this is a synthetic event to verify the loop is closed")
    .caused_by(
        CircuitEvent::new(
            CircuitEventKind::ContextLost {
                operation: "ios26-foreground-resume".into(),
                what: "rate-recalculation-async-deps".into(),
            },
            Severity::Error,
        ),
    );

    match circuit.report(&event) {
        Ok(d) => println!(
            "delivered: succeeded={:?} failed={:?}",
            d.succeeded,
            d.failed.iter().map(|(n, _)| n).collect::<Vec<_>>()
        ),
        Err(e) => eprintln!("delivery error: {e}"),
    }
}
