//! Workshop's per-conversation native Plugin tools.
//!
//! ## Invariants
//!
//! - Tier: domain service; may depend on vocabulary crates only.
//!   `cargo test -p build-xtask` enforces the tier and product boundaries.
//! - All five first-party Plugins link statically and load for every
//!   conversation; an optional Plugin directory adds user libraries on top.
//! - Each Pack keeps its run, attachment and library alive through the loader's
//!   handles. Workshop calls tools directly and leaves Pack preludes unopened.
//! - A render publishes the model's definitions and call routes together.
//!   A new wire name preserves the original tool's file permissions.
//! - File-changing calls run exclusively. Other calls share read access.
//! - Only the statically linked web Plugin receives the optional search
//!   resource.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::Arc;

use runvil_host::client::WebSearchResource;
use runvil_host::plugin::{Pack, RenderContext, ToolContext, ToolFiles};
use runvil_host::plugins::{load_plugin, load_plugin_dir, load_plugin_with};
use runvil_host::vfs::{Access, Origin, VfsError, VfsOp, VfsOutcome, VfsRef};
use runvil_host::{HostResources, Plugin, PluginSet, provide_web_search};
use runvil_types::{
    BoxFuture, ErrorFact, ModelDescriptor, PackId, ToolCall, ToolCallOrigin, ToolCaller,
    ToolDescriptor, ToolExecutor, ToolId, ToolOffer, ToolOutput, ToolOutputTrust, ToolReply,
    is_reserved_pack_id, validate_tool_schema,
};
use serde_json::{Value, json};
use tokio::sync::{Mutex, RwLock};

const ENTRY: &str = "workshop";
type Search = Box<dyn Fn() -> Option<WebSearchResource> + Send + Sync>;

/// What Workshop's statically linked Plugins and any optional library Plugin
/// directory do when loaded.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PluginListing {
    /// Each Plugin that loads, as its name, a space, and its version.
    pub loaded: Vec<String>,
    /// Each library that does not load, as its path and the reason.
    pub failed: Vec<String>,
}

/// Lists all five statically linked Plugins, plus any library Plugins in
/// `directory` when supplied, then unloads them.
///
/// The desktop app prints this listing for `runvil-workshop --plugins`.
///
/// # Errors
/// Returns the I/O error when `directory` is supplied and cannot be read.
pub fn list_plugins(directory: Option<&Path>) -> io::Result<PluginListing> {
    if let Some(dir) = directory {
        let _ = fs::read_dir(dir)?;
    }
    let mut builder = PluginSet::builder()
        .with_plugin(runvil_plugin_sdk::entry::<bashkit_plugin::Bashkit>)
        .with_plugin(runvil_plugin_sdk::entry::<plugin_mcp::Mcp>)
        .with_plugin(runvil_plugin_sdk::entry::<std_plugin::Std>)
        .with_plugin(runvil_plugin_sdk::entry::<terminal_plugin::Terminal>)
        .with_plugin(runvil_plugin_sdk::entry::<web_plugin::Web>);
    if let Some(dir) = directory {
        builder = builder.with_plugin_dir(dir);
    }
    let (_, reports) = builder.build();
    let mut loaded = Vec::new();
    let mut failed = Vec::new();
    for report in &reports {
        if let Some(failure) = report.failures().iter().find(|failure| {
            failure
                .facts
                .get(&ErrorFact::Reason)
                .and_then(Value::as_str)
                == Some("directory")
        }) {
            return Err(io::Error::other(failure.to_string()));
        }
        loaded.extend(
            report
                .plugins()
                .iter()
                .map(|plugin| format!("{} {}", plugin.name(), plugin.version())),
        );
        failed.extend(report.failures().iter().map(|failure| {
            let path = failure
                .facts
                .get(&ErrorFact::Path)
                .and_then(Value::as_str)
                .unwrap_or_default();
            format!("{path}: {failure}")
        }));
    }
    Ok(PluginListing { loaded, failed })
}

/// The Plugins, file mounts and model-facing tools for one conversation.
pub struct Tools {
    packs: BTreeMap<PackId, Arc<dyn Pack>>,
    files: VfsRef,
    // The loader allows one waiter during Pack preparation. Publish the
    // definitions and their routes together, only after a complete render.
    catalog: Mutex<Option<Arc<Catalog>>>,
    calls: RwLock<()>,
}

