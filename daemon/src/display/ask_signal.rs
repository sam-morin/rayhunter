//! Asks the modem how well it hears its tower, while data flows
//!
//! It reports its measurements on its own only while the connection is idle.
//! During a drive with a busy hotspot, that left gaps of minutes which looked
//! like there was no signal.

use std::time::{Duration, Instant};

use log::{info, warn};
use rayhunter::Device;
use rayhunter::sim::{SimError, serving_signal};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use super::live::SharedLiveData;

const ASK_EVERY: Duration = Duration::from_secs(4);
const RETRY_AFTER: Duration = Duration::from_secs(30);

pub fn run_ask_signal_worker(
    task_tracker: &TaskTracker,
    live: SharedLiveData,
    device: Device,
    shutdown_token: CancellationToken,
) {
    task_tracker.spawn(async move {
        tokio::select! {
            _ = shutdown_token.cancelled() => {}
            _ = ask(live, device) => {}
        }
    });
}

async fn ask(live: SharedLiveData, device: Device) {
    let mut last_problem = None;
    let mut is_first = true;
    loop {
        sleep(ASK_EVERY).await;
        if !live.lock().must_ask_signal(Instant::now()) {
            continue;
        }
        let problem = match serving_signal(&device).await {
            Ok(signal) => {
                if std::mem::take(&mut is_first) {
                    info!("the modem told its signal: {signal:?}");
                }
                live.lock().answered_signal(signal, Instant::now());
                last_problem = None;
                continue;
            }
            Err(SimError::UnsupportedDevice) => return,
            Err(e) => e.to_string(),
        };
        if last_problem.as_ref() != Some(&problem) {
            warn!("couldn't ask the modem for its signal: {problem}");
        }
        last_problem = Some(problem);
        sleep(RETRY_AFTER).await;
    }
}
