//! One shared gateway broker and model catalog. Only startup and explicit
//! refresh contact the local Runvil daemon (`runvil serve`) for discovery.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use runvil_context::InferenceBroker as _;
use runvil_host::client::{GatewayBroker, GatewayConfig, WebSearchResource};
use runvil_host::daemon::{DaemonConfig, DaemonError, ensure_running};
use runvil_host::keys::KeyStore;
use runvil_types::{ModelDescriptor, ModelId, ModelRole, ModelWorkload, SecretString};
use serde_json::{Value, json};
use workshop_protocol::Activity;
use workshop_registry::{BackgroundTaskAdapter, Push, Registration, Registry, ShutdownHandle};

const LOGIN: &str = "Configure a provider with `runvil login`, then choose Refresh models.";
const DISCOVERY: &str = "Could not list chat models. Check the connection and `runvil login`, then choose Refresh models.";
const DAEMON_LAUNCH: &str = "Could not start the Runvil daemon (`runvil serve`). Install `runvil` on PATH or set `RUNVIL_BIN`, then choose Refresh models.";
const DAEMON_UNREACHABLE: &str = "Could not reach the Runvil daemon (`runvil serve`). Check `runvil service status`, then choose Refresh models.";
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(20);

type ConnectFuture = Pin<Box<dyn Future<Output = Result<GatewayConfig, ConnectError>> + Send>>;
type Connector = Arc<dyn Fn() -> ConnectFuture + Send + Sync>;
type SearchLoader = Arc<dyn Fn() -> Option<WebSearchResource> + Send + Sync>;
type Current = Result<Catalog, String>;

enum ConnectError {
    Unconfigured,
    Daemon(DaemonError),
    Config,
}

pub(crate) struct Direct {
    connect: Connector,
    load_search: SearchLoader,
    refresh: tokio::sync::Mutex<()>,
    current: Mutex<Option<Current>>,
    push: Option<Push>,
}

struct Catalog {
    models: BTreeMap<String, ModelDescriptor>,
    default: String,
    broker: Arc<GatewayBroker>,
    search: Option<WebSearchResource>,
}

impl Direct {
    pub(crate) fn new() -> Self {
        // Test servers also start background tasks. They must never contact
        // the operator's live daemon, environment, credential manager or vault.
        if cfg!(any(test, feature = "test-fixtures")) {
            return Self::with_hooks(
                || Box::pin(async { Err(ConnectError::Unconfigured) }),
                || None,
            );
        }
        Self::with_hooks(
            || Box::pin(connect_daemon(DaemonConfig::default())),
            load_brave_search,
        )
    }

    fn with_hooks(
        connect: impl Fn() -> ConnectFuture + Send + Sync + 'static,
        load_search: impl Fn() -> Option<WebSearchResource> + Send + Sync + 'static,
    ) -> Self {
        Self {
            connect: Arc::new(connect),
            load_search: Arc::new(load_search),
            refresh: tokio::sync::Mutex::new(()),
            current: Mutex::new(None),
            push: None,
        }
    }

