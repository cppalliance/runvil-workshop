use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use runvil_context::{InferenceBroker, InferenceRequest, InferenceResponse};
use runvil_host::client::{
    InferWireEvent, InferWireRequest, ModelsListResponse, ROUTE_INFER, ROUTE_MODELS,
    encode_sse_event,
};
use runvil_host::daemon::{DaemonInfo, write_daemon_file};
use runvil_types::{
    ModelCatalog, ModelDescriptor, ModelId, ModelRole, ModelSelection, ModelWorkload,
    StreamBlockPosition, StreamDelta, StreamEvent,
};
use workshop_menu::{CatalogBus, MenuBus};

use super::*;

async fn serve(app: Router) -> (String, u16) {
    let (addr, _task) = workshop_support::fixtures::serve(app).await;
    (format!("http://{addr}"), addr.port())
}

fn chat_descriptor(
    server: &str,
    name: &str,
    context: Option<u32>,
    max_output: Option<u32>,
) -> ModelDescriptor {
    ModelDescriptor::new(
        ModelId::new(server, name).unwrap(),
        format!("Model {name}"),
        context.and_then(NonZeroU32::new),
        None,
    )
    .with_kind(ModelWorkload::Chat)
    .with_provider(server)
    .with_max_output(max_output.and_then(NonZeroU32::new))
}

fn sse_response(events: &[InferWireEvent]) -> Response {
    let mut body = String::new();
    for event in events {
        body.push_str(&encode_sse_event(event).unwrap());
    }
    ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
}

fn write_mock_daemon(dir: &std::path::Path, port: u16, token: &str) -> u32 {
    let pid = std::process::id();
    let info = DaemonInfo {
        port,
        pid,
        token: token.to_owned(),
        version: "99.0.0".to_owned(),
        build_id: "fixture-build".to_owned(),
        started_at: "2026-12-31T00:00:00Z".to_owned(),
    };
    write_daemon_file(dir, &info).unwrap();
    pid
}

fn health_json(pid: u32) -> Json<Value> {
    Json(json!({
        "status": "ok",
        "version": "99.0.0",
        "build_id": "fixture-build",
        "pid": pid,
        "active_jobs": 0,
        "uptime_secs": 1,
    }))
}

