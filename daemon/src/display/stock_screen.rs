//! Keeps the Orbic's own software from drawing over the pages
//!
//! That software has the screen's memory mapped and changes parts of it
//! whenever something like the signal changes. Drawing over that is always too
//! late to hide it. So while the pages are shown, its mapping of the screen is
//! replaced with one of an ordinary file, where it can draw without anyone
//! seeing it. Before it gets the screen back, that file is copied to the screen.
//!
//! Nothing of this is permanent, it's gone once the device restarts.

use std::io;
use std::ops::Range;
use std::path::Path;
use std::time::{Duration, Instant};

use log::{info, warn};

const FB_PATH: &str = "/dev/fb0";
/// This is in memory
const HIDDEN_PATH: &str = "/tmp/rayhunter-stock-screen";
const PROGRAM: &str = "qt_daemon";
/// It may have been restarted
const CHECK_EVERY: Duration = Duration::from_secs(5);
const MAX_FAILURES: u32 = 3;

#[derive(Clone, Debug, PartialEq)]
struct Mapping {
    range: Range<usize>,
    perms: String,
    offset: usize,
    path: String,
}

fn parse_mapping(line: &str) -> Option<Mapping> {
    let hex = |text: &str| usize::from_str_radix(text, 16).ok();
    let mut parts = line.splitn(6, ' ');
    let (start, end) = parts.next()?.split_once('-')?;
    Some(Mapping {
        range: hex(start)?..hex(end)?,
        perms: parts.next()?.to_string(),
        offset: hex(parts.next()?)?,
        path: parts.nth(2).unwrap_or_default().trim().to_string(),
    })
}

fn read_mappings(pid: i32) -> io::Result<Vec<Mapping>> {
    let maps = std::fs::read_to_string(format!("/proc/{pid}/maps"))?;
    Ok(maps.lines().filter_map(parse_mapping).collect())
}

fn find_program(name: &str) -> Option<i32> {
    std::fs::read_dir("/proc").ok()?.flatten().find_map(|dir| {
        let pid = dir.file_name().to_str()?.parse().ok()?;
        let comm = std::fs::read_to_string(dir.path().join("comm")).ok()?;
        (comm.trim() == name).then_some(pid)
    })
}

/// Makes a program that has `from` mapped use `to` instead, which gets the same
/// content. Returns whether there was anything to do.
fn replace_mapping(pid: i32, from: &Path, to: &Path) -> io::Result<bool> {
    let from_name = from.canonicalize()?;
    let mappings = read_mappings(pid)?;
    let (old, others): (Vec<_>, Vec<_>) = mappings
        .into_iter()
        .partition(|mapping| Path::new(&mapping.path) == from_name);
    if old.is_empty() {
        return Ok(false);
    }
    if old.iter().any(|mapping| !mapping.perms.ends_with('s')) {
        return Err(io::Error::other("the screen is mapped in an unknown way"));
    }
    tracer::replace(pid, from, to, &old, &others)?;
    if read_mappings(pid)?
        .iter()
        .any(|mapping| Path::new(&mapping.path) == from_name)
    {
        return Err(io::Error::other("the mapping is still the old one"));
    }
    Ok(true)
}

/// Runs system calls inside of another program
#[cfg(all(target_os = "linux", target_arch = "arm"))]
mod tracer {
    use super::*;
    use std::ffi::{CString, c_int, c_long, c_void};
    use std::fs::{File, OpenOptions};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{FileExt, OpenOptionsExt};

    const GETREGS: c_int = 12;
    const SETREGS: c_int = 13;
    const EVENT_STOP: c_int = 128;
    /// In r7, as the kernel expects it
    const SYS_OPEN: usize = 5;
    const SYS_CLOSE: usize = 6;
    const SYS_MUNMAP: usize = 91;
    const SYS_MMAP2: usize = 192;
    const PAGE: usize = 4096;
    /// The instruction `svc 0`, and the one in Thumb mode
    const SVC: [u8; 4] = [0, 0, 0, 0xef];
    const THUMB_SVC: [u8; 2] = [0, 0xdf];
    const PC: usize = 15;
    const SP: usize = 13;
    const CPSR: usize = 16;
    const THUMB_MODE: usize = 0x20;
    /// The state of Thumb's conditional instructions
    const THUMB_CONDITIONS: usize = 0x0600_fc00;
    const WITHIN: Duration = Duration::from_secs(2);

