mod analysis;
mod battery;
mod cleanup;
mod config;
mod crypto_provider;
mod diag;
mod diagnostics;
mod display;
mod error;
mod gps;
mod http_client;
mod key_input;
mod log_limit;
mod measurements;
mod network;
mod notifications;
mod pcap;
mod place_scan;
mod qmdl_store;
mod server;
mod stats;
mod update;
mod webdav;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::battery::run_battery_notification_worker;
use crate::cleanup::StorageLimits;
use crate::config::{GpsMode, UiLevel, parse_args, parse_config};
use crate::diag::run_diag_read_thread;
use crate::display::collection::Collection;
use crate::display::coverage::Coverage;
use crate::display::encounters::Encounters;
use crate::display::journal::Journal;
use crate::display::layout_api;
use crate::display::live::SharedLiveData;
use crate::display::places::Places;
use crate::display::player::PageSources;
use crate::display::settings::SettingsStore;
use crate::display::trail::Trail;
use crate::error::RayhunterError;
use crate::gps::{get_gps, post_gps, post_owntracks};
use crate::log_limit::run_log_limit_worker;
use crate::measurements::get_measurements;
use crate::network::{NetworkControl, run_network_worker};
use crate::notifications::{NotificationService, run_notification_worker};
use crate::pcap::get_pcap;
use crate::place_scan::run_place_scan_worker;
use crate::qmdl_store::RecordingStore;
use crate::server::{
    ServerState, add_mark, clear_map, debug_set_display_state, forget_place, get_analyzers,
    get_config, get_encounters, get_live, get_map, get_marks, get_modes, get_qmdl,
    get_screen_settings, get_time, get_towers, get_traffic, get_traffic_details, get_wifi_status,
    get_zip, scan_wifi, serve_static, set_config, set_mode, set_recording_title,
    set_screen_settings, set_time_offset, test_notification,
};
use crate::stats::{get_qmdl_manifest, get_system_stats, get_update_status};
use crate::update::{UpdateStatus, run_update_check_worker};
use crate::webdav::run_webdav_upload_worker;
use wifi_station::WifiStatus;

use analysis::{
    AnalysisCtrlMessage, AnalysisStatus, get_analysis_status, run_analysis_thread, start_analysis,
};
use axum::Router;
use axum::response::Redirect;
use axum::routing::{delete, get, post};
use diag::{
    DiagDeviceCtrlMessage, delete_all_recordings, delete_recording, get_analysis_report,
    start_recording, stop_recording,
};
use log::{error, info, warn};
use qmdl_store::RecordingStoreError;
use rayhunter::Device;
use stats::{get_log, get_previous_log};
use tokio::net::TcpListener;
use tokio::select;
use tokio::sync::RwLock;
use tokio::sync::mpsc::{self, Sender};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

type AppRouter = Router<Arc<ServerState>>;

