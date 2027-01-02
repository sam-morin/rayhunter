//! Reading the subscriber's home PLMN list off the SIM over a serial AT
//! command interface.

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::time::{Duration, Instant};

use log::debug;
use tokio::sync::{Mutex, oneshot};

use crate::plmn::{PACKED_BCD_LEN, decode_packed_bcd};
use crate::sim::{ServingCell, ServingSignal, SimError};

const TIMEOUT: Duration = Duration::from_secs(3);

/// Ask the modem to read the first two records of EF_HPLMNwAcT off the SIM.
///
/// EF_HPLMNwAcT is the file whose "data field shall contain the HPLMN code, or
/// codes together with the respected access technology" -- that is, the
/// operator(s) the card considers to be its own home network. TS 31.102 §4.2.54 gives
/// "Identifier: '6F62'", "Structure: Transparent" and "File size: 5n (n >= 1)
/// bytes".
///
/// Syntax is table 78 of 3GPP TS 27.007 §8.18, p. 138 of
/// <https://www.etsi.org/deliver/etsi_ts/127000_127099/127007/19.06.00_60/ts_127007v190600p.pdf>:
///     +CRSM=<command>,<fileid>,<P1>,<P2>,<P3>
/// where:
/// * `command` = `176`, or READ BINARY
/// * `fileid` = `28514`, or `0x6F62`, which is `EFHPLMNwAcT`'s file ID
/// * `<P1>,<P2>,<P3>` = `0,0,10`, or offset 0, read 10 bytes, i.e. the first two 5-byte records.
///
///   If a nonzero offset is needed, refer to TS 102 221 §11.1.3.2:
///   <https://www.etsi.org/deliver/etsi_ts/102200_102299/102221/18.03.00_60/ts_102221v180300p.pdf>
///
/// Two records is arbitrary. The file is "5n (n >= 1) bytes" with no upper
/// bound and we never tried reading more.
const READ_EF_HPLMNWACT: &str = "AT+CRSM=176,28514,0,0,10";

const RECORD_LEN: usize = 5;

pub async fn get_home_plmn(port: &str) -> Result<BTreeSet<String>, SimError> {
    let response = send_at_command(port, READ_EF_HPLMNWACT).await?;
    let (sw1, sw2, payload) = parse_crsm_response(&response)?;

    if !is_normal_ending(sw1, sw2) {
        return Err(SimError::AtCommandError(format!(
            "reading EF_HPLMNwAcT failed with status {sw1},{sw2}"
        )));
    }

    let plmns = parse_hplmnwact(&payload);
    if plmns.is_empty() {
        return Err(SimError::AtCommandError(
            "EF_HPLMNwAcT contained no usable PLMN".to_string(),
        ));
    }
    Ok(plmns)
}

/// Ask for the registration status with the location, 3GPP TS 27.007 §10.1.22.
/// `2` adds the tracking area and cell to the answer. It would also report each
/// change unasked, so it's turned off again at once.
const READ_REGISTRATION: &str = "AT+CEREG=2;+CEREG?;+CEREG=0";

/// Ask for the network, 3GPP TS 27.007 §7.3. `3` only sets the format: first to
/// numbers, then back to the default of long names.
const READ_OPERATOR: &str = "AT+COPS=3,2;+COPS?;+COPS=3,0";

/// `<AcT>` of E-UTRAN in both answers
const ACT_LTE: &str = "7";

pub async fn get_serving_cell(port: &str) -> Result<ServingCell, SimError> {
    let plmn = parse_operator(&send_at_command(port, READ_OPERATOR).await?)?;
    let (tac, cell) = parse_registration(&send_at_command(port, READ_REGISTRATION).await?)?;
    Ok(ServingCell { plmn, tac, cell })
}

/// Ask for the RSRP, with a command of Qualcomm. The Orbic doesn't know the
/// standard `AT+CESQ`.
const READ_SIGNAL: &str = "AT$QCRSRP?";

pub async fn get_serving_signal(port: &str) -> Result<Option<ServingSignal>, SimError> {
    parse_signal(&send_at_command(port, READ_SIGNAL).await?)
}

