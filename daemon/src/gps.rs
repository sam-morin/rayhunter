use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use log::{error, info, warn};
use serde::{Deserialize, Deserializer, Serialize};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::config::GpsMode;
use crate::diag::DiagDeviceCtrlMessage;
use crate::server::ServerState;

fn deserialize_latitude<'de, D>(deserializer: D) -> Result<f64, D::Error>
where
    D: Deserializer<'de>,
{
    use serde::de;
    let v = f64::deserialize(deserializer)?;
    if !(-90.0..=90.0).contains(&v) {
        return Err(de::Error::custom(format!(
            "latitude {v} out of range [-90, 90]"
        )));
    }
    Ok(v)
}

fn deserialize_longitude<'de, D>(deserializer: D) -> Result<f64, D::Error>
where
    D: Deserializer<'de>,
{
    use serde::de;
    let v = f64::deserialize(deserializer)?;
    if !(-180.0..=180.0).contains(&v) {
        return Err(de::Error::custom(format!(
            "longitude {v} out of range [-180, 180]"
        )));
    }
    Ok(v)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct GpsData {
    #[serde(deserialize_with = "deserialize_latitude")]
    pub latitude: f64,
    #[serde(deserialize_with = "deserialize_longitude")]
    pub longitude: f64,
}

#[derive(Serialize, Deserialize)]
pub struct GpsRecord {
    /// Packet timestamp (modem clock) for correlation with captured packets.
    /// None if no packets have been received yet.
    pub latest_packet_timestamp: Option<i64>,
    /// Drift-corrected system time when this GPS fix was received
    pub system_time: i64,
    pub lat: f64,
    pub lon: f64,
}

/// Reads all GPS records from a storage NDJSON file, logging and skipping malformed lines.
pub async fn load_gps_records(file: tokio::fs::File) -> Vec<GpsRecord> {
    let reader = BufReader::new(file);
    let mut lines = reader.lines();
    let mut records = Vec::new();
    loop {
        match lines.next_line().await {
            Ok(Some(line)) => match serde_json::from_str::<GpsRecord>(&line) {
                Ok(record) => records.push(record),
                Err(e) => warn!("skipping malformed GPS storage line: {e}"),
            },
            Ok(None) => break,
            Err(e) => {
                error!("error reading GPS storage file: {e}");
                break;
            }
        }
    }
    records.sort_by_key(|r| r.latest_packet_timestamp.unwrap_or(i64::MIN));
    records
}

/// Locations that OwnTracks saved up while it couldn't reach us
const OWNTRACKS_MAX_AGE_SECS: i64 = 300;
/// Metres. Worse ones come from cell towers, which is no use for mapping those.
const OWNTRACKS_MAX_ERROR: f64 = 500.0;

/// The part of an OwnTracks message that we use, see
/// https://owntracks.org/booklet/tech/json/
#[derive(Deserialize)]
struct OwnTracksLocation {
    #[serde(flatten)]
    position: OwnTracksPosition,
    /// Unix time
    tst: i64,
    /// Metres
    acc: Option<f64>,
}

#[derive(Deserialize)]
struct OwnTracksPosition {
    #[serde(deserialize_with = "deserialize_latitude")]
    lat: f64,
    #[serde(deserialize_with = "deserialize_longitude")]
    lon: f64,
}

/// Returns why, if there's nothing to use in the message.
fn parse_owntracks(body: &[u8], now: i64) -> Result<GpsData, String> {
    let message: serde_json::Value =
        serde_json::from_slice(body).map_err(|_| "it isn't JSON".to_string())?;
    match message.get("_type").and_then(|kind| kind.as_str()) {
        Some("location") => {}
        Some("encrypted") => return Err("it's encrypted, remove the secret key".to_string()),
        _ => return Err("it isn't a location".to_string()),
    }
    let location: OwnTracksLocation =
        serde_json::from_value(message).map_err(|_| "the location is incomplete".to_string())?;
    // our own clock may be far behind, so a location from the future is fine
    let age = now.saturating_sub(location.tst);
    if age > OWNTRACKS_MAX_AGE_SECS {
        return Err(format!("the location is {age} seconds old"));
    }
    if let Some(acc) = location.acc.filter(|acc| *acc > OWNTRACKS_MAX_ERROR) {
        return Err(format!("the location is only precise to {acc:.0} m"));
    }
    Ok(GpsData {
        latitude: location.position.lat,
        longitude: location.position.lon,
    })
}

/// Submit GPS coordinates
#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/gps",
    tag = "Configuration",
    request_body = GpsData,
    responses(
        (status = StatusCode::OK, description = "GPS data accepted"),
        (status = StatusCode::FORBIDDEN, description = "GPS API endpoint is disabled"),
        (status = StatusCode::INTERNAL_SERVER_ERROR, description = "Failed to send GPS update")
    ),
    summary = "Submit GPS coordinates",
    description = "Submit GPS coordinates from an external source (e.g. a phone app). Requires gps_mode to be set to 'Api' in configuration. latitude is in decimal degrees from -90 to 90, longitude is in decimal degrees from -180 to 180. The timestamp is derived from the most recent packet's modem timestamp."
))]
pub async fn post_gps(
    State(state): State<Arc<ServerState>>,
    Json(gps_data): Json<GpsData>,
) -> Result<StatusCode, (StatusCode, String)> {
    check_enabled(&state)?;
    use_location(&state, gps_data).await?;
    Ok(StatusCode::OK)
}

