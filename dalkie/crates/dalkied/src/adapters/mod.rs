//! Coding agent adapters and adapter registry.

pub mod codex;

use std::collections::HashMap;
use std::sync::Arc;

use dalkie_core::domain::AgentKind;
use dalkie_core::ports::AgentAdapter;

/// Registry mapping [`AgentKind`] to its concrete [`AgentAdapter`] implementation.
#[derive(Default)]
pub struct AdapterRegistry {
    adapters: HashMap<AgentKind, Arc<dyn AgentAdapter>>,
}

impl AdapterRegistry {
    /// Creates an empty adapter registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a registry populated with the built-in default adapters (currently Codex).
    pub fn with_defaults() -> Self {
        let mut registry = Self::new();
        registry.register(Arc::new(codex::CodexAdapter::default()));
        registry
    }

    /// Registers or replaces the adapter handling `adapter.agent()`.
    pub fn register(&mut self, adapter: Arc<dyn AgentAdapter>) {
        self.adapters.insert(adapter.agent(), adapter);
    }

    /// Looks up the adapter for `agent`, if registered.
    pub fn get(&self, agent: AgentKind) -> Option<Arc<dyn AgentAdapter>> {
        self.adapters.get(&agent).cloned()
    }

    /// Iterates over all registered adapters.
    pub fn iter(&self) -> impl Iterator<Item = &Arc<dyn AgentAdapter>> {
        self.adapters.values()
    }
}