/// Parse `$QCRSRP: <pci>,<earfcn>,"<rsrp>"`, which goes on with the same for
/// each neighbor. Without any cell, there's only an `OK`.
fn parse_signal(response: &str) -> Result<Option<ServingSignal>, SimError> {
    if !response.lines().any(|line| line.trim() == "OK") {
        return Err(SimError::AtCommandError("no signal report".to_string()));
    }
    let fields = match answer_fields(response, "$QCRSRP:") {
        Ok(fields) if fields != [""] => fields,
        _ => return Ok(None),
    };
    if let [pci, earfcn, rsrp, ..] = fields[..]
        && let (Ok(pci), Ok(earfcn), Ok(rsrp)) = (pci.parse(), earfcn.parse(), rsrp.parse::<f32>())
        && (-145.0..=-20.0).contains(&rsrp)
    {
        return Ok(Some(ServingSignal { pci, earfcn, rsrp }));
    }
    Err(SimError::AtCommandError(
        "the signal report makes no sense".to_string(),
    ))
}

/// The fields of the answer that starts with this, without quotes
fn answer_fields<'a>(response: &'a str, start: &str) -> Result<Vec<&'a str>, SimError> {
    response
        .lines()
        .filter_map(|line| line.trim().strip_prefix(start))
        .map(|fields| fields.split(',').map(|f| f.trim().trim_matches('"')))
        .map(|fields| fields.collect())
        .next()
        .ok_or_else(|| SimError::AtCommandError(format!("no {start} in the response")))
}

/// Parse `+COPS: <mode>,<format>,<oper>,<AcT>`, where a numeric `<oper>` is the
/// MCC followed by the MNC.
fn parse_operator(response: &str) -> Result<String, SimError> {
    let fields = answer_fields(response, "+COPS:")?;
    match fields[..] {
        [_, "2", operator, ACT_LTE, ..]
            if matches!(operator.len(), 5 | 6) && operator.bytes().all(|b| b.is_ascii_digit()) =>
        {
            Ok(format!("{}-{}", &operator[..3], &operator[3..]))
        }
        _ => Err(SimError::AtCommandError(
            "not on an LTE network".to_string(),
        )),
    }
}

/// Parse `+CEREG: <n>,<stat>,<tac>,<ci>,<AcT>`, where `<tac>` and `<ci>` are
/// hexadecimal. The Orbic has another field before `<ci>`, as older versions of
/// the standard did.
fn parse_registration(response: &str) -> Result<(u32, u32), SimError> {
    let fields = answer_fields(response, "+CEREG:")?;
    // registered at home, or roaming
    if let ["2", "1" | "5", tac, cell, ACT_LTE] | ["2", "1" | "5", tac, _, cell, ACT_LTE] =
        fields[..]
        && let (Ok(tac), Ok(cell)) = (u32::from_str_radix(tac, 16), u32::from_str_radix(cell, 16))
        && tac <= 0xffff
        && cell <= 0x0fff_ffff
    {
        return Ok((tac, cell));
    }
    Err(SimError::AtCommandError("not registered".to_string()))
}

/// Table 10.7 ("Status byte coding - normal processing") of ETSI TS 102 221
/// V18.3.0 §10.2.1.1 lists exactly three normal endings, and this matches them:
/// <https://www.etsi.org/deliver/etsi_ts/102200_102299/102221/18.03.00_60/ts_102221v180300p.pdf>
fn is_normal_ending(sw1: u8, sw2: u8) -> bool {
    matches!((sw1, sw2), (0x90, 0x00) | (0x91 | 0x92, _))
}

