//! The web page's side of the VPN and the firewall

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Html;
use serde::Deserialize;

use super::dot::DnsChange;
use super::firewall::Firewall;
use super::guest::GuestChange;
use super::hotspot::HotspotChange;
use super::{Location, NetworkControl, NetworkInfo, VpnChange};
use crate::server::ServerState;

type Answer<T> = Result<Json<T>, (StatusCode, String)>;

fn control(state: &ServerState) -> Result<&NetworkControl, (StatusCode, String)> {
    state.network.as_deref().ok_or((
        StatusCode::SERVICE_UNAVAILABLE,
        "this only works on the Orbic".to_string(),
    ))
}

fn answer<T>(result: Result<T, String>) -> Answer<T> {
    result.map(Json).map_err(|e| (StatusCode::BAD_REQUEST, e))
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/network",
    tag = "Network",
    responses(
        (status = StatusCode::OK, description = "Success", body = NetworkInfo),
        (status = StatusCode::SERVICE_UNAVAILABLE, description = "Not on this device")
    ),
    summary = "Get the VPN and the firewall",
    description = "Show the state of the VPN, who's on the hotspot and what's blocked. Keys are never included."
))]
pub async fn get_network(State(state): State<Arc<ServerState>>) -> Answer<NetworkInfo> {
    Ok(Json(control(&state)?.info().await))
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/network/vpn",
    tag = "Network",
    request_body = VpnChange,
    responses(
        (status = StatusCode::OK, description = "Success", body = NetworkInfo),
        (status = StatusCode::BAD_REQUEST, description = "Without a config file, or an unknown location")
    ),
    summary = "Change the VPN",
    description = "Turn the VPN or its kill switch on or off, switch the location, or choose those that the device's screen offers. Everything is optional."
))]
pub async fn set_vpn(
    State(state): State<Arc<ServerState>>,
    Json(change): Json<VpnChange>,
) -> Answer<NetworkInfo> {
    answer(control(&state)?.change_vpn(change).await)
}