fn get_router() -> AppRouter {
    Router::new()
        .route("/api/pcap/{name}", get(get_pcap))
        .route("/api/measurements/{name}", get(get_measurements))
        .route("/api/qmdl/{name}", get(get_qmdl))
        .route("/api/zip/{name}", get(get_zip))
        .route("/api/system-stats", get(get_system_stats))
        .route("/api/update-status", get(get_update_status))
        .route("/api/qmdl-manifest", get(get_qmdl_manifest))
        .route("/api/log", get(get_log))
        .route("/api/log/previous", get(get_previous_log))
        .route("/api/log/tail", get(diagnostics::get_log_tail))
        .route("/api/log/kernel", get(diagnostics::get_kernel_log))
        .route("/api/diagnostics", get(diagnostics::get_diagnostics))
        .route("/api/reboot", post(diagnostics::reboot))
        .route("/api/start-recording", post(start_recording))
        .route("/api/stop-recording", post(stop_recording))
        .route("/api/delete-recording/{name}", post(delete_recording))
        .route("/api/delete-all-recordings", post(delete_all_recordings))
        .route("/api/analysis-report/{name}", get(get_analysis_report))
        .route("/api/analysis", get(get_analysis_status))
        .route("/api/analysis/{name}", post(start_analysis))
        .route("/api/config", get(get_config))
        .route("/api/config", post(set_config))
        .route("/api/screen-settings", get(get_screen_settings))
        .route("/api/screen-settings", post(set_screen_settings))
        .route("/api/screen-layout", get(layout_api::get_layout))
        .route("/api/screen-layout", post(layout_api::set_layout))
        .route("/api/screen-layout/show", post(layout_api::show_page))
        .route("/api/screen-layout/preview", post(layout_api::preview_page))
        .route("/api/recording-title/{name}", post(set_recording_title))
        .route("/api/live", get(get_live))
        .route("/api/map", get(get_map))
        .route("/api/clear-map", post(clear_map))
        .route("/api/network", get(network::api::get_network))
        .route("/api/network/vpn", post(network::api::set_vpn))
        .route(
            "/api/network/vpn-config",
            post(network::api::add_vpn_config),
        )
        .route(
            "/api/network/vpn-config/{host}",
            delete(network::api::remove_vpn_config),
        )
        .route("/api/network/locations", get(network::api::get_locations))
        .route("/api/network/firewall", post(network::api::set_firewall))
        .route(
            "/api/network/firewall/keep",
            post(network::api::keep_firewall),
        )
        .route(
            "/api/network/firewall/undo",
            post(network::api::undo_firewall),
        )
        .route("/api/network/hotspot", post(network::api::set_hotspot))
        .route(
            "/api/network/hotspot/keep",
            post(network::api::keep_hotspot),
        )
        .route(
            "/api/network/hotspot/undo",
            post(network::api::undo_hotspot),
        )
        .route("/api/network/dns", post(network::api::set_dns))
        .route("/api/network/guest", post(network::api::set_guest))
        .route(
            "/api/network/guest/welcome",
            get(network::api::preview_welcome).post(network::api::preview_online),
        )
        .route(
            "/api/network/guest/{mac}",
            delete(network::api::remove_guest),
        )
        .route("/api/modes", get(get_modes))
        .route("/api/mode", post(set_mode))
        .route("/api/forget-place/{name}", post(forget_place))
        .route("/api/encounters", get(get_encounters))
        .route("/api/traffic", get(get_traffic))
        .route("/api/traffic/{id}", get(get_traffic_details))
        .route("/api/towers", get(get_towers))
        .route("/api/marks", get(get_marks))
        .route("/api/marks", post(add_mark))
        .route("/api/analyzers", get(get_analyzers))
        .route("/api/test-notification", post(test_notification))
        .route("/api/wifi-status", get(get_wifi_status))
        .route("/api/wifi-scan", post(scan_wifi))
        .route("/api/time", get(get_time))
        .route("/api/time-offset", post(set_time_offset))
        .route("/api/debug/display-state", post(debug_set_display_state))
        .route("/api/gps", get(get_gps))
        .route("/api/gps", post(post_gps))
        .route("/api/gps/owntracks", post(post_owntracks))
        .route("/", get(|| async { Redirect::permanent("/index.html") }))
        .route("/{*path}", get(serve_static))
}

// Runs the axum server, taking all the elements needed to build up our
// ServerState and a oneshot Receiver that'll fire when it's time to shutdown
// (i.e. user hit ctrl+c)
/// How long downloads may go on once the daemon restarts. The Wi-Fi client stops
/// at the same time, so without a limit, one over Wi-Fi could block the restart
/// until its connection times out, which takes many minutes.
const FINISH_REQUESTS_WITHIN: Duration = Duration::from_secs(5);

async fn serve(
    listener: TcpListener,
    app: Router,
    shutdown_token: CancellationToken,
    patience: Duration,
) {
    let too_late = async {
        shutdown_token.cancelled().await;
        tokio::time::sleep(patience).await;
    };
    let server =
        axum::serve(listener, app).with_graceful_shutdown(shutdown_token.clone().cancelled_owned());
    select! {
        result = async { server.await } => result.unwrap(),
        _ = too_late => warn!("not waiting any longer for requests to finish"),
    }
}

async fn run_server(
    task_tracker: &TaskTracker,
    state: Arc<ServerState>,
    shutdown_token: CancellationToken,
) -> JoinHandle<()> {
    info!("spinning up server");
    let addr = SocketAddr::from(([0, 0, 0, 0], state.config.port));
    let listener = TcpListener::bind(&addr).await.unwrap();
    let app = get_router().with_state(state);

    task_tracker.spawn(async move {
        info!("The orca is hunting for stingrays...");
        serve(listener, app, shutdown_token, FINISH_REQUESTS_WITHIN).await;
    })
}

