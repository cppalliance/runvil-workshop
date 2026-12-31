//! The chat-capable model catalog push channel, rebroadcast to every
//! connected `/ws` session as a `{"type":"models",...}` frame.
//!
//! Each catalog refresh replaces the entire picker. The [`RetainedBus`]
//! lets lagging sessions skip intermediate pushes and new sessions read
//! the current catalog immediately.

use std::sync::{Arc, Mutex, PoisonError};

use serde_json::Value;
use tokio::sync::{broadcast, watch};
use workshop_protocol::CatalogPush;
use workshop_support::RetainedBus;

pub use workshop_protocol::is_chat_capable;

/// Each catalog push is a full snapshot, so a small ring suffices.
const CATALOG_CHANNEL_CAPACITY: usize = 4;

/// One immutable chat-capable catalog generation.
#[derive(Debug, Clone, Default)]
pub struct ChatCatalog {
    /// Monotonically increasing whenever the chat-capable subset changes.
    pub generation: u64,
    /// The chat-capable entries for this generation.
    pub models: Vec<Value>,
}

/// The shared catalog bus: a cloneable handle onto the broadcast channel,
/// mirroring the status subsystem's [`RetainedBus`]-backed status bus.
#[derive(Debug, Clone)]
pub struct CatalogBus {
    bus: RetainedBus<CatalogPush>,
    chat_latest: Arc<Mutex<ChatCatalog>>,
    chat_generation: watch::Sender<u64>,
}

impl CatalogBus {
    /// Creates a bus with no subscribers, an empty ring, and no snapshot.
    #[must_use]
    pub fn new() -> Self {
        Self {
            bus: RetainedBus::new(CATALOG_CHANNEL_CAPACITY),
            chat_latest: Arc::new(Mutex::new(ChatCatalog::default())),
            chat_generation: watch::channel(0).0,
        }
    }

    /// Subscribes to every push sent from this call onward.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<CatalogPush> {
        self.bus.subscribe()
    }

    /// The most recently published catalog, retained so a session
    /// connecting later can send the current catalog as its snapshot.
    #[must_use]
    pub fn latest(&self) -> Option<CatalogPush> {
        self.bus.latest()
    }

    /// The current non-empty chat-capable catalog generation.
    #[must_use]
    pub fn latest_chat(&self) -> Option<ChatCatalog> {
        let chat = self
            .chat_latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        (!chat.models.is_empty()).then(|| chat.clone())
    }

    /// Subscribes to chat-capable catalog generation changes.
    #[must_use]
    pub fn subscribe_chat_generation(&self) -> watch::Receiver<u64> {
        self.chat_generation.subscribe()
    }

    /// Broadcasts one catalog, keeping only its chat-capable entries. With
    /// no subscribers this is a no-op; a slow subscriber skips ahead
    /// rather than applying backpressure.
    ///
    /// This is the catalog's only chat-capable filter: the chat
    /// generation and the menu read the filtered push as is.
    /// Transcription-only churn does not disturb chat runs.
    pub fn publish(&self, mut models: Vec<Value>) {
        models.retain(is_chat_capable);
        let changed = {
            let mut latest = self
                .chat_latest
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if latest.models == models {
                None
            } else {
                latest.generation = latest.generation.wrapping_add(1);
                latest.models.clone_from(&models);
                Some(latest.generation)
            }
        };
        if let Some(generation) = changed {
            self.chat_generation.send_replace(generation);
        }
        self.bus.send(CatalogPush { models });
    }
}

impl Default for CatalogBus {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[path = "catalog-tests.rs"]
mod tests;
