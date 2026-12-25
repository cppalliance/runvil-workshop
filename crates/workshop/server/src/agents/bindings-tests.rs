//! Chat resolves the direct picker selection at each round.

use workshop_menu::{CatalogBus, MenuBus};
use workshop_registry::Registry;

use crate::agents::selected_model;

#[test]
fn a_round_reads_the_latest_provider_and_model_from_the_picker() {
    let registry = Registry::new();
    assert_eq!(
        selected_model(&registry),
        None,
        "an unregistered menu serves no selection"
    );

    let catalog = CatalogBus::new();
    let menu = MenuBus::direct(catalog.clone());
    let _menu_guards = workshop_menu::register(&registry, &catalog, &menu);
    assert_eq!(
        selected_model(&registry),
        None,
        "a registered menu with nothing selected still serves no selection"
    );

    let models = ["openai/team/model", "openai-responses/team/model"];
    catalog.publish(
        models
            .iter()
            .map(|id| serde_json::json!({ "id": id, "kind": "chat" }))
            .collect(),
    );
    for id in models {
        menu.set_selected(id).expect("the id is in the catalog");
        assert_eq!(selected_model(&registry).as_deref(), Some(id));
    }
    assert!(menu.set_selected("unknown").is_err());
    assert_eq!(selected_model(&registry).as_deref(), Some(models[1]));
}
