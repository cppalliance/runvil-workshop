//! The agent-sessions subsystem of the server: the `/agents/ws`
//! agent-session socket ([`socket`]) and its frames ([`wire`]), the
//! `/v1/models` catalog relay ([`relay`]), and [`AgentSessions`], the
//! server's launcher of agent conversations. The `/ws` workshop socket
//! sits outside this subsystem; the two share only [`crate::websocket`].
//!
//! The server loads its Plugins once at startup, in the order they
//! install, and each run is built its own Host over them, with a finder
//! that reads each agent from the agents folder through `load_agent`. The
//! linked mcp Plugin is first, over the servers of the configured
//! `mcp.json`. The library Plugins in the configured Plugin directory
//! follow, the std Plugin with the file-tool Pack, the bashkit Plugin with
//! the shell Pack, the web Plugin with the web Pack, and the urls Plugin
//! with the `urls` native prelude Pack among them. Every
//! Host has the built-ins subagents and user beside their Packs. Every
//! tool call of a library Plugin is lent the server's [`resources`]: the
//! Gateway the registry holds as the call starts, which is where the web
//! Pack sends a search. Each launch opens a conversation in
//! `workshop-agents` and builds that conversation's one run its own
//! [`RunSetup`]: the conversation's tee over a memory recorder, the
//! server's inference broker ([`broker`]), the stock tokio timer of the
//! Gateway client, a user, the conversation's operator, so the run holds
//! `runvil/user`; the operator's messages reach the run's main chain
//! through the conversation, and a streaming callback that publishes each
//! live piece of a section's own round into the conversation under the
//! round's id. The run makes its own instance of each Pack it holds and
//! drops them when it ends. The run's model rounds reach the gateway only
//! through the server's inference broker, which follows the live gateway
//! binding and sends each round to the dropdown's current pick. Each
//! run's filesystem is an in-memory root, with a read-only mount beside it
//! for each entry of `agents.mounts` and for each of two demos whose switch
//! is on: the language guide and the machine's C drive (see [`run_vfs`]).
//! Both switches are committed as off. The filesystem has no policy of its
//! own, so the default one,
//! `AllowAll`, admits every operation: the file tools and the shell change
//! the files of the in-memory root, which end with the run, and a
//! read-only mount refuses each change. A launched run binds the menu's
//! pick ([`selected_model`]), read once the menu's catalog holds a
//! chat-capable model.
//! Status-bar reporting stays in the server ([`spawn_reporter`]): a
//! per-conversation reporter derives it from the conversation's events,
//! deltas, and failure reports.
//!
//! The server owns the conversation map. A tab close releases a socket
//! and stops the current round if that was the last tab. Reconnecting
//! subscribes to the same run and reads its indexed transcript. Discard
//! ends the run; server shutdown drops all conversations.
//!
//! **Registry carve-out.** Conversations survive socket disconnect and
//! sockets attach and detach (`socket`), so the launcher keeps the
//! conversation table the server's socket rule otherwise forbids. The rule
//! governed per-request relay work, where every held resource belonged to
//! one socket; a conversation is longer-lived than any socket on purpose.

mod broker;
mod relay;
mod socket;
mod wire;

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::routing::get;
use harness_client::{GatewayEndpoint, SecretString, TokioTimer, provide_gateway_resources};
use runvil::effect::Round;
use runvil::event::Event;
use runvil::harness::{
    Delta as HarnessDelta, HostResources, MemoryRecorder, PluginReport, RunId, insert_plugin_dir,
};
use runvil::ids::{ChainId, TaskId};
use runvil::model::ModelId;
use runvil::packs::PackId;
use runvil::plugin::{PackFactory, PackInfo, PackRegistry};
use runvil::vfs::{MemoryBackend, RealBackend, VfsRef, VfsRefBuilder, Writability};
use runvil::{Error, ErrorCode, ErrorFact, Harness, Host, PromptFinder, RunSetup};
use serde::Deserialize as _;
use serde_json::{Map, Value};
use tokio::runtime::Handle;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, watch};
use workshop_agents::{
    Conversation, ConversationId, Conversations, Delta, DeltaKind, FailureKind, LaunchError,
    SessionEvent, SessionFailure, SessionState, discover_agents, load_agent,
};
use workshop_gateway::GatewayHandles;
use workshop_menu::MenuHandles;
use workshop_protocol::Activity;
use workshop_registry::{
    BackgroundTaskAdapter, Push, Registration, Registry, RouteRegistrarAdapter, ShutdownHandle,
};
use workshop_support::{Config, MountConfig, RELAY_DEADLINE, ReconnectBackoff, with_deadline};

use self::broker::WorkshopBroker;
use self::socket::Receivers;
use self::wire::ResumableConversation;
use crate::websocket::SocketState;

/// The switch: `true` mounts the guide in every run.
const LANGUAGE_GUIDE_ENABLED: bool = false;

