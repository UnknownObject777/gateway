use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use gw_bench::InProcessBenchRunner;
use gw_bots::{BotEventBus, ForegroundActivityTracker};
use gw_compiler::AdaptiveCompiler;
use gw_core::{GatewayConfig, ModelPricingCatalog, TelemetrySink, TrackHealthRegistry};
use gw_guards::{FoldingPolicy, LogArchiveStore, ThrashingTracker};
use gw_mcp::{ControlPlane, MemoryMcpPolicy};
use gw_memory::SleepCycleWorker;
use gw_proxy::{BotsProxyHandle, ProxyRuntime, ProxyState};
use gw_workflow::KanbanStore;
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::cli::ServeArgs;
use crate::error::CliError;
use crate::m3_wiring::{
    build_enterprise_handle, build_memory_backend, build_pseudonymizer_and_proposal_store,
    build_scavenger_runtime, spawn_approved_proposals_sync_loop, ScavengerWiringDeps,
};
use crate::report::{format_terminal_report_with_lang, redact_report, resolve_cli_lang};
use crate::trace_printer::TracePrinter;
use crate::vault_bootstrap::bootstrap_cli_vault;

const DEFAULT_EXAMPLE_CONFIG: &str = "configs/gateway.example.yaml";

/// Loads `GatewayConfig`:
/// - Explicit `--config <path>` fails closed if missing or invalid.
/// - Omitted `--config` loads `configs/gateway.example.yaml` if present, else `GatewayConfig::default()`.
pub(crate) fn load_gateway_config(config_path: Option<&Path>) -> Result<GatewayConfig, CliError> {
    if let Some(path) = config_path {
        if !path.exists() {
            return Err(CliError::InvalidArgument(format!(
                "config file not found: {}",
                path.display()
            )));
        }
        return Ok(GatewayConfig::from_yaml_file(path)?);
    }

    let example = Path::new(DEFAULT_EXAMPLE_CONFIG);
    if example.exists() {
        return Ok(GatewayConfig::from_yaml_file(example)?);
    }

    tracing::info!(
        "no config path provided and configs/gateway.example.yaml absent; using default config"
    );
    Ok(GatewayConfig::default())
}

/// Composes the unified Compute Plane (`gw_proxy`) and Control Plane (`gw_mcp`) Axum router,
/// applying the idempotent OIDC Bearer JWT enforcement layer across both planes.
pub(crate) fn build_unified_router(
    proxy_state: ProxyState,
    control_plane: &ControlPlane,
) -> Router {
    let oidc_state = proxy_state.clone();
    let merged = gw_proxy::router(proxy_state).merge(gw_mcp::mcp_router(control_plane));
    gw_proxy::apply_oidc_layer(merged, &oidc_state)
}

/// Runs `gw serve` until `Ctrl+C`, draining `TelemetrySink` and printing the shutdown report.
pub(crate) async fn run_serve(args: &ServeArgs) -> Result<(), CliError> {
    run_serve_with_shutdown(args, async {
        let _ = tokio::signal::ctrl_c().await;
        tracing::info!("shutdown signal received");
    })
    .await
}