// Loads a RecordingStore if one exists, and if not, only create one if we're
// not in debug mode. If we fail to parse the manifest AND we're not in debug
// mode, try to recover the manifest from the existing QMDL files
async fn init_qmdl_store(config: &config::Config) -> Result<RecordingStore, RayhunterError> {
    let store_exists = RecordingStore::exists(&config.qmdl_store_path).await?;
    if config.debug_mode {
        if store_exists {
            Ok(RecordingStore::load(&config.qmdl_store_path).await?)
        } else {
            Err(RayhunterError::NoStoreDebugMode(
                config.qmdl_store_path.clone(),
            ))
        }
    } else if store_exists {
        match RecordingStore::load(&config.qmdl_store_path).await {
            Ok(store) => Ok(store),
            Err(RecordingStoreError::ParseManifestError(err)) => {
                error!("failed to parse QMDL manifest: {err}");
                info!("recovering manifest from existing QMDL files...");
                Ok(RecordingStore::recover(&config.qmdl_store_path).await?)
            }
            Err(err) => Err(err.into()),
        }
    } else {
        Ok(RecordingStore::create(&config.qmdl_store_path).await?)
    }
}

// Start a thread that'll track when user hits ctrl+c. When that happens,
// trigger various cleanup tasks, including sending signals to other threads to
// shutdown
fn run_shutdown_thread(
    task_tracker: &TaskTracker,
    diag_device_sender: Sender<DiagDeviceCtrlMessage>,
    shutdown_token: CancellationToken,
    qmdl_store_lock: Arc<RwLock<RecordingStore>>,
    analysis_tx: Sender<AnalysisCtrlMessage>,
) -> JoinHandle<Result<(), RayhunterError>> {
    info!("create shutdown thread");

    task_tracker.spawn(async move {
        select! {
            res = tokio::signal::ctrl_c() => {
                if let Err(err) = res {
                    error!("Unable to listen for shutdown signal: {err}");
                }
            }
            _ = shutdown_token.cancelled() => {}
        }

        let mut qmdl_store = qmdl_store_lock.write().await;
        if qmdl_store.current_entry.is_some() {
            info!("Closing current QMDL entry...");
            qmdl_store.close_current_entry().await?;
            info!("Done!");
        }

        shutdown_token.cancel();
        diag_device_sender
            .send(DiagDeviceCtrlMessage::Exit)
            .await
            .expect("couldn't send Exit message to diag thread");
        analysis_tx
            .send(AnalysisCtrlMessage::Exit)
            .await
            .expect("couldn't send Exit message to analysis thread");
        Ok(())
    })
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), RayhunterError> {
    if std::env::args().skip(1).eq(["--splash", "orbic"]) {
        return Ok(display::splash::run()?);
    }
    rayhunter::init_logging(log::LevelFilter::Info);
    diagnostics::init();

    crate::crypto_provider::install_default();

    let args = parse_args();

    loop {
        let config = parse_config(&args.config_path).await?;
        if !run_with_config(&args, config).await? {
            return Ok(());
        }
    }
}

