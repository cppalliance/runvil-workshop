//! Integration-test seams that exercise Workshop behavior in-process.

use crate::{AppState, Config};

pub use crate::app::{Omit, state_omitting};
pub use crate::spawn;
pub use workshop_menu::catalog::CatalogBus;
pub use workshop_menu::menu::{MenuBus, MenuRefusal};
pub use workshop_protocol::{Activity, Severity, StatusBarUpdate};
pub use workshop_registry::Push;
pub use workshop_status::status::StatusBus;

/// Serve a provider on a free loopback port and return its HTTP origin.
#[cfg(feature = "test-fixtures")]
pub async fn spawn_provider(app: axum::Router) -> String {
    let (addr, _handle) = workshop_support::fixtures::serve(app).await;
    format!("http://{addr}")
}

/// Builds a router fixture and loads its gateway catalog before returning.
/// `base_url` is the loopback Runvil Gateway root; the fixture serves
/// `GET /v1/models` and `POST /runvil/v1/infer` authenticated with `token`.
/// Fixtures never contact the operator's live daemon or credential store.
///
/// # Errors
/// Rejects non-loopback roots, invalid tokens, setup and discovery failures.
#[cfg(feature = "test-fixtures")]
pub async fn state_with_direct(
    config: &Config,
    base_url: &str,
    token: &str,
) -> Result<AppState, String> {
    let direct = crate::direct::Direct::fixture(base_url, token)?;
    let state = crate::app::compose(config, None, direct).map_err(|error| error.to_string())?;
    let direct = state
        .registry()
        .require::<crate::direct::Direct>()
        .map_err(|error| error.to_string())?;
    direct.refresh().await?;
    Ok(state)
}
