//! Looks for Wi-Fi networks nearby now and then, which tell where the device is.

use std::sync::Arc;
use std::time::{Duration, Instant};

use log::{info, warn};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use wifi_station::WifiState;

use crate::server::ServerState;

const SCAN_EVERY: Duration = Duration::from_secs(5 * 60);
/// While connected, the network already tells the place
const SCAN_EVERY_CONNECTED: Duration = Duration::from_secs(30 * 60);
/// Lets the Wi-Fi client start in peace
const FIRST_SCAN_AFTER: Duration = Duration::from_secs(90);
const CHECK_EVERY: Duration = Duration::from_secs(15);
const GIVE_UP_AFTER: Duration = Duration::from_secs(30);

fn is_due(state: WifiState, knows_place: bool, since_last: Duration) -> bool {
    match state {
        // the network may be a phone's hotspot, which says nothing
        WifiState::Connected if knows_place => since_last >= SCAN_EVERY_CONNECTED,
        WifiState::Connected | WifiState::Failed | WifiState::Disabled => since_last >= SCAN_EVERY,
        // never get in the way of connecting or repairing
        WifiState::Connecting | WifiState::Recovering | WifiState::DataPathDead => false,
    }
}

pub fn run_place_scan_worker(
    task_tracker: &TaskTracker,
    server: Arc<ServerState>,
    shutdown_token: CancellationToken,
) {
    let Some(live) = server.live_data.clone() else {
        return;
    };
    task_tracker.spawn(async move {
        let mut last_scan: Option<Instant> = None;
        let started = Instant::now();
        let mut was_ok = true;
        loop {
            tokio::select! {
                _ = shutdown_token.cancelled() => return,
                _ = tokio::time::sleep(CHECK_EVERY) => {}
            }
            if started.elapsed() < FIRST_SCAN_AFTER {
                continue;
            }
            let state = server.wifi_status.read().await.state;
            let knows_place = live
                .lock()
                .places
                .current()
                .is_some_and(|place| !place.is_moving() && !place.networks.is_empty());
            let since_last = last_scan.map_or(Duration::MAX, |at| at.elapsed());
            if !is_due(state, knows_place, since_last) {
                continue;
            }
            // someone is scanning on the web page
            let Ok(_guard) = server.wifi_scan_lock.try_lock() else {
                continue;
            };
            last_scan = Some(Instant::now());
            let scan = wifi_station::scan_wifi_networks(wifi_station::STA_IFACE);
            let result = tokio::select! {
                _ = shutdown_token.cancelled() => return,
                result = tokio::time::timeout(GIVE_UP_AFTER, scan) => result,
            };
            let is_ok = match result {
                Ok(Ok(networks)) if !networks.is_empty() => {
                    let names = networks.into_iter().map(|network| network.ssid).collect();
                    live.lock().places.scanned(names, Instant::now());
                    true
                }
                _ => false,
            };
            // no networks at all is normal in some places, so don't fill the log
            if is_ok != was_ok {
                if is_ok {
                    info!("found Wi-Fi networks nearby again");
                } else {
                    warn!("couldn't find any Wi-Fi networks nearby");
                }
                was_ok = is_ok;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_due() {
        let minutes = |m: u64| Duration::from_secs(m * 60);
        assert!(is_due(WifiState::Connected, false, minutes(5)));
        assert!(!is_due(WifiState::Connected, true, minutes(29)));
        assert!(is_due(WifiState::Failed, true, minutes(5)));
        assert!(!is_due(WifiState::Recovering, false, Duration::MAX));
    }
}