async fn run_with_config(
    args: &config::Args,
    config: config::Config,
) -> Result<bool, RayhunterError> {
    // TaskTrackers give us an interface to spawn tokio threads, and then
    // eventually await all of them ending
    let task_tracker = TaskTracker::new();
    println!("R A Y H U N T E R 🐳");

    let store = init_qmdl_store(&config).await?;
    let analysis_status = AnalysisStatus::new(&store);
    let qmdl_store_lock = Arc::new(RwLock::new(store));
    let (diag_tx, diag_rx) = mpsc::channel::<DiagDeviceCtrlMessage>(1);
    let (ui_update_tx, ui_update_rx) = mpsc::channel::<display::DisplayState>(1);
    let (analysis_tx, analysis_rx) = mpsc::channel::<AnalysisCtrlMessage>(5);
    let restart_token = CancellationToken::new();
    let shutdown_token = restart_token.child_token();
    // Ensure shutdown_token is cancelled when this function exits for any
    // reason (e.g. diag device init failure), so all spawned tasks get
    // signaled to stop.
    let _shutdown_guard = shutdown_token.clone().drop_guard();
    let wants_reboot = Arc::new(tokio::sync::Notify::new());

    let notification_service = NotificationService::new(config.ntfy_url.clone());
    let update_status_lock = Arc::new(RwLock::new(UpdateStatus::default()));

    let wifi_status = Arc::new(RwLock::new(WifiStatus::default()));
    let screen_settings =
        SettingsStore::load(Path::new(&args.config_path).with_file_name("screen.json"));

    let mut live_data = None;
    let mut network = None;
    if !config.debug_mode && matches!(config.device, Device::Orbic) {
        let folder = Path::new(&args.config_path).parent();
        let (control, requests) = NetworkControl::new(folder.unwrap_or(Path::new("/")));
        if config.wifi_enabled {
            control.join_wifi_first().await;
        }
        // before anything else, so that the VPN's kill switch leaves no gap
        control.tick().await;
        run_network_worker(
            &task_tracker,
            control.clone(),
            requests,
            wifi_status.clone(),
            shutdown_token.clone(),
        );
        network = Some(control);
    }
    if !config.debug_mode {
        run_log_limit_worker(&task_tracker, shutdown_token.clone());
        let file = |name| Path::new(&args.config_path).with_file_name(name);
        let journal = Journal::load(file("journal.json"));
        let storage_limits = StorageLimits {
            min_space_to_start_mb: config.min_space_to_start_recording_mb,
            min_space_to_continue_mb: config.min_space_to_continue_recording_mb,
            delete_old_below_mb: config.delete_old_recordings_below_mb,
            bookmarked: journal.marked_recordings(),
        };
        let live = (config.ui_level == UiLevel::Pages
            && matches!(config.device, Device::Orbic | Device::Moxee))
        .then(|| {
            let mut trail = Trail::load(file("trail.json"));
            let coverage = Coverage::load(file("coverage.json"), &mut trail);
            SharedLiveData::new(
                Collection::load(file("towers.json")),
                journal,
                Places::load(file("places.json")),
                Encounters::load(file("encounters.json")),
                trail,
                coverage,
            )
        });

        live_data = live.clone();

        info!("Starting Diag Thread");
        let gps_fixed_coords = match (config.gps_fixed_latitude, config.gps_fixed_longitude) {
            (Some(lat), Some(lon)) => Some((lat, lon)),
            _ => None,
        };
        run_diag_read_thread(
            &task_tracker,
            config.device.clone(),
            diag_rx,
            diag_tx.clone(),
            ui_update_tx.clone(),
            qmdl_store_lock.clone(),
            analysis_tx.clone(),
            config.analyzers.clone(),
            notification_service.new_handler(),
            storage_limits,
            config.gps_mode,
            gps_fixed_coords,
            live.clone(),
        );
        if let Some(live) = &live {
            display::identify::run_identify_worker(
                &task_tracker,
                live.clone(),
                config.device.clone(),
                shutdown_token.clone(),
            );
            display::ask_signal::run_ask_signal_worker(
                &task_tracker,
                live.clone(),
                config.device.clone(),
                shutdown_token.clone(),
            );
        }
        info!("Starting UI");
        display::splash::finish().await;

        let update_ui = match &config.device {
            Device::Orbic | Device::Moxee => display::orbic::update_ui,
            Device::Tplink => display::tplink::update_ui,
            Device::Tmobile => display::tmobile::update_ui,
            Device::Wingtech => display::wingtech::update_ui,
            Device::Pinephone => display::headless::update_ui,
            Device::Uz801 => display::uz801::update_ui,
        };
        match live {
            Some(live) => display::orbic::run_pages(
                &task_tracker,
                &config,
                shutdown_token.clone(),
                ui_update_rx,
                PageSources {
                    live,
                    wifi: wifi_status.clone(),
                    settings: screen_settings.clone(),
                    network: network.clone(),
                    wants_reboot: wants_reboot.clone(),
                },
            ),
            None => update_ui(&task_tracker, &config, shutdown_token.clone(), ui_update_rx),
        }

        info!("Starting Key Input service");
        key_input::run_key_input_thread(
            &task_tracker,
            &config,
            diag_tx.clone(),
            shutdown_token.clone(),
        );

        if config.auto_check_updates {
            run_update_check_worker(
                &task_tracker,
                shutdown_token.clone(),
                update_status_lock.clone(),
                notification_service.new_handler(),
                config.enabled_notifications.clone(),
            );
        }
    }

    let analysis_status_lock = Arc::new(RwLock::new(analysis_status));
    run_analysis_thread(
        &task_tracker,
        analysis_rx,
        qmdl_store_lock.clone(),
        analysis_status_lock.clone(),
        config.analyzers.clone(),
        config.device.clone(),
        config.debug_mode,
    );

    run_shutdown_thread(
        &task_tracker,
        diag_tx.clone(),
        shutdown_token.clone(),
        qmdl_store_lock.clone(),
        analysis_tx.clone(),
    );

    if !config.debug_mode {
        run_battery_notification_worker(
            &task_tracker,
            config.device.clone(),
            notification_service.new_handler(),
            shutdown_token.clone(),
        );
    }

    run_notification_worker(
        &task_tracker,
        notification_service,
        config.enabled_notifications.clone(),
    );

    if !config.debug_mode {
        wifi_station::run_wifi_client(
            &task_tracker,
            &config.wifi_config(),
            shutdown_token.clone(),
            wifi_status.clone(),
        );
    }

    if !config.webdav.url.trim().is_empty() {
        run_webdav_upload_worker(
            &task_tracker,
            shutdown_token.clone(),
            qmdl_store_lock.clone(),
            config.webdav.clone().into(),
        );
    }
    let initial_gps = if config.gps_mode == GpsMode::Fixed {
        match (config.gps_fixed_latitude, config.gps_fixed_longitude) {
            (Some(lat), Some(lon)) => Some(gps::GpsData {
                latitude: lat,
                longitude: lon,
            }),
            _ => {
                warn!(
                    "gps_mode is Fixed but gps_fixed_latitude or gps_fixed_longitude is missing from config — no GPS coordinates will be recorded"
                );
                None
            }
        }
    } else {
        None
    };

    let state = Arc::new(ServerState {
        config_path: args.config_path.clone(),
        config,
        qmdl_store_lock: qmdl_store_lock.clone(),
        diag_device_ctrl_sender: diag_tx,
        analysis_status_lock,
        analysis_sender: analysis_tx,
        daemon_restart_token: restart_token.clone(),
        ui_update_sender: Some(ui_update_tx),
        wifi_status,
        screen_settings,
        live_data,
        network,
        wifi_scan_lock: tokio::sync::Mutex::new(()),
        gps_state: Arc::new(tokio::sync::RwLock::new(initial_gps)),
        owntracks_failed: Default::default(),
        update_status_lock: update_status_lock.clone(),
    });
    run_place_scan_worker(&task_tracker, state.clone(), shutdown_token.clone());
    diagnostics::run_reboot_worker(
        &task_tracker,
        state.clone(),
        wants_reboot,
        shutdown_token.clone(),
    );
    run_server(&task_tracker, state, shutdown_token.clone()).await;

    task_tracker.close();
    task_tracker.wait().await;

    info!("see you space cowboy...");
    Ok(restart_token.is_cancelled())
}

#[cfg(test)]
mod test {
    use super::*;

    /// A download that nobody reads anymore must not block a restart.
    #[tokio::test]
    async fn test_stuck_download_does_not_block_shutdown() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new().route("/", get(|| async { vec![0u8; 64 << 20] }));
        let token = CancellationToken::new();
        let patience = Duration::from_millis(300);
        let server = tokio::spawn(serve(listener, app, token.clone(), patience));

        let mut client = tokio::net::TcpStream::connect(addr).await.unwrap();
        let request = b"GET / HTTP/1.1\r\nHost: x\r\n\r\n";
        client.write_all(request).await.unwrap();
        client.read_exact(&mut [0; 100]).await.unwrap();
        token.cancel();
        tokio::time::sleep(patience / 3).await;
        assert!(!server.is_finished());
        tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .expect("the server should stop")
            .unwrap();
        // the port is free for the next run
        TcpListener::bind(addr).await.unwrap();
    }

    #[test]
    fn test_get_router() {
        // assert that creating the router does not panic from invalid route patterns.
        let _ = get_router();
    }
}
