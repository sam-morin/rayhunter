//! Asks the modem which tower it uses, when the tower doesn't say so itself
//!
//! Towers identify themselves in a message that the modem only reads when it
//! comes to them. With a working SIM card it may do so before the recording
//! starts, and then stays for hours.

use std::time::{Duration, Instant};

use log::{info, warn};
use rayhunter::Device;
use rayhunter::sim::{SimError, serving_cell};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use super::live::SharedLiveData;

const TICK: Duration = Duration::from_secs(2);
/// Most towers identify themselves sooner
const WAIT_FOR: Duration = Duration::from_secs(6);
const RETRY_AFTER: Duration = Duration::from_secs(30);

pub fn run_identify_worker(
    task_tracker: &TaskTracker,
    live: SharedLiveData,
    device: Device,
    shutdown_token: CancellationToken,
) {
    task_tracker.spawn(async move {
        tokio::select! {
            _ = shutdown_token.cancelled() => {}
            _ = identify(live, device) => {}
        }
    });
}

async fn identify(live: SharedLiveData, device: Device) {
    let mut unknown = None;
    let mut last_problem = None;
    loop {
        sleep(TICK).await;
        let Some(key) = live.lock().unknown_serving(Instant::now()) else {
            unknown = None;
            continue;
        };
        match unknown {
            Some((last, since)) if last == key => {
                if Instant::now().duration_since(since) < WAIT_FOR {
                    continue;
                }
            }
            _ => {
                unknown = Some((key, Instant::now()));
                continue;
            }
        }
        let problem = match serving_cell(&device).await {
            // the modem may have moved on while it was asked
            Ok(cell) if live.lock().identified(key, &cell, Instant::now()) => {
                info!("the modem told which tower it uses");
                last_problem = None;
                continue;
            }
            Ok(_) => continue,
            Err(SimError::UnsupportedDevice) => return,
            Err(e) => e.to_string(),
        };
        if last_problem.as_ref() != Some(&problem) {
            warn!("couldn't ask the modem which tower it uses: {problem}");
        }
        last_problem = Some(problem);
        sleep(RETRY_AFTER).await;
    }
}
