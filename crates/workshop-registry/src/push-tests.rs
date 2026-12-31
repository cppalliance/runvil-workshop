//! Tests for the [`Push`] facade: every intent lands on the right sink
//! with the right frame, and an empty slot degrades the intent to a
//! no-op. The sinks are recording adapters - closures capturing into
//! channels - so the assertions read like the bus-receiver assertions in
//! the producers' own crates.

use std::sync::Arc;

use tokio::sync::broadcast;
use workshop_protocol::StatusBarUpdate;

use super::*;
use crate::{CatalogSinkAdapter, Registration, StatusSinkAdapter};

/// A registry wired with recording sinks for status and catalog frames.
struct Recording {
    push: Push,
    status_rx: broadcast::Receiver<StatusBarUpdate>,
    catalog_rx: broadcast::Receiver<Vec<serde_json::Value>>,
    // The registrations keep the sinks alive for the test's duration.
    _guards: (Registration, Registration),
}

/// Wires a registry with recording sink adapters and returns its push
/// facade plus the recording ends.
fn wired() -> Recording {
    let registry = Registry::new();
    let (status_tx, status_rx) = broadcast::channel(16);
    let (catalog_tx, catalog_rx) = broadcast::channel(16);
    let status_guard =
        registry.register_sink::<dyn StatusSink>(Arc::new(StatusSinkAdapter::new(move |update| {
            // A send only fails when the test dropped its receiver.
            let _ = status_tx.send(update);
        })));
    let catalog_guard = registry.register_sink::<dyn CatalogSink>(Arc::new(
        CatalogSinkAdapter::new(move |models| {
            let _ = catalog_tx.send(models);
        }),
    ));
    Recording {
        push: registry.push(),
        status_rx,
        catalog_rx,
        _guards: (status_guard, catalog_guard),
    }
}

/// Status-push intent under test.
#[derive(Clone, Copy)]
enum StatusIntent {
    Update,
    Failure,
    Activity,
    Busy,
    Idle,
}

/// `(case_label, intent, activity, expected_busy, expected_severity)`.
const STATUS_INTENT_CASES: &[(&str, StatusIntent, Activity, bool, Severity)] = {
    use Activity as A;
    use Severity as S;
    use StatusIntent as I;
    &[
        ("update_general", I::Update, A::General, false, S::Info),
        ("failure_general", I::Failure, A::General, false, S::Error),
        ("activity_gen", I::Activity, A::Generating, false, S::Debug),
        ("activity_think", I::Activity, A::Thinking, false, S::Debug),
        ("busy_general", I::Busy, A::General, true, S::Info),
        ("busy_thinking", I::Busy, A::Thinking, true, S::Info),
        ("idle_resting", I::Idle, A::General, false, S::Info),
    ]
};

#[tokio::test]
async fn every_status_intent_reaches_the_sink_with_its_wire_fields() {
    let mut recording = wired();
    for &(case_label, intent, activity, busy, severity) in STATUS_INTENT_CASES {
        let (exp_label, exp_desc) = match intent {
            StatusIntent::Update => {
                recording
                    .push
                    .push_status_update(case_label, "detail", activity);
                (case_label, "detail")
            }
            StatusIntent::Failure => {
                recording.push.push_failure(case_label, "detail", activity);
                (case_label, "detail")
            }
            StatusIntent::Activity => {
                recording.push.push_activity(case_label, "detail", activity);
                (case_label, "detail")
            }
            StatusIntent::Busy => {
                recording.push.push_busy(case_label, "detail", activity);
                (case_label, "detail")
            }
            StatusIntent::Idle => {
                recording.push.push_idle();
                ("Ready", "idle")
            }
        };
        let update = recording
            .status_rx
            .recv()
            .await
            .unwrap_or_else(|err| panic!("{case_label}: update reaches sink: {err}"));
        assert_eq!(
            update,
            StatusBarUpdate {
                label: exp_label.to_string(),
                description: exp_desc.to_string(),
                busy,
                severity,
                activity,
            },
            "{case_label}"
        );
    }
}

#[tokio::test]
async fn a_models_catalog_reaches_the_sink_as_one_snapshot() {
    let mut recording = wired();
    let models = vec![serde_json::json!({"id": "test-model", "object": "model"})];
    recording.push.push_models_catalog(models.clone());
    let received = recording
        .catalog_rx
        .recv()
        .await
        .expect("the push reaches the sink");
    assert_eq!(received, models, "the catalog sink takes the raw models");
}

#[test]
fn intents_on_empty_slots_are_no_ops() {
    let push = Registry::new().push();
    // None of these panic or fail without registered sinks.
    push.push_status_update("label", "description", Activity::General);
    push.push_failure("label", "description", Activity::General);
    push.push_activity("label", "description", Activity::General);
    push.push_busy("label", "description", Activity::General);
    push.push_idle();
    push.push_models_catalog(Vec::new());
}

#[test]
fn dropping_a_registration_stops_its_intents() {
    let registry = Registry::new();
    let (status_tx, mut status_rx) = broadcast::channel(16);
    let guard =
        registry.register_sink::<dyn StatusSink>(Arc::new(StatusSinkAdapter::new(move |update| {
            let _ = status_tx.send(update);
        })));
    let push = registry.push();
    push.push_idle();
    assert!(
        status_rx.try_recv().is_ok(),
        "the registered sink receives the intent"
    );
    drop(guard);
    push.push_idle();
    assert!(
        status_rx.try_recv().is_err(),
        "the dropped registration deregisters the sink"
    );
}
