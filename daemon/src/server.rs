use anyhow::Error;
use async_zip::Compression;
use async_zip::ZipEntryBuilder;
use async_zip::tokio::write::ZipFileWriter;
use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::extract::{Path, Query};
use axum::http::header::{self, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Local};
use futures::TryStreamExt;
use log::{error, warn};
use rayhunter::analysis::analyzer::{AnalyzerMetadata, get_analyzers_metadata};
use rayhunter::qmdl::QmdlMessageReader;
use serde::{Deserialize, Serialize};
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use tokio::fs::write;
use tokio::io::copy;
use tokio::io::duplex;
use tokio::sync::RwLock;
use tokio::sync::mpsc::Sender;
use tokio_util::compat::FuturesAsyncReadCompatExt;
use tokio_util::compat::FuturesAsyncWriteCompatExt;
use tokio_util::io::ReaderStream;
use tokio_util::sync::CancellationToken;

use crate::analysis::{AnalysisCtrlMessage, AnalysisStatus};
use crate::config::{Config, GpsMode};
use crate::diag::DiagDeviceCtrlMessage;
use crate::display::DisplayState;
use crate::display::encounters::Encounter;
use crate::display::journal::Mark;
use crate::display::live::SharedLiveData;
use crate::display::places::Mode;
use crate::display::settings::{ScreenSettings, SettingsStore};
use crate::display::traffic::{TrafficDetails, TrafficList};
use crate::display::web::{Live, Map, Modes, Towers};
use crate::gps::GpsData;
use crate::network::NetworkControl;
use crate::notifications::DEFAULT_NOTIFICATION_TIMEOUT;
use crate::pcap::{generate_pcap_data, load_gps_records_for_entry};
use crate::qmdl_store::{FileKind, RecordingStore, RecordingStoreError};
use crate::update::UpdateStatus;

pub struct ServerState {
    pub config_path: String,
    pub config: Config,
    pub qmdl_store_lock: Arc<RwLock<RecordingStore>>,
    pub diag_device_ctrl_sender: Sender<DiagDeviceCtrlMessage>,
    pub analysis_status_lock: Arc<RwLock<AnalysisStatus>>,
    pub analysis_sender: Sender<AnalysisCtrlMessage>,
    pub daemon_restart_token: CancellationToken,
    pub ui_update_sender: Option<Sender<DisplayState>>,
    pub wifi_status: Arc<RwLock<wifi_station::WifiStatus>>,
    pub screen_settings: SettingsStore,
    /// Only if the device's screen shows pages
    pub live_data: Option<SharedLiveData>,
    /// Only on devices where the VPN and the firewall work
    pub network: Option<Arc<NetworkControl>>,
    pub wifi_scan_lock: tokio::sync::Mutex<()>,
    pub gps_state: Arc<RwLock<Option<GpsData>>>,
    /// Whether the last message from OwnTracks was of no use
    pub owntracks_failed: AtomicBool,
    pub update_status_lock: Arc<RwLock<UpdateStatus>>,
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/qmdl/{name}",
    tag = "Recordings",
    responses(
        (status = StatusCode::OK, description = "QMDL download successful", content_type = "application/octet-stream"),
        (status = StatusCode::NOT_FOUND, description = "Could not find file {name}"),
        (status = StatusCode::SERVICE_UNAVAILABLE, description = "QMDL file is empty, or error opening file")
    ),
    params(
        ("name" = String, Path, description = "QMDL filename to convert and download")
    ),
    summary = "Download a QMDL file",
    description = "Stream the QMDL file {name} to the client."
))]
pub async fn get_qmdl(
    State(state): State<Arc<ServerState>>,
    Path(qmdl_name): Path<String>,
) -> Result<Response, (StatusCode, String)> {
    let qmdl_idx = qmdl_name.trim_end_matches(".qmdl");
    let qmdl_store = state.qmdl_store_lock.read().await;
    let (entry_index, _) = qmdl_store.entry_for_name(qmdl_idx).ok_or((
        StatusCode::NOT_FOUND,
        format!("couldn't find qmdl file with name {qmdl_idx}"),
    ))?;
    let qmdl_file = qmdl_store
        .open_file(entry_index, FileKind::Qmdl)
        .await
        .map_err(|err| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("error opening QMDL file: {err}"),
            )
        })?
        .ok_or((StatusCode::NOT_FOUND, "QMDL file not found".to_string()))?;
    let qmdl_reader = QmdlMessageReader::new(qmdl_file).await.map_err(|err| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("error reading QMDL file: {err}"),
        )
    })?;

    let headers = [(CONTENT_TYPE, "application/octet-stream")];
    let body = Body::from_stream(qmdl_reader.into_qmdl_stream());
    Ok((headers, body).into_response())
}