#[allow(clippy::too_many_lines)]
pub(crate) async fn run_serve_with_shutdown<F>(
    args: &ServeArgs,
    shutdown: F,
) -> Result<(), CliError>
where
    F: Future<Output = ()> + Send + 'static,
{
    let env_lang = std::env::var("GW_LANG").ok();
    let lang = resolve_cli_lang(args.lang.as_deref(), env_lang.as_deref())?;
    let config = Arc::new(load_gateway_config(args.config.as_deref())?);
    let requested_bind = args
        .bind
        .map_or_else(|| config.server.bind_addr.clone(), |addr| addr.to_string());

    let health_registry = Arc::new(TrackHealthRegistry::from_tracks(&config.tracks));
    let (redactor, broker) = bootstrap_cli_vault(&config, Some(&health_registry));

    let pricing_catalog = Arc::new(ModelPricingCatalog::load_or_embedded(
        config.pricing_catalog_path.as_deref(),
    )?);
    let telemetry = TelemetrySink::open(&config.storage.sqlite_path, Arc::clone(&health_registry))?;
    if let Some(mut printer) =
        TracePrinter::new(args.trace_printer, Arc::clone(&redactor), std::io::stderr())
    {
        telemetry
            .set_observer(move |event| printer.record(event))
            .await?;
    }
    let kanban = Arc::new(KanbanStore::open(&config.storage.sqlite_path)?);
    let log_archive = Arc::new(LogArchiveStore::open_with_policy(
        &config.storage.sqlite_path,
        FoldingPolicy {
            fold_max_lines: config.guards.fold_max_lines,
            fold_max_bytes: config.guards.fold_max_bytes,
            max_archived_blobs: config.guards.max_archived_blobs,
            max_archived_bytes: config.guards.max_archived_bytes,
        },
    )?);
    let thrashing_tracker = Arc::new(ThrashingTracker::with_capacity(
        config.guards.thrashing_lru_capacity,
    ));

    let http_client = reqwest::Client::new();
    let memory = build_memory_backend(
        &config,
        &config.storage.sqlite_path,
        &broker,
        &redactor,
        http_client.clone(),
    )
    .await?;
    let sleep_worker = SleepCycleWorker::spawn_with_capacity(
        Arc::clone(&memory),
        Arc::clone(&redactor),
        config.memory.sleep_queue_capacity,
    );
    let (pseudonymizer, proposal_store) = build_pseudonymizer_and_proposal_store(
        &config,
        &config.storage.sqlite_path,
        &redactor,
        Arc::clone(&memory),
        Arc::clone(&health_registry),
    )?;
    let enterprise_handle = build_enterprise_handle(
        &config,
        &config.storage.sqlite_path,
        &broker,
        &redactor,
        &http_client,
        Arc::clone(&pseudonymizer),
    )
    .await?;

    let otel_tracer = enterprise_handle.otel_tracer.clone();
    let (bot_shutdown_tx, bot_shutdown_rx) = watch::channel(false);
    let approval_sync_task = spawn_approved_proposals_sync_loop(
        proposal_store.clone(),
        Arc::clone(&health_registry),
        pseudonymizer,
        Duration::from_secs(1),
        bot_shutdown_rx.clone(),
    );
    let event_bus = Arc::new(BotEventBus::with_capacity(config.bots.event_bus_capacity));
    let activity_tracker = ForegroundActivityTracker::new();
    let scavenger_rt = build_scavenger_runtime(ScavengerWiringDeps {
        config: &config,
        event_bus: Arc::clone(&event_bus),
        activity_tracker: activity_tracker.clone(),
        proposal_store: proposal_store.clone(),
        redactor: Arc::clone(&redactor),
        health_registry: Arc::clone(&health_registry),
        broker: &broker,
        memory: Arc::clone(&memory),
    });
    let bot_loop_task = if config.bots.enabled {
        let loop_interval =
            Duration::from_millis(config.bots.idle_quiet_window_ms.clamp(10_000, 60_000));
        Some(Arc::clone(&scavenger_rt).spawn_background_loop(loop_interval, bot_shutdown_rx))
    } else {
        None
    };
    let bots_handle =
        BotsProxyHandle::new(event_bus, activity_tracker, proposal_store, scavenger_rt);

    let listener =
        TcpListener::bind(&requested_bind)
            .await
            .map_err(|source| gw_proxy::ProxyError::Bind {
                addr: requested_bind.clone(),
                source,
            })?;
    let actual_bind = listener
        .local_addr()
        .map_or(requested_bind, |addr| addr.to_string());

    let proxy_runtime = ProxyRuntime::new(
        Arc::clone(&config),
        broker,
        Arc::clone(&redactor),
        Arc::clone(&health_registry),
        pricing_catalog,
        Some(telemetry.clone()),
        http_client,
    )
    .with_bind_addr(actual_bind.clone())
    .with_kanban(Arc::clone(&kanban))
    .with_guards(Arc::clone(&log_archive), thrashing_tracker)
    .with_compiler(AdaptiveCompiler::new())
    .with_memory(Arc::clone(&memory))
    .with_sleep_worker(sleep_worker.clone())
    .with_enterprise(enterprise_handle)
    .with_bots(bots_handle.clone())
    .with_bench_runner(Arc::new(InProcessBenchRunner::new(Arc::clone(&redactor))));
    let proxy_state = ProxyState::from_runtime(proxy_runtime);

    let mut control_plane = ControlPlane::from_runtime(
        actual_bind.clone(),
        config.skills_dirs.clone(),
        Arc::clone(&health_registry),
        Some(telemetry.clone()),
        Arc::clone(&redactor),
    )
    .with_kanban(kanban)
    .with_log_archive(log_archive)
    .with_memory(memory, MemoryMcpPolicy::from(&config.memory))
    .with_sleep_worker(sleep_worker.clone());
    if config.bots.enabled {
        control_plane = control_plane.with_bot_events(Arc::clone(&bots_handle.event_bus));
    }

    if let Ok(health) = control_plane.gateway_health() {
        tracing::info!(
            bind = %actual_bind,
            mcp_health = %health,
            "unified gateway Compute Plane + Control Plane initialized"
        );
    }

    let app = build_unified_router(proxy_state, &control_plane);
    let storage = &config.storage;
    let retention = storage.retention_days.is_some() || storage.max_rows.is_some();
    let server = axum::serve(listener, app).with_graceful_shutdown(shutdown);
    tokio::select! {
        result = server => result.map_err(gw_proxy::ProxyError::Serve)?,
        () = async {
            loop {
                if let Err(err) = telemetry.prune_old_events(storage).await {
                    tracing::warn!(error = %err, "failed to prune telemetry");
                }
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
        }, if retention => {}
    }

    let _ = bot_shutdown_tx.send(true);
    let _ = approval_sync_task.await;
    if let Some(task) = bot_loop_task {
        let _ = task.await;
    }
    if let Err(err) = sleep_worker.shutdown().await {
        tracing::warn!(error = %err, "failed to shut down sleep cycle worker cleanly");
    }
    if let Some(ref tracer) = otel_tracer {
        if let Err(err) = tracer.shutdown().await {
            tracing::warn!(error = %err, "failed to shut down otel tracer cleanly");
        }
    }

    if let Err(err) = telemetry.flush().await {
        tracing::warn!(error = %err, "failed to flush telemetry on shutdown");
    }
    if retention {
        telemetry.prune_old_events(storage).await?;
    }
    let snapshot = telemetry.snapshot();
    let report = redact_report(
        &format_terminal_report_with_lang(&snapshot, lang),
        &redactor,
    );
    println!("{report}");
    Ok(())
}

#[cfg(test)]
#[path = "serve_tests.rs"]
mod tests;
