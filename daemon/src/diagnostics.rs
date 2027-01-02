//! What the web page shows about the device itself, and restarting it

use std::io::SeekFrom;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use log::{error, info, warn};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::process::Command;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::diag::DiagDeviceCtrlMessage;
use crate::server::ServerState;

const LOG_PATH: &str = "/data/rayhunter/rayhunter.log";
/// At most this much of the log is sent at once
const LOG_PART_BYTES: u64 = 256 * 1024;
const PATIENCE: Duration = Duration::from_secs(3);
/// How long the recording may take to end before a reboot
const STOP_WITHIN: Duration = Duration::from_secs(10);

static STARTED: LazyLock<(Instant, u64)> = LazyLock::new(|| {
    let since_epoch = SystemTime::now().duration_since(UNIX_EPOCH);
    let millis = since_epoch.unwrap_or_default().as_millis() as u64;
    (Instant::now(), millis)
});

/// Remembers when Rayhunter started, so it must be called then.
pub fn init() {
    LazyLock::force(&STARTED);
}

/// Time since the start in ticks. They only ever increase, so the difference
/// between two of these tells how busy it was meanwhile.
#[derive(Debug, PartialEq, Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct Cpu {
    pub busy: u64,
    pub total: u64,
}

#[derive(Debug, PartialEq, Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct Memory {
    pub total_kb: u64,
    /// What programs could still get
    pub available_kb: u64,
}

/// The Wi-Fi network that the device joined
#[derive(Debug, PartialEq, Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct JoinedWifi {
    pub mhz: u32,
    pub signal_dbm: Option<i32>,
}

/// Anything that the device can't tell is null
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct Diagnostics {
    /// Since the device started
    pub uptime_secs: u64,
    /// Since Rayhunter started
    pub rayhunter_secs: u64,
    pub cpu: Option<Cpu>,
    pub memory: Option<Memory>,
    /// Of the hottest sensor in the chip
    pub temperature_c: Option<f32>,
    pub wifi: Option<JoinedWifi>,
    pub hotspot_channel: Option<u8>,
}

fn parse_cpu(stat: &str) -> Option<Cpu> {
    let line = stat.lines().find_map(|line| line.strip_prefix("cpu "))?;
    // what comes after these is part of others
    let ticks: Vec<u64> = line
        .split_whitespace()
        .take(8)
        .map_while(|n| n.parse().ok())
        .collect();
    let total = ticks.iter().sum();
    let idle = ticks.get(3)? + ticks.get(4).unwrap_or(&0);
    Some(Cpu {
        busy: total - idle,
        total,
    })
}

fn parse_memory(meminfo: &str) -> Option<Memory> {
    let value = |key| {
        let line = meminfo.lines().find_map(|line| line.strip_prefix(key))?;
        line.split_whitespace().next()?.parse::<u64>().ok()
    };
    // old kernels don't have it
    let estimate = || Some(value("MemFree:")? + value("Cached:")?);
    Some(Memory {
        total_kb: value("MemTotal:")?,
        available_kb: value("MemAvailable:").or_else(estimate)?,
    })
}

fn parse_uptime(uptime: &str) -> Option<u64> {
    let secs: f64 = uptime.split_whitespace().next()?.parse().ok()?;
    Some(secs as u64)
}

/// In degrees or in thousandths of them, depending on the sensor
fn parse_temperature(kind: &str, value: &str) -> Option<f32> {
    if !kind.starts_with("tsens") && !kind.contains("cpu") {
        return None;
    }
    let value: f32 = value.trim().parse().ok()?;
    let degrees = if value > 1000.0 {
        value / 1000.0
    } else {
        value
    };
    // others aren't connected
    (1.0..=125.0).contains(&degrees).then_some(degrees)
}

async fn read_temperature(zones: &Path) -> Option<f32> {
    let mut hottest = None;
    let mut entries = tokio::fs::read_dir(zones).await.ok()?;
    while let Ok(Some(entry)) = entries.next_entry().await {
        let read = async |name| {
            let text = tokio::fs::read_to_string(entry.path().join(name)).await;
            text.unwrap_or_default()
        };
        let degrees = parse_temperature(&read("type").await, &read("temp").await);
        hottest = degrees.into_iter().chain(hottest).reduce(f32::max);
    }
    hottest
}