pub async fn serve_static(
    State(_): State<Arc<ServerState>>,
    Path(path): Path<String>,
) -> impl IntoResponse {
    static_file(path.trim_start_matches('/'))
}

fn static_file(path: &str) -> Response {
    match path {
        "rayhunter_orca_only.png" => (
            [(header::CONTENT_TYPE, HeaderValue::from_static("image/png"))],
            include_bytes!("../web/build/rayhunter_orca_only.png"),
        )
            .into_response(),
        "rayhunter_text.png" => (
            [(header::CONTENT_TYPE, HeaderValue::from_static("image/png"))],
            include_bytes!("../web/build/rayhunter_text.png"),
        )
            .into_response(),
        // browsers also ask for this one without being told to
        "favicon.png" | "favicon.ico" => (
            [(header::CONTENT_TYPE, HeaderValue::from_static("image/png"))],
            include_bytes!("../web/build/favicon.png"),
        )
            .into_response(),
        // iPhones try several names, with and without a size
        path if path.starts_with("apple-touch-icon") && path.ends_with(".png") => (
            [(header::CONTENT_TYPE, HeaderValue::from_static("image/png"))],
            include_bytes!("../web/build/apple-touch-icon.png"),
        )
            .into_response(),
        "index.html" => (
            [
                (header::CONTENT_TYPE, HeaderValue::from_static("text/html")),
                (header::CONTENT_ENCODING, HeaderValue::from_static("gzip")),
            ],
            include_bytes!("../web/build/index.html.gz"),
        )
            .into_response(),
        path => {
            warn!("404 on path: {path}");
            StatusCode::NOT_FOUND.into_response()
        }
    }
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/config",
    tag = "Configuration",
    responses(
        (status = StatusCode::OK, description = "Success", body = Config)
    ),
    summary = "Get config",
    description = "Show the running configuration for Rayhunter."
))]
pub async fn get_config(
    State(state): State<Arc<ServerState>>,
) -> Result<Json<Config>, (StatusCode, String)> {
    let mut config = state.config.clone();
    config.wifi_password = None;
    Ok(Json(config))
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/analyzers",
    tag = "Configuration",
    responses(
        (status = StatusCode::OK, description = "Success", body = Vec<AnalyzerMetadata>)
    ),
    summary = "List analyzers",
    description = "List the analyzers compiled into Rayhunter, including the config key that enables each of them."
))]
pub async fn get_analyzers() -> Json<Vec<AnalyzerMetadata>> {
    Json(get_analyzers_metadata())
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/config",
    tag = "Configuration",
    request_body(
        content = Option<[Config]>,
        description = "Any or all configuration elements from the valid config schema to be altered may be passed. Invalid keys will be discarded. Invalid values or value types will return an error."
    ),
    responses(
        (status = StatusCode::ACCEPTED, description = "Success"),
        (status = StatusCode::INTERNAL_SERVER_ERROR, description = "Failed to parse or write config file"),
        (status = 422, description = "Failed to deserialize JSON body")
    ),
    summary = "Set config",
    description = "Write a new configuration for Rayhunter and trigger a restart."
))]
pub async fn set_config(
    State(state): State<Arc<ServerState>>,
    Json(mut config): Json<Config>,
) -> Result<(StatusCode, String), (StatusCode, String)> {
    if config.gps_mode != GpsMode::Fixed {
        config.gps_fixed_latitude = None;
        config.gps_fixed_longitude = None;
    }
    let mut config_to_write = config.clone();
    config_to_write.wifi_ssid = None;
    config_to_write.wifi_password = None;
    config_to_write.wifi_security = None;

    let config_str = toml::to_string_pretty(&config_to_write).map_err(|err| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to serialize config as TOML: {err}"),
        )
    })?;

    write(&state.config_path, config_str).await.map_err(|err| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to write config file: {err}"),
        )
    })?;

    wifi_station::update_wpa_conf(&config.wifi_config()).await;

    // Trigger daemon restart after writing config
    state.daemon_restart_token.cancel();
    Ok((
        StatusCode::ACCEPTED,
        "wrote config and triggered restart".to_string(),
    ))
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/test-notification",
    tag = "Configuration",
    responses(
        (status = StatusCode::OK, description = "Success"),
        (status = StatusCode::BAD_REQUEST, description = "No notification URL set"),
        (status = StatusCode::INTERNAL_SERVER_ERROR, description = "Failed to send HTTP request. Ensure your device can reach the internet.")
    ),
    summary = "Test ntfy notification",
    description = "Send a test notification to the ntfy_url in the running configuration for Rayhunter."
))]
pub async fn test_notification(
    State(state): State<Arc<ServerState>>,
) -> Result<(StatusCode, String), (StatusCode, String)> {
    let url = state.config.ntfy_url.as_ref().ok_or((
        StatusCode::BAD_REQUEST,
        "No notification URL configured".to_string(),
    ))?;

    if url.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "Notification URL is empty".to_string(),
        ));
    }

    let http_client = crate::http_client::client().map_err(|err| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to create HTTP client: {err}"),
        )
    })?;
    let message = "Test notification from Rayhunter".to_string();

    crate::notifications::send_notification(
        &http_client,
        url,
        message,
        DEFAULT_NOTIFICATION_TIMEOUT,
    )
    .await
    .map(|()| {
        (
            StatusCode::OK,
            "Test notification sent successfully".to_string(),
        )
    })
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to send test notification: {e}"),
        )
    })
}