/// The sibling `runvil-docs` directory that holds the guide's pages.
const LANGUAGE_GUIDE_SOURCE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../../runvil-docs/src/language"
);

/// The virtual path a run sees the guide at.
const LANGUAGE_GUIDE_MOUNT: &str = "/_runvil/language-guide";

/// The switch: `true` mounts the whole C drive, read-only, in every run.
///
/// It is committed as `false`. While it is on, a model can read every
/// file the person who runs Workshop can, what it reads goes to the
/// model's provider, and a search that starts at `/` walks the drive.
const C_DRIVE: bool = false;

/// The root of the drive [`C_DRIVE`] mounts.
const C_DRIVE_SOURCE: &str = r"C:\";

/// The virtual path a run sees the drive at, so `C:\Users` is `/c/Users`,
/// the path Git Bash gives it.
const C_DRIVE_MOUNT: &str = "/c";

/// The label for a run that ended in error or was cut short: the agent
/// itself is gone.
const RUN_FAILED_LABEL: &str = "Agent failed";

/// The sessions subsystem's routes: the `/v1/models` catalog relay on the
/// relay deadline, and the `/agents/ws` WebSocket upgrade, which answers
/// immediately and then outlives any deadline.
fn routes(state: SocketState) -> Router {
    with_deadline(
        Router::new().route("/v1/models", get(relay::models)),
        RELAY_DEADLINE,
    )
    .route("/agents/ws", get(socket::upgrade))
    .with_state(state)
}

/// The sessions subsystem's registration guards: its routes and the
/// agent-session launcher. Dropping them deregisters the subsystem.
#[derive(Debug)]
#[must_use = "dropping the registrations deregisters the subsystem"]
pub(crate) struct SessionsRegistrations {
    /// The `/v1/models` and `/agents/ws` route registrar.
    pub(crate) routes: Registration,
    /// The agent-session launcher as a state handle.
    pub(crate) agents: Registration,
    /// Closes detached and attached runs on graceful shutdown.
    pub(crate) shutdown: Registration,
}

/// Registers the sessions subsystem into the registry: its routes, merged
/// into the server's API router, and the agent-session launcher as a
/// state handle. The returned guards keep the registrations alive; the
/// composition root holds them for the process lifetime.
pub(crate) fn register(
    registry: &Registry,
    state: &SocketState,
    agents: &AgentSessions,
) -> SessionsRegistrations {
    let routes = registry.register_routes(Arc::new(RouteRegistrarAdapter::new({
        let state = state.clone();
        move || routes(state.clone())
    })));
    let shutdown = registry.register_task(Arc::new(BackgroundTaskAdapter::new({
        let sessions = agents.clone();
        move || {
            let sessions = sessions.clone();
            ShutdownHandle::new(move || async move { sessions.shutdown().await })
        }
    })));
    let agents = registry.register_state::<AgentSessions>(Arc::new(agents.clone()));
    SessionsRegistrations {
        routes,
        agents,
        shutdown,
    }
}

/// One gateway generation whose endpoint and key both build.
struct UsableGateway {
    /// The generation the server assigned before publishing it.
    generation: u64,
    /// The gateway's OpenAI-compatible API root: its base URL with `/v1`.
    endpoint: GatewayEndpoint,
    /// The bearer paired with the base URL.
    key: SecretString,
}

impl UsableGateway {
    /// The current generation of `handles`, or `None` when its URL or key
    /// cannot build an endpoint and a bearer.
    fn read(handles: &GatewayHandles) -> Option<Self> {
        let snapshot = handles.binding().snapshot();
        let api_root = format!("{}/v1", snapshot.base_url().trim_end_matches('/'));
        Some(Self {
            generation: snapshot.generation(),
            endpoint: GatewayEndpoint::new(&api_root).ok()?,
            key: SecretString::new(snapshot.api_key()).ok()?,
        })
    }
}

/// The gateway `registry` holds, or `None` when no gateway handles are
/// registered or the current generation's URL or key cannot build.
fn usable_gateway(registry: &Registry) -> Option<UsableGateway> {
    let handles = registry.state::<GatewayHandles>()?;
    UsableGateway::read(&handles)
}

fn selected_model(registry: &Registry) -> Option<String> {
    registry
        .state::<MenuHandles>()
        .and_then(|handles| handles.menu().latest())
        .and_then(|snapshot| snapshot.selected_model)
        .filter(|name| ModelId::gateway(name).is_ok())
}

fn run_vfs(mounts: &[MountConfig]) -> VfsRef {
    let mut builder = VfsRef::builder().mount("/", MemoryBackend::new());
    let mut seen = HashSet::new();
    if LANGUAGE_GUIDE_ENABLED {
        builder = mount_into(
            builder,
            &mut seen,
            LANGUAGE_GUIDE_MOUNT,
            Path::new(LANGUAGE_GUIDE_SOURCE),
        );
    }
    if C_DRIVE {
        builder = mount_into(builder, &mut seen, C_DRIVE_MOUNT, Path::new(C_DRIVE_SOURCE));
    }
    mount_all(builder, &mut seen, mounts).build()
}

