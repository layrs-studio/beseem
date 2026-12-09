//! Beseem's domain: entities, commands, events, RPC payloads and the pure decision
//! step. No I/O: the server crate persists, runs effects and talks to providers.

pub mod catalog;
pub mod commands;
pub mod connectors;
pub mod decide;
pub mod entities;
pub mod events;
pub mod logins;
pub mod memory;
pub mod memory_graph;
pub mod memory_tree;
pub mod message;
pub mod rpc;
pub mod services;
pub mod sources;
pub mod tasks;

pub use catalog::*;
pub use connectors::*;
pub use commands::{Command, CommandResult};
pub use decide::{decide, Decision, EffectKind, EffectRequest, ReadModel, Signal, Write};
pub use entities::*;
pub use events::{DomainEvent, EventEnvelope};
pub use logins::*;
pub use message::Message;
pub use memory_graph::*;
pub use memory_tree::{TreeChange, TreeError, TreeTx};
pub use services::{ConnectedService, ServiceProvider};
pub use sources::{Source, SourceDefinition, SourceShape, SourceStatus};
pub use tasks::*;

/// A command refused by the decision step: a machine-readable `code` and a message
/// for the user.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{code}: {message}")]
pub struct Rejection {
    pub code: String,
    pub message: Message,
}

impl Rejection {
    /// A rejection whose message is `rejection.<code>`.
    pub fn new(code: &str) -> Self {
        Self { code: code.into(), message: Message::new(format!("rejection.{code}")) }
    }

    pub fn with_message(code: &str, message: Message) -> Self {
        Self { code: code.into(), message }
    }

    pub fn invalid(message: Message) -> Self {
        Self::with_message("invalid_command", message)
    }
}