/// Response for GET /api/time
#[derive(Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct TimeResponse {
    /// The raw system time (without clock offset)
    #[cfg_attr(feature = "apidocs", schema(value_type = String))]
    pub system_time: DateTime<Local>,
    /// The adjusted time (system time + offset)
    #[cfg_attr(feature = "apidocs", schema(value_type = String))]
    pub adjusted_time: DateTime<Local>,
    /// The current offset in seconds
    pub offset_seconds: i64,
}

/// Request for POST /api/time-offset
#[derive(Deserialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct SetTimeOffsetRequest {
    /// The offset to set, in seconds
    pub offset_seconds: i64,
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/time",
    tag = "Configuration",
    responses(
        (status = StatusCode::OK, description = "Success", body = TimeResponse)
    ),
    summary = "Get time",
    description = "Get the current time and offset (in seconds) of the device."
))]
pub async fn get_time() -> Json<TimeResponse> {
    let system_time = Local::now();
    let adjusted_time = rayhunter::clock::get_adjusted_now();
    let offset_seconds = adjusted_time
        .signed_duration_since(system_time)
        .num_seconds();
    Json(TimeResponse {
        system_time,
        adjusted_time,
        offset_seconds,
    })
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/time-offset",
    tag = "Configuration",
    request_body(
        content = SetTimeOffsetRequest
    ),
    responses(
        (status = StatusCode::OK, description = "Success", body = TimeResponse)
    ),
    summary = "Set time offset",
    description = "Set the difference (in seconds) between the system time and the adjusted time for Rayhunter."
))]
pub async fn set_time_offset(Json(req): Json<SetTimeOffsetRequest>) -> StatusCode {
    rayhunter::clock::set_offset(chrono::TimeDelta::seconds(req.offset_seconds));
    StatusCode::OK
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/zip/{name}",
    tag = "Recordings",
    responses(
        (status = StatusCode::OK, description = "ZIP download successful. It is possible that if the PCAP fails to convert, the same status will be returned, but the file will contain only the QMDL file.", content_type = "application/zip"),
        (status = StatusCode::NOT_FOUND, description = "Could not find file {name}"),
        (status = StatusCode::SERVICE_UNAVAILABLE, description = "QMDL file is empty, or error opening file")
    ),
    params(
        ("name" = String, Path, description = "QMDL filename to convert and download")
    ),
    summary = "Download a ZIP file",
    description = "Stream a ZIP file to the client which contains the QMDL file {name}, its NDJSON analysis report, its GPS NDJSON file (if present), and a PCAP generated from the QMDL."
))]
pub async fn get_zip(
    State(state): State<Arc<ServerState>>,
    Path(entry_name): Path<String>,
) -> Result<Response, (StatusCode, String)> {
    let qmdl_idx = entry_name.trim_end_matches(".zip").to_owned();
    let entry_index = {
        let qmdl_store = state.qmdl_store_lock.read().await;
        let (entry_index, entry) = qmdl_store.entry_for_name(&qmdl_idx).ok_or((
            StatusCode::NOT_FOUND,
            format!("couldn't find entry with name {qmdl_idx}"),
        ))?;

        if entry.qmdl_size_bytes == 0 {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "QMDL file is empty, try again in a bit!".to_string(),
            ));
        }

        entry_index
    };

    let qmdl_store_lock = state.qmdl_store_lock.clone();
    let gps_records = load_gps_records_for_entry(&state, entry_index).await;

    let (reader, writer) = duplex(8192);

    tokio::spawn(async move {
        let result: Result<(), Error> = async {
            let mut zip = ZipFileWriter::with_tokio(writer);

            // Add stored files
            for &file_kind in FileKind::ALL {
                let file_opt = {
                    let qmdl_store = qmdl_store_lock.read().await;
                    qmdl_store.open_file(entry_index, file_kind).await?
                };

                let Some(mut file) = file_opt else {
                    continue;
                };

                /*
                 * `qmdl_compressed` is always false here because even if the
                 * QMDL was already compressed, we decompress it before zipping.
                 * This is for two reasons
                 * 1. If this is the current entry, it's still being written and
                 *    lacks a GZIP footer. If we zipped up this partial .gz
                 *    file, some software might consider it damaged and refuse to
                 *    extract it.
                 * 2. Zipping an already-GZIP'd file is redundant and
                 *    inconvenient for the user.
                 */
                let zip_entry = ZipEntryBuilder::new(
                    file_kind.get_filename(&qmdl_idx, false).into(),
                    Compression::Stored,
                );
                // FuturesAsyncWriteCompatExt::compat_write because async-zip's entrystream does
                // not impl tokio's AsyncWrite, but only future's AsyncWrite. This can be removed
                // once https://github.com/Majored/rs-async-zip/pull/160 is released.
                let mut entry_writer = zip.write_entry_stream(zip_entry).await?.compat_write();

                if file_kind == FileKind::Qmdl {
                    let reader = QmdlMessageReader::new(&mut file).await?;
                    let stream = reader.into_qmdl_stream();
                    let mut reader = pin!(stream.into_async_read().compat());
                    copy(&mut reader, &mut entry_writer).await?;
                } else {
                    copy(&mut file, &mut entry_writer).await?;
                }
                entry_writer.into_inner().close().await?;
            }

            // Add PCAP file
            {
                let entry =
                    ZipEntryBuilder::new(format!("{qmdl_idx}.pcapng").into(), Compression::Stored);
                let mut entry_writer = zip.write_entry_stream(entry).await?.compat_write();

                let qmdl_file_for_pcap = {
                    let qmdl_store = qmdl_store_lock.read().await;
                    qmdl_store
                        .open_file(entry_index, FileKind::Qmdl)
                        .await?
                        .ok_or_else(|| anyhow::anyhow!("QMDL file not found"))?
                };
                let qmdl_reader = QmdlMessageReader::new(qmdl_file_for_pcap).await?;

                if let Err(e) =
                    generate_pcap_data(&mut entry_writer, qmdl_reader, gps_records).await
                {
                    // if we fail to generate the PCAP file, we should still continue and give the
                    // user the QMDL.
                    error!("Failed to generate PCAP: {e:?}");
                }

                entry_writer.into_inner().close().await?;
            }

            zip.close().await?;
            Ok(())
        }
        .await;

        if let Err(e) = result {
            error!("Error generating ZIP file: {e:?}");
        }
    });

    let headers = [(CONTENT_TYPE, "application/zip")];
    let body = Body::from_stream(ReaderStream::new(reader));
    Ok((headers, body).into_response())
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/wifi-status",
    tag = "Configuration",
    responses(
        (status = StatusCode::OK, description = "Success", body = wifi_station::WifiStatus)
    ),
    summary = "Get wifi status",
    description = "Show the status of the wifi client."
))]
pub async fn get_wifi_status(
    State(state): State<Arc<ServerState>>,
) -> Json<wifi_station::WifiStatus> {
    let status = state.wifi_status.read().await;
    Json(status.clone())
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/wifi-scan",
    tag = "Configuration",
    responses(
        (status = StatusCode::OK, description = "Scan success", body = inline(Vec<wifi_station::WifiNetwork>), content_type = "application/json"),
        (status = StatusCode::TOO_MANY_REQUESTS, description = "Scan already in progress"),
        (status = StatusCode::INTERNAL_SERVER_ERROR, description = "Scan failed"),
    ),
    summary = "Wifi SSID scan",
    description = "Poll for a list of available wifi networks. Returns an array of WifiNetwork objects."
))]
pub async fn scan_wifi(
    State(state): State<Arc<ServerState>>,
) -> Result<Json<Vec<wifi_station::WifiNetwork>>, (StatusCode, String)> {
    let _guard = state.wifi_scan_lock.try_lock().map_err(|_| {
        (
            StatusCode::TOO_MANY_REQUESTS,
            "WiFi scan already in progress".to_string(),
        )
    })?;
    let networks = wifi_station::scan_wifi_networks(wifi_station::STA_IFACE)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("WiFi scan failed: {e}"),
            )
        })?;
    Ok(Json(networks))
}

