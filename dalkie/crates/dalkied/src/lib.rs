//! Resident local daemon library (`dalkied`) managing session persistence,
//! coding-agent adapters, and IPC dispatch.

#![recursion_limit = "256"]

pub mod adapters;
pub mod daemon;
pub mod inbound;
pub mod matrix;
pub mod notifications;
pub mod store;