fn mount_into(
    builder: VfsRefBuilder,
    seen: &mut HashSet<String>,
    mount: &str,
    source: &Path,
) -> VfsRefBuilder {
    if seen.contains(mount) {
        tracing::warn!(
            source = ?source,
            mount,
            "a mount shares a path with an earlier mount; runs start without it"
        );
        return builder;
    }
    match RealBackend::rooted(source) {
        Ok(backend) => {
            seen.insert(mount.to_owned());
            builder.mount(mount, backend.with_writability(Writability::ReadOnly))
        }
        Err(error) => {
            tracing::warn!(
                source = ?source,
                mount,
                %error,
                "a directory is not mounted; runs start without it"
            );
            builder
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct Turns {
    tracked: Arc<Mutex<Vec<(Conversation, bool)>>>,
}

impl Turns {
    pub(crate) fn track(&self, conversation: &Conversation) {
        let mut tracked = lock(&self.tracked);
        if !tracked.iter().any(|(entry, _)| entry == conversation) {
            tracked.push((conversation.clone(), false));
        }
    }

    pub(crate) fn start(&self, conversation: &Conversation) -> bool {
        let mut tracked = lock(&self.tracked);
        if conversation.state() != SessionState::Alive {
            return false;
        }
        let Some((_, busy)) = tracked.iter_mut().find(|(entry, _)| entry == conversation) else {
            return false;
        };
        *busy = true;
        true
    }

    pub(crate) fn finish(&self, conversation: &Conversation) -> bool {
        let mut tracked = lock(&self.tracked);
        let Some((_, busy)) = tracked.iter_mut().find(|(entry, _)| entry == conversation) else {
            return false;
        };
        let was_busy = std::mem::replace(busy, false);
        was_busy && !tracked.iter().any(|(_, busy)| *busy)
    }

    pub(crate) fn untrack(&self, conversation: &Conversation) -> bool {
        let mut tracked = lock(&self.tracked);
        let Some(at) = tracked.iter().position(|(entry, _)| entry == conversation) else {
            return false;
        };
        let (_, was_busy) = tracked.swap_remove(at);
        was_busy && !tracked.iter().any(|(_, busy)| *busy)
    }
}

/// Spawns the status reporter for `conversation`, reporting through `push`
/// and resetting `backoff` on completed replies.
fn spawn_reporter(
    conversation: &Conversation,
    push: Push,
    backoff: ReconnectBackoff,
    turns: Turns,
) {
    let events = conversation.subscribe_events();
    let deltas = conversation.subscribe_deltas();
    let errors = conversation.subscribe_errors();
    turns.track(conversation);
    tokio::spawn(report(
        events,
        deltas,
        errors,
        push,
        backoff,
        Some((turns, conversation.clone())),
    ));
}

/// Reports until all of the conversation's channels have closed. They
/// close together as the run ends, when its last reports, its success or
/// its failure, can still be queued, so each channel is drained to its
/// close. Deltas are drained ahead of events, so a round's activity
/// pulses precede the idle the main chain's next wait or its run's
/// success pushes when both sit queued.
async fn report(
    mut events: broadcast::Receiver<SessionEvent>,
    mut deltas: broadcast::Receiver<Delta>,
    mut errors: broadcast::Receiver<SessionFailure>,
    push: Push,
    backoff: ReconnectBackoff,
    turn: Option<(Turns, Conversation)>,
) {
    let (mut deltas_open, mut events_open, mut errors_open) = (true, true, true);
    loop {
        tokio::select! {
            biased;
            received = deltas.recv(), if deltas_open => match received {
                Ok(delta) => {
                    if turn
                        .as_ref()
                        .is_none_or(|(turns, conversation)| turns.start(conversation))
                    {
                        on_delta(&delta, &push);
                    }
                }
                // Pulses are ephemeral: a lost chunk's LED state is
                // repaired by the next one or by the next wait's idle.
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => deltas_open = false,
            },
            received = events.recv(), if events_open => match received {
                Ok(event) => on_event(&event, &push, &backoff, turn.as_ref()),
                // A lagged receiver missed at most a status transition the
                // next event restates; the transcript still holds every event.
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => events_open = false,
            },
            received = errors.recv(), if errors_open => match received {
                Ok(failure) => {
                    on_error(&failure, &push);
                    if let Some((turns, conversation)) = &turn {
                        let _ = turns.finish(conversation);
                    }
                }
                // Reports are ephemeral like the deltas; a lagged receiver
                // missed a failure the error frame already reported.
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => errors_open = false,
            },
            else => {
                if let Some((turns, conversation)) = &turn
                    && turns.untrack(conversation)
                {
                    push.push_idle();
                }
                return;
            }
        }
    }
}

/// The activity pulse that lights the status LED: Generating for answer
/// content, Thinking for the reasoning side channel.
fn on_delta(delta: &Delta, push: &Push) {
    let activity = match delta.kind {
        DeltaKind::Reasoning => Activity::Thinking,
        // `Text`, or any other kind of the conversation's
        // `#[non_exhaustive]` `DeltaKind`: the agent is producing output.
        _ => Activity::Generating,
    };
    push.push_activity("Streaming response...", "an agent response chunk", activity);
}

/// The side effects the server wires to the conversation's events: the
/// backoff reset at a completed reply (an agent reply is useful gateway
/// work), and the idle status that releases the turn-dispatch Thinking
/// push once the main chain waits on its inbox or its run succeeds. A
/// reply alone leaves the status busy, since a message that lands as it
/// does makes the loop go on. A failed run's end pushes nothing, since
/// its failure report sets the status.
fn on_event(
    event: &SessionEvent,
    push: &Push,
    backoff: &ReconnectBackoff,
    turn: Option<&(Turns, Conversation)>,
) {
    let Ok(event) = Event::deserialize(&event.event) else {
        return;
    };
    match event {
        Event::AssistantReply { .. } => {
            backoff.record_useful_work();
        }
        Event::InboxMessage { provenance, .. }
            if provenance.task == TaskId::from(ChainId::root()) =>
        {
            if let Some((turns, conversation)) = turn {
                let _ = turns.start(conversation);
            }
        }
        Event::InboxWaiting { provenance, .. } | Event::RunSucceeded { provenance, .. }
            if provenance.task == TaskId::from(ChainId::root()) =>
        {
            let idle = match turn {
                Some((turns, conversation)) => turns.finish(conversation),
                None => true,
            };
            if idle {
                push.push_idle();
            }
        }
        _ => {}
    }
}

/// The operator-facing failure status for one of the conversation's
/// failure reports. The conversation reports the kind - a failed model
/// turn or tool call the program survived, a run that ended in error, or
/// a run a close cut short - and the server labels it; the report's
/// message passes through as the description, the same text the socket's
/// error frame reports. Each kind is terminal for its turn, so this status
/// releases the turn-dispatch Thinking push at once. A run that failed or
/// was cut short waits on its inbox no more, so for it this status is the
/// one frame that does; without it the status bar's sustained amber LED
/// never returns to idle.
fn on_error(failure: &SessionFailure, push: &Push) {
    // The match is exhaustive on purpose: a new kind fails this build until
    // it is labelled here.
    let label = match failure.kind {
        FailureKind::ModelTurnFailed => "Model turn failed",
        FailureKind::ToolCallFailed => "Tool call failed",
        FailureKind::RunFailed | FailureKind::Canceled | FailureKind::Unrecorded => {
            RUN_FAILED_LABEL
        }
    };
    push.push_failure(label, &failure.message, Activity::General);
}

const STOP_WAIT: Duration = Duration::from_secs(5);

/// Locks `mutex`. Every mutation behind these locks is one insert, remove,
/// or count step, so a poisoned lock still holds a usable map.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
/// `registry` holds the Gateway that each tool call of a library Plugin
/// is lent ([`resources`]). `mcp` is the `[agents] mcp` setting: the mcp
/// Pack is installed over the servers of the file it names. `plugins` is
/// the `[agents] plugins` setting: the directory whose library Plugins
/// are loaded.
fn server_packs(registry: &Registry, mcp: Option<&Path>, plugins: Option<&Path>) -> PluginPacks {
    let (packs, reports) = with_plugins(&resources(registry), read_mcp_servers(mcp), plugins);
    PluginPacks {
        _reports: reports,
        ..packs
    }
}

/// The `mcpServers` object of the `mcp.json`-format file at `setting`,
/// with every other top-level key ignored. No setting or a missing file
/// gives an empty object, and so does a file that cannot be read or is
/// not an `mcpServers` object, with a warning that names the file and the
/// rule and holds no entry value. The object is handed on as it stands:
/// the mcp Pack refuses a malformed entry on its own, and the other
/// servers still connect.
fn read_mcp_servers(setting: Option<&Path>) -> Value {
    let none = || Value::Object(Map::new());
    let Some(path) = setting else {
        return none();
    };
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return none(),
        Err(error) => {
            tracing::warn!(
                path = %path.display(),
                %error,
                "the MCP file could not be read; no MCP servers are configured"
            );
            return none();
        }
    };
    let document = match serde_json::from_str::<Value>(&text) {
        Ok(document) => document,
        Err(error) => {
            tracing::warn!(
                path = %path.display(),
                %error,
                "the MCP file is not valid JSON; no MCP servers are configured"
            );
            return none();
        }
    };
    let Value::Object(mut top) = document else {
        tracing::warn!(
            path = %path.display(),
            "the MCP file must be a JSON object; no MCP servers are configured"
        );
        return none();
    };
    match top.remove("mcpServers") {
        None => none(),
        Some(servers @ Value::Object(_)) => servers,
        Some(_) => {
            tracing::warn!(
                path = %path.display(),
                "the MCP file's `mcpServers` must be a JSON object; no MCP servers are configured"
            );
            none()
        }
    }
}

/// The linked mcp Plugin installs first, over the `servers` object, with
/// the handle of the runtime this is called on. Then every library Plugin
/// in the directory `plugins` loads, when the server is given one, and
/// every tool call of its Packs is lent `resources`.
fn with_plugins(
    resources: &HostResources,
    servers: Value,
    plugins: Option<&Path>,
) -> (PluginPacks, Vec<PluginReport>) {
    let mut registry = PackRegistry::new();
    if let Ok(runtime) = Handle::try_current()
        && let Err(error) = plugin_mcp::install(&mut registry, servers, runtime)
    {
        tracing::warn!(%error, "Plugin failed");
    }
    let mut reports = Vec::new();
    // A directory that is known to be missing is a state: a build that has
    // not placed its Plugins has none.
    if let Some(directory) = plugins.filter(|directory| directory.try_exists().unwrap_or(true)) {
        let report = insert_plugin_dir(&mut registry, directory, resources);
        log_report(&report);
        reports.push(report);
    }
    let packs = PluginPacks {
        entries: registry
            .into_entries()
            .map(|(info, _, factory)| (info, factory))
            .collect(),
        _reports: Vec::new(),
    };
    for pack in SHIPPED_PACKS {
        if !packs.holds(pack) {
            tracing::warn!(
                directory = ?plugins,
                pack,
                "no library Plugin inserted a Pack that Workshop ships; an agent that requires it is refused"
            );
        }
    }
    (packs, reports)
}

/// Logs each Plugin `report` lists as loaded, and each failure in it as a
/// warning naming the library's path.
fn log_report(report: &PluginReport) {
    for plugin in report.plugins() {
        tracing::info!(
            name = plugin.name(),
            version = plugin.version(),
            source = ?plugin.source(),
            "Plugin loaded"
        );
    }
    for error in report.failures() {
        let path = error.facts.get(&ErrorFact::Path).and_then(Value::as_str);
        tracing::warn!(path, %error, "Plugin failed");
    }
}

/// One loaded Pack: its info, and its factory or the reason it is
/// unavailable.
type PackEntry = (PackInfo, Result<Arc<dyn PackFactory>, Error>);

/// The Packs the server loads once at startup. Each run's Host is built
/// over a copy of these entries, so no library opens twice and each MCP
/// server keeps its one connection.
struct PluginPacks {
    entries: Vec<PackEntry>,
    _reports: Vec<PluginReport>,
}

impl PluginPacks {
    /// A new registry holding a copy of every entry: the same factory
    /// behind its `Arc`, or the same reason of an unavailable Pack.
    fn registry(&self) -> Result<PackRegistry, Error> {
        let mut registry = PackRegistry::new();
        for (info, factory) in &self.entries {
            match factory {
                Ok(factory) => {
                    let factory = Arc::clone(factory);
                    registry.insert(*info, move |id: &PackId| factory.new_pack(id))?;
                }
                Err(reason) => registry.insert_unavailable(*info, reason.clone())?,
            }
        }
        Ok(registry)
    }

    /// Whether a loaded Pack has the full name `pack`.
    fn holds(&self, pack: &str) -> bool {
        self.entries.iter().any(|(info, _)| info.fqn == pack)
    }
}

/// The Packs that only a library Plugin Workshop ships inserts: the file
/// tools, from the std Plugin, the shell, from the bashkit Plugin, the web
/// tools, from the web Plugin, and the `urls` native prelude, from the urls
/// Plugin.
const SHIPPED_PACKS: [&str; 4] = ["runvil/std", "runvil/bash", "runvil/web", "runvil/urls"];

/// What the library Plugins in one directory do when they are loaded.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PluginListing {
    /// Each Plugin that loads, as its name, a space, and its version, in
    /// the order the directory loads them.
    pub loaded: Vec<String>,
    /// Each library that does not load, as its path and the reason.
    pub failed: Vec<String>,
}

/// Loads every library Plugin in `directory`, lists what each did, and
/// unloads them all again.
///
/// The desktop app prints the listing for `runvil-workshop --plugins`.
/// Workshop keeps no log, so this is how a person, or an installer test,
/// sees which Plugins an installation loads.
///
/// # Errors
/// Returns the I/O error when `directory` cannot be read, as when it does
/// not exist.
pub fn list_plugin_dir(directory: &Path) -> io::Result<PluginListing> {
    let _ = fs::read_dir(directory)?;
    let mut packs = PackRegistry::new();
    // A listing only loads and unloads the Plugins, so it offers them
    // empty resources.
    let report = insert_plugin_dir(&mut packs, directory, &HostResources::new());
    if let Some(failure) = report.failures().iter().find(|failure| {
        failure
            .facts
            .get(&ErrorFact::Reason)
            .and_then(Value::as_str)
            == Some("directory")
    }) {
        return Err(io::Error::other(failure.to_string()));
    }
    let loaded = report
        .plugins()
        .iter()
        .map(|plugin| format!("{} {}", plugin.name(), plugin.version()))
        .collect();
    let failed = report
        .failures()
        .iter()
        .map(|failure| {
            let path = failure
                .facts
                .get(&ErrorFact::Path)
                .and_then(Value::as_str)
                .unwrap_or_default();
            format!("{path}: {failure}")
        })
        .collect();
    Ok(PluginListing { loaded, failed })
}

/// What the server offers every library Plugin it loads: the Gateway that
/// `registry` holds. The Harness asks for it as each tool call of such a
/// Plugin starts, so a replaced Gateway serves the next call, and a call
/// that starts while the heartbeat reports the Gateway down is lent
/// resources that leave it out. The web Pack sends a search to the
/// Gateway its call is lent.
fn resources(registry: &Registry) -> HostResources {
    let mut resources = HostResources::new();
    let registry = registry.clone();
    // The first offer on empty resources, so the Gateway's name is free
    // and the call cannot be refused.
    let _ = provide_gateway_resources(&mut resources, move || reachable_gateway(&registry));
    resources
}

/// The Gateway `registry` holds now, when the heartbeat says it is
/// reachable: its API root and its bearer key. `None` when no gateway
/// handles are registered, when the heartbeat reports the Gateway down,
/// and when the current generation's URL or key cannot build.
fn reachable_gateway(registry: &Registry) -> Option<(GatewayEndpoint, SecretString)> {
    let handles = registry.state::<GatewayHandles>()?;
    if !handles.health().is_reachable() {
        return None;
    }
    let gateway = UsableGateway::read(&handles)?;
    Some((gateway.endpoint, gateway.key))
}

/// The Host finder over the agents folder at `agents_path`: the source
/// `load_agent` reads for each name, or its refusal mapped to
/// [`ErrorCode::NotFound`] for unknown agents and [`ErrorCode::Io`] for
/// unreadable sources. It comes inside an `Arc`, as a Host's builder
/// takes its finder.
fn agent_finder(agents_path: PathBuf) -> Arc<dyn PromptFinder> {
    Arc::new(move |name: &str| {
        load_agent(&agents_path, name)
            .map(|(_file, source)| source)
            .map_err(|refusal| {
                let code = match refusal {
                    LaunchError::UnknownAgent { .. } => ErrorCode::NotFound,
                    _ => ErrorCode::Io,
                };
                Error::new(code, refusal.to_string(), code.prose())
            })
    })
}

/// The server's launcher of agent conversations: discovery, launch,
/// lookup, and close, plus the server-side work a launch wires up - the
/// run's setup and the status reporter.
///
/// The composition root supplies a registry, reconnect backoff and
/// Plugins. Each run looks up the other subsystems through the registry.
#[derive(Clone)]
pub struct AgentSessions {
    inner: Arc<Inner>,
}

/// The shared state behind the cloneable handle.
struct Inner {
    /// The subsystem registry: the gateway and menu handles and the push
    /// facade are read through it.
    registry: Registry,
    /// Reset on completed replies: an agent reply is useful gateway work.
    backoff: ReconnectBackoff,
    /// The folder the launchable agents are discovered in.
    agents_path: PathBuf,
    mounts: Vec<MountConfig>,
    /// The inference broker every run's setup holds.
    broker: WorkshopBroker,
    /// The Packs the server loaded once, which each run's Host is built
    /// over.
    packs: PluginPacks,
    /// Serializes attachment, the last-tab stop, discard and shutdown.
    clients: Mutex<Clients>,
    turns: Turns,
    conversations: Conversations,
}

#[derive(Default)]
struct Clients {
    sockets: HashMap<ConversationId, usize>,
    stopping: bool,
}

impl fmt::Debug for AgentSessions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AgentSessions")
            .field("conversations", &self.inner.conversations)
            .finish_non_exhaustive()
    }
}