fn no_pages() -> (StatusCode, String) {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        "this needs the UI level \"Pages\"".to_string(),
    )
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/map",
    tag = "Statistics",
    responses(
        (status = StatusCode::OK, description = "Success", body = Map),
        (status = StatusCode::SERVICE_UNAVAILABLE, description = "The device's screen doesn't show pages")
    ),
    summary = "Get the map",
    description = "Show where the device has been, with the tower and signal there. Needs a phone that sends its location."
))]
pub async fn get_map(
    State(state): State<Arc<ServerState>>,
) -> Result<Json<Map>, (StatusCode, String)> {
    let live = state.live_data.as_ref().ok_or_else(no_pages)?;
    Ok(Json(Map::new(&live.lock(), std::time::Instant::now())))
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/clear-map",
    tag = "Statistics",
    responses(
        (status = StatusCode::OK, description = "Success"),
        (status = StatusCode::SERVICE_UNAVAILABLE, description = "The device's screen doesn't show pages")
    ),
    summary = "Clear the map",
    description = "Forget where the device has been. Recordings keep the locations that they have."
))]
pub async fn clear_map(State(state): State<Arc<ServerState>>) -> Result<(), (StatusCode, String)> {
    let live = state.live_data.as_ref().ok_or_else(no_pages)?;
    let mut live = live.lock();
    live.trail.clear();
    live.coverage.clear();
    Ok(())
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/modes",
    tag = "Configuration",
    responses(
        (status = StatusCode::OK, description = "Success", body = Modes),
        (status = StatusCode::SERVICE_UNAVAILABLE, description = "The device's screen doesn't show pages")
    ),
    summary = "Get modes",
    description = "Show the mode, which tells where the device is, and the places to choose from."
))]
pub async fn get_modes(
    State(state): State<Arc<ServerState>>,
) -> Result<Json<Modes>, (StatusCode, String)> {
    let live = state.live_data.as_ref().ok_or_else(no_pages)?;
    Ok(Json(Modes::new(&live.lock().places)))
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/mode",
    tag = "Configuration",
    request_body(content = Mode),
    responses(
        (status = StatusCode::OK, description = "Success", body = Modes),
        (status = StatusCode::BAD_REQUEST, description = "The name can't be used"),
        (status = StatusCode::SERVICE_UNAVAILABLE, description = "The device's screen doesn't show pages")
    ),
    summary = "Set mode",
    description = "Tell where the device is. A place with a new name is added."
))]
pub async fn set_mode(
    State(state): State<Arc<ServerState>>,
    Json(mode): Json<Mode>,
) -> Result<Json<Modes>, (StatusCode, String)> {
    let live = state.live_data.as_ref().ok_or_else(no_pages)?;
    let mut live = live.lock();
    let result = live.places.set_mode(mode, std::time::Instant::now());
    result.map_err(|err| (StatusCode::BAD_REQUEST, err.to_string()))?;
    Ok(Json(Modes::new(&live.places)))
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/forget-place/{name}",
    tag = "Configuration",
    responses(
        (status = StatusCode::OK, description = "Success", body = Modes),
        (status = StatusCode::NOT_FOUND, description = "No such place"),
        (status = StatusCode::SERVICE_UNAVAILABLE, description = "The device's screen doesn't show pages")
    ),
    params(
        ("name" = String, Path, description = "Name of the place")
    ),
    summary = "Forget a place",
    description = "Forget which towers are normal at a place. Except for Home and Work, this removes the place too."
))]
pub async fn forget_place(
    State(state): State<Arc<ServerState>>,
    Path(name): Path<String>,
) -> Result<Json<Modes>, (StatusCode, String)> {
    let live = state.live_data.as_ref().ok_or_else(no_pages)?;
    let mut live = live.lock();
    if !live.places.forget(&name, std::time::Instant::now()) {
        return Err((StatusCode::NOT_FOUND, "there's no such place".to_string()));
    }
    Ok(Json(Modes::new(&live.places)))
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/encounters",
    tag = "Statistics",
    responses(
        (status = StatusCode::OK, description = "Success", body = [Encounter])
    ),
    summary = "Get suspicious encounters",
    description = "List the connections to towers that looked like fake ones, latest first."
))]
pub async fn get_encounters(State(state): State<Arc<ServerState>>) -> Json<Vec<Encounter>> {
    let live = state.live_data.as_ref();
    Json(live.map_or_else(Vec::new, |live| live.lock().encounters.latest()))
}

