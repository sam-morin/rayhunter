use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tempfile::TempDir;

const STARTUP_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

struct DaemonGuard {
    child: Option<Child>,
    stderr: Arc<Mutex<Vec<u8>>>,
}

impl DaemonGuard {
    fn stderr_dump(&self) -> String {
        let buf = self.stderr.lock().unwrap();
        String::from_utf8_lossy(&buf).into_owned()
    }

    fn shutdown(&mut self, timeout: Duration) -> std::io::Result<ExitStatus> {
        let mut child = self
            .child
            .take()
            .expect("daemon already shut down or never started");

        #[cfg(unix)]
        {
            let pid = child.id() as libc::pid_t;
            // SAFETY: child.id() returns the OS pid of a process we own.
            unsafe { libc::kill(pid, libc::SIGINT) };
        }
        #[cfg(not(unix))]
        {
            let _ = child.kill();
        }

        let start = Instant::now();
        loop {
            match child.try_wait()? {
                Some(status) => return Ok(status),
                None => {
                    if start.elapsed() >= timeout {
                        let _ = child.kill();
                        return child.wait();
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
    }
}

impl Drop for DaemonGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn pick_free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    listener.local_addr().expect("local_addr").port()
}

fn wait_for_port(port: u16, timeout: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// A QMDL file with a SIB1 and a signal measurement of the same cell.
fn test_recording() -> Vec<u8> {
    let sib1 = [
        0x40, 0x4c, 0x46, 0x90, 0x12, 0xee, 0x11, 0x38, 0x81, 0x01, 0x81, 0x8c, 0x03, 0x00, 0x00,
    ];
    // header version, RRC release, bearer, PCI 212, EARFCN 3350, frame, PDU type, SIB mask
    let mut rrc_ota = vec![20, 14, 48, 0, 212, 0, 0x16, 0x0d, 0, 0, 0, 0, 2, 0, 0, 0, 0];
    rrc_ota.extend((sib1.len() as u16).to_le_bytes());
    rrc_ota.extend(sib1);
    // taken from the tests in lib/src/diag/diaglog/ml1.rs
    let serving_cell = [
        0x05, 0x01, 0x00, 0x00, 0x16, 0x0d, 0x00, 0x00, 0xd4, 0x0e, 0x00, 0x00, 0x4b, 0xb4, 0x44,
        0x00, 0x54, 0x44, 0x45, 0x00, 0x39, 0xe5, 0x14, 0x13, 0x31, 0x49, 0x07, 0x00, 0x48, 0xad,
        0xfe, 0x01, 0x9f, 0x31, 0x01, 0x00, 0xa2, 0x3f, 0x00, 0x00,
    ];
    let mut qmdl = Vec::new();
    for (log_type, body) in [(0xb0c0u16, &rrc_ota[..]), (0xb17f, &serving_cell[..])] {
        let length = (body.len() as u16 + 12).to_le_bytes();
        let mut msg = vec![16, 0];
        msg.extend(length);
        msg.extend(length);
        msg.extend(log_type.to_le_bytes());
        msg.extend(72659535985485082u64.to_le_bytes());
        msg.extend(body);
        qmdl.extend(rayhunter::hdlc::hdlc_encapsulate(
            &msg,
            &rayhunter::diag::CRC_CCITT,
        ));
    }
    qmdl
}

#[tokio::test(flavor = "current_thread")]
async fn daemon_serves_index_and_api_and_recordings() {
    let port = pick_free_port();

    let tmp = TempDir::new().unwrap();
    let qmdl_dir = tmp.path().join("qmdl");
    std::fs::create_dir(&qmdl_dir).unwrap();
    // The daemon refuses to create a store in debug_mode, so seed an empty
    // manifest. See init_qmdl_store in daemon/src/main.rs.
    std::fs::write(
        qmdl_dir.join("manifest.toml"),
        "[[entries]]\nname = \"1\"\nstart_time = \"2026-01-01T00:00:00Z\"\nqmdl_size_bytes = 1\n",
    )
    .unwrap();
    std::fs::write(qmdl_dir.join("1.qmdl"), test_recording()).unwrap();

    let config_path = tmp.path().join("config.toml");
    std::fs::write(
        &config_path,
        format!(
            "qmdl_store_path = \"{}\"\nport = {}\ndebug_mode = true\n",
            qmdl_dir.display(),
            port,
        ),
    )
    .unwrap();

    let daemon_bin = env!("CARGO_BIN_EXE_rayhunter-daemon");
    let mut child = Command::new(daemon_bin)
        .arg(&config_path)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn daemon");

    let stderr_buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    if let Some(mut pipe) = child.stderr.take() {
        let sink = stderr_buf.clone();
        std::thread::spawn(move || {
            let mut chunk = [0u8; 4096];
            loop {
                match pipe.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => sink.lock().unwrap().extend_from_slice(&chunk[..n]),
                }
            }
        });
    }

    let mut guard = DaemonGuard {
        child: Some(child),
        stderr: stderr_buf,
    };

    if !wait_for_port(port, STARTUP_TIMEOUT) {
        panic!(
            "daemon did not start listening on {port} within {STARTUP_TIMEOUT:?}\n--- daemon stderr ---\n{}",
            guard.stderr_dump(),
        );
    }

    // reqwest's rustls backend gets pulled in via feature unification with the
    // daemon's production deps. The test process needs its own crypto provider.
    rayhunter_daemon::crypto_provider::install_default();

    let client = reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .gzip(true)
        .build()
        .unwrap();
    let base = format!("http://127.0.0.1:{port}");

    let resp = client
        .get(format!("{base}/index.html"))
        .send()
        .await
        .expect("GET /index.html failed");
    assert!(
        resp.status().is_success(),
        "GET /index.html returned {}",
        resp.status(),
    );
    let body = resp.text().await.expect("could not read index.html body");
    assert!(
        body.contains("Rayhunter"),
        "decompressed index.html body did not contain 'Rayhunter' marker (len={})",
        body.len(),
    );

    let resp = client
        .get(format!("{base}/api/qmdl-manifest"))
        .send()
        .await
        .expect("GET /api/qmdl-manifest failed");
    assert!(
        resp.status().is_success(),
        "GET /api/qmdl-manifest returned {}",
        resp.status(),
    );

    let resp = client
        .get(format!("{base}/api/measurements/1"))
        .send()
        .await
        .expect("GET /api/measurements/1 failed");
    assert!(resp.status().is_success(), "returned {}", resp.status());
    let body = resp.text().await.unwrap();
    let lines: Vec<serde_json::Value> = body
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 2, "unexpected measurements: {body}");
    assert_eq!(lines[0]["type"], "cell");
    assert_eq!(lines[0]["cell"], 20480257);
    assert_eq!(lines[1]["type"], "serving");
    for line in &lines {
        assert_eq!(line["pci"], 212);
        assert_eq!(line["earfcn"], 3350);
    }

    let resp = client
        .get(format!("{base}/api/pcap/1.pcapng"))
        .send()
        .await
        .expect("GET /api/pcap/1.pcapng failed");
    assert!(resp.status().is_success(), "returned {}", resp.status());
    assert!(resp.bytes().await.unwrap().len() > 100);

    for path in ["measurements/nope", "pcap/nope.pcapng"] {
        let resp = client
            .get(format!("{base}/api/{path}"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::NOT_FOUND, "{path}");
    }

    let status = guard
        .shutdown(SHUTDOWN_TIMEOUT)
        .expect("waiting for daemon exit failed");
    assert!(
        status.success(),
        "daemon did not exit cleanly after SIGINT: {status}\n--- daemon stderr ---\n{}",
        guard.stderr_dump(),
    );
}