impl AgentSessions {
    /// Builds the launcher for `config` over the subsystem registry and
    /// the server's reconnect backoff. The only file this reads is the
    /// `[agents] mcp` file, when the setting names one, and the only
    /// connections it starts are the background ones to that file's MCP
    /// servers, on the server's runtime. It opens each dynamic library in
    /// the `[agents] plugins` directory, when the setting names one, and
    /// loads its Plugin, which runs that library's code.
    #[must_use]
    pub fn new(config: &Config, registry: Registry, backoff: ReconnectBackoff) -> Self {
        let packs = server_packs(
            &registry,
            config.agents.mcp.as_deref(),
            config.agents.plugins.as_deref(),
        );
        Self {
            inner: Arc::new(Inner {
                agents_path: config.agents.path.clone(),
                mounts: config.agents.mounts.clone(),
                broker: WorkshopBroker::new(registry.clone()),
                packs,
                conversations: Conversations::new(),
                clients: Mutex::default(),
                turns: Turns::default(),
                registry,
                backoff,
            }),
        }
    }

    /// The launchable agent names: the `.md` file stems under the
    /// configured agents directory plus the built-in `chat`, sorted.
    #[must_use]
    pub fn discover(&self) -> Vec<String> {
        discover_agents(&self.inner.agents_path)
    }

