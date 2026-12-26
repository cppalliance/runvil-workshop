//! One shared selection and provider pool. Only startup and explicit refresh
//! read credentials or contact providers for discovery.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::{StreamExt, stream};
use runvil_client::{Broker, BrokerConfig, BrokerPool, WebSearchResource};
use runvil_keys::{KeyStore, ResolvedSecrets, find_provider};
use runvil_types::{Error, ModelDescriptor, ModelId, ModelRole, ModelWorkload, SecretString};
use serde_json::{Value, json};
use workshop_protocol::Activity;
use workshop_registry::{BackgroundTaskAdapter, Push, Registration, Registry, ShutdownHandle};

const LOGIN: &str = "Configure a provider with `runvil login`, then choose Refresh models.";
const DISCOVERY: &str = "Could not list chat models. Check the connection and `runvil login`, then choose Refresh models.";

type Settings = (ResolvedSecrets, Option<WebSearchResource>);
type Current = Result<Catalog, &'static str>;

pub(crate) struct Direct {
    load: Arc<dyn Fn() -> Result<Settings, Error> + Send + Sync>,
    pool: BrokerPool,
    refresh: tokio::sync::Mutex<()>,
    current: Mutex<Option<Current>>,
    push: Option<Push>,
}

struct Catalog {
    models: BTreeMap<String, ModelDescriptor>,
    default: String,
    roles: BrokerConfig,
    active: Option<Arc<Broker>>,
    search: Option<WebSearchResource>,
}

impl Direct {
    pub(crate) fn new() -> Self {
        Self::with_loader(|| {
            // Test servers also start background tasks. They must never consult
            // the operator's environment, credential manager or vault.
            if cfg!(any(test, feature = "test-fixtures")) {
                return Ok((ResolvedSecrets::default(), None));
            }
            let store = KeyStore::open_default();
            let mut settings = store.resolve_for_run(true)?;
            let search = brave(&store, settings.brave_key.take());
            Ok((settings, search))
        })
    }