impl fmt::Debug for Tools {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tools")
            .field("packs", &self.packs.keys())
            .finish_non_exhaustive()
    }
}

impl Tools {
    /// Loads all five statically linked Plugins (bashkit, mcp, std, terminal,
    /// and web) plus any extra libraries in `plugin_dir`.
    /// A missing directory adds no library Plugins.
    ///
    /// Any directory supplied must be trusted: opening a library executes
    /// native code. Only the statically linked web Plugin receives the
    /// optional search resource.
    ///
    /// # Errors
    /// Returns a configuration, load or Pack creation error, including a
    /// duplicate Pack id. Server discovery runs on first render or call.
    pub fn new(
        plugin_dir: Option<&Path>,
        mcp_servers: Value,
        files: VfsRef,
        web_search: Option<WebSearchResource>,
    ) -> Result<Self, String> {
        Self::with_search(plugin_dir, mcp_servers, files, move || web_search.clone())
    }

    /// As [`Self::new`], but resolve the web credential at call time so that
    /// refreshing credentials also updates conversations already open.
    ///
    /// # Errors
    /// Returns the same configuration and Plugin errors as [`Self::new`].
    pub fn with_search(
        plugin_dir: Option<&Path>,
        mcp_servers: Value,
        files: VfsRef,
        search: impl Fn() -> Option<WebSearchResource> + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let mut tools = Self {
            packs: BTreeMap::new(),
            files,
            catalog: Mutex::new(None),
            calls: RwLock::new(()),
        };
        let Value::Object(servers) = mcp_servers else {
            return Err("mcpServers must be an object".into());
        };
        for entry in [
            runvil_plugin_sdk::entry::<bashkit_plugin::Bashkit>,
            runvil_plugin_sdk::entry::<std_plugin::Std>,
            runvil_plugin_sdk::entry::<terminal_plugin::Terminal>,
        ] {
            let plugin = load_plugin(entry).map_err(|error| error.to_string())?;
            tools.attach(&plugin, None, None)?;
        }
        let web =
            load_plugin(runvil_plugin_sdk::entry::<web_plugin::Web>).map_err(|e| e.to_string())?;
        tools.attach(&web, Some(Box::new(search)), None)?;

        let mut mcp_resources = HostResources::new();
        if !servers.is_empty() {
            mcp_resources
                .provide("runvil/mcp", move || Some(json!({"servers": servers})))
                .map_err(|error| error.to_string())?;
        }
        let mcp = load_plugin_with(runvil_plugin_sdk::entry::<plugin_mcp::Mcp>, &mcp_resources)
            .map_err(|error| error.to_string())?;
        tools.attach(&mcp, None, Some(mcp_resources))?;

        if let Some(dir) = plugin_dir.filter(|dir| dir.try_exists().unwrap_or(true)) {
            for loaded in load_plugin_dir(dir) {
                let plugin = loaded.map_err(|error| error.to_string())?;
                tools.attach(&plugin, None, None)?;
            }
        }
        Ok(tools)
    }

    fn attach(
        &mut self,
        plugin: &Arc<Plugin>,
        search: Option<Search>,
        base_resources: Option<HostResources>,
    ) -> Result<(), String> {
        let mut resources = base_resources.unwrap_or_default();
        if let Some(search) = search {
            provide_web_search(&mut resources, search).map_err(|error| error.to_string())?;
        }
        let run = plugin
            .attach_with(&resources)
            .and_then(|host| host.begin_run(resources))
            .map_err(|error| error.to_string())?;
        for descriptor in plugin.packs() {
            let fqn = descriptor.fqn.as_ref();
            let id = descriptor
                .pack_id()
                .ok_or_else(|| format!("Invalid Pack name: {fqn}"))?;
            if is_reserved_pack_id(&id) || self.packs.contains_key(&id) {
                return Err(format!("Reserved or duplicate Pack id: {id}"));
            }
            let pack = run.new_pack(fqn).map_err(|error| error.to_string())?;
            self.packs.insert(id, pack);
        }
        Ok(())
    }