    /// Launches a conversation running the discovered agent `name` and
    /// returns it with its channels, subscribed before the run starts so
    /// the launching socket sees everything the run reports, a parse
    /// failure included. Its run goes until its program returns, fails,
    /// or [`close`](Self::close) drops it; a stop drops only the round in
    /// flight.
    ///
    /// A launch with no usable gateway is refused before the agent is
    /// read, since its every model round would fail.
    ///
    /// # Errors
    /// Returns [`LaunchRefusal::GatewayUnusable`] when no gateway is
    /// registered or its URL or key cannot build, and the conversation's
    /// own [`LaunchError`] for unknown or unreadable agents. Shutdown
    /// refuses new launches.
    async fn launch(
        &self,
        name: &str,
    ) -> Result<(Conversation, Receivers, Attachment), LaunchRefusal> {
        if usable_gateway(&self.inner.registry).is_none() {
            return Err(LaunchRefusal::GatewayUnusable);
        }
        // The folder walk and the source read are filesystem work, so
        // they run on the blocking pool; a worker that cannot report is
        // the same unreadable state as an unreadable file. The run reads
        // the agent again through the Host's finder when it parses it.
        let agents_path = self.inner.agents_path.clone();
        let agent = name.to_owned();
        tokio::task::spawn_blocking(move || load_agent(&agents_path, &agent))
            .await
            .unwrap_or_else(|join| {
                Err(LaunchError::Unreadable {
                    source: io::Error::other(join),
                })
            })?;
        let (conversation, hold) = {
            let mut clients = lock(&self.inner.clients);
            if clients.stopping {
                return Err(LaunchRefusal::Stopping);
            }
            let conversation = self.inner.conversations.open(name);
            let hold = self.hold(&mut clients, &conversation);
            (conversation, hold)
        };
        let receivers = Receivers::subscribe(&conversation);
        spawn_reporter(
            &conversation,
            self.inner.registry.push(),
            self.inner.backoff.clone(),
            self.inner.turns.clone(),
        );
        let sessions = self.clone();
        let running = conversation.clone();
        tokio::spawn(async move {
            running.run_harness(sessions.harness_for(&running)).await;
        });
        Ok((conversation, receivers, hold))
    }