#[derive(Deserialize)]
pub struct TrafficQuery {
    /// Only messages with a higher ID
    #[serde(default)]
    after: u64,
}

fn decoding_failed(err: tokio::task::JoinError) -> (StatusCode, String) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        format!("failed to decode: {err}"),
    )
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/traffic",
    tag = "Statistics",
    responses(
        (status = StatusCode::OK, description = "Success", body = TrafficList),
        (status = StatusCode::SERVICE_UNAVAILABLE, description = "The device's screen doesn't show pages")
    ),
    params(
        ("after" = Option<u64>, Query, description = "Only list messages with a higher ID")
    ),
    summary = "Get the latest messages",
    description = "List the latest messages between the device and towers, without any numbers that tell who somebody is."
))]
pub async fn get_traffic(
    State(state): State<Arc<ServerState>>,
    Query(query): Query<TrafficQuery>,
) -> Result<Json<TrafficList>, (StatusCode, String)> {
    let live = state.live_data.as_ref().ok_or_else(no_pages)?;
    let decode = live.lock().traffic.after(query.after);
    let list = tokio::task::spawn_blocking(decode).await;
    list.map(Json).map_err(decoding_failed)
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/traffic/{id}",
    tag = "Statistics",
    responses(
        (status = StatusCode::OK, description = "Success", body = TrafficDetails),
        (status = StatusCode::NOT_FOUND, description = "No longer in memory")
    ),
    params(
        ("id" = u64, Path, description = "ID of the message")
    ),
    summary = "Get all of a message",
    description = "Show everything in a message, which can include the IMSI and similar numbers."
))]
pub async fn get_traffic_details(
    State(state): State<Arc<ServerState>>,
    Path(id): Path<u64>,
) -> Result<Json<TrafficDetails>, (StatusCode, String)> {
    let live = state.live_data.as_ref();
    let decode = live.and_then(|live| live.lock().traffic.details(id));
    let decode = decode.ok_or((
        StatusCode::NOT_FOUND,
        "this message is no longer in memory".to_string(),
    ))?;
    let details = tokio::task::spawn_blocking(decode).await;
    details.map(Json).map_err(decoding_failed)
}

