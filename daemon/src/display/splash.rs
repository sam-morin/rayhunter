//! Keeps the startup animation going until the pages are ready
//!
//! The Orbic's own software starts long before Rayhunter and shows an
//! animation, which can be replaced with one that ends with `splash.png`. What
//! comes after it is the Orbic's own screen, for some 15 seconds. In that time,
//! `rayhunter-daemon --splash orbic` goes on with the animation instead.
//!
//! It only starts once it finds that picture on the screen. So it does nothing
//! with another animation, or while the device only charges.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::FileExt;
use std::os::unix::net::UnixDatagram;
use std::path::Path;
use std::time::{Duration, Instant};

const FB_PATH: &str = "/dev/fb0";
const SIZE: usize = 128;
const BYTES: usize = SIZE * SIZE * 2;

/// The animation starts at about the same time as this, and takes 3 seconds
const FIND_WITHIN: Duration = Duration::from_secs(25);
/// In case that Rayhunter doesn't start
const GIVE_UP_AFTER: Duration = Duration::from_secs(45);
const LOOK_EVERY: Duration = Duration::from_millis(15);
/// Sending a whole picture to the screen takes 50 ms
const DRAW_EVERY: Duration = Duration::from_millis(100);

/// The middle of the orca, where the rings come from
const CENTER: (f32, f32) = (64.0, 50.0);
const RING_SECS: f32 = 1.3;
const RING_STARTS: [f32; 2] = [0.3, 0.9];
const PERIOD_SECS: f32 = 2.8;
const RING_COLOR: [f32; 3] = [148.0, 234.0, 24.0];

struct Picture {
    pixels: Vec<[u8; 3]>,
    background: [u8; 3],
}

fn to_rgb565([r, g, b]: [u8; 3]) -> u16 {
    (r as u16 >> 3) << 11 | (g as u16 >> 2) << 5 | b as u16 >> 3
}

impl Picture {
    fn load() -> Self {
        let png = include_bytes!("../../images/splash.png");
        let image = image::load_from_memory(png).expect("the splash picture is broken");
        let pixels: Vec<_> = image.to_rgb8().pixels().map(|pixel| pixel.0).collect();
        assert_eq!(pixels.len(), SIZE * SIZE);
        Picture {
            background: pixels[0],
            pixels,
        }
    }

    /// Whether this is on the screen. Its colors may be rounded differently.
    fn is_shown(&self, screen: &[u8]) -> bool {
        let close = |a: u16, b: u16| {
            let part = |c: u16, shift: u16, mask: u16| ((c >> shift) & mask) as i32;
            (part(a, 11, 31) - part(b, 11, 31)).abs() <= 1
                && (part(a, 5, 63) - part(b, 5, 63)).abs() <= 2
                && (part(a, 0, 31) - part(b, 0, 31)).abs() <= 1
        };
        let same = screen
            .as_chunks::<2>()
            .0
            .iter()
            .zip(&self.pixels)
            .filter(|(bytes, pixel)| close(u16::from_le_bytes(**bytes), to_rgb565(**pixel)))
            .count();
        screen.len() == BYTES && same >= SIZE * SIZE * 98 / 100
    }

    /// What to show this long after the animation. It starts with the same
    /// picture that the animation ended with.
    fn draw(&self, secs: f32) -> Vec<u8> {
        let at = secs % PERIOD_SECS;
        // radius and brightness
        let rings: Vec<(f32, f32)> = RING_STARTS
            .iter()
            .map(|start| (at - start) / RING_SECS)
            .filter(|part| (0.0..1.0).contains(part))
            .map(|part| (30.0 + 70.0 * part, 1.0 - part))
            .collect();
        let mut bytes = Vec::with_capacity(BYTES);
        for (i, pixel) in self.pixels.iter().enumerate() {
            let mut color = *pixel;
            // they pass behind the orca and the name
            if *pixel == self.background && !rings.is_empty() {
                let (x, y) = ((i % SIZE) as f32 + 0.5, (i / SIZE) as f32 + 0.5);
                let distance = (x - CENTER.0).hypot(y - CENTER.1);
                let light = rings
                    .iter()
                    .map(|(radius, light)| {
                        (1.6 - (distance - radius).abs()).clamp(0.0, 1.0) * light
                    })
                    .fold(0.0, f32::max);
                for (part, ring) in color.iter_mut().zip(RING_COLOR) {
                    *part = (*part as f32 + (ring - *part as f32) * light) as u8;
                }
            }
            bytes.extend(to_rgb565(color).to_le_bytes());
        }
        bytes
    }
}

/// Where the splash waits for its end
fn open_socket(name: &str, listens: bool) -> io::Result<UnixDatagram> {
    #[cfg(target_os = "linux")]
    {
        use std::os::linux::net::SocketAddrExt;
        // without a file, as not every folder can be written to that early
        let address = std::os::unix::net::SocketAddr::from_abstract_name(name)?;
        if listens {
            return UnixDatagram::bind_addr(&address);
        }
        let socket = UnixDatagram::unbound()?;
        socket.connect_addr(&address)?;
        Ok(socket)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let path = std::env::temp_dir().join(name);
        if listens {
            let _ = std::fs::remove_file(&path);
            return UnixDatagram::bind(path);
        }
        let socket = UnixDatagram::unbound()?;
        socket.connect(path)?;
        Ok(socket)
    }
}