/// Send one AT command and read until a terminating status line.
///
/// `\r` terminates the command line. Command echo is left enabled, so parse by
/// line, not by position. pysim likewise leaves the modem's echo setting alone
/// and detects it instead:
/// <https://github.com/osmocom/pysim/blob/25e43e1540144be9026a2733bc3a4271b8fa7d25/pySim/transport/modem_atcmd.py#L108-L124>
async fn send_at_command(port: &str, command: &str) -> Result<String, SimError> {
    // answers to two at once would get mixed up
    static ONE_AT_A_TIME: Mutex<()> = Mutex::const_new(());
    let timed_out =
        || SimError::AtCommandError(format!("timed out waiting for a response to {command:?}"));

    let (path, line) = (port.to_string(), format!("{command}\r"));
    let at = async {
        let guard = ONE_AT_A_TIME.lock().await;
        let (sender, receiver) = oneshot::channel();
        // opening it could block for good. Nothing waits for this thread then,
        // and as it keeps the guard, there's never more than one.
        std::thread::spawn(move || {
            let _ = sender.send(exchange(&path, &line));
            drop(guard);
        });
        receiver.await
    };
    let response = tokio::time::timeout(TIMEOUT * 2, at)
        .await
        .map_err(|_| timed_out())?
        .map_err(|e| SimError::AtCommandError(e.to_string()))??;
    if !is_terminated(&response) {
        return Err(timed_out());
    }

    debug!("AT command {command:?} -> {response:?}");
    Ok(response)
}

/// Write a line, and read until the response is over or the time is up.
///
/// The port is opened without `O_NONBLOCK`. With it, the Orbic only allows that
/// once, and fails with `EAGAIN` ever after.
fn exchange(port: &str, line: &str) -> Result<String, SimError> {
    let failed = |e: std::io::Error| SimError::AtCommandError(format!("couldn't open {port}: {e}"));
    let mut file = std::fs::File::options()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY)
        .open(port)
        .map_err(failed)?;
    set_raw(&file).map_err(failed)?;

    let deadline = Instant::now() + TIMEOUT;
    file.write_all(line.as_bytes())?;
    let mut response = String::new();
    let mut chunk = [0u8; 512];
    while !is_terminated(&response) && wait_readable(&file, deadline)? {
        let n = file.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        response.push_str(&String::from_utf8_lossy(&chunk[..n]));
    }
    Ok(response)
}

/// Keep the terminal layer from changing or echoing anything.
fn set_raw(file: &std::fs::File) -> std::io::Result<()> {
    let fd = file.as_raw_fd();
    let mut settings = std::mem::MaybeUninit::<libc::termios>::uninit();
    // SAFETY: the descriptor is open, and the settings are only used once
    // `tcgetattr` has filled them in.
    unsafe {
        if libc::tcgetattr(fd, settings.as_mut_ptr()) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut settings = settings.assume_init();
        libc::cfmakeraw(&mut settings);
        settings.c_cflag |= libc::CREAD | libc::CLOCAL;
        if libc::tcsetattr(fd, libc::TCSANOW, &settings) != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Returns false once the deadline has passed.
fn wait_readable(file: &std::fs::File, deadline: Instant) -> std::io::Result<bool> {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(false);
        }
        let mut poll = libc::pollfd {
            fd: file.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: there's exactly one entry, and it outlives the call.
        match unsafe { libc::poll(&mut poll, 1, left.as_millis() as libc::c_int + 1) } {
            0 => return Ok(false),
            n if n > 0 => return Ok(true),
            _ => {
                let e = std::io::Error::last_os_error();
                if e.kind() != std::io::ErrorKind::Interrupted {
                    return Err(e);
                }
            }
        }
    }
}

/// Whether a response buffer has reached a final result code. Same set pysim
/// terminates on:
/// <https://github.com/osmocom/pysim/blob/25e43e1540144be9026a2733bc3a4271b8fa7d25/pySim/transport/modem_atcmd.py#L80-L88>
///
/// `+CME ERROR: <err>` is "similar to the regular ERROR result code" and is what
/// `+CRSM` returns "when the command cannot be passed to the SIM" (3GPP TS 27.007
/// §9.2 and §8.18). `+CMS ERROR:` is the SMS-flavoured equivalent from TS 27.005
/// and shouldn't turn up here, but firmware is careless about error namespaces
/// and treating it as terminal beats waiting out the timeout.
fn is_terminated(response: &str) -> bool {
    response.lines().map(str::trim).any(|line| {
        line == "OK"
            || line == "ERROR"
            || line.starts_with("+CME ERROR:")
            || line.starts_with("+CMS ERROR:")
    })
}

/// Parse `+CRSM: <sw1>,<sw2>[,<response>]`, per table 78 of 3GPP TS 27.007
/// §8.18 ("Restricted SIM access +CRSM"), p. 138 of
/// <https://www.etsi.org/deliver/etsi_ts/127000_127099/127007/19.06.00_60/ts_127007v190600p.pdf>.
///
/// `<sw1>`/`<sw2>` are a pair of status codes that have to be checked together,
/// see [`is_normal_ending`]. They're always present; `<response>` is not, since
/// it's the "response of a successful completion of the command previously
/// issued". Both are "integer type", hence decimal parsing even though every
/// status word table is written in hex (`144,0` is `0x90,0x00`).
fn parse_crsm_response(response: &str) -> Result<(u8, u8, Vec<u8>), SimError> {
    let line = response
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("+CRSM:"))
        .ok_or_else(|| {
            SimError::AtCommandError(format!("no +CRSM line in response {response:?}"))
        })?;

    let mut fields = line.trim_start_matches("+CRSM:").trim().split(',');
    let mut next_u8 = |what: &str| -> Result<u8, SimError> {
        fields
            .next()
            .map(str::trim)
            .and_then(|f| f.parse::<u8>().ok())
            .ok_or_else(|| SimError::AtCommandError(format!("couldn't parse {what} from {line:?}")))
    };
    let sw1 = next_u8("sw1")?;
    let sw2 = next_u8("sw2")?;

    let payload = match fields.next() {
        Some(field) => decode_hex(field.trim().trim_matches('"')).ok_or_else(|| {
            SimError::AtCommandError(format!("couldn't decode hex payload in {line:?}"))
        })?,
        None => Vec::new(),
    };

    Ok((sw1, sw2, payload))
}