const MAX_TITLE_LEN: usize = 80;

#[derive(Deserialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct RecordingTitle {
    /// Empty to remove it
    pub title: String,
}

/// Makes it a single line without spaces around it, or nothing at all.
fn clean_title(title: &str) -> Option<String> {
    let title: String = title.chars().filter(|c| !c.is_control()).collect();
    let title: String = title.trim().chars().take(MAX_TITLE_LEN).collect();
    Some(title.trim_end().to_string()).filter(|title| !title.is_empty())
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/recording-title/{name}",
    tag = "Recordings",
    request_body(content = RecordingTitle),
    responses(
        (status = StatusCode::OK, description = "Success"),
        (status = StatusCode::NOT_FOUND, description = "No such recording"),
        (status = StatusCode::INTERNAL_SERVER_ERROR, description = "Failed to save the title"),
        (status = 422, description = "Failed to deserialize JSON body")
    ),
    params(
        ("name" = String, Path, description = "Name of the recording")
    ),
    summary = "Rename a recording",
    description = "Set what the recording {name} is called. Its files and {name} itself stay the same."
))]
pub async fn set_recording_title(
    State(state): State<Arc<ServerState>>,
    Path(name): Path<String>,
    Json(body): Json<RecordingTitle>,
) -> Result<(), (StatusCode, String)> {
    let mut store = state.qmdl_store_lock.write().await;
    let result = store.set_title(&name, clean_title(&body.title)).await;
    result.map_err(|err| match err {
        RecordingStoreError::NoSuchEntryError => (
            StatusCode::NOT_FOUND,
            format!("no recording with name {name}"),
        ),
        err => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("couldn't rename recording: {err}"),
        ),
    })
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/live",
    tag = "Statistics",
    responses(
        (status = StatusCode::OK, description = "Success, or null if the device's screen doesn't show pages", body = Option<Live>)
    ),
    summary = "Get what's going on right now",
    description = "Show the suspicion score, the tower in use, its signal and what happened today."
))]
pub async fn get_live(State(state): State<Arc<ServerState>>) -> Json<Option<Live>> {
    let live = state.live_data.as_ref();
    Json(live.map(|live| Live::new(&live.lock(), std::time::Instant::now())))
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/towers",
    tag = "Statistics",
    responses(
        (status = StatusCode::OK, description = "Success", body = Towers)
    ),
    summary = "Get collected towers",
    description = "List every tower that the device has used, and the times without a signal."
))]
pub async fn get_towers(State(state): State<Arc<ServerState>>) -> Json<Towers> {
    let live = state.live_data.as_ref();
    Json(live.map_or_else(Towers::default, |live| Towers::new(&live.lock())))
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/marks",
    tag = "Recordings",
    responses(
        (status = StatusCode::OK, description = "Success", body = [Mark])
    ),
    summary = "Get bookmarks",
    description = "List the moments that were bookmarked on the device or its web page, oldest first."
))]
pub async fn get_marks(State(state): State<Arc<ServerState>>) -> Json<Vec<Mark>> {
    let live = state.live_data.as_ref();
    Json(live.map_or_else(Vec::new, |live| live.lock().journal.marks().to_vec()))
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/marks",
    tag = "Recordings",
    responses(
        (status = StatusCode::OK, description = "Success", body = Mark),
        (status = StatusCode::SERVICE_UNAVAILABLE, description = "The device's screen doesn't show pages")
    ),
    summary = "Bookmark this moment",
    description = "Remember this moment, and which recording and tower it belongs to."
))]
pub async fn add_mark(
    State(state): State<Arc<ServerState>>,
) -> Result<Json<Mark>, (StatusCode, String)> {
    let live = state.live_data.as_ref().ok_or((
        StatusCode::SERVICE_UNAVAILABLE,
        "bookmarks need the UI level \"Pages\"".to_string(),
    ))?;
    Ok(Json(live.lock().mark(std::time::Instant::now())))
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/screen-settings",
    tag = "Configuration",
    responses(
        (status = StatusCode::OK, description = "Success", body = ScreenSettings)
    ),
    summary = "Get screen settings",
    description = "Show the settings of the pages on the device's screen."
))]
pub async fn get_screen_settings(State(state): State<Arc<ServerState>>) -> Json<ScreenSettings> {
    Json(state.screen_settings.get())
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/screen-settings",
    tag = "Configuration",
    request_body(content = ScreenSettings),
    responses(
        (status = StatusCode::OK, description = "Success"),
        (status = StatusCode::INTERNAL_SERVER_ERROR, description = "Failed to save the settings"),
        (status = 422, description = "Failed to deserialize JSON body")
    ),
    summary = "Set screen settings",
    description = "Change the settings of the pages on the device's screen. They apply within a second, without a restart."
))]
pub async fn set_screen_settings(
    State(state): State<Arc<ServerState>>,
    Json(settings): Json<ScreenSettings>,
) -> Result<(), (StatusCode, String)> {
    state.screen_settings.set(settings).await.map_err(|err| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to save screen settings: {err}"),
        )
    })
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/debug/display-state",
    tag = "Configuration",
    request_body(
        content = DisplayState
    ),
    responses(
        (status = StatusCode::OK, description = "Display state updated successfully"),
        (status = StatusCode::INTERNAL_SERVER_ERROR, description = "Error sending update to the display"),
        (status = StatusCode::SERVICE_UNAVAILABLE, description = "Display system not available")
    ),
    summary = "Set display state",
    description = "Change the display state (color bar or otherwise) of the device for debugging purposes."
))]
pub async fn debug_set_display_state(
    State(state): State<Arc<ServerState>>,
    Json(display_state): Json<DisplayState>,
) -> Result<(StatusCode, String), (StatusCode, String)> {
    if let Some(ui_sender) = &state.ui_update_sender {
        ui_sender.send(display_state).await.map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to send display state update".to_string(),
            )
        })?;
        Ok((
            StatusCode::OK,
            "display state updated successfully".to_string(),
        ))
    } else {
        Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "display system not available".to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::config::GpsMode;
    use async_zip::base::read::mem::ZipFileReader;
    use axum::extract::{Path, State};
    use futures::AsyncReadExt;
    use rayhunter::{
        diag::{DataType, HdlcEncapsulatedMessage, Message, MessagesContainer},
        qmdl::{QmdlMessageReader, QmdlWriter},
    };
    use tempfile::TempDir;

    async fn create_test_qmdl_store() -> (TempDir, Arc<RwLock<crate::qmdl_store::RecordingStore>>) {
        let temp_dir = TempDir::new().unwrap();
        let store_path = temp_dir.path().to_path_buf();
        let store = crate::qmdl_store::RecordingStore::create(&store_path)
            .await
            .unwrap();
        (temp_dir, Arc::new(RwLock::new(store)))
    }

    async fn create_test_entry_with_data(
        store_lock: &Arc<RwLock<crate::qmdl_store::RecordingStore>>,
        test_data: &MessagesContainer,
    ) -> String {
        let entry_name = {
            let mut store = store_lock.write().await;
            let (mut qmdl_gz_file, _analysis_file) =
                store.new_entry(GpsMode::Disabled).await.unwrap();

            let mut writer = QmdlWriter::new(&mut qmdl_gz_file);
            writer.write_container(test_data).await.unwrap();
            writer.close().await.unwrap();

            let qmdl_file_size = qmdl_gz_file.metadata().await.unwrap().len() as usize;

            let current_entry = store.current_entry.unwrap();
            let entry = &store.manifest.entries[current_entry];
            let entry_name = entry.name.clone();

            store
                .update_current_entry_qmdl_size(qmdl_file_size)
                .await
                .unwrap();
            entry_name
        };

        let mut store = store_lock.write().await;
        store.close_current_entry().await.unwrap();
        entry_name
    }

    fn create_test_server_state(
        store_lock: Arc<RwLock<crate::qmdl_store::RecordingStore>>,
    ) -> Arc<ServerState> {
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let (analysis_tx, _analysis_rx) = tokio::sync::mpsc::channel(1);

        let analysis_status = {
            let store = store_lock.try_read().unwrap();
            crate::analysis::AnalysisStatus::new(&store)
        };

        Arc::new(ServerState {
            config_path: "/tmp/test_config.toml".to_string(),
            config: Config::default(),
            qmdl_store_lock: store_lock,
            diag_device_ctrl_sender: tx,
            analysis_status_lock: Arc::new(RwLock::new(analysis_status)),
            analysis_sender: analysis_tx,
            daemon_restart_token: CancellationToken::new(),
            ui_update_sender: None,
            wifi_status: Arc::new(RwLock::new(wifi_station::WifiStatus::default())),
            screen_settings: SettingsStore::load("/tmp/test_screen.json".into()),
            live_data: None,
            network: None,
            wifi_scan_lock: tokio::sync::Mutex::new(()),
            gps_state: Arc::new(RwLock::new(None)),
            owntracks_failed: AtomicBool::new(false),
            update_status_lock: Arc::new(RwLock::new(UpdateStatus::default())),
        })
    }

    // valid HDLC encapsulated diag message generated from
    // rayhunter::diag::test::get_test_message
    fn create_test_container() -> MessagesContainer {
        MessagesContainer {
            data_type: DataType::UserSpace,
            num_messages: 1,
            messages: vec![HdlcEncapsulatedMessage {
                len: 39,
                data: vec![
                    16, 0, 32, 0, 32, 0, 192, 176, 26, 165, 245, 135, 118, 35, 2, 1, 20, 14, 48, 0,
                    160, 0, 2, 8, 0, 0, 217, 15, 5, 0, 0, 0, 0, 1, 0, 10, 13, 196, 126,
                ],
            }],
        }
    }

    #[test]
    fn test_icons() {
        for path in [
            "apple-touch-icon.png",
            "apple-touch-icon-precomposed.png",
            "apple-touch-icon-120x120.png",
            "apple-touch-icon-120x120-precomposed.png",
            "favicon.ico",
            "favicon.png",
        ] {
            let response = static_file(path);
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            assert_eq!(response.headers()[CONTENT_TYPE], "image/png", "{path}");
        }
        assert_eq!(static_file("other.png").status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn test_clean_title() {
        assert_eq!(clean_title("  Trip\n home "), Some("Trip home".to_string()));
        assert_eq!(clean_title(" \t "), None);
        assert_eq!(clean_title(&"ü".repeat(100)), Some("ü".repeat(80)));
    }

    #[tokio::test]
    async fn test_get_zip_success() {
        let (_temp_dir, store_lock) = create_test_qmdl_store().await;
        let test_qmdl_data = create_test_container();
        let entry_name = create_test_entry_with_data(&store_lock, &test_qmdl_data).await;
        let state = create_test_server_state(store_lock);

        let response = get_zip(State(state), Path(entry_name.clone()))
            .await
            .unwrap();

        let headers = response.headers();
        assert_eq!(headers.get("content-type").unwrap(), "application/zip");

        let body = response.into_body();
        let body_bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();

        let zip_reader = ZipFileReader::new(body_bytes.to_vec()).await.unwrap();
        let zip_reader_file = zip_reader.file();
        let filenames: Vec<String> = zip_reader_file
            .entries()
            .iter()
            .map(|entry| entry.filename().as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            filenames,
            vec![
                format!("{entry_name}.qmdl"),
                format!("{entry_name}.ndjson"),
                format!("{entry_name}-gps.ndjson"),
                format!("{entry_name}.pcapng"),
            ]
        );

        let mut qmdl_body = Vec::with_capacity(128);
        zip_reader
            .reader_without_entry(0)
            .await
            .unwrap()
            .read_to_end(&mut qmdl_body)
            .await
            .unwrap();
        let mut qmdl_reader = QmdlMessageReader::new(Cursor::new(qmdl_body))
            .await
            .unwrap();
        let expected_message = Message::from_hdlc(&test_qmdl_data.messages[0].data).unwrap();
        assert_eq!(
            qmdl_reader.get_next_message().await.unwrap(),
            Some(Ok(expected_message)),
        );
    }
}
