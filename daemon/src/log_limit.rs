//! Keeps the daemon's own log from filling the storage.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::time::Duration;

use log::{info, warn};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

const MAX_BYTES: u64 = 1024 * 1024;
const CHECK_EVERY: Duration = Duration::from_secs(60);

/// The file that a file descriptor writes to, if it's one
fn file_of(fd: RawFd) -> Option<PathBuf> {
    let path = std::fs::read_link(format!("/proc/self/fd/{fd}")).ok()?;
    path.is_file().then_some(path)
}

fn previous(log: &Path) -> PathBuf {
    let mut path = log.as_os_str().to_owned();
    path.push(".old");
    path.into()
}

/// Once the log is too long, renames it and makes `fds` write to a new one.
/// The startup script uses the same name for the log from before a restart.
fn limit(log: &Path, fds: &[RawFd], max_bytes: u64) -> io::Result<bool> {
    if std::fs::metadata(log)?.len() <= max_bytes {
        return Ok(false);
    }
    let old = previous(log);
    std::fs::rename(log, &old)?;
    let new: File = match OpenOptions::new().create(true).append(true).open(log) {
        Ok(file) => file,
        Err(e) => {
            // it still writes to the old one
            std::fs::rename(&old, log)?;
            return Err(e);
        }
    };
    for fd in fds {
        // SAFETY: both are open, and dup2 replaces `fd` in one step
        if unsafe { libc::dup2(new.as_raw_fd(), *fd) } < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(true)
}

pub fn run_log_limit_worker(task_tracker: &TaskTracker, shutdown_token: CancellationToken) {
    // the startup scripts send both to the log file
    let Some(log) = file_of(libc::STDERR_FILENO) else {
        info!("the log isn't a file, so its size isn't limited");
        return;
    };
    let mut fds = vec![libc::STDERR_FILENO];
    if file_of(libc::STDOUT_FILENO).as_ref() == Some(&log) {
        fds.push(libc::STDOUT_FILENO);
    }
    task_tracker.spawn(async move {
        loop {
            match limit(&log, &fds, MAX_BYTES) {
                Ok(true) => info!("started a new log, the last one is {:?}", previous(&log)),
                Ok(false) => {}
                Err(e) => {
                    warn!("can't limit the size of {log:?}: {e}");
                    return;
                }
            }
            tokio::select! {
                _ = shutdown_token.cancelled() => return,
                _ = tokio::time::sleep(CHECK_EVERY) => {}
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn test_limit() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("rayhunter.log");
        let old = dir.path().join("rayhunter.log.old");
        std::fs::write(&old, "before the restart").unwrap();
        let mut writer = File::create(&log).unwrap();
        let fds = [writer.as_raw_fd()];

        writer.write_all(b"12345").unwrap();
        assert!(!limit(&log, &fds, 5).unwrap());
        writer.write_all(b"6").unwrap();
        assert!(limit(&log, &fds, 5).unwrap());
        writer.write_all(b"new").unwrap();
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "123456");
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "new");

        writer.write_all(b"more").unwrap();
        assert!(limit(&log, &fds, 5).unwrap());
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "newmore");
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "");
    }
}