#[tokio::test]
async fn boot_and_refresh_use_ensure_running_and_gateway_broker_with_bearer_auth() {
    let token = "mock-daemon-token";
    let count = Arc::new(AtomicUsize::new(0));
    let requests = Arc::clone(&count);
    let pid = std::process::id();

    let (_, port) = serve(
        Router::new()
            .route("/health", get(move || async move { health_json(pid) }))
            .route(
                ROUTE_MODELS,
                get(move |headers: HeaderMap| async move {
                    assert_eq!(headers[header::AUTHORIZATION], format!("Bearer {token}"));
                    requests.fetch_add(1, Ordering::Relaxed);
                    let default_id = ModelId::new("openai", "team/default").unwrap();
                    let fast_id = ModelId::new("openai-responses", "fast").unwrap();
                    let catalog = ModelCatalog::new([
                        chat_descriptor("openai", "team/default", None, None),
                        chat_descriptor("openai", "team/pick", Some(32_768), None),
                        chat_descriptor("openai-responses", "fast", None, Some(512)),
                        ModelDescriptor::new(
                            ModelId::new("openai", "embed").unwrap(),
                            "Embedding",
                            None,
                            None,
                        )
                        .with_kind(ModelWorkload::Embedding)
                        .with_provider("openai"),
                    ])
                    .unwrap();
                    let selection = ModelSelection {
                        selected_model: None,
                        role_models: BTreeMap::from([
                            (ModelRole::Default, default_id),
                            (ModelRole::Fast, fast_id),
                        ]),
                    };
                    Json(ModelsListResponse::from_catalog(&catalog).with_selection(selection))
                }),
            )
            .route(
                ROUTE_INFER,
                post(
                    move |headers: HeaderMap, Json(wire): Json<InferWireRequest>| async move {
                        assert_eq!(headers[header::AUTHORIZATION], format!("Bearer {token}"));
                        assert_eq!(wire.request.model().server(), "openai");
                        assert_eq!(wire.request.model().name(), "team/pick");
                        if wire.stream {
                            let response = InferenceResponse::text("team/pick", "ok").unwrap();
                            sse_response(&[
                                InferWireEvent::Event(StreamEvent::BlockDelta {
                                    at: StreamBlockPosition {
                                        message: 0,
                                        block: 0,
                                    },
                                    piece: StreamDelta::Reasoning("mm".into()),
                                }),
                                InferWireEvent::Event(StreamEvent::BlockDelta {
                                    at: StreamBlockPosition {
                                        message: 0,
                                        block: 1,
                                    },
                                    piece: StreamDelta::Text("o".into()),
                                }),
                                InferWireEvent::Event(StreamEvent::BlockDelta {
                                    at: StreamBlockPosition {
                                        message: 0,
                                        block: 1,
                                    },
                                    piece: StreamDelta::Text("k".into()),
                                }),
                                InferWireEvent::Response(Box::new(response)),
                            ])
                        } else {
                            Json(InferenceResponse::text("team/pick", "non-stream-ok").unwrap())
                                .into_response()
                        }
                    },
                ),
            ),
    )
    .await;

    let run_dir = tempfile::tempdir().unwrap();
    write_mock_daemon(run_dir.path(), port, token);

    let search_store = KeyStore::in_memory();
    search_store.set("brave", "mock-search-key").unwrap();

    let daemon_cfg = DaemonConfig {
        port,
        run_dir: Some(run_dir.path().to_path_buf()),
        exe_path: Some(run_dir.path().join("missing-runvil-should-not-spawn")),
        ..DaemonConfig::default()
    };

    let registry = Registry::new();
    let catalog = CatalogBus::new();
    let menu = MenuBus::direct(catalog.clone());
    let _menu = workshop_menu::register(&registry, &catalog, &menu);
    let _direct = Direct::from_daemon_config(daemon_cfg, move || brave_from_store(&search_store))
        .register(&registry);
    let mut snapshots = menu.subscribe();
    let boot = registry.tasks()[0].spawn();
    let snapshot = tokio::time::timeout(Duration::from_secs(5), snapshots.recv())
        .await
        .unwrap()
        .unwrap();
    boot.shutdown().await;

    let service = registry.require::<Direct>().unwrap();
    // Embedding model is excluded; only the 3 chat models reach the picker.
    assert_eq!(catalog.latest().unwrap().models.len(), 3);
    assert_eq!(
        service.default_slug().as_deref(),
        Some("openai/team/default")
    );
    assert_eq!(snapshot.selected_model, service.default_slug());
    assert!(snapshot.chat_ready && service.web_search().is_some());

    menu.set_selected("openai/team/pick").unwrap();
    let (broker, info) = service.selected("openai/team/pick").unwrap();
    let selection = broker.model_selection();
    assert_eq!(
        selection.role_models[&ModelRole::Default],
        ModelId::new("openai", "team/default").unwrap()
    );
    let fast = &selection.role_models[&ModelRole::Fast];
    assert_eq!(slug(fast), "openai-responses/fast");
    let facts = broker.catalog();
    assert_eq!(facts.get(fast).unwrap().max_output().unwrap().get(), 512);
    assert_eq!(facts.get(info.id()), Some(&info));
    assert_eq!(info.context().unwrap().get(), 32_768);

    // Streaming inference delivers live deltas and terminal response.
    let deltas = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&deltas);
    let reply = broker
        .infer(
            InferenceRequest::prompt(info.id.clone(), "hi"),
            Some(Arc::new(move |event| {
                if let Some(delta) = event.into_delta() {
                    captured.lock().unwrap().push(delta);
                }
            })),
        )
        .await
        .unwrap();
    assert_eq!(reply.visible_text(), "ok");
    assert_eq!(
        *deltas.lock().unwrap(),
        vec![
            StreamDelta::Reasoning("mm".into()),
            StreamDelta::Text("o".into()),
            StreamDelta::Text("k".into()),
        ]
    );

    // Non-streaming inference also works over POST /runvil/v1/infer.
    let plain = broker
        .infer(InferenceRequest::prompt(info.id.clone(), "hi"), None)
        .await
        .unwrap();
    assert_eq!(plain.visible_text(), "non-stream-ok");

    assert!(Arc::ptr_eq(
        &broker,
        &service.selected("openai/team/pick").unwrap().0
    ));
    assert_eq!(count.load(Ordering::Relaxed), 1);

    service.refresh().await.unwrap();
    assert_eq!(count.load(Ordering::Relaxed), 2);
    assert_eq!(
        menu.latest().unwrap().selected_model.as_deref(),
        Some("openai/team/pick")
    );
}