    fn with_loader(load: impl Fn() -> Result<Settings, Error> + Send + Sync + 'static) -> Self {
        Self {
            load: Arc::new(load),
            pool: BrokerPool::default(),
            refresh: tokio::sync::Mutex::new(()),
            current: Mutex::new(None),
            push: None,
        }
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub(crate) fn fixture(base_url: &str, key: &str) -> Result<Self, String> {
        if !runvil_client::BaseUrl::new(base_url).is_ok_and(|url| url.is_loopback()) {
            return Err("Direct fixture requires a loopback API root.".into());
        }
        let store = KeyStore::in_memory();
        store
            .set_base_url("openai", Some(base_url))
            .map_err(|_| "Invalid fixture URL.")?;
        if !key.is_empty() {
            store
                .set("openai", key)
                .map_err(|_| "Invalid fixture key.")?;
        }
        Ok(Self::with_loader(move || {
            Ok((store.resolve_for_run_with_env(true, |_| None)?, None))
        }))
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
    /// another refresh. Already issued brokers keep their immutable routes.
    pub(crate) async fn refresh(&self) -> Result<Vec<ModelDescriptor>, String> {
        let _gate = self.refresh.lock().await;
        let load = self.load.clone();
        let next = match tokio::task::spawn_blocking(move || load()).await {
            Ok(Ok((settings, search))) => discover(&self.pool, settings, search).await,
            _ => Err(
                "Could not read Runvil credentials. Check `runvil login`, then choose Refresh models.",
            ),
        };
        let result = next
            .as_ref()
            .map(|catalog| {
                let mut models: Vec<_> = catalog.models.iter().collect();
                models.sort_by_key(|(key, _)| *key != &catalog.default);
                models
                    .into_iter()
                    .map(|(_, info)| info.clone())
                    .collect::<Vec<_>>()
            })
            .map_err(|e| (*e).to_owned());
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

    /// The menu pick overrides the saved default for both model and role selection.
    pub(crate) fn selected(&self, slug: &str) -> Result<(Arc<Broker>, ModelDescriptor), String> {
        let mut current = self.current();
        let catalog = current
            .as_mut()
            .ok_or(LOGIN)?
            .as_mut()
            .map_err(|e| (*e).to_owned())?;
        let info = catalog.models.get(slug).ok_or(
            "The selected model is unavailable. Choose Refresh models and select a chat model.",
        )?;
        let config = catalog
            .roles
            .clone()
            .with_model(slug)
            .with_role(ModelRole::Default, slug)
            .with_model_info(info.clone());
        let broker = self
            .pool
            .prepare(config, catalog.active.as_ref())
            .map_err(|_| "Check the selected model and role settings in `runvil login`.")?;
        catalog.active = Some(broker.clone());
        Ok((broker, info.clone()))
    }

    pub(crate) fn default_slug(&self) -> Option<String> {
        Some(self.current().as_ref()?.as_ref().ok()?.default.clone())
    }

    /// Replayed on reconnect even if another status replaced the startup error.
    pub(crate) fn failure(&self) -> Option<&'static str> {
        self.current().as_ref()?.as_ref().err().copied()
    }

    /// Only for trusted Plugin resources. The serialized value contains the key.
    pub(crate) fn web_search(&self) -> Option<WebSearchResource> {
        self.current().as_ref()?.as_ref().ok()?.search.clone()
    }
}

fn brave(store: &KeyStore, saved: Option<String>) -> Option<WebSearchResource> {
    let entry = find_provider("brave").ok()?;
    // resolve_for_run supplies the stored fallback only.
    let key = std::env::var(&entry.key_env)
        .ok()
        .filter(|key| !key.is_empty())
        .or(saved)?;
    WebSearchResource::brave(SecretString::new(key).ok()?)
        .with_base_url(&store.effective_base_url(entry).ok()?)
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

async fn discover(
    pool: &BrokerPool,
    mut settings: ResolvedSecrets,
    search: Option<WebSearchResource>,
) -> Current {
    // resolve_for_run lists unconfigured providers too. A stock loopback
    // address alone is not permission to probe the local service.
    settings.endpoints.retain(|ep| {
        ep.key().is_some()
            || (ep.base_url().is_loopback()
                && (ep.base_url() != &ep.provider().base_url || find_provider(ep.id()).is_err()))
    });
    if settings.endpoints.is_empty() {
        return Err(LOGIN);
    }

    let mut roles = BrokerConfig::new(settings.endpoints.clone());
    // One OpenAI listing supplies both the Chat and Responses profiles.
    let listings = stream::iter(
        settings
            .endpoints
            .into_iter()
            .filter(|ep| ep.id() != "openai-responses"),
    )
    .map(|ep| {
        let pool = pool.clone();
        async move {
            let client = pool.client(ep).ok()?;
            tokio::time::timeout(Duration::from_secs(10), client.fetch_route_models())
                .await
                .ok()?
                .ok()
        }
    })
    .buffer_unordered(8)
    .collect::<Vec<_>>()
    .await;
    let models: BTreeMap<_, _> = listings
        .into_iter()
        .flatten()
        .flatten()
        .filter(|info| info.kind() == Some(ModelWorkload::Chat))
        .map(|info| (slug(info.id()), info))
        .collect();
    // Compare endpoint and upstream separately: "openai" should precede
    // "openai-responses" even though '-' sorts before the slug separator.
    let mut default = slug(
        models
            .values()
            .map(ModelDescriptor::id)
            .min()
            .ok_or(DISCOVERY)?,
    );
    for role in ModelRole::ALL {
        let Some(selector) = settings.role_models.get(role.as_str()) else {
            continue;
        };
        let Ok((_, id)) = roles.resolve_model(selector) else {
            continue;
        };
        let Some(info) = models.get(&slug(&id)) else {
            continue;
        };
        if role == ModelRole::Default {
            default = slug(&id);
        } else {
            roles = roles
                .with_role(role, selector)
                .with_model_info(info.clone());
        }
    }
    Ok(Catalog {
        models,
        default,
        roles,
        active: None,
        search,
    })
}

#[cfg(test)]
mod tests;
