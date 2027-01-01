use std::ops::DerefMut;
use std::pin::pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};
use futures::{StreamExt, TryStreamExt, future};
use log::{debug, error, info, warn};
use rayhunter::Device;
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::gps::GpsRecord;
use tokio::sync::mpsc::{Receiver, Sender};
use tokio::sync::{RwLock, oneshot};
use tokio_stream::wrappers::LinesStream;
use tokio_util::task::TaskTracker;

use rayhunter::DeviceMetadata;
#[cfg(feature = "apidocs")]
use rayhunter::analysis::analyzer::ReportMetadata;
use rayhunter::analysis::analyzer::{AnalysisLineNormalizer, AnalyzerConfig, EventType};
use rayhunter::diag::{DataType, Message, MessagesContainer};
use rayhunter::diag_device::DiagDevice;
use rayhunter::measurements;
use rayhunter::qmdl::QmdlWriter;

use crate::analysis::{AnalysisCtrlMessage, AnalysisWriter};
use crate::cleanup::{StorageLimits, make_space};
use crate::config::GpsMode;
use crate::display;
use crate::display::encounters::cell_key;
use crate::display::live::SharedLiveData;
use crate::display::traffic::{is_personal, pcap_message, summary};
use crate::notifications::{Notification, NotificationType};
use crate::qmdl_store::{FileKind, RecordingStore, RecordingStoreError};
use crate::server::ServerState;
use crate::stats::DiskStats;

const DISK_CHECK_BYTES_INTERVAL: usize = 256 * 1024;
/// The current recording can't be deleted, so if old ones are, a new one starts
/// at this size. That's about 16 hours on the Orbic.
const MAX_RECORDING_BYTES: usize = 10 * 1024 * 1024;

pub enum DiagDeviceCtrlMessage {
    StopRecording,
    StartRecording {
        response_tx: Option<oneshot::Sender<Result<(), RecordingStoreError>>>,
    },
    DeleteEntry {
        name: String,
        response_tx: oneshot::Sender<Result<(), RecordingStoreError>>,
    },
    DeleteAllEntries {
        response_tx: oneshot::Sender<Result<(), RecordingStoreError>>,
    },
    GpsUpdate {
        lat: f64,
        lon: f64,
    },
    Exit,
}

pub struct DiagTask {
    ui_update_sender: Sender<display::DisplayState>,
    analysis_sender: Sender<AnalysisCtrlMessage>,
    analyzer_config: AnalyzerConfig,
    device: Device,
    notification_channel: tokio::sync::mpsc::Sender<Notification>,
    storage_limits: StorageLimits,
    gps_mode: GpsMode,
    gps_fixed_coords: Option<(f64, f64)>,
    state: DiagState,
    max_type_seen: EventType,
    bytes_since_space_check: usize,
    low_space_warned: bool,
    latest_packet_timestamp: Option<i64>,
    /// Set if the screen shows details
    live: Option<SharedLiveData>,
}

enum DiagState {
    Recording {
        qmdl_writer: Box<QmdlWriter<File>>,
        analysis_writer: Box<AnalysisWriter>,
    },
    Stopped,
}

fn current_name(qmdl_store: &RecordingStore) -> Option<String> {
    let (_, entry) = qmdl_store.get_current_entry()?;
    Some(entry.name.clone())
}

enum DiskSpaceCheck {
    Ok(u64),
    Warning(u64),
    Critical(u64),
    Failed,
}

fn check_disk_space(path: &std::path::Path, warning_mb: u64, critical_mb: u64) -> DiskSpaceCheck {
    match DiskStats::new(path.to_str().unwrap()) {
        Ok(stats) => {
            let available_mb = stats.available_bytes.unwrap_or(0) / 1024 / 1024;
            if available_mb < critical_mb {
                DiskSpaceCheck::Critical(available_mb)
            } else if available_mb < warning_mb {
                DiskSpaceCheck::Warning(available_mb)
            } else {
                DiskSpaceCheck::Ok(available_mb)
            }
        }
        Err(e) => {
            warn!("Failed to check disk space: {e}");
            DiskSpaceCheck::Failed
        }
    }
}

