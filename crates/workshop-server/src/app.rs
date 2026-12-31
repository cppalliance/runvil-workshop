//! Shared handler state and the composition root that assembles the
//! per-feature routers into the workshop server.
//!
//! [`AppState`] keeps subsystem registrations alive for the router and server tasks.

#[cfg(test)]
pub(crate) mod test_helpers;
#[cfg(test)]
mod tests;

use std::fmt;
use std::sync::Arc;

use axum::Router;
use axum::http::header;
use axum::middleware;
use axum::response::IntoResponse;
use axum::routing::get;
use workshop_menu::MenuHandles;
use workshop_menu::catalog::CatalogBus;
use workshop_menu::menu::MenuBus;
use workshop_registry::{MissingContribution, Push, Registration, Registry};
use workshop_status::StatusBus;
use workshop_support::{Config, DEFAULT_DEADLINE, with_deadline};
use workshop_user_state::UserStateStore;
use workshop_workspace::Workspace;

use crate::agents::{self, AgentSessions};
use crate::direct::Direct;
use crate::websocket::SocketState;
use crate::workshop_socket;
use crate::{assets, cross_site, prompts, speech};

/// Shared subsystem registry and its registration guards.
#[derive(Debug, Clone)]
pub struct AppState {
    registry: Registry,
    // Keeps the subsystems' self-registrations alive; dropping the last
    // state clone deregisters them.
    _registrations: Arc<Registrations>,
}

/// The registration guards keeping every subsystem's self-registrations
/// alive: the push channels, the producer sinks, the state handles, the
/// route registrars, and the background tasks.
struct Registrations {
    guards: Vec<Registration>,
}

impl Registrations {
    fn new() -> Self {
        Self { guards: Vec::new() }
    }

    /// Holds one registration guard for the state's lifetime.
    fn hold(&mut self, guard: Registration) {
        self.guards.push(guard);
    }
}

impl fmt::Debug for Registrations {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Registrations")
            .field("held", &self.guards.len())
            .finish()
    }
}

impl AppState {
    /// Compose native Workshop services. Discovery starts when serving begins.
    ///
    /// # Errors
    /// Returns an error if a required subsystem failed to register.
    pub fn new(config: &Config) -> Result<Self, StateError> {
        compose(config, None, Direct::new())
    }

    /// The status bus, which every `/ws` session subscribes to so it can
    /// forward updates; producers report through [`AppState::push`].
    ///
    /// # Panics
    /// Panics when the composition root never registered the bus - a bug
    /// boot already refuses: `AppState::new` requires every
    /// contribution before sharing state.
    #[must_use]
    pub fn status(&self) -> StatusBus {
        self.required::<StatusBus>()
    }

    /// The push facade over the status and catalog sinks, held
    /// by every subsystem that reports what happened.
    #[must_use]
    pub fn push(&self) -> Push {
        self.registry.push()
    }

    /// A clone of the handle set a subsystem registered as `T`.
    ///
    /// # Panics
    /// Panics when the composition root never registered `T` - a bug
    /// boot already refuses: [`AppState::new`] requires every
    /// contribution before sharing state.
    fn required<T: Clone + Send + Sync + 'static>(&self) -> T {
        self.registry
            .require::<T>()
            .map_or_else(|error| panic!("{error}"), |handles| (*handles).clone())
    }

    /// The menu subsystem's registered handles.
    fn menu_handles(&self) -> MenuHandles {
        self.required::<MenuHandles>()
    }

    /// Direct model snapshots, published on startup and explicit refresh.
    #[must_use]
    pub fn catalog(&self) -> CatalogBus {
        self.menu_handles().catalog().clone()
    }

    /// The menu bus, whose workbench snapshots every `/ws` session
    /// forwards and whose mutators the session's menu events drive.
    #[must_use]
    pub fn menu(&self) -> MenuBus {
        self.menu_handles().menu().clone()
    }

    /// The subsystem registry: the contribution collections the
    /// subsystems self-register into, so consumers reach them by type
    /// instead of by name.
    #[must_use]
    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// Native chat sessions behind `/agents/ws`. They outlive sockets, so
    /// the embedding binary ends one through `AgentSessions::close`.
    ///
    /// # Panics
    /// Panics when the composition root never registered the opener - a
    /// bug boot already refuses: `AppState::new` requires every
    /// contribution before sharing state.
    #[must_use]
    pub fn agents(&self) -> AgentSessions {
        self.required::<AgentSessions>()
    }

    /// Reopens the workspace file that was open when the server last
    /// ran, and returns whether one was reopened. Boot awaits this after
    /// binding the listener and before it serves, so the first
    /// request already sees the restored grants. It never fails: a
    /// missing or corrupt pointer, a vanished target, or a refused file
    /// logs and leaves the workspace ephemeral.
    ///
    /// # Panics
    /// Panics when the composition root never registered the workspace -
    /// a bug boot already refuses: `AppState::new` requires every
    /// contribution before sharing state.
    pub async fn reopen_last_workspace(&self) -> bool {
        self.required::<Workspace>().reopen_last().await
    }
}

/// One subsystem's `register` call, named so a boot-composition test can
/// omit it and watch startup refuse to share state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    not(any(test, feature = "test-fixtures")),
    expect(
        unreachable_pub,
        reason = "the gated `fixtures` module is its only public path"
    )
)]
pub enum Omit {
    /// `workshop_status::register`.
    Status,
    /// `workshop_menu::register`.
    Menu,
    /// `workshop_workspace::register`.
    Workspace,
    /// `agents::register`: the session routes and opener.
    AgentSessions,
    /// `workshop_user_state::register`.
    UserState,
}