/// Submit a location from the OwnTracks app
#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/gps/owntracks",
    tag = "Configuration",
    request_body(content = String, description = "An OwnTracks message", content_type = "application/json"),
    responses(
        (status = StatusCode::OK, description = "Message accepted, or ignored as it isn't a recent and precise location"),
        (status = StatusCode::FORBIDDEN, description = "GPS API endpoint is disabled"),
        (status = StatusCode::INTERNAL_SERVER_ERROR, description = "Failed to send GPS update")
    ),
    summary = "Submit a location from OwnTracks",
    description = "The URL to enter in the OwnTracks phone app, in HTTP mode. Requires gps_mode to be set to 'Api' in configuration."
))]
pub async fn post_owntracks(
    State(state): State<Arc<ServerState>>,
    body: Bytes,
) -> Result<Json<Vec<()>>, (StatusCode, String)> {
    check_enabled(&state)?;
    let now = rayhunter::clock::get_adjusted_now().timestamp();
    // the app sends anything that isn't accepted again and again
    match parse_owntracks(&body, now) {
        Ok(gps_data) => {
            let mut is_first = state.gps_state.read().await.is_none();
            is_first |= state.owntracks_failed.swap(false, Ordering::Relaxed);
            if is_first {
                info!("got a location from OwnTracks");
            }
            use_location(&state, gps_data).await?;
        }
        // it may be the same reason hundreds of times
        Err(reason) => {
            if !state.owntracks_failed.swap(true, Ordering::Relaxed) {
                info!("ignored a message from OwnTracks, as {reason}");
            }
        }
    }
    Ok(Json(vec![]))
}

fn check_enabled(state: &ServerState) -> Result<(), (StatusCode, String)> {
    if state.config.gps_mode != GpsMode::Api {
        return Err((
            StatusCode::FORBIDDEN,
            "GPS API endpoint is disabled. Set gps_mode to API endpoint in configuration."
                .to_string(),
        ));
    }
    Ok(())
}

async fn use_location(state: &ServerState, gps_data: GpsData) -> Result<(), (StatusCode, String)> {
    if let Some(live) = &state.live_data {
        let now = std::time::Instant::now();
        let mut live = live.lock();
        live.places
            .located(gps_data.latitude, gps_data.longitude, now);
    }

    // Update in-memory state for GET /api/gps
    let mut gps = state.gps_state.write().await;
    *gps = Some(gps_data.clone());
    drop(gps);

    // Send to DiagTask to write to storage with packet timestamp
    state
        .diag_device_ctrl_sender
        .send(DiagDeviceCtrlMessage::GpsUpdate {
            lat: gps_data.latitude,
            lon: gps_data.longitude,
        })
        .await
        .map_err(|e| {
            error!("failed to send GPS update: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("failed to send GPS update: {e}"),
            )
        })?;

    Ok(())
}

/// Get the current GPS coordinates
#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/gps",
    tag = "Configuration",
    responses(
        (status = StatusCode::OK, description = "Current GPS data", body = GpsData),
        (status = StatusCode::NOT_FOUND, description = "No GPS data available")
    ),
    summary = "Get current GPS coordinates",
    description = "Returns the most recently submitted GPS coordinates. Returns 404 if no coordinates have been submitted yet this session."
))]
pub async fn get_gps(State(state): State<Arc<ServerState>>) -> Result<Json<GpsData>, StatusCode> {
    let gps = state.gps_state.read().await;
    match gps.as_ref() {
        Some(data) => Ok(Json(data.clone())),
        None => Err(StatusCode::NOT_FOUND),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_owntracks() {
        let parse = |json: &str| {
            let gps = parse_owntracks(json.as_bytes(), 1000).ok()?;
            Some((gps.latitude, gps.longitude))
        };
        let good =
            r#"{"_type":"location","tid":"me","lat":40.5,"lon":-75,"tst":990,"acc":12,"batt":80}"#;
        assert_eq!(parse(good), Some((40.5, -75.0)));
        assert_eq!(
            parse(&good.replace(r#","acc":12"#, "")),
            Some((40.5, -75.0))
        );
        // our clock can be behind
        assert!(parse(&good.replace("990", "99999999")).is_some());
        assert_eq!(parse(&good.replace("990", "100")), None);
        assert_eq!(parse(&good.replace("12", "2000")), None);
        assert_eq!(parse(&good.replace("40.5", "95")), None);
        assert_eq!(parse(r#"{"_type":"status"}"#), None);
        assert_eq!(parse("nonsense"), None);
    }
}
