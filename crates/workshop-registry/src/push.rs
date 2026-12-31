//! The intent-named push facade over the producer sink slots: business
//! code reports what happened and never chooses a severity or builds a
//! bus payload (SiYuan's `PushReloadFiletree` pattern).
//!
//! Producers hold a [`Push`] and speak in intents - a status update, a
//! failure, an activity pulse, busy, idle, a fresh model catalog.
//! Each `/ws` session subscribes to the status, catalog, and menu buses
//! and serializes what it receives.
//!
//! Every intent degrades to a no-op while its sink slot is empty, so a
//! producer spawned before its subsystem registers never fails.

use serde_json::Value;
use workshop_protocol::{Activity, Severity, StatusBarUpdate};

use crate::Registry;
use crate::traits::{CatalogSink, StatusSink};

/// The intent-named push handle over the status and catalog sinks.
///
/// Clones are cheap (a few `Arc` bumps) and every clone reads the same
/// registry slots, so producers take their own copy, as they did with
/// the buses themselves.
#[derive(Debug, Clone)]
pub struct Push {
    registry: Registry,
}

impl Push {
    /// Wraps the registry whose sink slots every unsolicited push flows
    /// through.
    pub(crate) fn new(registry: Registry) -> Self {
        Self { registry }
    }

    /// Pushes a user-visible status update: a `{"type":"status",...}`
    /// `StatusFrame` at info severity, not busy.
    pub fn push_status_update(
        &self,
        label: impl Into<String>,
        description: impl Into<String>,
        activity: Activity,
    ) {
        self.emit(label, description, false, Severity::Info, activity);
    }

    /// Pushes a failure the user should see: a `{"type":"status",...}`
    /// `StatusFrame` at error severity.
    pub fn push_failure(
        &self,
        label: impl Into<String>,
        description: impl Into<String>,
        activity: Activity,
    ) {
        self.emit(label, description, false, Severity::Error, activity);
    }

    /// Pushes an activity pulse the UI does not display as text: a
    /// `{"type":"status",...}` `StatusFrame` at debug severity, whose
    /// `activity` field drives the status bar's LED.
    pub fn push_activity(
        &self,
        label: impl Into<String>,
        description: impl Into<String>,
        activity: Activity,
    ) {
        self.emit(label, description, false, Severity::Debug, activity);
    }

    /// Pushes work in flight: a `{"type":"status",...}` `StatusFrame`
    /// at [`Severity::Info`] with `busy` set, which the status bar
    /// renders as its text plus the indeterminate barberpole. The work
    /// ends with any later non-busy frame - [`Push::push_idle`], a
    /// status update, or a failure.
    pub fn push_busy(
        &self,
        label: impl Into<String>,
        description: impl Into<String>,
        activity: Activity,
    ) {
        self.emit(label, description, true, Severity::Info, activity);
    }

    /// Pushes the status bar back to its resting state: the
    /// `Ready`/`idle` `{"type":"status",...}` `StatusFrame`.
    pub fn push_idle(&self) {
        self.push_status_update("Ready", "idle", Activity::General);
    }

    /// Pushes one complete model catalog. The catalog sink filters it to
    /// chat models, publishes the `models` frame and revalidates the
    /// selected model.
    pub fn push_models_catalog(&self, models: Vec<Value>) {
        if let Some(catalog) = self.registry.sink::<dyn CatalogSink>() {
            catalog.publish(models);
        }
    }

    /// Builds one status frame and emits it into the status sink; a
    /// no-op while the status subsystem has not registered.
    fn emit(
        &self,
        label: impl Into<String>,
        description: impl Into<String>,
        busy: bool,
        severity: Severity,
        activity: Activity,
    ) {
        let Some(status) = self.registry.sink::<dyn StatusSink>() else {
            return;
        };
        status.emit(StatusBarUpdate {
            label: label.into(),
            description: description.into(),
            busy,
            severity,
            activity,
        });
    }
}

#[cfg(test)]
#[path = "push-tests.rs"]
mod tests;