const SOCKET: &str = "rayhunter-splash";

fn read_screen(screen: &File) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; BYTES];
    screen.read_exact_at(&mut bytes, 0)?;
    Ok(bytes)
}

fn play(path: &Path, socket: &UnixDatagram, find_within: Duration) -> io::Result<()> {
    let picture = Picture::load();
    let screen = OpenOptions::new().read(true).write(true).open(path)?;
    socket.set_nonblocking(true)?;
    let is_over = || socket.recv(&mut [0; 1]).is_ok();

    let started = Instant::now();
    while !picture.is_shown(&read_screen(&screen)?) {
        if is_over() || started.elapsed() > find_within {
            return Ok(());
        }
        std::thread::sleep(LOOK_EVERY);
    }

    let started = Instant::now();
    let mut drawn = picture.draw(0.0);
    let mut drawn_at = started;
    while !is_over() && started.elapsed() < GIVE_UP_AFTER {
        if drawn_at.elapsed() >= DRAW_EVERY {
            drawn = picture.draw(started.elapsed().as_secs_f32());
            drawn_at = Instant::now();
        }
        // also if the device's own software has drawn something
        if read_screen(&screen)? != drawn {
            screen.write_all_at(&drawn, 0)?;
        }
        std::thread::sleep(LOOK_EVERY);
    }
    Ok(())
}

/// Runs in a process of its own, until `finish` is called in the other one.
pub fn run() -> io::Result<()> {
    play(Path::new(FB_PATH), &open_socket(SOCKET, true)?, FIND_WITHIN)
}

/// Ends the splash, if there's one. Its last picture stays on the screen.
pub async fn finish() {
    finish_at(SOCKET).await;
}

async fn finish_at(name: &str) {
    for _ in 0..50 {
        // this fails once it's gone
        let Ok(socket) = open_socket(name, false) else {
            return;
        };
        let _ = socket.set_nonblocking(true);
        if socket
            .send(&[1])
            .is_err_and(|e| e.kind() != io::ErrorKind::WouldBlock)
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_finds_its_picture() {
        let picture = Picture::load();
        let mut screen = picture.draw(0.0);
        assert!(picture.is_shown(&screen));
        // one pixel in 64 may differ
        for bytes in screen.as_chunks_mut::<128>().0 {
            bytes[0] ^= 0xff;
        }
        assert!(picture.is_shown(&screen));
        assert!(!picture.is_shown(&vec![0; BYTES]));
        assert!(!picture.is_shown(&vec![0xff; BYTES]));
        // without the name below the orca
        let mut early = picture.draw(0.0);
        for (i, bytes) in early.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            if i / SIZE >= 90 {
                bytes.copy_from_slice(&to_rgb565(picture.background).to_le_bytes());
            }
        }
        assert!(!picture.is_shown(&early));
    }

    #[test]
    fn test_rings_stay_behind() {
        let picture = Picture::load();
        let still = picture.draw(0.0);
        assert_eq!(picture.draw(PERIOD_SECS - 0.01), still);
        let rings = picture.draw(0.8);
        assert_ne!(rings, still);
        for (i, pixel) in picture.pixels.iter().enumerate() {
            if *pixel != picture.background {
                assert_eq!(rings[i * 2..i * 2 + 2], still[i * 2..i * 2 + 2]);
            }
        }
    }

    #[tokio::test]
    async fn test_covers_other_things_until_the_end() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let picture = Picture::load();
        std::fs::write(file.path(), vec![0; BYTES]).unwrap();
        let name = format!("rayhunter-splash-{}", std::process::id());
        let socket = open_socket(&name, true).unwrap();
        let path = file.path().to_owned();
        let splash = std::thread::spawn(move || play(&path, &socket, FIND_WITHIN));
        let wait = async || tokio::time::sleep(Duration::from_millis(400)).await;

        // it leaves another picture alone
        wait().await;
        assert_eq!(std::fs::read(file.path()).unwrap(), vec![0; BYTES]);
        let screen = OpenOptions::new().write(true).open(file.path()).unwrap();
        screen.write_all_at(&picture.draw(0.0), 0).unwrap();
        wait().await;
        screen.write_all_at(&[0xff; BYTES / 2], 0).unwrap();
        wait().await;
        assert_ne!(std::fs::read(file.path()).unwrap()[..2], [0xff; 2]);

        assert!(!splash.is_finished());
        finish_at(&name).await;
        splash.join().unwrap().unwrap();
        // without one, it doesn't wait
        let started = Instant::now();
        finish_at(&name).await;
        assert!(started.elapsed() < Duration::from_millis(100));
    }

    /// For looking at it: writes one period as raw pictures to `SPLASH_OUT`.
    #[test]
    #[ignore]
    fn write_pictures() {
        let picture = Picture::load();
        let steps = (PERIOD_SECS / DRAW_EVERY.as_secs_f32()) as usize;
        let all: Vec<u8> = (0..steps)
            .flat_map(|i| picture.draw(i as f32 * DRAW_EVERY.as_secs_f32()))
            .collect();
        std::fs::write(std::env::var("SPLASH_OUT").unwrap(), all).unwrap();
    }
}