    type Registers = [usize; 18];

    fn ptrace(request: c_int, pid: i32, addr: usize, data: usize) -> io::Result<()> {
        // Sound for the requests used here: only GETREGS writes to our memory,
        // to registers that are large enough
        let result: c_long =
            unsafe { libc::ptrace(request as _, pid, addr as *mut c_void, data as *mut c_void) };
        if result == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Waits until the program stops, and returns the signal and the event
    fn wait(pid: i32) -> io::Result<(c_int, c_int)> {
        let started = Instant::now();
        loop {
            let mut status = 0;
            let result = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG | libc::__WALL) };
            if result == -1 {
                return Err(io::Error::last_os_error());
            }
            if result == pid {
                if !libc::WIFSTOPPED(status) {
                    return Err(io::Error::other("the program has ended"));
                }
                return Ok((libc::WSTOPSIG(status), status >> 16));
            }
            if started.elapsed() > WITHIN {
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(Duration::from_micros(200));
        }
    }

    /// Where the program has the instruction for a system call. Nothing after it
    /// runs, so it may also be a part of something else.
    struct SystemCall {
        at: usize,
        is_thumb: bool,
    }

    /// A program that's stopped, until this is dropped
    struct Stopped {
        pid: i32,
        registers: Registers,
        svc: SystemCall,
        /// Signals that came in the meantime
        signals: Vec<c_int>,
    }

    impl Stopped {
        fn new(pid: i32, svc: SystemCall) -> io::Result<Self> {
            let options = libc::PTRACE_O_TRACESYSGOOD as usize;
            ptrace(libc::PTRACE_SEIZE as _, pid, 0, options)?;
            ptrace(libc::PTRACE_INTERRUPT as _, pid, 0, 0)?;
            loop {
                let (signal, event) = wait(pid)?;
                if event == EVENT_STOP {
                    break;
                }
                ptrace(libc::PTRACE_CONT as _, pid, 0, signal as usize)?;
            }
            let mut registers: Registers = [0; 18];
            ptrace(GETREGS, pid, 0, registers.as_mut_ptr() as usize)?;
            Ok(Stopped {
                pid,
                registers,
                svc,
                signals: vec![],
            })
        }

        fn wait_for_syscall(&mut self) -> io::Result<()> {
            loop {
                ptrace(libc::PTRACE_SYSCALL as _, self.pid, 0, 0)?;
                match wait(self.pid)? {
                    (signal, 0) if signal == libc::SIGTRAP | 0x80 => return Ok(()),
                    (signal, 0) => self.signals.push(signal),
                    _ => {}
                }
            }
        }

        fn call(&mut self, number: usize, args: &[usize]) -> io::Result<usize> {
            let mut registers = self.registers;
            registers[..args.len()].copy_from_slice(args);
            registers[7] = number;
            registers[PC] = self.svc.at;
            registers[CPSR] &= !(THUMB_MODE | THUMB_CONDITIONS);
            if self.svc.is_thumb {
                registers[CPSR] |= THUMB_MODE;
            }
            ptrace(SETREGS, self.pid, 0, registers.as_ptr() as usize)?;
            // when it starts and when it ends
            self.wait_for_syscall()?;
            self.wait_for_syscall()?;
            ptrace(GETREGS, self.pid, 0, registers.as_mut_ptr() as usize)?;
            let result = registers[0];
            if result > usize::MAX - PAGE {
                return Err(io::Error::from_raw_os_error(-(result as i32)));
            }
            Ok(result)
        }
    }

    impl Drop for Stopped {
        fn drop(&mut self) {
            // it goes on exactly where it was, with its system call starting over
            let registers = self.registers.as_ptr() as usize;
            let result = ptrace(SETREGS, self.pid, 0, registers)
                .and_then(|_| ptrace(libc::PTRACE_DETACH as _, self.pid, 0, 0));
            if let Err(e) = result {
                warn!("couldn't let the device's own software go on: {e}");
            }
            for signal in &self.signals {
                unsafe { libc::syscall(libc::SYS_tgkill, self.pid, self.pid, *signal) };
            }
        }
    }

