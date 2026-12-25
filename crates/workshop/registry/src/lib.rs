//! workshop-registry - the keystone of the workshop server
//! decomposition: four contribution collections into which subsystems
//! self-register - routes and background tasks as ordered vectors of
//! trait objects, state handles and push sinks as maps keyed by type.
//! Consumers reach subsystems through the registry instead of by name,
//! so the composition root never hand-wires what a subsystem can
//! announce itself.
//!
//! [`Push::push_models_catalog`] sends the catalog to the menu subsystem,
//! which updates the picker and revalidates the selected model.
//!
//! ## Invariants
//!
//! - Tier: vocabulary; may depend on: `workshop-protocol` (the wire
//!   types the push-channel contributions use). `cargo test -p build-xtask`
//!   enforces the product and container boundaries.
//! - Every subsystem trait is sealed (a private empty supertrait), so
//!   only this crate implements them: registrants plug in through the
//!   adapters provided here, never by implementing a trait downstream.
//! - Subsystem names live in the sealed traits ([`CatalogSink`],
//!   [`StatusChannel`], [`StatusSink`]); the collections stay keyed by
//!   type. The composition root uses [`Registry::require`] for each
//!   subsystem's handle set.
//! - An unregistered contribution is a graceful no-op, never an error:
//!   consumers branch on `None` and continue degraded, and the [`Push`]
//!   facade drops intents whose sink is unregistered. The composition
//!   root alone is total: it calls [`Registry::require`] for the boot
//!   set, so a missing required contribution fails startup with a typed
//!   error naming the absent type.
//! - A registration is alive exactly as long as its guard: dropping the
//!   guard deregisters the contribution.

mod push;
mod registry;
mod traits;

pub use push::Push;
pub use registry::{MissingContribution, Registration, Registry};
pub use traits::{
    BackgroundTask, BackgroundTaskAdapter, CatalogSink, CatalogSinkAdapter, RouteRegistrar,
    RouteRegistrarAdapter, ShutdownHandle, StatusChannel, StatusChannelAdapter, StatusSink,
    StatusSinkAdapter,
};