fn parse_link(link: &str) -> Option<JoinedWifi> {
    let value = |key| {
        let line = link.lines().find_map(|line| line.trim().strip_prefix(key));
        line?.split_whitespace().next()
    };
    Some(JoinedWifi {
        mhz: value("freq:")?.split('.').next()?.parse().ok()?,
        signal_dbm: value("signal:").and_then(|signal| signal.parse().ok()),
    })
}

fn parse_hotspot(status: &str) -> Option<u8> {
    let value = |key| status.lines().find_map(|line| line.strip_prefix(key));
    if value("state=")? != "ENABLED" {
        return None;
    }
    value("channel=")?.parse().ok().filter(|c| *c > 0)
}

async fn run(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(PATIENCE, output).await.ok()?.ok()?;
    let is_fine = output.status.success();
    is_fine.then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/diagnostics",
    tag = "Statistics",
    responses(
        (status = StatusCode::OK, description = "Success", body = Diagnostics)
    ),
    summary = "Device diagnostics",
    description = "How busy and how hot the device is, and the state of its Wi-Fi."
))]
pub async fn get_diagnostics() -> Json<Diagnostics> {
    let read = async |path| tokio::fs::read_to_string(path).await.unwrap_or_default();
    let (link, hotspot) = tokio::join!(
        run("iw", &["dev", wifi_station::STA_IFACE, "link"]),
        run("hostapd_cli", &["-p", "/tmp", "-i", "wlan0", "status"]),
    );
    let rayhunter_secs = STARTED.0.elapsed().as_secs();
    Json(Diagnostics {
        uptime_secs: parse_uptime(&read("/proc/uptime").await).unwrap_or(rayhunter_secs),
        rayhunter_secs,
        cpu: parse_cpu(&read("/proc/stat").await),
        memory: parse_memory(&read("/proc/meminfo").await),
        temperature_c: read_temperature(Path::new("/sys/class/thermal")).await,
        wifi: link.as_deref().and_then(parse_link),
        hotspot_channel: hotspot.as_deref().and_then(parse_hotspot),
    })
}

#[derive(Deserialize)]
pub struct LogPosition {
    /// The `next` of the part before
    #[serde(default)]
    from: u64,
    /// The `session` of the part before
    session: Option<u64>,
}

/// Whole lines of the log
#[derive(Debug, PartialEq, Serialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct LogPart {
    /// Changes when Rayhunter starts again, with a new log
    pub session: u64,
    /// Where this starts. That's not where it was asked for if the log is
    /// another one, or too long.
    pub from: u64,
    /// Where the next part starts
    pub next: u64,
    pub text: String,
}

async fn read_log_part(path: &Path, from: u64) -> std::io::Result<(u64, u64, String)> {
    let mut file = tokio::fs::File::open(path).await?;
    let len = file.metadata().await?.len();
    let mut from = if from > len { 0 } else { from };
    let is_cut = len - from > LOG_PART_BYTES;
    if is_cut {
        from = len - LOG_PART_BYTES;
    }
    file.seek(SeekFrom::Start(from)).await?;
    let mut bytes = Vec::new();
    file.take(LOG_PART_BYTES).read_to_end(&mut bytes).await?;
    let line_end = |bytes: &[u8]| bytes.iter().position(|b| *b == b'\n').map(|i| i + 1);
    if is_cut && let Some(start) = line_end(&bytes) {
        bytes.drain(..start);
        from += start as u64;
    }
    // the last line may not be complete yet
    let end = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    bytes.truncate(end);
    // a sudden power loss can leave garbage in the file
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Ok((from, from + end as u64, text))
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/log/tail",
    tag = "Statistics",
    params(
        ("from" = Option<u64>, Query, description = "The `next` of the part before"),
        ("session" = Option<u64>, Query, description = "The `session` of the part before")
    ),
    responses(
        (status = StatusCode::OK, description = "Success", body = LogPart),
        (status = StatusCode::INTERNAL_SERVER_ERROR, description = "Could not read the log")
    ),
    summary = "Follow the log",
    description = "Get what was added to the device log since the last time."
))]
pub async fn get_log_tail(
    Query(position): Query<LogPosition>,
) -> Result<Json<LogPart>, (StatusCode, String)> {
    let session = STARTED.1;
    let is_same = position.session == Some(session);
    let from = if is_same { position.from } else { 0 };
    let (from, next, text) = read_log_part(Path::new(LOG_PATH), from)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(LogPart {
        session,
        from,
        next,
        text,
    }))
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/log/kernel",
    tag = "Statistics",
    responses(
        (status = StatusCode::OK, description = "Success", content_type = "text/plain"),
        (status = StatusCode::INTERNAL_SERVER_ERROR, description = "Could not run dmesg")
    ),
    summary = "Display kernel log",
    description = "Get the latest messages of the device's kernel in plaintext."
))]
pub async fn get_kernel_log() -> Result<String, (StatusCode, String)> {
    run("dmesg", &[]).await.ok_or((
        StatusCode::INTERNAL_SERVER_ERROR,
        "couldn't read the kernel's log".to_string(),
    ))
}

