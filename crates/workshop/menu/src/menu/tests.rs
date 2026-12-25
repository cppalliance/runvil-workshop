//! Menu bus tests: model selection, refusals, and published snapshots.

use super::*;

use tokio::sync::broadcast::error::{RecvError, TryRecvError};

/// A catalog bus already holding one push of the given model ids.
fn catalog_of(ids: &[&str]) -> CatalogBus {
    let catalog = CatalogBus::new();
    catalog.publish(ids.iter().map(|id| serde_json::json!({"id": id})).collect());
    catalog
}

/// A menu on a catalog of the given model ids.
fn menu_of(ids: &[&str]) -> MenuBus {
    MenuBus::direct(catalog_of(ids))
}

/// The retained snapshot, which every mutation publishes.
fn snapshot(menu: &MenuBus) -> WorkbenchSnapshot {
    menu.latest().expect("a mutation published a snapshot")
}

#[test]
fn direct_selection_survives_refresh_until_its_route_disappears() {
    let catalog = catalog_of(&["office/preferred", "office/team/pick"]);
    let menu = MenuBus::direct(catalog.clone());
    menu.reconcile_catalog();
    assert_eq!(
        snapshot(&menu).selected_model.as_deref(),
        Some("office/preferred")
    );
    menu.set_selected("office/team/pick").expect("listed route");
    assert!(snapshot(&menu).chat_ready);
    catalog.publish(vec![
        serde_json::json!({"id": "lab/next"}),
        serde_json::json!({"id": "office/team/pick"}),
    ]);
    menu.reconcile_catalog();
    assert_eq!(
        snapshot(&menu).selected_model.as_deref(),
        Some("office/team/pick")
    );
    catalog.publish(vec![serde_json::json!({"id": "lab/next"})]);
    menu.reconcile_catalog();
    assert_eq!(snapshot(&menu).selected_model.as_deref(), Some("lab/next"));
    assert!(snapshot(&menu).chat_ready);
    catalog.publish(Vec::new());
    menu.reconcile_catalog();
    assert!(!snapshot(&menu).chat_ready);
    assert!(snapshot(&menu).selected_model.is_none());
}

#[test]
fn a_known_model_selects_and_publishes_the_snapshot() {
    let menu = menu_of(&["model-a", "model-b"]);
    let mut receiver = menu.subscribe();
    menu.set_selected("model-b")
        .expect("the id is in the catalog");
    assert_eq!(
        receiver.try_recv().expect("selection published"),
        snapshot(&menu)
    );
    assert_eq!(snapshot(&menu).selected_model.as_deref(), Some("model-b"));
    assert!(snapshot(&menu).chat_ready);
}

#[test]
fn an_unknown_model_is_refused_and_not_applied() {
    let menu = menu_of(&["model-a"]);
    menu.set_selected("model-a")
        .expect("the id is in the catalog");
    let mut receiver = menu.subscribe();
    let refusal = menu
        .set_selected("model-x")
        .expect_err("an unknown id is refused");
    assert_eq!(
        refusal,
        MenuRefusal::UnknownModel {
            id: "model-x".to_string()
        }
    );
    assert_eq!(
        snapshot(&menu).selected_model.as_deref(),
        Some("model-a"),
        "a refused selection leaves the applied one in place"
    );
    assert!(matches!(receiver.try_recv(), Err(TryRecvError::Empty)));
}

#[test]
fn the_newest_snapshot_is_retained_for_the_connect_snapshot() {
    let menu = menu_of(&["model-a", "model-b"]);
    assert!(menu.latest().is_none(), "an untouched menu has no snapshot");
    menu.set_selected("model-a")
        .expect("the id is in the catalog");
    menu.set_selected("model-b")
        .expect("the id is in the catalog");
    assert_eq!(
        snapshot(&menu).selected_model.as_deref(),
        Some("model-b"),
        "a session connecting now snapshots the newest state"
    );
}

#[tokio::test]
async fn a_lagged_receiver_skips_ahead_instead_of_blocking() {
    let menu = menu_of(&["model-a"]);
    let mut receiver = menu.subscribe();
    for _ in 0..=MENU_CHANNEL_CAPACITY {
        menu.set_selected("model-a").expect("listed model");
    }
    match receiver.recv().await {
        Err(RecvError::Lagged(1)) => {}
        other => panic!("expected a lag report of one, got {other:?}"),
    }
    receiver
        .recv()
        .await
        .expect("the ring still holds snapshots");
}

#[test]
fn a_catalog_change_that_keeps_the_selection_republishes_nothing() {
    let catalog = catalog_of(&["model-a"]);
    let menu = MenuBus::direct(catalog.clone());
    menu.set_selected("model-a")
        .expect("the id is in the catalog");
    let mut receiver = menu.subscribe();
    catalog.publish(vec![
        serde_json::json!({"id": "model-a"}),
        serde_json::json!({"id": "model-b"}),
    ]);
    menu.reconcile_catalog();
    assert!(
        matches!(receiver.try_recv(), Err(TryRecvError::Empty)),
        "an unchanged snapshot is not republished"
    );
}

#[test]
fn an_empty_catalog_publishes_once_then_chat_recovers_on_the_next_model() {
    let catalog = catalog_of(&[]);
    let menu = MenuBus::direct(catalog.clone());
    let mut receiver = menu.subscribe();
    menu.reconcile_catalog();
    let empty = receiver.try_recv().expect("initial empty snapshot");
    assert_eq!(empty.selected_model, None);
    assert!(!empty.chat_ready);
    menu.reconcile_catalog();
    assert!(matches!(receiver.try_recv(), Err(TryRecvError::Empty)));

    catalog.publish(vec![serde_json::json!({"id": "model-a"})]);
    menu.reconcile_catalog();
    let ready = receiver.try_recv().expect("ready snapshot");
    assert_eq!(ready.selected_model.as_deref(), Some("model-a"));
    assert!(ready.chat_ready);
}