impl DiagTask {
    #[allow(clippy::too_many_arguments)]
    fn new(
        ui_update_sender: Sender<display::DisplayState>,
        analysis_sender: Sender<AnalysisCtrlMessage>,
        analyzer_config: AnalyzerConfig,
        device: Device,
        notification_channel: tokio::sync::mpsc::Sender<Notification>,
        storage_limits: StorageLimits,
        gps_mode: GpsMode,
        gps_fixed_coords: Option<(f64, f64)>,
        live: Option<SharedLiveData>,
    ) -> Self {
        Self {
            ui_update_sender,
            analysis_sender,
            analyzer_config,
            device,
            notification_channel,
            storage_limits,
            gps_mode,
            gps_fixed_coords,
            state: DiagState::Stopped,
            max_type_seen: EventType::Informational,
            bytes_since_space_check: 0,
            low_space_warned: false,
            latest_packet_timestamp: None,
            live,
        }
    }

    /// Start recording, returning an error if disk space is too low.
    async fn start(&mut self, qmdl_store: &mut RecordingStore) -> Result<(), RecordingStoreError> {
        self.max_type_seen = EventType::Informational;
        self.bytes_since_space_check = 0;
        self.low_space_warned = false;

        self.delete_old_recordings(qmdl_store).await;
        match check_disk_space(
            &qmdl_store.path,
            self.storage_limits.min_space_to_start_mb,
            self.storage_limits.min_space_to_continue_mb,
        ) {
            DiskSpaceCheck::Critical(mb) | DiskSpaceCheck::Warning(mb) => {
                return Err(RecordingStoreError::InsufficientDiskSpace(
                    mb,
                    self.storage_limits.min_space_to_start_mb,
                ));
            }
            DiskSpaceCheck::Ok(mb) => {
                info!("Starting recording with {}MB disk space available", mb);
            }
            DiskSpaceCheck::Failed => {}
        }

        self.open_recording(qmdl_store).await?;
        if let Some(live) = &self.live {
            live.lock()
                .recording_started(current_name(qmdl_store), Instant::now());
        }
        self.update_live_storage(qmdl_store);
        if let Err(e) = self
            .ui_update_sender
            .send(display::DisplayState::Recording)
            .await
        {
            warn!("couldn't send ui update message: {e}");
        }
        Ok(())
    }

    async fn open_recording(
        &mut self,
        qmdl_store: &mut RecordingStore,
    ) -> Result<(), RecordingStoreError> {
        let (qmdl_gz_file, analysis_file) = qmdl_store.new_entry(self.gps_mode).await?;

        // For fixed-mode sessions, write the configured coordinates to the storage
        // immediately so the per-session GPS is stored durably and isn't affected
        // by future config changes or GPS API calls.
        if self.gps_mode == GpsMode::Fixed
            && let Some((lat, lon)) = self.gps_fixed_coords
            && let Some((entry_idx, _)) = qmdl_store.get_current_entry()
        {
            let mut gps_file = qmdl_store
                .open_entry_gps_for_append(entry_idx)
                .await?
                .ok_or(RecordingStoreError::GpsStorageNotFound)?;

            let record = GpsRecord {
                latest_packet_timestamp: None,
                system_time: rayhunter::clock::get_adjusted_now().timestamp(),
                lat,
                lon,
            };
            let mut json = serde_json::to_vec(&record)?;
            json.push(b'\n');
            gps_file
                .write_all(&json)
                .await
                .map_err(RecordingStoreError::WriteFileError)?;
        }
        self.stop_current_recording(qmdl_store).await;
        let qmdl_writer = Box::new(QmdlWriter::new(qmdl_gz_file));
        let device_metadata = DeviceMetadata {
            home_plmn: rayhunter::sim::home_plmn(&self.device).await,
        };
        let analysis_writer =
            AnalysisWriter::new(analysis_file, &self.analyzer_config, &device_metadata)
                .await
                .map_err(RecordingStoreError::WriteFileError)?;
        self.state = DiagState::Recording {
            qmdl_writer,
            analysis_writer: Box::new(analysis_writer),
        };
        Ok(())
    }