/// As JSON, so that other websites can't make a browser send it
#[derive(Deserialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct RebootRequest {
    /// Must be true
    confirm: bool,
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/reboot",
    tag = "Configuration",
    request_body(
        content = RebootRequest
    ),
    responses(
        (status = StatusCode::ACCEPTED, description = "The device is about to restart"),
        (status = StatusCode::BAD_REQUEST, description = "Not confirmed"),
        (status = StatusCode::FORBIDDEN, description = "System is in debug mode"),
        (status = StatusCode::CONFLICT, description = "It's already about to restart")
    ),
    summary = "Restart the device",
    description = "End the recording and restart the whole device."
))]
pub async fn reboot(
    State(state): State<Arc<ServerState>>,
    Json(request): Json<RebootRequest>,
) -> Result<(StatusCode, String), (StatusCode, String)> {
    let refuse = |status, text: &str| Err((status, text.to_string()));
    if state.config.debug_mode {
        return refuse(StatusCode::FORBIDDEN, "server is in debug mode");
    }
    if !request.confirm {
        return refuse(StatusCode::BAD_REQUEST, "it isn't confirmed");
    }
    if !start_reboot(state) {
        return refuse(StatusCode::CONFLICT, "it's already rebooting");
    }
    info!("rebooting, as the web page asked for");
    Ok((StatusCode::ACCEPTED, "rebooting".to_string()))
}

/// Restarts the device whenever someone holds its buttons for that.
pub fn run_reboot_worker(
    task_tracker: &TaskTracker,
    state: Arc<ServerState>,
    wants_reboot: Arc<Notify>,
    shutdown_token: CancellationToken,
) {
    task_tracker.spawn(async move {
        loop {
            tokio::select! {
                _ = shutdown_token.cancelled() => break,
                _ = wants_reboot.notified() => {
                    if state.config.debug_mode {
                        warn!("not rebooting, as it's in debug mode");
                    } else if start_reboot(state.clone()) {
                        info!("rebooting, as both buttons were held");
                    }
                }
            }
        }
    });
}

/// Returns false if that's already going on.
fn start_reboot(state: Arc<ServerState>) -> bool {
    static IS_REBOOTING: AtomicBool = AtomicBool::new(false);
    if IS_REBOOTING.swap(true, Ordering::Relaxed) {
        return false;
    }
    tokio::spawn(async move {
        // the web page gets its answer first
        tokio::time::sleep(Duration::from_millis(500)).await;
        let was_recording = end_recording(&state).await;
        if let Err(e) = restart_device().await {
            error!("couldn't reboot: {e}");
            if was_recording {
                let start = DiagDeviceCtrlMessage::StartRecording { response_tx: None };
                let _ = state.diag_device_ctrl_sender.send(start).await;
            }
            IS_REBOOTING.store(false, Ordering::Relaxed);
        }
    });
    true
}