    fn turn_started(&self, conversation: &Conversation) -> bool {
        self.inner.turns.start(conversation)
    }

    /// Subscribe to an existing run without starting another Harness.
    fn reconnect(&self, id: &str) -> Option<(Conversation, Receivers, Attachment)> {
        let mut clients = lock(&self.inner.clients);
        let conversation = self.get(id)?;
        if clients.stopping || conversation.state() != SessionState::Alive {
            return None;
        }
        let hold = self.hold(&mut clients, &conversation);
        let receivers = Receivers::subscribe(&conversation);
        Some((conversation, receivers, hold))
    }

    async fn discard(
        &self,
        id: &str,
        attached: Option<&Conversation>,
    ) -> Result<(), (DiscardRefusal, bool)> {
        let conversation = {
            let clients = lock(&self.inner.clients);
            let conversation = self.get(id).ok_or((DiscardRefusal::Unknown, false))?;
            let own = attached == Some(&conversation);
            if clients
                .sockets
                .get(conversation.id())
                .copied()
                .unwrap_or_default()
                > usize::from(own)
            {
                return Err((DiscardRefusal::Open, false));
            }
            // Mark closing under the same lock that grants attachments.
            conversation.close();
            conversation
        };
        tokio::time::timeout(STOP_WAIT, conversation.ended())
            .await
            .map_err(|_| (DiscardRefusal::Running, true))
    }