#[tokio::test]
async fn missing_runvil_binary_and_unreachable_daemon_return_actionable_errors() {
    // 1. No live daemon and missing `runvil` binary -> DaemonError::LaunchFailed.
    let empty_dir = tempfile::tempdir().unwrap();
    let launch_cfg = DaemonConfig {
        port: 0,
        run_dir: Some(empty_dir.path().to_path_buf()),
        exe_path: Some(empty_dir.path().join("no-such-runvil")),
        ..DaemonConfig::default()
    };
    let service = Direct::from_daemon_config(launch_cfg, || None);
    let error = service.refresh().await.unwrap_err();
    assert_eq!(error, DAEMON_LAUNCH);
    assert_eq!(service.failure().as_deref(), Some(DAEMON_LAUNCH));
    assert!(service.default_slug().is_none());

    // 2. Live daemon.json whose /health answers 503 -> DaemonError::Protocol.
    let (_, port) = serve(Router::new().route(
        "/health",
        get(|| async { (StatusCode::SERVICE_UNAVAILABLE, "unhealthy") }),
    ))
    .await;
    let bad_dir = tempfile::tempdir().unwrap();
    write_mock_daemon(bad_dir.path(), port, "secret-token");
    let unreachable_cfg = DaemonConfig {
        port,
        run_dir: Some(bad_dir.path().to_path_buf()),
        exe_path: Some(bad_dir.path().join("no-such-runvil")),
        ..DaemonConfig::default()
    };
    let unreachable = Direct::from_daemon_config(unreachable_cfg, || None);
    let error = unreachable.refresh().await.unwrap_err();
    assert_eq!(error, DAEMON_UNREACHABLE);
    assert!(!error.contains("secret-token"));
    assert_eq!(unreachable.failure().as_deref(), Some(DAEMON_UNREACHABLE));
}

#[tokio::test]
async fn refresh_retires_old_routes_and_redacts_gateway_errors_and_tokens() {
    let phase = Arc::new(AtomicUsize::new(0));
    let step = Arc::clone(&phase);
    let (root, _) = serve(Router::new().route(
        ROUTE_MODELS,
        get(move || {
            let current = step.load(Ordering::Relaxed);
            async move {
                match current {
                    0 => Json(ModelsListResponse::from_catalog(&ModelCatalog::empty()))
                        .into_response(),
                    1 => {
                        let catalog =
                            ModelCatalog::new([chat_descriptor("office", "model", None, None)])
                                .unwrap();
                        Json(ModelsListResponse::from_catalog(&catalog)).into_response()
                    }
                    _ => (StatusCode::UNAUTHORIZED, "echo secret-bearer-token").into_response(),
                }
            }
        }),
    ))
    .await;

    let service = Direct::fixture(&root, "secret-bearer-token").unwrap();
    assert!(
        service
            .refresh()
            .await
            .unwrap_err()
            .contains("runvil login")
    );

    phase.store(1, Ordering::Relaxed);
    assert_eq!(service.refresh().await.unwrap().len(), 1);
    assert!(
        !service
            .selected("bad/secret-bearer-token")
            .unwrap_err()
            .contains("secret-bearer-token")
    );

    let (issued, info) = service.selected("office/model").unwrap();
    phase.store(2, Ordering::Relaxed);
    let error = service.refresh().await.unwrap_err();
    assert!(error.contains("Refresh models"));
    assert!(!error.contains("secret-bearer-token") && !error.contains(&root));
    assert_eq!(service.failure().as_deref(), Some(error.as_str()));
    assert!(service.default_slug().is_none());
    assert!(service.selected("office/model").is_err());
    assert!(issued.catalog().get(info.id()).is_some());
}