    fn find_svc(memory: &File, mappings: &[Mapping]) -> Option<SystemCall> {
        let mut thumb = None;
        let code = mappings
            .iter()
            .filter(|mapping| mapping.perms == "r-xp" && mapping.path.starts_with('/'));
        for mapping in code {
            let mut page = [0; PAGE];
            for start in mapping.range.clone().step_by(PAGE) {
                if memory.read_exact_at(&mut page, start as u64).is_err() {
                    break;
                }
                if let Some(at) = page.as_chunks::<4>().0.iter().position(|code| *code == SVC) {
                    return Some(SystemCall {
                        at: start + at * 4,
                        is_thumb: false,
                    });
                }
                let mut codes = page.as_chunks::<2>().0.iter();
                if thumb.is_none()
                    && let Some(at) = codes.position(|code| *code == THUMB_SVC)
                {
                    thumb = Some(SystemCall {
                        at: start + at * 2,
                        is_thumb: true,
                    });
                }
            }
        }
        thumb
    }

    pub fn replace(
        pid: i32,
        from: &Path,
        to: &Path,
        old: &[Mapping],
        others: &[Mapping],
    ) -> io::Result<()> {
        let memory = OpenOptions::new()
            .read(true)
            .write(true)
            .open(format!("/proc/{pid}/mem"))?;
        let svc = find_svc(&memory, others)
            .ok_or_else(|| io::Error::other("found no system call in the program"))?;
        let source = File::open(from)?;
        let target = OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(to)?;
        let path = CString::new(to.as_os_str().as_bytes())?;
        let path = path.as_bytes_with_nul();

        let mut program = Stopped::new(pid, svc)?;
        // nothing is below the end of the stack
        let path_at = (program.registers[SP] - 256 - path.len()) & !7;
        memory.write_all_at(path, path_at as u64)?;
        let fd = program.call(SYS_OPEN, &[path_at, libc::O_RDWR as usize, 0])?;
        let result = (|| {
            let map = |program: &mut Stopped, mapping: &Mapping, addr, flags: c_int| {
                let prot = if mapping.perms.contains('w') {
                    libc::PROT_READ | libc::PROT_WRITE
                } else {
                    libc::PROT_READ
                };
                let flags = (libc::MAP_SHARED | flags) as usize;
                let offset = mapping.offset / PAGE;
                let len = mapping.range.len();
                program.call(SYS_MMAP2, &[addr, len, prot as usize, flags, fd, offset])
            };
            // if the last step failed, the program would be left without any
            // screen, so try it somewhere else first
            for mapping in old {
                let addr = map(&mut program, mapping, 0, 0)?;
                program.call(SYS_MUNMAP, &[addr, mapping.range.len()])?;
            }
            // while it's stopped, so that nothing it draws gets lost
            for mapping in old {
                let mut content = vec![0; mapping.range.len()];
                // the screen may be smaller than its last page
                let len = source.read_at(&mut content, mapping.offset as u64)?;
                target.write_all_at(&content[..len], mapping.offset as u64)?;
            }
            for mapping in old {
                map(&mut program, mapping, mapping.range.start, libc::MAP_FIXED)?;
            }
            Ok(())
        })();
        program.call(SYS_CLOSE, &[fd])?;
        result
    }
}

#[cfg(not(all(target_os = "linux", target_arch = "arm")))]
mod tracer {
    use super::*;