    async fn shutdown(&self) {
        lock(&self.inner.clients).stopping = true;
        self.inner.conversations.close_all().await;
    }

    fn subscribe_lists(&self) -> watch::Receiver<()> {
        self.inner.conversations.subscribe_lists()
    }

    fn resumable(&self) -> Vec<ResumableConversation> {
        self.inner
            .conversations
            .list()
            .into_iter()
            .map(|(conversation, title)| {
                ResumableConversation::new(
                    conversation.id().to_string(),
                    conversation.agent().to_owned(),
                    title,
                )
            })
            .collect()
    }

    /// Read the menu selection after the catalog is ready so a pick
    /// during startup applies to this run. Parsing can load prompt files.
    async fn harness_for(&self, conversation: &Conversation) -> Result<Harness, String> {
        self.inner.broker.chat_model_ready().await;
        let mut setup = RunSetup::new(
            conversation.recorder(MemoryRecorder::new()),
            self.inner.broker.clone(),
            TokioTimer,
        )
        .has_user(true)
        .streaming(live_pieces(conversation.clone()));
        if let Some(name) = selected_model(&self.inner.registry) {
            setup = setup
                .selected_model(ModelId::gateway(&name).map_err(|error| error.located_message())?);
        }
        let packs = self
            .inner
            .packs
            .registry()
            .map_err(|error| error.located_message())?;
        let prompts = agent_finder(self.inner.agents_path.clone());
        let mounts = self.inner.mounts.clone();
        let agent = conversation.agent().to_owned();
        tokio::task::spawn_blocking(move || {
            let host = Host::builder(prompts)
                .with_rust_plugin(move |registry| {
                    *registry = packs;
                    Ok(())
                })
                .build();
            let prompt = host
                .parse(&agent)
                .map_err(|error| error.located_message())?;
            Ok(Harness::new(host, prompt, setup.vfs(run_vfs(&mounts))))
        })
        .await
        .map_err(|join| format!("the agent could not be parsed: {join}"))?
    }