#[tokio::test]
async fn edge_spaced_names_keep_exact_ids_across_both_openai_routes_and_selection() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
    let seen_infer = Arc::clone(&seen);
    let saved_default = Arc::new(std::sync::Mutex::new(None::<ModelId>));
    let default_slot = Arc::clone(&saved_default);
    let (root, _) = serve(
        Router::new()
            .route(
                ROUTE_MODELS,
                get(move || {
                    let chosen = default_slot.lock().unwrap().clone();
                    async move {
                        let catalog = ModelCatalog::new([
                            chat_descriptor("openai", " team/my model ", None, Some(777)),
                            chat_descriptor("openai", "team/my model", None, Some(555)),
                            chat_descriptor("openai-responses", " team/my model ", None, Some(777)),
                            chat_descriptor("openai-responses", "team/my model", None, Some(555)),
                        ])
                        .unwrap();
                        let mut selection = ModelSelection::default();
                        selection.role_models.insert(
                            ModelRole::Fast,
                            ModelId::new("openai", "team/my model").unwrap(),
                        );
                        if let Some(default_id) = chosen {
                            selection.role_models.insert(ModelRole::Default, default_id);
                        }
                        Json(ModelsListResponse::from_catalog(&catalog).with_selection(selection))
                    }
                }),
            )
            .route(
                ROUTE_INFER,
                post(move |Json(wire): Json<InferWireRequest>| {
                    let seen_infer = Arc::clone(&seen_infer);
                    async move {
                        seen_infer.lock().unwrap().push((
                            wire.request.model().server().to_owned(),
                            wire.request.model().name().to_owned(),
                        ));
                        Json(InferenceResponse::text(wire.request.model().name(), "ok").unwrap())
                    }
                }),
            ),
    )
    .await;

    let catalog = CatalogBus::new();
    let menu = MenuBus::direct(catalog.clone());
    let registry = Registry::new();
    let _menu = workshop_menu::register(&registry, &catalog, &menu);
    let _direct = Direct::fixture(&root, "edge-token")
        .unwrap()
        .register(&registry);
    let service = registry.require::<Direct>().unwrap();
    service.refresh().await.unwrap();

    for (pick, expected_server, expected_name) in [
        ("openai/ team/my model ", "openai", " team/my model "),
        ("openai/team/my model", "openai", "team/my model"),
        (
            "openai-responses/ team/my model ",
            "openai-responses",
            " team/my model ",
        ),
        (
            "openai-responses/team/my model",
            "openai-responses",
            "team/my model",
        ),
    ] {
        menu.set_selected(pick).unwrap();
        let (broker, info) = service.selected(pick).unwrap();
        assert_eq!(slug(info.id()), pick);
        assert_eq!(info.id().server(), expected_server);
        assert_eq!(info.id().name(), expected_name);
        let selection = broker.model_selection();
        let fast = &selection.role_models[&ModelRole::Fast];
        assert_eq!(fast.name(), "team/my model");
        assert_eq!(
            broker
                .catalog()
                .get(fast)
                .unwrap()
                .max_output()
                .unwrap()
                .get(),
            555
        );
        broker
            .infer(InferenceRequest::prompt(info.id().clone(), "hi"), None)
            .await
            .unwrap();
        assert_eq!(
            seen.lock().unwrap().last().unwrap(),
            &(expected_server.to_owned(), expected_name.to_owned())
        );
    }

    // Active surviving selection stays selected when saved Default changes on refresh.
    *saved_default.lock().unwrap() = Some(ModelId::new("openai", "team/my model").unwrap());
    menu.set_selected("openai/ team/my model ").unwrap();
    service.refresh().await.unwrap();
    assert_eq!(
        service.default_slug().as_deref(),
        Some("openai/team/my model")
    );
    assert_eq!(
        menu.latest().unwrap().selected_model.as_deref(),
        Some("openai/ team/my model ")
    );
}

#[tokio::test]
async fn in_flight_request_completes_when_refresh_fails() {
    let fail_models = Arc::new(AtomicBool::new(false));
    let fail_flag = Arc::clone(&fail_models);
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let started_cb = Arc::clone(&started);
    let release_cb = Arc::clone(&release);

    let (root, _) = serve(
        Router::new()
            .route(
                ROUTE_MODELS,
                get(move || {
                    let fail = fail_flag.load(Ordering::Relaxed);
                    async move {
                        if fail {
                            return (StatusCode::SERVICE_UNAVAILABLE, "down").into_response();
                        }
                        let catalog =
                            ModelCatalog::new([chat_descriptor("openai", "m", None, None)])
                                .unwrap();
                        Json(ModelsListResponse::from_catalog(&catalog)).into_response()
                    }
                }),
            )
            .route(
                ROUTE_INFER,
                post(move || {
                    let started_cb = Arc::clone(&started_cb);
                    let release_cb = Arc::clone(&release_cb);
                    async move {
                        started_cb.notify_one();
                        release_cb.notified().await;
                        Json(InferenceResponse::text("m", "ok").unwrap())
                    }
                }),
            ),
    )
    .await;

    let service = Direct::fixture(&root, "token").unwrap();
    service.refresh().await.unwrap();
    let (broker, info) = service.selected("openai/m").unwrap();
    let task = tokio::spawn(async move {
        broker
            .infer(InferenceRequest::prompt(info.id, "hi"), None)
            .await
    });
    started.notified().await;
    fail_models.store(true, Ordering::Relaxed);
    assert!(service.refresh().await.is_err());
    assert!(service.selected("openai/m").is_err());
    release.notify_one();
    assert_eq!(task.await.unwrap().unwrap().visible_text(), "ok");
}

#[test]
fn brave_search_loader_ignores_model_keys_and_resolves_only_brave() {
    let store = KeyStore::in_memory();
    assert!(brave_from_store(&store).is_none());

    store.set("openai", "model-secret-never-used").unwrap();
    assert!(brave_from_store(&store).is_none());

    store.set("brave", "brave-search-key").unwrap();
    store
        .set_base_url("brave", Some("http://127.0.0.1:9000/res/v1"))
        .unwrap();
    assert!(brave_from_store(&store).is_some());
}