/// Returns whether there was one. It doesn't keep the device from restarting.
async fn end_recording(state: &ServerState) -> bool {
    let is_recording = async || state.qmdl_store_lock.read().await.current_entry.is_some();
    let was_recording = is_recording().await;
    let end = async {
        let stop = DiagDeviceCtrlMessage::StopRecording;
        let _ = state.diag_device_ctrl_sender.send(stop).await;
        while is_recording().await {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    if was_recording && tokio::time::timeout(STOP_WITHIN, end).await.is_err() {
        warn!("the recording doesn't end, rebooting anyway");
    }
    was_recording
}

async fn restart_device() -> Result<(), String> {
    // SAFETY: it has no arguments, and always succeeds
    tokio::task::spawn_blocking(|| unsafe { libc::sync() })
        .await
        .map_err(|e| e.to_string())?;
    let output = Command::new("reboot")
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        let problem = String::from_utf8_lossy(&output.stderr);
        return Err(format!("{}: {}", output.status, problem.trim()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cpu() {
        let stat = "cpu  100 5 50 800 20 3 7 0 9 9\ncpu0 1 1 1 1\nintr 5\n";
        let expected = Cpu {
            busy: 165,
            total: 985,
        };
        assert_eq!(parse_cpu(stat), Some(expected));
        assert_eq!(parse_cpu("cpu  1 2\n"), None);
        assert_eq!(parse_cpu(""), None);
    }

    #[test]
    fn test_memory() {
        let info = "MemTotal:  163738 kB\nMemFree:  9000 kB\nBuffers: 1 kB\nCached: 30000 kB\n";
        let memory = |available_kb| {
            Some(Memory {
                total_kb: 163738,
                available_kb,
            })
        };
        assert_eq!(parse_memory(info), memory(39000));
        let newer = format!("{info}MemAvailable: 42000 kB\n");
        assert_eq!(parse_memory(&newer), memory(42000));
        assert_eq!(parse_memory(""), None);
        assert_eq!(parse_uptime("123.45 99.0\n"), Some(123));
    }

    #[tokio::test]
    async fn test_temperature() {
        assert_eq!(parse_temperature("tsens_tz_sensor0\n", "41\n"), Some(41.0));
        assert_eq!(parse_temperature("cpu-thermal\n", "41500\n"), Some(41.5));
        for (kind, value) in [("battery", "30"), ("tsens", "-40"), ("tsens", "x")] {
            assert_eq!(parse_temperature(kind, value), None);
        }
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(read_temperature(folder.path()).await, None);
        for (name, temp) in [("zone0", "40"), ("zone1", "44"), ("zone2", "")] {
            let zone = folder.path().join(name);
            std::fs::create_dir(&zone).unwrap();
            std::fs::write(zone.join("type"), "tsens_tz_sensor\n").unwrap();
            std::fs::write(zone.join("temp"), temp).unwrap();
        }
        assert_eq!(read_temperature(folder.path()).await, Some(44.0));
    }

    #[test]
    fn test_wifi() {
        let link = "Connected to x (on wlan1)\n\tSSID: signal: 5\n\tfreq: 2437.0\n\
                    \tsignal: -56 dBm\n";
        let wifi = parse_link(link).unwrap();
        assert_eq!((wifi.mhz, wifi.signal_dbm), (2437, Some(-56)));
        assert_eq!(parse_link("Not connected.\n"), None);

        assert_eq!(parse_hotspot("state=ENABLED\nchannel=6\n"), Some(6));
        assert_eq!(parse_hotspot("state=HT_SCAN\nchannel=6\n"), None);
        assert_eq!(parse_hotspot("Failed to connect\n"), None);
    }

    #[tokio::test]
    async fn test_log_parts() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("log");
        assert!(read_log_part(&path, 0).await.is_err());
        let part = async |from| read_log_part(&path, from).await.unwrap();

        std::fs::write(&path, "one\ntwo\nthr").unwrap();
        assert_eq!(part(0).await, (0, 8, "one\ntwo\n".to_string()));
        assert_eq!(part(8).await, (8, 8, String::new()));
        std::fs::write(&path, "one\ntwo\nthree\n").unwrap();
        assert_eq!(part(8).await, (8, 14, "three\n".to_string()));
        // a new log
        std::fs::write(&path, "new\n").unwrap();
        assert_eq!(part(14).await, (0, 4, "new\n".to_string()));

        // only the end of a long one, in whole lines
        let long = "0123456789\n".repeat(30_000);
        std::fs::write(&path, &long).unwrap();
        let (from, next, text) = part(0).await;
        assert!(from > 0 && from % 11 == 0 && next == long.len() as u64);
        assert_eq!(text.len() as u64, next - from);
    }
}