/// Decode a hex string, ignoring any whitespace within it.
fn decode_hex(s: &str) -> Option<Vec<u8>> {
    let digits: Vec<u8> = s
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .map(|b| (b as char).to_digit(16).map(|d| d as u8))
        .collect::<Option<Vec<u8>>>()?;

    if !digits.len().is_multiple_of(2) {
        return None;
    }
    Some(digits.chunks(2).map(|c| (c[0] << 4) | c[1]).collect())
}

/// Pull every usable PLMN out of an EF_HPLMNwAcT payload: a flat array of
/// 5-byte records, decoded like pysim's `EF_xPLMNwAcT`, including the all-`0xFF`
/// skip:
/// <https://github.com/osmocom/pysim/blob/25e43e1540144be9026a2733bc3a4271b8fa7d25/pySim/ts_51_011.py#L868-L872>
///
/// The AcT mask is dropped. Bit 15 is UTRAN, while E-UTRAN is a 3-bit field at
/// bits 14-12 (`0x7000`):
/// <https://github.com/osmocom/pysim/blob/25e43e1540144be9026a2733bc3a4271b8fa7d25/pySim/utils.py#L186-L207>
///
/// So one operator can appear twice, as `..8000` (UTRAN) and `..4000` (E-UTRAN
/// WB-S1 + NB-S1); the set collapses those. Trailing partial records are
/// ignored.
fn parse_hplmnwact(payload: &[u8]) -> BTreeSet<String> {
    payload
        .chunks(RECORD_LEN)
        .filter_map(|record| decode_packed_bcd(record.get(..PACKED_BCD_LEN)?))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::os::fd::FromRawFd;

    use super::*;

    fn set(plmns: &[&str]) -> BTreeSet<String> {
        plmns.iter().map(|p| p.to_string()).collect()
    }

    #[test]
    fn detects_terminators() {
        assert!(is_terminated("\r\nOK\r\n"));
        assert!(is_terminated("\r\nERROR\r\n"));
        assert!(is_terminated("\r\n+CME ERROR: unknown\r\n"));
        assert!(!is_terminated("\r\n+CRSM: 144,0,\"32F230"));
        assert!(!is_terminated(""));
    }

    #[test]
    fn accepts_only_normal_ending_status_words() {
        // TS 102 221 table 10.7, normal processing.
        assert!(is_normal_ending(0x90, 0x00));
        assert!(is_normal_ending(0x91, 0x20));
        assert!(is_normal_ending(0x92, 0x01));

        // 0x90 is only a success paired with sw2 == 0x00.
        assert!(!is_normal_ending(0x90, 0x04));

        // GSM-only codes: +CRSM gives us the payload inline, so treating these
        // as success would mean silently parsing data we never fetched.
        assert!(!is_normal_ending(0x9E, 0x0A));
        assert!(!is_normal_ending(0x9F, 0x0A));

        // "File not found" and friends.
        assert!(!is_normal_ending(0x6A, 0x82));
        assert!(!is_normal_ending(0x6F, 0x00));
    }

    #[test]
    fn parses_successful_crsm_response() {
        // Real response from a TP-Link M7350.
        let raw =
            "AT+CRSM=176,28514,0,0,10\r\n\r\n+CRSM: 144,0,\"32F230400032F2308000\"\r\n\r\nOK\r\n";
        let (sw1, sw2, payload) = parse_crsm_response(raw).unwrap();
        assert_eq!((sw1, sw2), (144, 0));
        assert_eq!(
            payload,
            vec![0x32, 0xF2, 0x30, 0x40, 0x00, 0x32, 0xF2, 0x30, 0x80, 0x00]
        );
    }

    #[test]
    fn parses_file_not_found_without_payload() {
        let (sw1, sw2, payload) = parse_crsm_response("\r\n+CRSM: 106,130\r\n\r\nOK\r\n").unwrap();
        assert_eq!((sw1, sw2), (106, 130));
        assert!(payload.is_empty());
    }

    #[test]
    fn errors_when_no_crsm_line_present() {
        assert!(parse_crsm_response("\r\n+CME ERROR: unknown\r\n").is_err());
    }

    #[tokio::test]
    async fn asks_again_and_again() {
        let (mut modem, mut port) = (0, 0);
        let mut name = [0; 128];
        // SAFETY: all pointers are valid, and the unused ones may be null
        let result = unsafe {
            libc::openpty(
                &mut modem,
                &mut port,
                name.as_mut_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(result, 0);
        // SAFETY: `openpty` ended it with a zero, and nobody else has `modem`
        let (name, mut modem) = unsafe {
            let name = std::ffi::CStr::from_ptr(name.as_ptr());
            (
                name.to_str().unwrap().to_string(),
                std::fs::File::from_raw_fd(modem),
            )
        };
        std::thread::spawn(move || {
            let mut line = vec![];
            let mut byte = [0];
            while modem.read_exact(&mut byte).is_ok() {
                line.push(byte[0]);
                if byte[0] == b'\r' {
                    let answer: &[u8] = match &line[..] {
                        b"AT+SILENT\r" => b"",
                        line if line.starts_with(b"AT+COPS") => {
                            b"\r\n+COPS: 0,2,\"310410\",7\r\n\r\nOK\r\n"
                        }
                        _ => b"\r\n+CEREG: 2,1,\"1\",\"2\",7\r\n\r\nOK\r\n",
                    };
                    modem.write_all(answer).unwrap();
                    line.clear();
                }
            }
        });
        for _ in 0..3 {
            let cell = get_serving_cell(&name).await.unwrap();
            assert_eq!((cell.plmn.as_str(), cell.tac, cell.cell), ("310-410", 1, 2));
        }
        assert!(send_at_command(&name, "AT+SILENT").await.is_err());
        assert!(send_at_command("/dev/does-not-exist", "AT").await.is_err());
    }

    #[test]
    fn parses_serving_cell() {
        let echo = "AT+COPS=3,2;+COPS?;+COPS=3,0\r\r\n";
        let operator = |answer: &str| parse_operator(&format!("{echo}{answer}\r\n\r\nOK\r\n"));
        assert_eq!(operator("+COPS: 0,2,\"310410\",7").unwrap(), "310-410");
        assert_eq!(operator("+COPS: 0,2,\"26001\",7").unwrap(), "260-01");
        assert!(operator("+COPS: 0").is_err());
        assert!(operator("+COPS: 0,2,\"310410\",2").is_err());
        assert!(operator("+COPS: 0,0,\"AT&T\",7").is_err());

        let echo = "AT+CEREG=2;+CEREG?;+CEREG=0\r\r\n";
        let registration =
            |answer: &str| parse_registration(&format!("{echo}{answer}\r\n\r\nOK\r\n"));
        let found = registration("+CEREG: 2,5,\"1A2B\",\"0ABCDEF\",7").unwrap();
        assert_eq!(found, (0x1a2b, 0xabcdef));
        let found = registration("+CEREG: 2,5,\"1A2B\",\"DB\",\"0ABCDEF\",7").unwrap();
        assert_eq!(found, (0x1a2b, 0xabcdef));
        assert!(registration("+CEREG: 2,2").is_err());
        assert!(registration("+CEREG: 2,2,\"1A2B\",\"0ABCDEF\",7").is_err());
        assert!(registration("+CEREG: 2,1,\"1A2B\",\"FFFFFFFF\",7").is_err());
        assert!(parse_registration("ERROR").is_err());
    }

    #[test]
    fn parses_signal() {
        let signal =
            |answer: &str| parse_signal(&format!("AT$QCRSRP?\r\r\n{answer}\r\n\r\nOK\r\n"));
        let found = signal("$QCRSRP: 372,2025,\"-097.40\",192,2025,\"-098.50\"").unwrap();
        let expected = ServingSignal {
            pci: 372,
            earfcn: 2025,
            rsrp: -97.4,
        };
        assert_eq!(found, Some(expected));
        assert_eq!(signal("").unwrap(), None);
        assert_eq!(signal("$QCRSRP: ").unwrap(), None);
        assert!(signal("$QCRSRP: 372,2025,\"0\"").is_err());
        assert!(signal("$QCRSRP: 372").is_err());
        assert!(parse_signal("ERROR").is_err());
    }

    #[test]
    fn rejects_malformed_hex() {
        assert_eq!(decode_hex("32F"), None);
        assert_eq!(decode_hex("32FZ"), None);
    }

    #[test]
    fn parses_real_tplink_payload() {
        // 232-03 on E-UTRAN (0x4000), then the same PLMN on UTRAN (0x8000).
        let payload = [0x32, 0xF2, 0x30, 0x40, 0x00, 0x32, 0xF2, 0x30, 0x80, 0x00];
        assert_eq!(parse_hplmnwact(&payload), set(&["232-03"]));
    }

    #[test]
    fn parses_real_orbic_payload() {
        // 311-480 (Verizon) on E-UTRAN, then an unused record: covers a
        // 3-digit MNC and trailing 0xFF padding.
        let payload = [0x13, 0x01, 0x84, 0x40, 0x00, 0xFF, 0xFF, 0xFF, 0x00, 0x00];
        assert_eq!(parse_hplmnwact(&payload), set(&["311-480"]));
    }

    #[test]
    fn parses_real_orbic_response_end_to_end() {
        let raw = "\r\n+CRSM: 144,0,\"1301844000FFFFFF0000\"\r\n\r\nOK\r\n";
        let (sw1, _, payload) = parse_crsm_response(raw).unwrap();
        assert_eq!(sw1, 144);
        assert_eq!(parse_hplmnwact(&payload), set(&["311-480"]));
    }

    #[test]
    fn skips_unused_leading_records() {
        let payload = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x32, 0xF2, 0x30, 0x40, 0x00];
        assert_eq!(parse_hplmnwact(&payload), set(&["232-03"]));
    }

    #[test]
    fn handles_three_digit_mnc() {
        let payload = [0x13, 0x00, 0x62, 0x40, 0x00];
        assert_eq!(parse_hplmnwact(&payload), set(&["310-260"]));
    }

    #[test]
    fn returns_none_for_empty_or_padded_file() {
        assert!(parse_hplmnwact(&[]).is_empty());
        assert!(parse_hplmnwact(&[0xFF; 10]).is_empty());
    }

    #[test]
    fn ignores_trailing_partial_record() {
        let payload = [0x32, 0xF2, 0x30, 0x40, 0x00, 0xFF, 0xFF];
        assert_eq!(parse_hplmnwact(&payload), set(&["232-03"]));
    }

    #[test]
    fn keeps_distinct_plmns() {
        // 232-03 on E-UTRAN, then 232-07 on UTRAN.
        let payload = [0x32, 0xF2, 0x30, 0x40, 0x00, 0x32, 0xF2, 0x70, 0x80, 0x00];
        assert_eq!(parse_hplmnwact(&payload), set(&["232-03", "232-07"]));
    }
}