    /// Closes the files of the current recording, optionally with a reason.
    async fn finish_recording(&mut self, qmdl_store: &mut RecordingStore, reason: Option<String>) {
        self.stop_current_recording(qmdl_store).await;
        if let Some(reason) = reason
            && let Err(e) = qmdl_store.set_current_stop_reason(reason).await
        {
            warn!("couldn't set stop reason: {e}");
        }
        if let Some((_, entry)) = qmdl_store.get_current_entry()
            && let Err(e) = self
                .analysis_sender
                .send(AnalysisCtrlMessage::RecordingFinished(
                    entry.name.to_string(),
                ))
                .await
        {
            warn!("couldn't send analysis message: {e}");
        }
        if let Err(e) = qmdl_store.close_current_entry().await {
            error!("couldn't close current entry: {e}");
        }
    }

    /// Stop recording, optionally annotating the entry with a reason.
    async fn stop(&mut self, qmdl_store: &mut RecordingStore, reason: Option<String>) {
        self.finish_recording(qmdl_store, reason).await;
        if let Some(live) = &self.live {
            live.lock().recording_stopped();
        }
        if let Err(e) = self
            .ui_update_sender
            .send(display::DisplayState::Paused)
            .await
        {
            warn!("couldn't send ui update message: {e}");
        }
    }

    /// Goes on in a new recording. The screen keeps showing earlier warnings.
    async fn continue_in_new_recording(&mut self, qmdl_store: &mut RecordingStore) {
        info!("the recording is long, starting a new one");
        self.finish_recording(qmdl_store, None).await;
        match self.open_recording(qmdl_store).await {
            Ok(()) => {
                if let Some(live) = &self.live {
                    live.lock()
                        .recording_continued(current_name(qmdl_store), Instant::now());
                }
            }
            Err(e) => {
                let reason = format!("Couldn't start the next recording: {e}");
                error!("{reason}");
                self.notification_channel
                    .send(Notification::new(NotificationType::Warning, reason, None))
                    .await
                    .ok();
                self.stop(qmdl_store, None).await;
            }
        }
    }

    async fn delete_old_recordings(&mut self, qmdl_store: &mut RecordingStore) {
        if !self.storage_limits.deletes_old() {
            return;
        }
        let Some(path) = qmdl_store.path.to_str() else {
            return;
        };
        let free = match DiskStats::new(path) {
            Ok(stats) => stats.available_bytes,
            Err(e) => {
                warn!("not deleting old recordings, as the free space is unknown: {e}");
                None
            }
        };
        let Some(free) = free else {
            return;
        };
        let bookmarked = match &self.live {
            Some(live) => live.lock().journal.marked_recordings(),
            None => vec![],
        };
        if make_space(qmdl_store, &self.storage_limits, &bookmarked, free).await > 0 {
            self.update_live_storage(qmdl_store);
        }
    }

    fn update_live_storage(&self, qmdl_store: &RecordingStore) {
        if let Some(live) = &self.live {
            let entries = &qmdl_store.manifest.entries;
            let total = entries.iter().map(|e| e.qmdl_size_bytes as u64).sum();
            let current = qmdl_store
                .get_current_entry()
                .map(|(_, entry)| entry.qmdl_size_bytes as u64);
            live.lock()
                .stored(entries.len(), total, current, Instant::now());
        }
    }

    async fn delete_entry(
        &mut self,
        qmdl_store: &mut RecordingStore,
        name: &str,
    ) -> Result<(), RecordingStoreError> {
        if qmdl_store.is_current_entry(name) {
            self.stop(qmdl_store, None).await;
        }
        let res = qmdl_store.delete_entry(name).await;
        if let Err(e) = res.as_ref() {
            error!("Error deleting QMDL entry {e}");
        }
        self.update_live_storage(qmdl_store);
        res
    }

    async fn delete_all_entries(
        &mut self,
        qmdl_store: &mut RecordingStore,
    ) -> Result<(), RecordingStoreError> {
        self.stop(qmdl_store, None).await;
        let res = qmdl_store.delete_all_entries().await;
        if let Err(e) = res.as_ref() {
            error!("Error deleting QMDL entries {e}");
        }
        self.update_live_storage(qmdl_store);
        res
    }