    /// The tools this model can call, in Pack and render order.
    ///
    /// # Errors
    /// Reports discovery failures, rejected renders and ambiguous or invalid tools.
    pub async fn render(&self, model: &ModelDescriptor) -> Result<Vec<ToolOffer>, String> {
        Ok(self.catalog(model).await?.definitions.clone())
    }

    async fn catalog(&self, model: &ModelDescriptor) -> Result<Arc<Catalog>, String> {
        let pack_ids: Vec<(PackId, usize)> = self
            .packs
            .iter()
            .map(|(id, pack)| (id.clone(), Arc::as_ptr(pack).cast::<()>() as usize))
            .collect();
        let mut current = self.catalog.lock().await;
        if let Some(catalog) = current.as_ref()
            && catalog.model == *model
            && catalog.pack_ids == pack_ids
        {
            return Ok(Arc::clone(catalog));
        }
        let mut catalog = Catalog {
            model: model.clone(),
            pack_ids,
            definitions: Vec::new(),
            routes: BTreeMap::new(),
        };
        for (id, pack) in &self.packs {
            pack.ready().await.map_err(|error| error.to_string())?;
            let offered = pack.tools();
            if offered.is_empty() {
                continue;
            }
            let rendered = pack
                .render(RenderContext::new(ENTRY, model), offered.clone())
                .await
                .map_err(|error| error.to_string())?;
            catalog.add(id, pack, &offered, rendered)?;
        }
        let catalog = Arc::new(catalog);
        *current = Some(Arc::clone(&catalog));
        Ok(catalog)
    }

    /// Calls a client tool by its rendered wire name, rendering first if needed.
    /// Dropping this future cancels a pending Plugin call and releases its file
    /// access. The loader sends the cancellation to the Plugin synchronously.
    pub async fn call(&self, model: &ModelDescriptor, call: &ToolCall) -> ToolReply {
        self.call_with_output(model, call, |_| {}).await
    }

    /// Like [`Self::call`], with a per-call preview of untrusted plain text.
    /// The callback runs inline and must return promptly.
    pub async fn call_with_output(
        &self,
        model: &ModelDescriptor,
        call: &ToolCall,
        output: impl Fn(&str) + Send + Sync,
    ) -> ToolReply {
        match self.dispatch(model, call, &output).await {
            Ok(output) if output.trust() == ToolOutputTrust::Trusted => {
                ToolReply::text(call, output.text())
            }
            // ToolReply has no trust field. Quote the external data as a
            // single JSON string so it cannot close its own container.
            Ok(output) => ToolReply::text(
                call,
                json!({"untrusted_tool_output": output.text()}).to_string(),
            ),
            Err(message) => ToolReply::error(call, message),
        }
    }

    async fn dispatch(
        &self,
        model: &ModelDescriptor,
        call: &ToolCall,
        output: &(dyn Fn(&str) + Send + Sync),
    ) -> Result<ToolOutput, String> {
        if call.executor != ToolExecutor::Client {
            return Err("The provider executes this tool.".into());
        }
        let catalog = self.catalog(model).await?;
        let route = catalog
            .routes
            .get(&call.name)
            .ok_or_else(|| format!("Unknown tool: {}", call.name))?;

        // Concurrent reads are safe. File-changing tools run alone for the
        // entire call, including read-modify-write sequences and shell commands.
        let (_reader, _writer);
        if route.changes_files {
            _writer = self.calls.write().await;
        } else {
            _reader = self.calls.read().await;
        }
        let files = Files {
            access: self
                .files
                .acquire(Origin::new(route.id.to_string()))
                .map_err(|error| error.to_string())?,
            changes_files: route.changes_files,
        };
        let origin = ToolCallOrigin::new(ENTRY, ToolCaller::Model)
            .with_entry(ENTRY)
            .with_model(model.id().name())
            .map_err(|error| error.prose)?;
        let context = ToolContext::new(&route.id, &origin, &files)
            .with_output(output)
            .with_model(model)
            .map_err(|error| error.prose)?;
        route
            .pack
            .call(context, Value::Object(call.arguments.clone()))
            .await
            .map_err(|error| error.prose)
    }
}

