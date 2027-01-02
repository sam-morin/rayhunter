pub mod analysis;
pub mod battery;
pub mod cleanup;
pub mod config;
pub mod crypto_provider;
pub mod diag;
pub mod diagnostics;
pub mod display;
pub mod error;
pub mod gps;
pub mod http_client;
pub mod key_input;
pub mod log_limit;
pub mod measurements;
pub mod network;
pub mod notifications;
pub mod pcap;
pub mod place_scan;
pub mod qmdl_store;
pub mod server;
pub mod stats;
pub mod update;
pub mod webdav;

#[cfg(feature = "apidocs")]
use utoipa::OpenApi;

// Add anotated paths to api docs
#[cfg(feature = "apidocs")]
#[derive(OpenApi)]
#[openapi(
    info(
        description = "OpenAPI documentation for Rayhunter daemon\n\n**Note:** API endpoints are subject to change as needs arise, though we will try to keep them as stable as possible and notify about breaking changes in the changelogs for new versions.\n\nNo endpoints require any authentication. To use the in-browser execution on this page, you may need to disable CORS temporarily for your browser.",
        license(
            name = "GNU General Public License v3.0",
            url = "https://github.com/EFForg/rayhunter/blob/main/LICENSE"
        )
    ),
    paths(
        pcap::get_pcap,
        measurements::get_measurements,
        server::get_qmdl,
        server::get_zip,
        stats::get_system_stats,
        stats::get_qmdl_manifest,
        stats::get_update_status,
        stats::get_log,
        stats::get_previous_log,
        diagnostics::get_log_tail,
        diagnostics::get_kernel_log,
        diagnostics::get_diagnostics,
        diagnostics::reboot,
        diag::start_recording,
        diag::stop_recording,
        diag::delete_recording,
        diag::delete_all_recordings,
        diag::get_analysis_report,
        analysis::get_analysis_status,
        analysis::start_analysis,
        server::get_config,
        server::set_config,
        server::set_recording_title,
        server::get_live,
        server::get_encounters,
        server::get_modes,
        network::api::get_network,
        network::api::set_vpn,
        network::api::add_vpn_config,
        network::api::remove_vpn_config,
        network::api::get_locations,
        network::api::set_firewall,
        network::api::keep_firewall,
        network::api::undo_firewall,
        network::api::set_hotspot,
        network::api::keep_hotspot,
        network::api::undo_hotspot,
        network::api::set_dns,
        network::api::set_guest,
        network::api::remove_guest,
        network::api::preview_welcome,
        server::get_map,
        server::clear_map,
        server::set_mode,
        server::forget_place,
        server::get_traffic,
        server::get_traffic_details,
        server::get_towers,
        server::get_marks,
        server::add_mark,
        server::get_screen_settings,
        server::set_screen_settings,
        display::layout_api::get_layout,
        display::layout_api::set_layout,
        display::layout_api::show_page,
        display::layout_api::preview_page,
        server::get_analyzers,
        server::test_notification,
        server::get_time,
        server::set_time_offset,
        server::debug_set_display_state,
        gps::post_gps,
        gps::post_owntracks,
        gps::get_gps
    ),
    servers(
        (
            url = "http://localhost:8080",
            description = "ADB port bridge"
        ),
        (
            url = "http://192.168.1.1:8080",
            description = "Orbic WiFi GUI"
        ),
        (
            url = "http://192.168.0.1:8080",
            description = "TPLink WiFi GUI"
        ),
    )
)]
pub struct ApiDocs;

#[cfg(feature = "apidocs")]
impl ApiDocs {
    pub fn generate() -> String {
        ApiDocs::openapi().to_pretty_json().unwrap()
    }
}