    async fn handle_gps_update(&mut self, qmdl_store: &RecordingStore, lat: f64, lon: f64) {
        let Some((entry_idx, _)) = qmdl_store.get_current_entry() else {
            info!("GPS update received but no recording active, not writing to storage");
            return;
        };
        let mut file = match qmdl_store.open_entry_gps_for_append(entry_idx).await {
            Ok(Some(f)) => f,
            Ok(None) => {
                error!("GPS storage not found, cannot write GPS record");
                return;
            }
            Err(e) => {
                error!("failed to open GPS storage: {e}");
                return;
            }
        };
        let record = GpsRecord {
            latest_packet_timestamp: self.latest_packet_timestamp,
            system_time: rayhunter::clock::get_adjusted_now().timestamp(),
            lat,
            lon,
        };
        let Ok(mut json) = serde_json::to_vec(&record) else {
            error!("failed to serialize GPS record");
            return;
        };
        json.push(b'\n');
        if let Err(e) = file.write_all(&json).await {
            error!("failed to write GPS record to storage: {e}");
        }
    }

    async fn stop_current_recording(&mut self, qmdl_store: &mut RecordingStore) {
        let mut state = DiagState::Stopped;
        std::mem::swap(&mut self.state, &mut state);
        if let DiagState::Recording {
            qmdl_writer,
            analysis_writer,
            ..
        } = state
        {
            match (qmdl_writer.close().await, analysis_writer.close().await) {
                (Ok(size), Ok(())) => {
                    if let Err(err) = qmdl_store.update_current_entry_qmdl_size(size).await {
                        error!("failed to update QMDL entry size while closing it: {err:?}");
                    }
                }
                (qmdl_result, analysis_result) => {
                    if let Err(err) = qmdl_result {
                        error!("failed to close QmdlWriter: {err:?}");
                    }
                    if let Err(err) = analysis_result {
                        error!("failed to close AnalysisWriter: {err:?}");
                    }
                    panic!();
                }
            }
        }
    }

    /// Makes space and splits long recordings, or stops if there's no space.
    async fn check_storage(&mut self, qmdl_store: &mut RecordingStore) {
        self.delete_old_recordings(qmdl_store).await;
        match check_disk_space(
            &qmdl_store.path,
            self.storage_limits.min_space_to_start_mb,
            self.storage_limits.min_space_to_continue_mb,
        ) {
            DiskSpaceCheck::Critical(mb) => {
                let reason = format!(
                    "Disk space critically low ({}MB free), recording stopped automatically",
                    mb
                );
                error!("{reason}");

                self.notification_channel
                    .send(Notification::new(
                        NotificationType::Warning,
                        reason.clone(),
                        None,
                    ))
                    .await
                    .ok();

                self.stop(qmdl_store, Some(reason)).await;
                return;
            }
            DiskSpaceCheck::Warning(mb) if !self.low_space_warned => {
                self.low_space_warned = true;
                warn!("Disk space low: {}MB remaining", mb);
                self.notification_channel
                    .send(Notification::new(
                        NotificationType::Warning,
                        format!("Disk space low: {}MB free", mb),
                        Some(Duration::from_secs(30)),
                    ))
                    .await
                    .ok();
            }
            _ => {}
        }
        let is_long = qmdl_store
            .get_current_entry()
            .is_some_and(|(_, entry)| entry.qmdl_size_bytes >= MAX_RECORDING_BYTES);
        if is_long && self.storage_limits.deletes_old() {
            self.continue_in_new_recording(qmdl_store).await;
        }
    }