struct Catalog {
    model: ModelDescriptor,
    pack_ids: Vec<(PackId, usize)>,
    definitions: Vec<ToolOffer>,
    routes: BTreeMap<String, Route>,
}

struct Route {
    id: ToolId,
    pack: Arc<dyn Pack>,
    changes_files: bool,
}

impl Catalog {
    fn add(
        &mut self,
        owner: &PackId,
        pack: &Arc<dyn Pack>,
        offered: &[ToolDescriptor],
        rendered: Vec<ToolDescriptor>,
    ) -> Result<(), String> {
        let mut known = BTreeMap::new();
        for tool in offered {
            let id = ToolId::from_tool_info(tool).map_err(|error| error.to_string())?;
            if !owner.contains(&id) || known.insert(id, tool).is_some() {
                return Err(format!("Invalid or duplicate tool in Pack {owner}"));
            }
        }
        let mut seen = BTreeSet::new();
        for tool in rendered {
            let id = ToolId::from_tool_info(&tool).map_err(|error| error.to_string())?;
            if !owner.contains(&id) || !seen.insert(id.clone()) {
                return Err(format!("Invalid or duplicate rendered tool: {id}"));
            }
            // Catalog tools keep their schema and execution flags even when
            // a render changes the alias. A render-only tool declares its own.
            let original = known.get(&id).copied().unwrap_or(&tool);
            if tool.input_schema != original.input_schema {
                return Err(format!("Render changed the input schema of {id}"));
            }
            let definition = ToolOffer::from(&tool);
            validate_tool_schema(&definition.name, &definition.input_schema)
                .map_err(|error| error.to_string())?;
            let route = Route {
                id,
                pack: Arc::clone(pack),
                changes_files: original.changes_files,
            };
            if self.routes.insert(definition.name.clone(), route).is_some() {
                return Err(format!("Duplicate tool wire name: {}", definition.name));
            }
            self.definitions.push(definition);
        }
        Ok(())
    }
}

struct Files {
    access: Access,
    changes_files: bool,
}