#[derive(Deserialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct VpnConfig {
    /// What's in the file
    config: String,
    /// What to call it, if not by the name in the file
    name: Option<String>,
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/network/vpn-config",
    tag = "Network",
    request_body = VpnConfig,
    responses(
        (status = StatusCode::OK, description = "Success", body = NetworkInfo),
        (status = StatusCode::BAD_REQUEST, description = "Not a WireGuard config file")
    ),
    summary = "Add a VPN config file",
    description = "Save a WireGuard config file and switch to it. One for the same server is replaced."
))]
pub async fn add_vpn_config(
    State(state): State<Arc<ServerState>>,
    Json(file): Json<VpnConfig>,
) -> Answer<NetworkInfo> {
    answer(
        control(&state)?
            .add_vpn_config(&file.config, file.name.as_deref())
            .await,
    )
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    delete,
    path = "/api/network/vpn-config/{host}",
    tag = "Network",
    params(("host" = String, Path, description = "The server in the file")),
    responses((status = StatusCode::OK, description = "Success", body = NetworkInfo)),
    summary = "Remove a VPN config file",
    description = "Delete a config file with its key. The VPN then uses another one, or is off."
))]
pub async fn remove_vpn_config(
    State(state): State<Arc<ServerState>>,
    Path(host): Path<String>,
) -> Answer<NetworkInfo> {
    answer(control(&state)?.remove_vpn_config(&host).await)
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/network/locations",
    tag = "Network",
    responses(
        (status = StatusCode::OK, description = "Success", body = Vec<Location>),
        (status = StatusCode::BAD_REQUEST, description = "The provider didn't answer")
    ),
    summary = "Get the VPN's locations",
    description = "Ask the VPN provider for its locations. Empty if there's only the one in the config file."
))]
pub async fn get_locations(State(state): State<Arc<ServerState>>) -> Answer<Vec<Location>> {
    answer(control(&state)?.locations().await)
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/network/firewall",
    tag = "Network",
    request_body = Firewall,
    responses(
        (status = StatusCode::OK, description = "Success", body = NetworkInfo),
        (status = StatusCode::BAD_REQUEST, description = "Something in it is wrong")
    ),
    summary = "Change the firewall",
    description = "Replace everything that's blocked. It's undone after a minute, unless it's kept."
))]
pub async fn set_firewall(
    State(state): State<Arc<ServerState>>,
    Json(firewall): Json<Firewall>,
) -> Answer<NetworkInfo> {
    answer(control(&state)?.set_firewall(firewall).await)
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/network/firewall/keep",
    tag = "Network",
    responses((status = StatusCode::OK, description = "Success", body = NetworkInfo)),
    summary = "Keep the last firewall change"
))]
pub async fn keep_firewall(State(state): State<Arc<ServerState>>) -> Answer<NetworkInfo> {
    answer(control(&state)?.keep_firewall().await)
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/network/firewall/undo",
    tag = "Network",
    responses((status = StatusCode::OK, description = "Success", body = NetworkInfo)),
    summary = "Undo the last firewall change"
))]
pub async fn undo_firewall(State(state): State<Arc<ServerState>>) -> Answer<NetworkInfo> {
    answer(control(&state)?.undo_firewall().await)
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/network/hotspot",
    tag = "Network",
    request_body = HotspotChange,
    responses(
        (status = StatusCode::OK, description = "Success", body = NetworkInfo),
        (status = StatusCode::BAD_REQUEST, description = "The name or password doesn't work")
    ),
    summary = "Change the hotspot",
    description = "Turn the hotspot on or off, change its name or password, or hide the name. Everything is optional. With a new name or password, or if the name gets hidden or visible, every device has to join again, and it's undone after 5 minutes, unless it's kept."
))]
pub async fn set_hotspot(
    State(state): State<Arc<ServerState>>,
    Json(change): Json<HotspotChange>,
) -> Answer<NetworkInfo> {
    answer(control(&state)?.change_hotspot(change).await)
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/network/hotspot/keep",
    tag = "Network",
    responses(
        (status = StatusCode::OK, description = "Success", body = NetworkInfo)
    ),
    summary = "Keep the last change of the hotspot"
))]
pub async fn keep_hotspot(State(state): State<Arc<ServerState>>) -> Answer<NetworkInfo> {
    answer(control(&state)?.keep_hotspot().await)
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/network/hotspot/undo",
    tag = "Network",
    responses(
        (status = StatusCode::OK, description = "Success", body = NetworkInfo)
    ),
    summary = "Undo the last change of the hotspot"
))]
pub async fn undo_hotspot(State(state): State<Arc<ServerState>>) -> Answer<NetworkInfo> {
    answer(control(&state)?.undo_hotspot().await)
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/network/dns",
    tag = "Network",
    request_body = DnsChange,
    responses(
        (status = StatusCode::OK, description = "Success", body = NetworkInfo),
        (status = StatusCode::BAD_REQUEST, description = "Couldn't save it")
    ),
    summary = "Change the DNS",
    description = "Turn encrypted DNS on or off, or choose who looks up the names. Everything is optional."
))]
pub async fn set_dns(
    State(state): State<Arc<ServerState>>,
    Json(change): Json<DnsChange>,
) -> Answer<NetworkInfo> {
    answer(control(&state)?.change_dns(change).await)
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/network/guest",
    tag = "Network",
    request_body = GuestChange,
    responses(
        (status = StatusCode::OK, description = "Success", body = NetworkInfo),
        (status = StatusCode::BAD_REQUEST, description = "One of the settings doesn't work")
    ),
    summary = "Change the guest Wi-Fi",
    description = "Turn a second Wi-Fi for guests on or off, or change its settings. Everything is optional."
))]
pub async fn set_guest(
    State(state): State<Arc<ServerState>>,
    Json(change): Json<GuestChange>,
) -> Answer<NetworkInfo> {
    answer(control(&state)?.change_guests(change).await)
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    delete,
    path = "/api/network/guest/{mac}",
    tag = "Network",
    params(("mac" = String, Path, description = "The MAC address")),
    responses(
        (status = StatusCode::OK, description = "Success", body = NetworkInfo),
        (status = StatusCode::BAD_REQUEST, description = "No such guest")
    ),
    summary = "Send a guest back to the welcome page"
))]
pub async fn remove_guest(
    State(state): State<Arc<ServerState>>,
    Path(mac): Path<String>,
) -> Answer<NetworkInfo> {
    answer(control(&state)?.remove_guest(&mac).await)
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/network/guest/welcome",
    tag = "Network",
    responses((status = StatusCode::OK, description = "Success", content_type = "text/html")),
    summary = "See what guests see first"
))]
pub async fn preview_welcome(
    State(state): State<Arc<ServerState>>,
) -> Result<Html<String>, (StatusCode, String)> {
    Ok(Html(control(&state)?.preview_welcome(false).await))
}

/// What the button on that page leads to. It changes nothing.
pub async fn preview_online(
    State(state): State<Arc<ServerState>>,
) -> Result<Html<String>, (StatusCode, String)> {
    Ok(Html(control(&state)?.preview_welcome(true).await))
}