    async fn process_container(
        &mut self,
        qmdl_store: &mut RecordingStore,
        container: MessagesContainer,
    ) {
        if container.data_type != DataType::UserSpace {
            debug!("skipping non-userspace diag messages...");
            return;
        }
        if matches!(self.state, DiagState::Recording { .. })
            && self.bytes_since_space_check >= DISK_CHECK_BYTES_INTERVAL
        {
            self.bytes_since_space_check = 0;
            self.check_storage(qmdl_store).await;
        }
        // keep track of how many bytes were written to the QMDL file so we can read
        // a valid block of data from it in the HTTP server
        if let DiagState::Recording {
            qmdl_writer,
            analysis_writer,
        } = &mut self.state
        {
            if let Err(e) = qmdl_writer.write_container(&container).await {
                let reason = format!("failed to write to QMDL (disk full?): {e}");
                error!("{reason}");
                self.stop(qmdl_store, Some(reason)).await;
                return;
            }
            if let Ok(file_size) = qmdl_writer.size().await {
                debug!(
                    "total QMDL bytes written: {}, updating manifest...",
                    file_size
                );
                if let Err(e) = qmdl_store.update_current_entry_qmdl_size(file_size).await {
                    let reason = format!("failed to update manifest (disk full?): {e}");
                    error!("{reason}");
                    self.stop(qmdl_store, Some(reason)).await;
                    return;
                }
                debug!("done!");
            }

            // Extract the latest packet timestamp from this container
            let mut latest_timestamp = None;
            let mut traffic = vec![];
            let mut encounters = vec![];
            for (index, message) in container.messages().into_iter().enumerate() {
                let Ok(message) = message else {
                    continue;
                };
                if let Message::Log { timestamp, .. } = &message {
                    latest_timestamp =
                        latest_timestamp.max(Some(timestamp.to_datetime().timestamp()));
                }
                if let Some(live) = &self.live {
                    let key = cell_key(&message);
                    let now = Instant::now();
                    if let Some((ts_ms, message)) = pcap_message(&message) {
                        if is_personal(&message) {
                            let summary = summary(ts_ms, &message);
                            encounters.extend(live.lock().add_message(key, summary, now));
                        }
                        traffic.push((index, ts_ms, message));
                    }
                    for measurement in measurements::extract(message) {
                        let ts_ms = measurement.ts_ms;
                        let mut live = live.lock();
                        live.add_measurement(measurement, now);
                        encounters.extend(live.find_encounters(ts_ms, now));
                    }
                }
            }
            if latest_timestamp.is_some() {
                self.latest_packet_timestamp = latest_timestamp;
            }

            let container_bytes: usize = container.messages.iter().map(|m| m.data.len()).sum();
            self.bytes_since_space_check += container_bytes;
            let warnings = match analysis_writer.analyze_container(container).await {
                Ok(warnings) => warnings,
                Err(e) => {
                    warn!("failed to analyze container: {e}");
                    vec![]
                }
            };
            let max_type = warnings
                .iter()
                .map(|(_, event)| event)
                .chain(&encounters)
                .map(|event| event.event_type)
                .max()
                .unwrap_or(EventType::Informational);
            self.update_live_storage(qmdl_store);
            if let Some(live) = &self.live {
                let time = rayhunter::clock::get_adjusted_now().format("%H:%M");
                for (index, ts_ms, message) in traffic {
                    let caused = warnings.iter().filter(|(at, _)| *at == index);
                    let worst = caused.max_by_key(|(_, event)| event.event_type);
                    let warning = worst.map(|(_, event)| event.clone());
                    live.lock().traffic.add(ts_ms, message, warning);
                }
                for event in encounters {
                    live.lock().list_warning(event, time.to_string());
                }
                for (_, event) in warnings {
                    live.lock().add_warning(event, time.to_string());
                }
            }

            if max_type > EventType::Informational {
                info!("a heuristic triggered on this run!");
                self.notification_channel
                    .send(Notification::new(
                        NotificationType::Warning,
                        format!("Rayhunter has detected a {:?} severity event", max_type),
                        Some(Duration::from_secs(60 * 5)),
                    ))
                    .await
                    .expect("Failed to send to notification channel");
            }

            if max_type > self.max_type_seen {
                self.max_type_seen = max_type;
                if self.max_type_seen > EventType::Informational {
                    self.ui_update_sender
                        .send(display::DisplayState::WarningDetected {
                            event_type: self.max_type_seen,
                        })
                        .await
                        .expect("couldn't send ui update message: {}");
                }
            }
        } else {
            debug!("no qmdl_writer set, continuing...");
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn run_diag_read_thread(
    task_tracker: &TaskTracker,
    device: Device,
    mut qmdl_file_rx: Receiver<DiagDeviceCtrlMessage>,
    qmdl_file_tx: Sender<DiagDeviceCtrlMessage>,
    ui_update_sender: Sender<display::DisplayState>,
    qmdl_store_lock: Arc<RwLock<RecordingStore>>,
    analysis_sender: Sender<AnalysisCtrlMessage>,
    analyzer_config: AnalyzerConfig,
    notification_channel: tokio::sync::mpsc::Sender<Notification>,
    storage_limits: StorageLimits,
    gps_mode: GpsMode,
    gps_fixed_coords: Option<(f64, f64)>,
    live: Option<SharedLiveData>,
) {
    task_tracker.spawn(async move {
        info!("Using configuration for device: {0:?}", device);
        let mut dev = DiagDevice::new(&device)
            .await?;
        dev.config_logs()
            .await?;

        let mut diag_stream = pin!(dev.as_stream().into_stream());
        let mut diag_task = DiagTask::new(
            ui_update_sender,
            analysis_sender,
            analyzer_config,
            device.clone(),
            notification_channel,
            storage_limits,
            gps_mode,
            gps_fixed_coords,
            live,
        );
        qmdl_file_tx
            .send(DiagDeviceCtrlMessage::StartRecording { response_tx: None })
            .await
            .unwrap();
        loop {
            tokio::select! {
                msg = qmdl_file_rx.recv() => {
                    match msg {
                        Some(DiagDeviceCtrlMessage::StartRecording { response_tx }) => {
                            let mut qmdl_store = qmdl_store_lock.write().await;
                            let result = diag_task.start(qmdl_store.deref_mut()).await;
                            if let Some(tx) = response_tx {
                                tx.send(result).ok();
                            }
                        },
                        Some(DiagDeviceCtrlMessage::StopRecording) => {
                            let mut qmdl_store = qmdl_store_lock.write().await;
                            diag_task.stop(qmdl_store.deref_mut(), None).await;
                        },
                        // None means all the Senders have been dropped, so it's
                        // time to go
                        Some(DiagDeviceCtrlMessage::Exit) | None => {
                            info!("Diag reader thread exiting...");
                            let mut qmdl_store = qmdl_store_lock.write().await;
                            diag_task.stop_current_recording(qmdl_store.deref_mut()).await;
                            return Ok(())
                        },
                        Some(DiagDeviceCtrlMessage::DeleteEntry { name, response_tx }) => {
                            let mut qmdl_store = qmdl_store_lock.write().await;
                            let resp = diag_task.delete_entry(qmdl_store.deref_mut(), name.as_str()).await;
                            if response_tx.send(resp).is_err() {
                                error!("Failed to send delete entry respons, receiver dropped");
                            }
                        },
                        Some(DiagDeviceCtrlMessage::DeleteAllEntries { response_tx }) => {
                            let mut qmdl_store = qmdl_store_lock.write().await;
                            let resp = diag_task.delete_all_entries(qmdl_store.deref_mut()).await;
                            if response_tx.send(resp).is_err() {
                                error!("Failed to send delete all entries respons, receiver dropped");
                            }
                        },
                        Some(DiagDeviceCtrlMessage::GpsUpdate { lat, lon }) => {
                            let qmdl_store = qmdl_store_lock.read().await;
                            diag_task.handle_gps_update(&qmdl_store, lat, lon).await;
                        },
                    }
                }
                maybe_container = diag_stream.next() => {
                    match maybe_container.unwrap() {
                        Ok(container) => {
                            let mut qmdl_store = qmdl_store_lock.write().await;
                            diag_task.process_container(qmdl_store.deref_mut(), container).await
                        },
                        Err(err) => {
                            error!("error reading diag device: {err}");
                            return Err(err);
                        }
                    }
                }
            }
        }
    });
}

/// Start recording API for web thread
#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/start-recording",
    tag = "Recordings",
    responses(
        (status = StatusCode::ACCEPTED, description = "Success"),
        (status = StatusCode::FORBIDDEN, description = "System is in debug mode"),
        (status = StatusCode::INTERNAL_SERVER_ERROR, description = "Recording action unsuccessful")
    ),
    summary = "Start recording",
    description = "Begin a new data capture."
))]
pub async fn start_recording(
    State(state): State<Arc<ServerState>>,
) -> Result<(StatusCode, String), (StatusCode, String)> {
    if state.config.debug_mode {
        return Err((StatusCode::FORBIDDEN, "server is in debug mode".to_string()));
    }

    let (response_tx, response_rx) = oneshot::channel();
    state
        .diag_device_ctrl_sender
        .send(DiagDeviceCtrlMessage::StartRecording {
            response_tx: Some(response_tx),
        })
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("couldn't send start recording message: {e}"),
            )
        })?;

    match response_rx.await {
        Ok(Ok(())) => Ok((StatusCode::ACCEPTED, "ok".to_string())),
        Ok(Err(reason)) => Err((StatusCode::INSUFFICIENT_STORAGE, reason.to_string())),
        Err(e) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to receive start recording response: {e}"),
        )),
    }
}

