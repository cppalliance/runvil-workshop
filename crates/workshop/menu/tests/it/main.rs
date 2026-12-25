//! Integration tests for `workshop-menu`: a single catalog push updates
//! both buses served through the registry's menu handles.

use workshop_menu::{CatalogBus, MenuBus, MenuHandles, register};
use workshop_registry::{CatalogSink, Registry};

/// A catalog of chat models with the given ids.
fn models(ids: &[&str]) -> Vec<serde_json::Value> {
    ids.iter()
        .map(|id| serde_json::json!({ "id": id }))
        .collect()
}

#[test]
fn a_catalog_push_reconciles_the_registered_menu_after_filtering() {
    let registry = Registry::new();
    let catalog = CatalogBus::new();
    let menu = MenuBus::direct(catalog.clone());
    let _guards = register(&registry, &catalog, &menu);
    let push = registry.push();
    let audio = serde_json::json!({"id": "audio", "kind": "transcription"});
    let mut entries = vec![audio.clone()];
    entries.extend(models(&["model-a", "model-b"]));
    push.push_models_catalog(entries);
    assert_eq!(
        catalog.latest().expect("the catalog sink publishes").models,
        models(&["model-a", "model-b"]),
        "the catalog sink publishes onto the caller's catalog bus"
    );

    let ready = menu.latest().expect("the first catalog selects a model");
    assert_eq!(ready.selected_model.as_deref(), Some("model-a"));
    assert!(ready.chat_ready);
    assert!(menu.set_selected("audio").is_err());

    push.push_models_catalog(models(&["model-b"]));
    assert_eq!(
        menu.latest()
            .expect("the reconcile republishes")
            .selected_model
            .as_deref(),
        Some("model-b"),
        "a missing selection falls back to the first available chat model"
    );

    let handles = registry
        .state::<MenuHandles>()
        .expect("the menu's state handles are registered");
    assert_eq!(
        handles.catalog().latest().map(|push| push.models),
        Some(models(&["model-b"])),
        "the state handles share the caller's catalog bus"
    );
    assert_eq!(
        handles.menu().latest(),
        menu.latest(),
        "the state handles share the caller's menu bus"
    );

    push.push_models_catalog(vec![audio]);
    let empty = handles.menu().latest().expect("empty menu snapshot");
    assert_eq!(empty.selected_model, None);
    assert!(!empty.chat_ready);
}

#[test]
fn dropping_the_guards_deregisters_every_contribution() {
    let registry = Registry::new();
    let catalog = CatalogBus::new();
    let guards = register(&registry, &catalog, &MenuBus::direct(catalog.clone()));
    assert!(registry.sink::<dyn CatalogSink>().is_some());
    assert!(registry.state::<MenuHandles>().is_some());
    drop(guards);
    assert!(registry.sink::<dyn CatalogSink>().is_none());
    assert!(registry.state::<MenuHandles>().is_none());
}
