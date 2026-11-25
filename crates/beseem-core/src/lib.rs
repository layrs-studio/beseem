//! Beseem's domain: entities, commands, events, RPC payloads and the pure decision
//! step. No I/O: the server crate persists, runs effects and talks to providers.

pub mod commands;
pub mod decide;
pub mod entities;
pub mod events;
pub mod memory;
pub mod rpc;

pub use commands::{Command, CommandResult};
pub use decide::{decide, Decision, EffectKind, EffectRequest, ReadModel, Signal, Write};
pub use entities::*;
pub use events::{DomainEvent, EventEnvelope};

/// A command refused by the decision step. Its message is shown to users (French).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{code}: {message}")]
pub struct Rejection {
    pub code: String,
    pub message: String,
}

impl Rejection {
    pub fn new(code: &str, message: &str) -> Self {
        Self { code: code.into(), message: message.into() }
    }

    pub fn invalid(message: String) -> Self {
        Self { code: "invalid_command".into(), message }
    }
}