/// Stop recording API for web thread
#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/stop-recording",
    tag = "Recordings",
    responses(
        (status = StatusCode::ACCEPTED, description = "Success"),
        (status = StatusCode::FORBIDDEN, description = "System is in debug mode"),
        (status = StatusCode::INTERNAL_SERVER_ERROR, description = "Recording action unsuccessful")
    ),
    summary = "Stop recording",
    description = "Stop current data capture."
))]
pub async fn stop_recording(
    State(state): State<Arc<ServerState>>,
) -> Result<(StatusCode, String), (StatusCode, String)> {
    if state.config.debug_mode {
        return Err((StatusCode::FORBIDDEN, "server is in debug mode".to_string()));
    }
    state
        .diag_device_ctrl_sender
        .send(DiagDeviceCtrlMessage::StopRecording)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("couldn't send stop recording message: {e}"),
            )
        })?;
    Ok((StatusCode::ACCEPTED, "ok".to_string()))
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/delete-recording/{name}",
    tag = "Recordings",
    responses(
        (status = StatusCode::ACCEPTED, description = "Success"),
        (status = StatusCode::FORBIDDEN, description = "System is in debug mode"),
        (status = StatusCode::INTERNAL_SERVER_ERROR, description = "Delete action unsuccessful"),
        (status = StatusCode::BAD_REQUEST, description = "Bad recording name or no such recording")
    ),
    params(
        ("name" = String, Path, description = "QMDL file to delete")
    ),
    summary = "Delete recording",
    description = "Remove data capture file named {name}."
))]
pub async fn delete_recording(
    State(state): State<Arc<ServerState>>,
    Path(qmdl_name): Path<String>,
) -> Result<(StatusCode, String), (StatusCode, String)> {
    if state.config.debug_mode {
        return Err((StatusCode::FORBIDDEN, "server is in debug mode".to_string()));
    }
    let (response_tx, response_rx) = oneshot::channel();
    state
        .diag_device_ctrl_sender
        .send(DiagDeviceCtrlMessage::DeleteEntry {
            name: qmdl_name.clone(),
            response_tx,
        })
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("couldn't send delete entry message: {e}"),
            )
        })?;
    match response_rx.await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to receive delete response: {e}"),
        )
    })? {
        Ok(_) => Ok((StatusCode::ACCEPTED, "ok".to_string())),
        Err(RecordingStoreError::NoSuchEntryError) => Err((
            StatusCode::BAD_REQUEST,
            format!("no recording with name {qmdl_name}"),
        )),
        Err(e) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("couldn't delete recording: {e}"),
        )),
    }
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/delete-all-recordings",
    tag = "Recordings",
    responses(
        (status = StatusCode::ACCEPTED, description = "Success"),
        (status = StatusCode::FORBIDDEN, description = "System is in debug mode"),
        (status = StatusCode::INTERNAL_SERVER_ERROR, description = "Delete action unsuccessful")
    ),
    summary = "Delete all recordings",
    description = "Remove all saved data capture files."
))]
pub async fn delete_all_recordings(
    State(state): State<Arc<ServerState>>,
) -> Result<(StatusCode, String), (StatusCode, String)> {
    if state.config.debug_mode {
        return Err((StatusCode::FORBIDDEN, "server is in debug mode".to_string()));
    }
    let (response_tx, response_rx) = oneshot::channel();
    state
        .diag_device_ctrl_sender
        .send(DiagDeviceCtrlMessage::DeleteAllEntries { response_tx })
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("couldn't send delete all entries message: {e}"),
            )
        })?;
    match response_rx.await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to receive delete all response: {e}"),
        )
    })? {
        Ok(_) => Ok((StatusCode::ACCEPTED, "ok".to_string())),
        Err(e) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("couldn't delete recordings: {e}"),
        )),
    }
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/analysis-report/{name}",
    tag = "Recordings",
    responses(
        (status = StatusCode::OK, description = "Success", body = ReportMetadata, content_type = "application/x-ndjson"),
        (status = StatusCode::SERVICE_UNAVAILABLE, description = "No QMDL files available; start a new recording."),
        (status = StatusCode::NOT_FOUND, description = "File {name} not found")
    ),
    params(
        ("name" = String, Path, description = "QMDL file to analyze")
    ),
    summary = "Analysis report",
    description = "Download processed analysis report for QMDL file {name}, as well as the types (and versions) of analyzers used."
))]
pub async fn get_analysis_report(
    State(state): State<Arc<ServerState>>,
    Path(qmdl_name): Path<String>,
) -> Result<Response, (StatusCode, String)> {
    let qmdl_store = state.qmdl_store_lock.read().await;
    let (entry_index, _) = if qmdl_name == "live" {
        qmdl_store.get_current_entry().ok_or((
            StatusCode::SERVICE_UNAVAILABLE,
            "No QMDL data's being recorded to analyze, try starting a new recording!".to_string(),
        ))?
    } else {
        qmdl_store.entry_for_name(&qmdl_name).ok_or((
            StatusCode::NOT_FOUND,
            format!("Couldn't find QMDL entry with name \"{qmdl_name}\""),
        ))?
    };
    let analysis_file = qmdl_store
        .open_file(entry_index, FileKind::Analysis)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:?}")))?
        .ok_or((StatusCode::NOT_FOUND, "Analysis file not found".to_string()))?;

    // Read and normalize the NDJSON file
    let reader = BufReader::new(analysis_file);
    let lines_stream = LinesStream::new(reader.lines());

    let mut normalizer = AnalysisLineNormalizer::new();
    let normalized_stream = lines_stream
        .try_filter(|line| future::ready(!line.is_empty()))
        .map_ok(move |line| normalizer.normalize_line(line));

    let headers = [(CONTENT_TYPE, "application/x-ndjson")];
    let body = Body::from_stream(normalized_stream);
    Ok((headers, body).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc;

    #[tokio::test]
    async fn test_long_recording_continues_in_a_new_one() {
        for (delete_old_below_mb, expected) in [(0, 1), (1, 2)] {
            let dir = tempfile::tempdir().unwrap();
            let mut store = RecordingStore::create(dir.path()).await.unwrap();
            let (ui_tx, mut ui_rx) = mpsc::channel(8);
            let (analysis_tx, mut analysis_rx) = mpsc::channel(8);
            let (notification_tx, mut notification_rx) = mpsc::channel(8);
            let live = SharedLiveData::default();
            let mut task = DiagTask::new(
                ui_tx,
                analysis_tx,
                AnalyzerConfig::default(),
                Device::Orbic,
                notification_tx,
                StorageLimits {
                    delete_old_below_mb,
                    ..Default::default()
                },
                GpsMode::Disabled,
                None,
                Some(live.clone()),
            );
            task.start(&mut store).await.unwrap();
            assert!(matches!(
                ui_rx.try_recv(),
                Ok(display::DisplayState::Recording)
            ));
            let first = current_name(&store).unwrap();

            task.check_storage(&mut store).await;
            assert_eq!(current_name(&store).as_ref(), Some(&first));

            // recordings are named after the second in which they start
            tokio::time::sleep(Duration::from_millis(1100)).await;
            store.manifest.entries[0].qmdl_size_bytes = MAX_RECORDING_BYTES;
            task.max_type_seen = EventType::High;
            task.check_storage(&mut store).await;
            assert_eq!(store.manifest.entries.len(), expected);
            assert_eq!(store.current_entry, Some(expected - 1));
            assert!(matches!(task.state, DiagState::Recording { .. }));
            assert_eq!(
                live.lock().mark(Instant::now()).recording,
                current_name(&store)
            );
            // the screen still shows the warning
            assert_eq!(task.max_type_seen, EventType::High);
            assert!(ui_rx.try_recv().is_err());
            assert!(notification_rx.try_recv().is_err());
            match analysis_rx.try_recv() {
                Ok(AnalysisCtrlMessage::RecordingFinished(name)) => {
                    assert_eq!((name, expected), (first, 2))
                }
                _ => assert_eq!(expected, 1),
            }
        }
    }
}