/// Test boot composition with a required registration omitted.
///
/// # Errors
/// Returns the missing contribution reported by the startup checks.
#[cfg(any(test, feature = "test-fixtures"))]
pub fn state_omitting(config: &Config, omit: Omit) -> Result<AppState, StateError> {
    compose(config, Some(omit), Direct::new())
}

pub(crate) fn compose(
    config: &Config,
    omit: Option<Omit>,
    direct: Direct,
) -> Result<AppState, StateError> {
    let status = StatusBus::new();
    let catalog = CatalogBus::new();
    let state_dir = &config.server.state_dir;
    // A crash between an atomic write's temp file and its rename
    // orphans the temp; boot is the one moment the directory is
    // known and quiet, so it is swept here.
    workshop_support::sweep_orphaned_temps(state_dir);
    let menu = MenuBus::direct(catalog.clone());
    // The subsystems self-register: consumers reach their channels,
    // sinks, state handles, routes, and tasks through the registry's
    // collections instead of by name.
    let registry = Registry::new();
    let mut registrations = Registrations::new();

    if omit != Some(Omit::Status) {
        let regs = workshop_status::register(&registry, &status);
        registrations.hold(regs.channel);
        registrations.hold(regs.sink);
        registrations.hold(regs.state);
    }

    if omit != Some(Omit::Menu) {
        let regs = workshop_menu::register(&registry, &catalog, &menu);
        registrations.hold(regs.catalog_sink);
        registrations.hold(regs.state);
    }
    for guard in direct.register(&registry) {
        registrations.hold(guard);
    }

    // The workspace remembers its last-used file in the state directory;
    // boot follows that memory through `reopen_last_workspace` once the
    // runtime is up, since the reopen is async and composition is not.
    let workspace = Workspace::with_state_dir(state_dir);
    if omit != Some(Omit::Workspace) {
        let regs = workshop_workspace::register(&registry, &workspace);
        registrations.hold(regs.routes);
        registrations.hold(regs.state);
        // The shutdown lever that closes the workspace file inside the
        // graceful stop, so a quit leaves one complete file and no
        // sidecar.
        registrations.hold(workshop_workspace::register_tasks(&registry, &workspace));
    }

    if omit != Some(Omit::UserState) {
        let user_state = Arc::new(UserStateStore::new(state_dir));
        let regs = workshop_user_state::register(&registry, user_state);
        registrations.hold(regs.routes);
        registrations.hold(regs.state);
    }

    let agent_sessions = AgentSessions::new(config, registry.clone());
    let socket_state = SocketState::new(registry.clone(), cross_site::origin_allowed);
    if omit != Some(Omit::AgentSessions) {
        let regs = agents::register(&registry, &socket_state, &agent_sessions);
        registrations.hold(regs.routes);
        registrations.hold(regs.agents);
        registrations.hold(regs.shutdown);
    }

    registrations.hold(workshop_socket::register(&registry, &socket_state));
    for guard in speech::register(&registry, &socket_state, state_dir.join("speech")) {
        registrations.hold(guard);
    }

    // The boot contract: every subsystem's handle set is present before
    // state is shared, so a missing contribution fails here, naming the
    // type, instead of panicking later at first use.
    registry.require::<StatusBus>()?;
    registry.require::<MenuHandles>()?;
    registry.require::<Direct>()?;
    registry.require::<AgentSessions>()?;
    registry.require::<Workspace>()?;
    registry.require::<UserStateStore>()?;
    registry.push().push_idle();
    Ok(AppState {
        registry,
        _registrations: Arc::new(registrations),
    })
}

/// A shared-state construction failure: rich, init-only, and never sent
/// over the wire (the HTTP failure type is `crate::error::AppError`).
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StateError {
    /// A required subsystem contribution was never registered: the
    /// composition root itself is broken, so boot fails naming the
    /// absent type instead of panicking later at first use.
    #[non_exhaustive]
    #[error("compose the subsystem registry")]
    Composition(#[from] MissingContribution),
}

/// Answers the stateless liveness probe with a static JSON body so it
/// responds even while every backing service is degraded.
async fn health() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "application/json")],
        r#"{"status":"serving"}"#,
    )
}

/// Compose the local HTTP API, sockets, UI assets, and readiness probe.
pub fn router(state: AppState) -> Router {
    let registrars = state.registry().routes();
    let mut api = with_deadline(prompts::routes(), DEFAULT_DEADLINE);
    // The subsystems' routes merge in registration order; an empty
    // vector is a graceful no-op.
    for registrar in registrars {
        api = api.merge(registrar.routes());
    }
    let api = api.layer(middleware::from_fn(cross_site::guard));
    Router::new()
        .merge(with_deadline(assets::routes(), DEFAULT_DEADLINE))
        .merge(with_deadline(
            Router::new().route("/health", get(health)),
            DEFAULT_DEADLINE,
        ))
        .merge(api)
        // A standalone router must keep its registrations alive even after
        // the caller hands it the last AppState.
        .layer(axum::Extension(state))
        // The outermost layer on the server's own routes: every response
        // is stamped with the CSP, error envelopes included, so the desktop app's
        // External-origin webview runs under the policy no matter which
        // route answered.
        .layer(middleware::from_fn(cross_site::csp_header))
}