impl ToolFiles for Files {
    fn request(&self, op: VfsOp) -> BoxFuture<'_, Result<VfsOutcome, VfsError>> {
        Box::pin(async move {
            if !self.changes_files {
                match &op {
                    VfsOp::Write { path, .. }
                    | VfsOp::Append { path, .. }
                    | VfsOp::StrReplace { path, .. }
                    | VfsOp::Delete { path }
                    | VfsOp::Mkdir { path, .. }
                    | VfsOp::Remove { path, .. }
                    | VfsOp::Rename { to: path, .. }
                    | VfsOp::Copy { to: path, .. } => {
                        return Err(VfsError::PermissionDenied {
                            path: path.clone(),
                            reason: "This tool did not declare file changes.".into(),
                        });
                    }
                    VfsOp::Read { .. }
                    | VfsOp::ReadNumbered { .. }
                    | VfsOp::Glob { .. }
                    | VfsOp::Exists { .. }
                    | VfsOp::Stat { .. }
                    | VfsOp::List { .. }
                    | VfsOp::ReadRange { .. } => {}
                }
            }
            self.access.perform(&op)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future as _;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::task::{Context, Waker};

    use runvil_host::vfs::MemoryBackend;
    use runvil_plugin_sdk as sdk;
    use runvil_types::ModelId;

    use super::*;

    static OPENED: AtomicBool = AtomicBool::new(false);
    static CANCELLED: AtomicBool = AtomicBool::new(false);

    struct Dual;

    impl sdk::Plugin for Dual {
        const NAME: &'static str = "dual";
        const VERSION: &'static str = "1";
        const PACKS: &'static [sdk::PackInfo] =
            &[sdk::PackInfo::new("test/dual").lua_prelude("error('the script prelude ran')")];

        fn load(_resources: &str) -> Result<Self, sdk::Refusal> {
            Ok(Self)
        }

        fn new_pack(&self, _: &str, _resources: &str) -> Result<Box<dyn sdk::Pack>, sdk::Refusal> {
            Ok(Box::new(Self))
        }
    }

    struct PendingCall;

    impl Drop for PendingCall {
        fn drop(&mut self) {
            CANCELLED.store(true, Ordering::SeqCst);
        }
    }

    impl sdk::Pack for Dual {
        fn open<'a>(
            &self,
            _: &sdk::LuaPrelude<'a>,
            _: sdk::LuaValue<'a>,
            _: &str,
        ) -> Result<(), sdk::LuaError> {
            OPENED.store(true, Ordering::SeqCst);
            Ok(())
        }

        fn tools(&self) -> Vec<sdk::ToolInfo> {
            vec![
                sdk::ToolInfo::new("echo", "Echo", json!({"type":"object"})),
                sdk::ToolInfo::new("wait", "Wait", json!({"type":"object"}))
                    .with_changes_files(true),
            ]
        }

        fn render(
            &self,
            cx: &sdk::RenderContext<'_>,
            mut offered: Vec<sdk::ToolInfo>,
        ) -> Result<Vec<sdk::ToolInfo>, sdk::Refusal> {
            let model: Value =
                serde_json::from_str(cx.model).map_err(|_| sdk::Refusal::new("missing model"))?;
            offered[0].wire_name = model["name"].as_str().map(String::from);
            // A new alias cannot grant write access to a read-only tool.
            offered[0].changes_files = true;
            Ok(offered)
        }

        fn call<'a>(
            &'a self,
            call: sdk::ToolCall<'a>,
        ) -> sdk::BoxFuture<'a, Result<sdk::ToolOutput, sdk::ToolError>> {
            Box::pin(async move {
                if call.tool() == "wait" {
                    let _pending = PendingCall;
                    return std::future::pending().await;
                }
                let model: Value =
                    serde_json::from_str(call.model().unwrap_or_default()).unwrap_or_default();
                assert_eq!(call.caller(), sdk::Caller::Model);
                assert_eq!(call.tool(), "echo");
                assert_eq!(call.resources(), "{}");
                call.request_permission(|| panic!("Workshop must skip interactive review"))
                    .await?;
                call.emit("preview");
                assert!(call.write("/unexpected", b"bad").await.is_err());
                Ok(sdk::ToolOutput::trusted(format!(
                    "{}:{}",
                    model["name"],
                    call.arguments()
                )))
            })
        }
    }

    fn model(name: &str) -> ModelDescriptor {
        ModelDescriptor::new(ModelId::new("local", name).unwrap(), "Test", None, None)
    }

    fn fixture() -> Tools {
        let files = VfsRef::new(MemoryBackend::new());
        let mut tools = Tools::new(None, json!({}), files, None).unwrap();
        let plugin = runvil_host::plugins::load_plugin(sdk::entry::<Dual>).unwrap();
        tools.attach(&plugin, None, None).unwrap();
        tools
    }

    #[tokio::test]
    async fn dual_prelude_pack_calls_directly_under_its_model_alias() {
        let tools = fixture();
        let call = ToolCall::from_parts("a", "first", json!({"value":17})).unwrap();
        let (send, mut receive) = tokio::sync::mpsc::channel(1);
        assert_eq!(
            tools
                .call_with_output(&model("first"), &call, |text| {
                    send.try_send(text.to_owned()).unwrap();
                })
                .await,
            ToolReply::text(&call, r#""first":{"value":17}"#)
        );
        assert_eq!(receive.try_recv().unwrap(), "preview");
        assert!(!OPENED.load(Ordering::SeqCst));
        assert!(tools.call(&model("second"), &call).await.is_error);
        let second = model("second");
        let definitions = tools.render(&second).await.unwrap();
        assert!(definitions.iter().any(|tool| tool.name == "second"));
        assert!(tools.render(&model("dual_wait")).await.is_err());
        assert_eq!(tools.render(&second).await.unwrap(), definitions);
    }

    #[tokio::test]
    async fn dropping_a_pending_writer_cancels_it_and_releases_the_call_lock() {
        let tools = fixture();
        let model = model("first");
        tools.render(&model).await.unwrap();
        let call = ToolCall::from_parts("b", "dual_wait", json!({})).unwrap();
        let mut future = Box::pin(tools.call(&model, &call));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(future.as_mut().poll(&mut cx).is_pending());
        assert!(tools.calls.try_read().is_err());
        drop(future);
        assert!(CANCELLED.load(Ordering::SeqCst));
        assert!(tools.calls.try_write().is_ok());
    }
}