    fn get(&self, id: &str) -> Option<Conversation> {
        self.inner.conversations.get(&ConversationId::parse(id)?)
    }

    /// Ends a run and removes its conversation. A tab close only
    /// releases its attachment.
    #[must_use]
    pub fn close(&self, id: &str) -> bool {
        self.inner.conversations.close(&ConversationId::new(id))
    }

    fn hold(&self, clients: &mut Clients, conversation: &Conversation) -> Attachment {
        *clients
            .sockets
            .entry(conversation.id().clone())
            .or_default() += 1;
        Attachment {
            sessions: self.clone(),
            conversation: conversation.clone(),
            held: true,
        }
    }

    fn detach(&self, conversation: &Conversation, close: bool) {
        let mut clients = lock(&self.inner.clients);
        if let Some(sockets) = clients.sockets.get_mut(conversation.id()) {
            *sockets -= 1;
            if *sockets == 0 {
                clients.sockets.remove(conversation.id());
                if close {
                    conversation.stop_round();
                }
            }
        }
    }

    /// The Harness run id, once the conversation has started.
    #[must_use]
    pub fn run_id(&self, id: &str) -> Option<RunId> {
        self.get(id)?.run_id()
    }
}

/// The run's streaming callback: publishes each live piece of a section's
/// own round into `conversation`, under the round's id. It sends on the
/// conversation's own broadcast and returns, and it calls nothing of the
/// Harness.
fn live_pieces(conversation: Conversation) -> impl Fn(Round, HarnessDelta) + Send + Sync + 'static {
    move |round, piece| {
        let (kind, content) = match piece {
            HarnessDelta::Text(text) => (DeltaKind::Text, text),
            HarnessDelta::Reasoning(text) => (DeltaKind::Reasoning, text),
        };
        conversation.publish_delta(round.id, kind, content);
    }
}

/// A refused agent launch, relayed to the client as an error frame.
#[derive(Debug, thiserror::Error)]
enum LaunchRefusal {
    #[error("the server is shutting down")]
    Stopping,
    /// No gateway is registered, or the registered gateway's URL or key
    /// cannot build, so no agent could complete a model round.
    #[error("agent sessions need a usable gateway binding; check the gateway base URL and key")]
    GatewayUnusable,
    /// The agent was refused.
    #[error(transparent)]
    Refused(#[from] LaunchError),
}

fn mount_all(
    mut builder: VfsRefBuilder,
    seen: &mut HashSet<String>,
    mounts: &[MountConfig],
) -> VfsRefBuilder {
    for mount in mounts {
        if let Some(point) = mount.mount_point().filter(|_| mount.source.is_absolute()) {
            builder = mount_into(builder, seen, &point, &mount.source);
        } else {
            tracing::warn!(
                at = %mount.at,
                source = ?mount.source,
                "a mount's source is not an absolute path, or its path is not an absolute virtual path below the root, so runs start without it"
            );
        }
    }
    builder
}

#[cfg(test)]
fn mounted(mounts: &[MountConfig]) -> VfsRef {
    let builder = VfsRef::builder().mount("/", MemoryBackend::new());
    let mut seen = HashSet::new();
    mount_all(builder, &mut seen, mounts).build()
}

/// A socket disconnect detaches without interrupting an active round.
/// An explicit close stops the round if this was the last tab.
pub(super) struct Attachment {
    sessions: AgentSessions,
    conversation: Conversation,
    held: bool,
}

impl Attachment {
    pub(super) fn release(mut self) {
        self.held = false;
        self.sessions.detach(&self.conversation, true);
    }
}

impl Drop for Attachment {
    fn drop(&mut self) {
        if self.held {
            self.sessions.detach(&self.conversation, false);
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum DiscardRefusal {
    #[error("no conversation has this id")]
    Unknown,
    #[error("the conversation is open in a chat tab; close that tab to delete it")]
    Open,
    #[error("the conversation did not stop within 5 s; delete it again")]
    Running,
}

#[cfg(test)]
mod tests;
