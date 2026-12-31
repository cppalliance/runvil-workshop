//! The menu subsystem registers the catalog sink and [`MenuHandles`],
//! the catalog and workbench buses the composition root requires by type.

use std::sync::Arc;

use workshop_registry::{CatalogSink, CatalogSinkAdapter, Registration, Registry};

use crate::{CatalogBus, MenuBus};

/// The menu subsystem's state handles: the chat model catalog channel
/// and the workbench bus, bundled for registration into the subsystem
/// registry so the composition root fetches them by slot instead of
/// holding them by name.
#[derive(Debug, Clone)]
pub struct MenuHandles {
    catalog: CatalogBus,
    menu: MenuBus,
}

impl MenuHandles {
    /// Bundles the catalog channel and the menu bus for registration.
    #[must_use]
    pub fn new(catalog: CatalogBus, menu: MenuBus) -> Self {
        Self { catalog, menu }
    }

    /// The chat model catalog channel.
    #[must_use]
    pub fn catalog(&self) -> &CatalogBus {
        &self.catalog
    }

    /// The workbench menu bus.
    #[must_use]
    pub fn menu(&self) -> &MenuBus {
        &self.menu
    }
}

/// Dropping these guards deregisters the catalog sink and menu handles.
#[derive(Debug)]
#[must_use = "dropping the registrations deregisters the subsystem"]
pub struct MenuRegistrations {
    /// The catalog channel's receiving end.
    pub catalog_sink: Registration,
    /// The menu's state handle.
    pub state: Registration,
}

/// Registers the catalog sink and the menu's state handles. A catalog
/// push first publishes the filtered catalog, then reconciles the menu
/// against the same catalog that sessions receive.
pub fn register(registry: &Registry, catalog: &CatalogBus, menu: &MenuBus) -> MenuRegistrations {
    let catalog_guard =
        registry.register_sink::<dyn CatalogSink>(Arc::new(CatalogSinkAdapter::new({
            let catalog = catalog.clone();
            let menu = menu.clone();
            move |models| {
                catalog.publish(models);
                menu.reconcile_catalog();
            }
        })));
    let state = registry
        .register_state::<MenuHandles>(Arc::new(MenuHandles::new(catalog.clone(), menu.clone())));
    MenuRegistrations {
        catalog_sink: catalog_guard,
        state,
    }
}
