//! Reads the device's buttons, for flipping through pages.

use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use log::{info, warn};
use tokio::io::unix::AsyncFd;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

/// `struct input_event` starts with two longs
const EVENT_SIZE: usize = 2 * size_of::<libc::c_long>() + 8;
const EV_KEY: u16 = 1;
const KEY_POWER: u16 = 116;
/// Codes from here on are for mice, touch screens and the like
const FIRST_BTN: u16 = 0x100;
/// The input device with the Orbic's Menu button. Only take over buttons that are
/// known to be safe: without its power button, the device can't be turned off.
const MENU_DEVICE: &str = "wps_reset";
const EVIOCGRAB: u32 = 0x4004_4590;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    Power,
    Menu {
        /// Whether we can keep presses from the device's own software
        can_grab: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeyEvent {
    pub key: Key,
    pub down: bool,
}

fn parse_event(event: &[u8; EVENT_SIZE], device: &str) -> Option<KeyEvent> {
    let field = |at: usize| u16::from_le_bytes([event[at], event[at + 1]]);
    let start = EVENT_SIZE - 8;
    let (kind, code, value) = (field(start), field(start + 2), field(start + 4));
    // a value of 2 means that the key is still held
    if kind != EV_KEY || code >= FIRST_BTN || value > 1 {
        return None;
    }
    let key = match code {
        KEY_POWER => Key::Power,
        // the Orbic has a second one, which sends another code
        _ if device.contains("power") => Key::Power,
        _ => Key::Menu {
            can_grab: device == MENU_DEVICE,
        },
    };
    Some(KeyEvent {
        key,
        down: value == 1,
    })
}

fn set_grab(file: &std::fs::File, grab: bool) {
    // Sound, as the file is open and this ioctl takes a number. The kernel
    // also releases the button if we crash, as it closes the file.
    let result = unsafe { libc::ioctl(file.as_raw_fd(), EVIOCGRAB as _, grab as libc::c_int) };
    if result != 0 {
        let e = std::io::Error::last_os_error();
        warn!("couldn't change who gets button presses: {e}");
    }
}

/// Sends button presses to `events`. While `grab` is true, the device's own
/// software doesn't get presses of the Menu button. It always gets those of the
/// power button.
pub fn run_button_threads(
    task_tracker: &TaskTracker,
    shutdown_token: CancellationToken,
    events: mpsc::Sender<KeyEvent>,
    grab: watch::Receiver<bool>,
) {
    for i in 0..8 {
        let sys = format!("/sys/class/input/event{i}/device");
        if !Path::new(&sys).exists() {
            continue;
        }
        let read = |name: &str| {
            let text = std::fs::read_to_string(format!("{sys}/{name}"));
            text.unwrap_or_default().trim().to_string()
        };
        let (name, keys) = (read("name"), read("capabilities/key"));
        info!("input device {i}: {name:?}, keys {keys:?}");
        if keys.chars().all(|c| c == '0' || c == ' ') || name.contains("Touch") {
            continue;
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(format!("/dev/input/event{i}"))
            .and_then(|file| {
                // Sound, as nothing replaces or closes the file inside of the AsyncFd
                unsafe { AsyncFd::register(file) }.map_err(Into::into)
            });
        let file = match file {
            Ok(file) => file,
            Err(e) => {
                warn!("couldn't open input device {i}: {e}");
                continue;
            }
        };
        let (shutdown_token, events, grab) = (shutdown_token.clone(), events.clone(), grab.clone());
        task_tracker.spawn(async move {
            tokio::select! {
                _ = shutdown_token.cancelled() => {}
                result = read_buttons(&file, &name, events, grab) => {
                    if let Err(e) = result {
                        warn!("stopped reading input device {i}: {e}");
                    }
                }
            }
            // closing the file releases the button
        });
    }
}

async fn read_buttons(
    file: &AsyncFd<std::fs::File>,
    device: &str,
    events: mpsc::Sender<KeyEvent>,
    mut grab: watch::Receiver<bool>,
) -> std::io::Result<()> {
    let mut grabbed = false;
    loop {
        let wanted = device == MENU_DEVICE && *grab.borrow_and_update();
        if wanted != grabbed {
            set_grab(file.get_ref(), wanted);
            grabbed = wanted;
        }
        let mut event = [0; EVENT_SIZE];
        tokio::select! {
            changed = grab.changed() => {
                if changed.is_err() {
                    return Ok(());
                }
            }
            ready = file.readable() => {
                match ready?.try_io(|file| file.get_ref().read(&mut event)) {
                    Ok(Ok(EVENT_SIZE)) => {
                        if let Some(event) = parse_event(&event, device) {
                            info!("button on {device:?}: {event:?}");
                            // if there are too many, some may get lost
                            events.try_send(event).ok();
                        }
                    }
                    Ok(Ok(_)) => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                    Ok(Err(e)) => return Err(e),
                    Err(_would_block) => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: u16, code: u16, value: i32) -> [u8; EVENT_SIZE] {
        let mut event = [0xaa; EVENT_SIZE];
        let start = EVENT_SIZE - 8;
        event[start..start + 2].copy_from_slice(&kind.to_le_bytes());
        event[start + 2..start + 4].copy_from_slice(&code.to_le_bytes());
        event[start + 4..].copy_from_slice(&value.to_le_bytes());
        event
    }

    #[test]
    fn test_parse_event() {
        let power = Some(KeyEvent {
            key: Key::Power,
            down: true,
        });
        assert_eq!(parse_event(&event(EV_KEY, KEY_POWER, 1), "qpnp_pon"), power);
        // the Orbic's power button must never count as Menu
        assert_eq!(parse_event(&event(EV_KEY, 110, 1), "powerkey"), power);
        let menu = Some(KeyEvent {
            key: Key::Menu { can_grab: true },
            down: false,
        });
        assert_eq!(parse_event(&event(EV_KEY, 9, 0), MENU_DEVICE), menu);
        let other = Some(KeyEvent {
            key: Key::Menu { can_grab: false },
            down: false,
        });
        assert_eq!(parse_event(&event(EV_KEY, 9, 0), "other"), other);
        assert_eq!(parse_event(&event(EV_KEY, 9, 2), MENU_DEVICE), None);
        assert_eq!(parse_event(&event(EV_KEY, 0x14a, 1), MENU_DEVICE), None);
        assert_eq!(parse_event(&event(0, 0, 0), MENU_DEVICE), None);
    }
}