    #[cfg(test)]
    fn from_daemon_config(
        config: DaemonConfig,
        load_search: impl Fn() -> Option<WebSearchResource> + Send + Sync + 'static,
    ) -> Self {
        Self::with_hooks(
            move || Box::pin(connect_daemon(config.clone())),
            load_search,
        )
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub(crate) fn fixture(base_url: &str, token: &str) -> Result<Self, String> {
        if !runvil_host::client::BaseUrl::new(base_url).is_ok_and(|url| url.is_loopback()) {
            return Err("Gateway fixture requires a loopback API root.".into());
        }
        let mut config =
            GatewayConfig::from_url(base_url).map_err(|_| "Invalid fixture URL.".to_owned())?;
        if !token.is_empty() {
            let secret =
                SecretString::new(token).map_err(|_| "Invalid fixture token.".to_owned())?;
            config = config.with_token(secret);
        }
        Ok(Self::with_hooks(
            move || {
                let config = config.clone();
                Box::pin(async move { Ok(config) })
            },
            || None,
        ))
    }

    pub(crate) fn register(mut self, registry: &Registry) -> [Registration; 2] {
        self.push = Some(registry.push());
        let direct = Arc::new(self);
        let state = registry.register_state(direct.clone());
        let boot = registry.register_task(Arc::new(BackgroundTaskAdapter::new(move || {
            let direct = direct.clone();
            let task = tokio::spawn(async move {
                let _ = direct.refresh().await;
            });
            ShutdownHandle::new(move || async move {
                task.abort();
                let _ = task.await;
            })
        })));
        [state, boot]
    }

    fn current(&self) -> MutexGuard<'_, Option<Current>> {
        self.current.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Serialize through publication, so a late discovery cannot overwrite
    /// another refresh. Already issued brokers keep their immutable clients.
    pub(crate) async fn refresh(&self) -> Result<Vec<ModelDescriptor>, String> {
        let _gate = self.refresh.lock().await;
        let load_search = Arc::clone(&self.load_search);
        let search_task = tokio::task::spawn_blocking(move || load_search());
        let connected = (self.connect)().await;
        let search = search_task.await.ok().flatten();
        let next = match connected {
            Ok(config) => discover(config, search).await,
            Err(error) => Err(connect_error_message(&error).to_owned()),
        };
        let result = next
            .as_ref()
            .map(|catalog| {
                let mut models: Vec<_> = catalog.models.iter().collect();
                models.sort_by(|(left_key, left), (right_key, right)| {
                    (*left_key != &catalog.default, left.id())
                        .cmp(&(*right_key != &catalog.default, right.id()))
                });
                models
                    .into_iter()
                    .map(|(_, model)| model.clone())
                    .collect::<Vec<_>>()
            })
            .map_err(Clone::clone);
        *self.current() = Some(next);
        if let Some(push) = &self.push {
            match &result {
                Ok(models) => {
                    push.push_models_catalog(models.iter().map(model_record).collect());
                    push.push_idle();
                }
                Err(message) => {
                    push.push_models_catalog(Vec::new());
                    push.push_failure("Models unavailable", message, Activity::General);
                }
            }
        }
        result
    }

    /// Returns the shared gateway broker and descriptor for the picked model.
    /// Existing selections that still appear in a refreshed catalog remain active
    /// in `MenuBus::reconcile_catalog`.
    pub(crate) fn selected(
        &self,
        slug: &str,
    ) -> Result<(Arc<GatewayBroker>, ModelDescriptor), String> {
        let current = self.current();
        let catalog = current
            .as_ref()
            .ok_or(LOGIN)?
            .as_ref()
            .map_err(Clone::clone)?;
        let model = catalog.models.get(slug).ok_or(
            "The selected model is unavailable. Choose Refresh models and select a chat model.",
        )?;
        Ok((Arc::clone(&catalog.broker), model.clone()))
    }

    pub(crate) fn default_slug(&self) -> Option<String> {
        Some(self.current().as_ref()?.as_ref().ok()?.default.clone())
    }

    /// Replayed on reconnect even if another status replaced the startup error.
    pub(crate) fn failure(&self) -> Option<String> {
        match self.current().as_ref()? {
            Ok(_) => None,
            Err(message) => Some(message.clone()),
        }
    }

    /// Only for trusted Plugin resources. The serialized value contains the key.
    pub(crate) fn web_search(&self) -> Option<WebSearchResource> {
        self.current().as_ref()?.as_ref().ok()?.search.clone()
    }
}

async fn connect_daemon(config: DaemonConfig) -> Result<GatewayConfig, ConnectError> {
    let info = ensure_running(&config)
        .await
        .map_err(ConnectError::Daemon)?;
    let token = SecretString::new(&info.token).map_err(|_| ConnectError::Config)?;
    let gateway = GatewayConfig::from_url(&info.base_url())
        .map_err(|_| ConnectError::Config)?
        .with_token(token);
    Ok(gateway)
}

fn connect_error_message(error: &ConnectError) -> &'static str {
    match error {
        ConnectError::Unconfigured => LOGIN,
        ConnectError::Daemon(DaemonError::LaunchFailed(_)) => DAEMON_LAUNCH,
        ConnectError::Daemon(_) => DAEMON_UNREACHABLE,
        ConnectError::Config => DISCOVERY,
    }
}

/// Resolves only the optional Brave web-search resource for the linked web
/// Plugin; never reads any model provider API key.
fn load_brave_search() -> Option<WebSearchResource> {
    brave_from_store(&KeyStore::open_default())
}

fn brave_from_store(store: &KeyStore) -> Option<WebSearchResource> {
    let provider = store.provider("brave").ok()?;
    let endpoint = provider.resolve().ok()?;
    let key = endpoint.key?;
    WebSearchResource::brave(key)
        .with_base_url(endpoint.base_url.url())
        .ok()
}

/// Only the first slash separates the endpoint from an upstream name like `org/model`.
pub(crate) fn slug(id: &ModelId) -> String {
    format!("{}/{}", id.server(), id.name())
}

/// Both HTTP and socket consumers see the same allow-listed fields.
pub(crate) fn model_record(info: &ModelDescriptor) -> Value {
    json!({
        "id": slug(info.id()), "object": "model", "kind": "chat",
        "description": info.description(), "provider": info.provider(),
        "context": info.context(), "max_output": info.max_output(),
    })
}

async fn discover(config: GatewayConfig, search: Option<WebSearchResource>) -> Current {
    let broker = GatewayBroker::new(config).map_err(|_| DISCOVERY.to_owned())?;
    let catalog = tokio::time::timeout(DISCOVERY_TIMEOUT, broker.refresh_catalog())
        .await
        .map_err(|_| DISCOVERY.to_owned())?
        .map_err(|_| DISCOVERY.to_owned())?;

    if catalog.models().is_empty() {
        return Err(LOGIN.to_owned());
    }

    let mut models = BTreeMap::new();
    for descriptor in catalog.models() {
        if descriptor
            .kind()
            .is_none_or(|kind| kind == ModelWorkload::Chat)
        {
            models.insert(slug(descriptor.id()), descriptor.clone());
        }
    }
    if models.is_empty() {
        return Err(DISCOVERY.to_owned());
    }

    let selection = broker.model_selection();
    let preferred = selection
        .selected_model
        .as_ref()
        .map(slug)
        .filter(|candidate| models.contains_key(candidate))
        .or_else(|| {
            selection
                .role_models
                .get(&ModelRole::Default)
                .map(slug)
                .filter(|candidate| models.contains_key(candidate))
        });

    // Compare endpoint and upstream separately: "openai" should precede
    // "openai-responses" even though '-' sorts before the slug separator.
    let default = match preferred {
        Some(chosen) => chosen,
        None => slug(
            models
                .values()
                .map(ModelDescriptor::id)
                .min()
                .ok_or_else(|| DISCOVERY.to_owned())?,
        ),
    };

    Ok(Catalog {
        models,
        default,
        broker: Arc::new(broker),
        search,
    })
}

#[cfg(test)]
mod tests;
