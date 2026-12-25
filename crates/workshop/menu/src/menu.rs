//! The server owns the Model menu. A valid selection in the chat catalog
//! makes chat ready. Each `/ws` session receives the complete workbench
//! snapshot on connect and whenever the selection changes.

use std::sync::{Arc, Mutex, PoisonError};

use serde_json::Value;
use tokio::sync::broadcast;
use workshop_protocol::WorkbenchSnapshot;
use workshop_support::RetainedBus;

use crate::catalog::CatalogBus;

/// Each push supersedes the previous snapshot, so a small ring suffices.
const MENU_CHANNEL_CAPACITY: usize = 8;

/// The shared menu bus: the Model-menu state, its mutators, and the
/// broadcast channel their snapshots fan out on, mirroring
/// [`crate::catalog::CatalogBus`].
///
/// Clones are cheap (a few `Arc` bumps) and share one state, one retained
/// snapshot, and one channel.
#[derive(Debug, Clone)]
pub struct MenuBus {
    bus: RetainedBus<WorkbenchSnapshot>,
    // Serialize validation and publication across user picks and catalog
    // refreshes. The retained snapshot is the source of truth for both.
    update: Arc<Mutex<()>>,
    catalog: CatalogBus,
}

/// A refused menu mutation. A refusal is a state to report, not an error
/// to escalate: the caller relays it and the applied state is untouched.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MenuRefusal {
    /// The requested model id is not in the current catalog.
    #[error("unknown model {id:?}: not in the current catalog")]
    #[non_exhaustive]
    UnknownModel {
        /// The id that was requested.
        id: String,
    },
}

impl MenuBus {
    /// A chat picker whose first model is the preferred direct model.
    #[must_use]
    pub fn direct(catalog: CatalogBus) -> Self {
        Self {
            bus: RetainedBus::new(MENU_CHANNEL_CAPACITY),
            update: Arc::default(),
            catalog,
        }
    }

    /// Subscribes to every snapshot published from this call onward.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<WorkbenchSnapshot> {
        self.bus.subscribe()
    }

    /// The most recently published snapshot, retained so a session
    /// connecting later can send the current menu as its snapshot.
    #[must_use]
    pub fn latest(&self) -> Option<WorkbenchSnapshot> {
        self.bus.latest()
    }

    /// Selects `id` as the chat model and publishes a fresh snapshot.
    ///
    /// # Errors
    /// Returns [`MenuRefusal::UnknownModel`] when `id` is not in the
    /// current catalog; the refused selection is not applied.
    pub fn set_selected(&self, id: &str) -> Result<(), MenuRefusal> {
        let _guard = self.update.lock().unwrap_or_else(PoisonError::into_inner);
        if !self
            .catalog
            .latest()
            .is_some_and(|push| models_contain(&push.models, id))
        {
            return Err(MenuRefusal::UnknownModel { id: id.to_owned() });
        }
        self.bus.send(snapshot(Some(id.to_owned())));
        Ok(())
    }

    /// Keeps a listed selection or falls back to the first chat model.
    /// The registered catalog sink calls this after each catalog push.
    pub fn reconcile_catalog(&self) {
        let _guard = self.update.lock().unwrap_or_else(PoisonError::into_inner);
        let models = self
            .catalog
            .latest()
            .map_or_else(Vec::new, |push| push.models);
        let current = self.latest();
        if let Some(id) = current
            .as_ref()
            .and_then(|menu| menu.selected_model.as_deref())
            && models_contain(&models, id)
        {
            return;
        }
        let next = snapshot(first_model_id(&models));
        if current.as_ref() != Some(&next) {
            self.bus.send(next);
        }
    }
}

/// Only selections validated against the chat catalog reach this point.
fn snapshot(selected_model: Option<String>) -> WorkbenchSnapshot {
    WorkbenchSnapshot {
        chat_ready: selected_model.is_some(),
        selected_model,
    }
}

/// Whether the catalog `models` array holds an entry whose `id` is `id`.
fn models_contain(models: &[Value], id: &str) -> bool {
    models
        .iter()
        .any(|model| model.get("id").and_then(Value::as_str) == Some(id))
}

/// The `id` of the first catalog entry, when there is one.
fn first_model_id(models: &[Value]) -> Option<String> {
    models
        .iter()
        .find_map(|model| model.get("id").and_then(Value::as_str).map(str::to_owned))
}

#[cfg(test)]
mod tests;