    pub fn replace(_: i32, _: &Path, _: &Path, _: &[Mapping], _: &[Mapping]) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Returns whether anything changed
fn set_hidden(hidden: bool) -> io::Result<bool> {
    let Some(pid) = find_program(PROGRAM) else {
        return Ok(false);
    };
    let (screen, file) = (Path::new(FB_PATH), Path::new(HIDDEN_PATH));
    if !hidden {
        return Ok(file.exists() && replace_mapping(pid, file, screen)?);
    }
    let screen_name = screen.canonicalize()?;
    let needed = read_mappings(pid)?
        .iter()
        .filter(|mapping| Path::new(&mapping.path) == screen_name)
        .map(|mapping| mapping.offset + mapping.range.len())
        .max();
    let Some(needed) = needed else {
        return Ok(false);
    };
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(file)?
        .set_len(needed as u64)?;
    replace_mapping(pid, screen, file)
}

/// Decides whether the device's own software can draw on the screen.
#[derive(Default)]
pub struct StockScreen {
    hidden: Option<bool>,
    checked_at: Option<Instant>,
    failures: u32,
}

impl StockScreen {
    pub async fn set_hidden(&mut self, hidden: bool) {
        let is_due = self.checked_at.is_none_or(|at| at.elapsed() >= CHECK_EVERY);
        // giving the screen back is always worth a try
        let may_try = !hidden || self.failures < MAX_FAILURES;
        if !may_try || (self.hidden == Some(hidden) && !is_due) {
            return;
        }
        self.hidden = Some(hidden);
        self.checked_at = Some(Instant::now());
        // All of it must happen in the same thread. If that ends, the kernel
        // lets the program go.
        let (sender, result) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || sender.send(set_hidden(hidden)));
        match result.await {
            Ok(Ok(changed)) => {
                self.failures = 0;
                if changed {
                    info!("the device's own screen is hidden: {hidden}");
                }
            }
            Ok(Err(e)) => {
                self.failures += 1;
                warn!("couldn't set whether the device's own screen is hidden to {hidden}: {e}");
            }
            Err(_) => self.failures += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_mapping() {
        let line = "b5a3f000-b5a47000 rw-s 00001000 00:05 1234       /dev/fb0";
        let expected = Mapping {
            range: 0xb5a3f000..0xb5a47000,
            perms: "rw-s".to_string(),
            offset: 0x1000,
            path: "/dev/fb0".to_string(),
        };
        assert_eq!(parse_mapping(line), Some(expected));
        let heap = parse_mapping("0001f000-00020000 rw-p 00000000 00:00 0 ").unwrap();
        assert_eq!(heap.path, "");
        assert_eq!(parse_mapping("nonsense"), None);
    }

    /// For trying it on a device: hides its real screen for some seconds.
    #[test]
    #[ignore]
    fn hide_the_real_one() {
        for _ in 0..3 {
            assert!(set_hidden(true).unwrap());
            std::thread::sleep(Duration::from_secs(4));
            assert!(set_hidden(false).unwrap());
            std::thread::sleep(Duration::from_secs(1));
        }
    }

    /// Only runs on a 32-bit ARM device. Another process keeps drawing, while
    /// its mapping is replaced many times.
    #[cfg(all(target_os = "linux", target_arch = "arm"))]
    #[test]
    fn test_replaces_the_mapping_of_a_running_program() {
        use std::os::fd::AsRawFd;
        use std::sync::atomic::{AtomicU32, Ordering};
        const LEN: usize = 32768;

        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        for path in [&a, &b] {
            std::fs::write(path, [0; LEN]).unwrap();
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&a)
            .unwrap();
        let pid = unsafe { libc::fork() };
        if pid == 0 {
            // counts up, and sleeps in between
            unsafe {
                let prot = libc::PROT_READ | libc::PROT_WRITE;
                let fd = file.as_raw_fd();
                let map = libc::mmap(std::ptr::null_mut(), LEN, prot, libc::MAP_SHARED, fd, 0);
                let counter = &*(map as *const AtomicU32);
                loop {
                    counter.fetch_add(1, Ordering::SeqCst);
                    if libc::poll(std::ptr::null_mut(), 0, 3) != 0 {
                        libc::_exit(1);
                    }
                }
            }
        }
        struct KillLater(i32);
        impl Drop for KillLater {
            fn drop(&mut self) {
                unsafe { libc::kill(self.0, libc::SIGKILL) };
                unsafe { libc::waitpid(self.0, std::ptr::null_mut(), 0) };
            }
        }
        let _kill_later = KillLater(pid);
        let count =
            |path: &Path| u32::from_le_bytes(std::fs::read(path).unwrap()[..4].try_into().unwrap());
        let wait = || std::thread::sleep(Duration::from_millis(30));
        wait();
        let (mut from, mut to) = (&a, &b);
        let mut last = 0;
        for _ in 0..200 {
            assert!(replace_mapping(pid, from, to).unwrap());
            let old = count(from);
            assert!(old >= last);
            wait();
            assert_eq!(count(from), old);
            last = count(to);
            assert!(last > old, "{last} > {old}");
            // there's nothing left to do
            assert!(!replace_mapping(pid, from, to).unwrap());
            (from, to) = (to, from);
        }
        let fds = std::fs::read_dir(format!("/proc/{pid}/fd"))
            .unwrap()
            .count();
        assert!(fds < 20, "{fds} files are open");
        let mut status = 0;
        let ended = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
        assert_eq!(ended, 0);
    }
}
