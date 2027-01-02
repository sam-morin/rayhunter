//! More pages: radar, hunt, collection, network, QR code and settings.

use crate::network::guest::{GuestInfo, GuestState};
use crate::network::{Request, VpnInfo, VpnState};
use qrcodegen::{QrCode, QrCodeEcc};
use wifi_station::WifiState;

use super::*;
use crate::display::places::{LEARN_FOR, Mode};

pub const SETTINGS_ROWS: usize = 9;

pub(super) fn radar(canvas: &mut Canvas, data: &ScreenData, frame: u32) {
    const CENTER: (i32, i32) = (64, 69);
    const RADIUS: f32 = 50.0;
    canvas.header("RADAR", data.good(), data);
    for radius in [17, 34, 50] {
        let at = Point::new(CENTER.0 - radius, CENTER.1 - radius);
        let Ok(()) = Circle::new(at, radius as u32 * 2 + 1)
            .into_styled(PrimitiveStyle::with_stroke(GRID, 1))
            .draw(canvas);
    }
    canvas.line((14, CENTER.1), (114, CENTER.1), 1, GRID);
    canvas.line((CENTER.0, 19), (CENTER.0, 119), 1, GRID);

    let on_circle = |degrees: f32, radius: f32| {
        let angle = degrees.to_radians();
        (
            CENTER.0 + (angle.cos() * radius).round() as i32,
            CENTER.1 + (angle.sin() * radius).round() as i32,
        )
    };
    let sweep = (frame % 24) as f32 * 15.0;
    for (behind, shade) in [
        (24.0, 0x0c3a24),
        (16.0, 0x14603a),
        (8.0, 0x1f9455),
        (0.0, 0x2ee67a),
    ] {
        let shade = if data.colorblind_mode {
            // the same shades in blue
            (shade & 0xff0000) | (shade & 0xff) << 8 | (shade >> 8 & 0xff)
        } else {
            shade
        };
        canvas.line(CENTER, on_circle(sweep - behind, RADIUS), 2, rgb(shade));
    }

    // Nobody knows the direction, so each cell just gets its own
    let direction = |pci: u16| (pci as f32 * 137.5) % 360.0;
    let distance = |rsrp: f32| {
        let part = (RSRP_BEST - rsrp) / (RSRP_BEST - RSRP_WORST);
        8.0 + part.clamp(0.0, 1.0) * (RADIUS - 12.0)
    };
    let mut blip = |pci: u16, rsrp: f32, size: i32, color: Rgb888| {
        let degrees = direction(pci);
        let (x, y) = on_circle(degrees, distance(rsrp));
        // brighter just after the sweep went over it
        let since = (sweep - degrees).rem_euclid(360.0);
        let grow = i32::from(since < 60.0);
        let size = size + grow * 2;
        canvas.rect(x - size / 2, y - size / 2, size, size, color);
    };
    for neighbor in data.neighbors.iter().take(16) {
        blip(neighbor.pci, neighbor.rsrp, 3, BLUE);
    }
    if let (Some((_, rsrp)), Some(pci)) = (data.signal.last(), data.serving_pci) {
        blip(pci, *rsrp, 5, TEXT);
    }
    canvas.text(
        &format!(
            "{}",
            data.neighbors.len() + usize::from(data.serving_pci.is_some())
        ),
        4,
        20,
        &FONT_7X13_BOLD,
        TEXT,
    );
    canvas.text("near", 4, 33, &FONT_5X8, DIM);
}

/// Whether the signal got better (1), worse (-1) or neither lately
fn trend(signal: &[(Duration, f32)]) -> i32 {
    let average = |from: u64, to: u64| {
        let range = Duration::from_secs(from)..Duration::from_secs(to);
        let values: Vec<f32> = signal
            .iter()
            .filter(|(age, _)| range.contains(age))
            .map(|(_, rsrp)| *rsrp)
            .collect();
        (!values.is_empty()).then(|| values.iter().sum::<f32>() / values.len() as f32)
    };
    match (average(0, 8), average(8, 30)) {
        (Some(now), Some(before)) if now - before >= 2.0 => 1,
        (Some(now), Some(before)) if before - now >= 2.0 => -1,
        _ => 0,
    }
}

pub(super) fn hunt(canvas: &mut Canvas, data: &ScreenData, frame: u32) {
    const BLOCKS: i32 = 14;
    canvas.header("HUNT", ORANGE, data);
    let Some((age, rsrp)) = data.signal.last() else {
        canvas.text_center("Listening...", 48, &FONT_7X13_BOLD, TEXT);
        canvas.text_center("no signal data yet", 66, &FONT_6X10, DIM);
        return;
    };
    canvas.text_center(&format!("{rsrp:.0}"), 22, &FONT_10X20, TEXT);
    canvas.text_center("dBm", 41, &FONT_5X8, DIM);

    let part = ((rsrp - RSRP_WORST) / (RSRP_BEST - RSRP_WORST)).clamp(0.0, 1.0);
    let lit = (part * BLOCKS as f32).round() as i32;
    for i in 0..BLOCKS {
        let color = match i {
            _ if i >= lit => GRID,
            0..=3 => BLUE,
            4..=7 => YELLOW,
            8..=10 => ORANGE,
            _ => RED,
        };
        let height = 8 + i;
        canvas.rect(9 + i * 8, 78 - height, 6, height, color);
    }
    canvas.text("cold", 9, 81, &FONT_5X8, DIM);
    canvas.text_right("hot", W - 9, 81, &FONT_5X8, DIM);

    let blink = frame % 4 < 3;
    let (text, color) = match trend(&data.signal) {
        _ if age.as_secs() > 10 => ("no update", DIM),
        1 => (if blink { "> WARMER <" } else { "  WARMER  " }, RED),
        -1 => ("colder...", BLUE),
        _ => ("steady", TEXT),
    };
    canvas.text_center(text, 94, &FONT_7X13_BOLD, color);
    let name = data.tower.as_ref().map(|t| {
        let name = carrier(&t.plmn).unwrap_or("site");
        format!("{name} {}", t.cell >> 8)
    });
    canvas.text_center(&name.unwrap_or_default(), 109, &FONT_5X8, DIM);
}

pub(super) fn collection(canvas: &mut Canvas, data: &ScreenData) {
    canvas.header("COLLECTION", YELLOW, data);
    canvas.text(&data.collected.to_string(), 5, 20, &FONT_10X20, TEXT);
    let x = 10 + data.collected.to_string().len() as i32 * 10;
    canvas.text("towers", x, 20, &FONT_6X10, TEXT);
    canvas.text("so far", x, 30, &FONT_6X10, DIM);
    if data.latest_towers.is_empty() {
        canvas.text_center("go find some!", 66, &FONT_6X10, DIM);
        return;
    }
    for (i, tower) in data.latest_towers.iter().take(4).enumerate() {
        let y = 44 + i as i32 * 18;
        canvas.rect(3, y, W - 6, 16, PANEL);
        canvas.rect(3, y, 3, 16, if i == 0 { data.good() } else { GRID });
        let name = carrier(&tower.plmn).unwrap_or(&tower.plmn);
        canvas.text(name, 9, y, &FONT_5X8, TEXT);
        canvas.text(&tower.site.to_string(), 9, y + 8, &FONT_5X8, DIM);
        let visits = format!("x{}", tower.visits);
        canvas.text_right(&visits, W - 6, y + 3, &FONT_6X10, YELLOW);
    }
}

pub(super) fn today(canvas: &mut Canvas, data: &ScreenData) {
    canvas.header("TODAY", data.good(), data);
    let today = &data.today;
    let rows = [
        (
            "recorded",
            duration_text(Duration::from_millis(today.recorded_ms)),
        ),
        ("towers", today.towers.len().to_string()),
        ("new towers", today.new_towers.to_string()),
        ("warnings", today.warnings.to_string()),
        ("dropouts", today.dropouts.to_string()),
        ("bookmarks", today.marks.to_string()),
    ];
    for (i, (label, value)) in rows.iter().enumerate() {
        let y = 20 + i as i32 * 14;
        let is_bad = *label == "warnings" && today.warnings > 0;
        canvas.text(label, 5, y, &FONT_6X10, DIM);
        let color = if is_bad { ORANGE } else { TEXT };
        canvas.text_right(value, W - 5, y, &FONT_6X10, color);
        canvas.rect(5, y + 11, W - 10, 1, PANEL);
    }
    canvas.text_center("hold Menu to bookmark", 108, &FONT_5X8, YELLOW);
}

pub(super) fn dropouts(canvas: &mut Canvas, data: &ScreenData) {
    let color = if data.is_dropped { RED } else { BLUE };
    canvas.header("DROPOUTS", color, data);
    if data.dropouts.is_empty() {
        canvas.text_center("None yet", 48, &FONT_7X13_BOLD, data.good());
        canvas.text_center("signal never went", 66, &FONT_6X10, DIM);
        canvas.text_center("silent for 30 sec", 77, &FONT_6X10, DIM);
        return;
    }
    for (i, dropout) in data.dropouts.iter().take(4).enumerate() {
        let y = 19 + i as i32 * 25;
        let is_now = i == 0 && data.is_dropped;
        canvas.rect(3, y, W - 6, 23, PANEL);
        canvas.rect(3, y, 3, 23, if is_now { RED } else { GRID });
        let at = if is_now { "NO SIGNAL" } else { &dropout.at };
        canvas.text(at, 9, y + 2, &FONT_5X8, if is_now { RED } else { DIM });
        let length = match dropout.secs {
            secs @ 0..120 => format!("{secs}s"),
            secs => duration_text(Duration::from_secs(secs)),
        };
        canvas.text_right(&length, W - 6, y + 2, &FONT_6X10, TEXT);
        let last = dropout.last.as_ref().map(|(plmn, site, rsrp)| {
            let name = carrier(plmn).unwrap_or(plmn);
            format!("{name} {site} {rsrp:.0}")
        });
        let last = last.unwrap_or_else(|| "tower unknown".to_string());
        canvas.text(&last, 9, y + 13, &FONT_5X8, TEXT);
    }
}

pub(super) fn storage(canvas: &mut Canvas, data: &ScreenData) {
    let Some(storage) = &data.storage else {
        canvas.header("STORAGE", BLUE, data);
        canvas.text_center("Free space unknown", 56, &FONT_6X10, DIM);
        return;
    };
    let disk = &storage.disk;
    let left = storage.time_left();
    let day = Duration::from_secs(24 * 60 * 60);
    let is_low = disk.free <= disk.limit || left.is_some_and(|left| left < day);
    // running into the limit is normal if old recordings make space
    let color = if is_low && !disk.deletes_old {
        RED
    } else {
        data.good()
    };
    canvas.header("STORAGE", color, data);

    let mb = |bytes: u64| bytes as f64 / (1024.0 * 1024.0);
    let free = format!("{:.0} MB", mb(disk.free));
    canvas.text(&free, 5, 19, &FONT_10X20, TEXT);
    let x = 10 + free.len() as i32 * 10;
    canvas.text("free", x, 26, &FONT_6X10, DIM);
    let width = W - 10;
    let used = disk.total.saturating_sub(disk.free) as f64 / disk.total.max(1) as f64;
    canvas.rect(5, 41, width, 8, GRID);
    canvas.rect(5, 41, (used * width as f64).round() as i32, 8, color);

    let rows = [
        ("recordings", storage.recordings.to_string()),
        (
            "they use",
            format!("{:.1} MB", mb(storage.recordings_bytes)),
        ),
        (
            "room for",
            match left {
                Some(left) if left >= day => {
                    format!("{} days", left.as_secs() / day.as_secs())
                }
                Some(left) => duration_text(left),
                None => "measuring".to_string(),
            },
        ),
    ];
    for (i, (label, value)) in rows.iter().enumerate() {
        let y = 55 + i as i32 * 14;
        canvas.text(label, 5, y, &FONT_6X10, DIM);
        canvas.text_right(value, W - 5, y, &FONT_6X10, TEXT);
        canvas.rect(5, y + 11, W - 10, 1, PANEL);
    }
    let then = if disk.deletes_old {
        "then the oldest go"
    } else {
        "then recording stops"
    };
    canvas.text_center(then, 104, &FONT_5X8, YELLOW);
}

pub(super) fn network(canvas: &mut Canvas, data: &ScreenData) {
    canvas.header("NETWORK", BLUE, data);
    let (state, color) = match data.wifi.state {
        WifiState::Connected => ("Connected", data.good()),
        WifiState::Disabled => ("Wi-Fi is off", DIM),
        WifiState::Connecting => ("Connecting...", YELLOW),
        WifiState::Recovering | WifiState::DataPathDead => ("Reconnecting", ORANGE),
        WifiState::Failed => ("Failed", RED),
    };
    canvas.text(state, 5, 21, &FONT_7X13_BOLD, color);
    let y = 38;
    canvas.text("wi-fi", 5, y, &FONT_5X8, DIM);
    let ssid = data.wifi.ssid.as_deref().unwrap_or("none");
    for (i, line) in wrap(ssid, 23, 2).iter().enumerate() {
        canvas.text(line, 5, y + 9 + i as i32 * 9, &FONT_5X8, TEXT);
    }
    canvas.text("open in a browser", 5, 70, &FONT_5X8, DIM);
    let address = web_address(data);
    for (i, line) in wrap(address.trim_start_matches("http://"), 20, 2)
        .iter()
        .enumerate()
    {
        canvas.text(line, 5, 80 + i as i32 * 10, &FONT_6X10, TEXT);
    }
    if data.wifi.ip.is_none() {
        canvas.text("on the Orbic's hotspot", 5, 98, &FONT_5X8, DIM);
    }
}

/// How suspicious things look, and why
pub(super) fn score(canvas: &mut Canvas, data: &ScreenData) {
    let color = data.score_color();
    canvas.header("SCORE", color, data);
    if data.recording_for.is_none() {
        canvas.text_center("Not recording", 56, &FONT_6X10, DIM);
        return;
    }
    let total = data.score.total.to_string();
    canvas.text(&total, 5, 18, &FONT_10X20, color);
    canvas.text(
        data.score.level(),
        10 + total.len() as i32 * 10,
        25,
        &FONT_6X10,
        TEXT,
    );
    for i in 0..20 {
        let is_lit = data.score.total > i as u32 * 5;
        let color = if is_lit { color } else { GRID };
        canvas.rect(5 + i * 6, 41, 4, 8, color);
    }
    if data.score.reasons.is_empty() {
        canvas.text_center("Nothing stands out", 66, &FONT_6X10, data.good());
    }
    for (i, reason) in data.score.reasons.iter().take(4).enumerate() {
        let y = 54 + i as i32 * 12;
        canvas.text(&format!("+{}", reason.points), 5, y, &FONT_6X10, YELLOW);
        canvas.text(reason.sign.text(), 27, y, &FONT_6X10, TEXT);
        let age = match reason.age.as_secs() / 60 {
            0 => "now".to_string(),
            minutes @ 1..60 => format!("{minutes}m"),
            minutes => format!("{}h", minutes / 60),
        };
        canvas.text_right(&age, W - 4, y + 1, &FONT_5X8, DIM);
    }
    canvas.text_center("a hint, not proof", 108, &FONT_5X8, DIM);
}

/// Where the device is, and how well it knows that place
pub(super) fn place(canvas: &mut Canvas, data: &ScreenData) {
    canvas.header("PLACE", BLUE, data);
    canvas.text_center("hold Menu: modes", 110, &FONT_5X8, YELLOW);
    let phone = match data.location_age {
        _ if !data.uses_location => "off".to_string(),
        None => "waiting".to_string(),
        Some(age) if age.as_secs() < 60 => "just now".to_string(),
        Some(age) => format!("{} ago", duration_text(age)),
    };
    if data.mode == Mode::Travel || data.is_away {
        let lines = if data.is_away {
            [
                "You seem to be away.",
                "It learns again once",
                "you're back.",
            ]
        } else {
            ["Every tower is new,", "so none is odd.", "Learns nothing."]
        };
        canvas.text(data.mode.name(), 5, 20, &FONT_7X13_BOLD, TEXT);
        for (i, line) in lines.into_iter().enumerate() {
            canvas.text(line, 5, 40 + i as i32 * 11, &FONT_6X10, DIM);
        }
        canvas.text("phone GPS", 5, 90, &FONT_6X10, DIM);
        canvas.text_right(&phone, W - 5, 90, &FONT_6X10, TEXT);
        return;
    }
    let Some(place) = &data.place else {
        canvas.text_center("On the move", 34, &FONT_7X13_BOLD, TEXT);
        canvas.text_center("or a new place.", 52, &FONT_6X10, DIM);
        canvas.text_center("Give it 5 minutes.", 63, &FONT_6X10, DIM);
        canvas.text("phone GPS", 5, 92, &FONT_6X10, DIM);
        canvas.text_right(&phone, W - 5, 92, &FONT_6X10, TEXT);
        return;
    };
    for line in wrap(&place.name, 17, 1) {
        canvas.text(&line, 5, 20, &FONT_7X13_BOLD, TEXT);
    }
    // while learning, the line has no room for it
    if data.mode == Mode::Auto && place.is_learned() {
        canvas.text_right("auto", W - 5, 35, &FONT_5X8, DIM);
    }
    let hour = 60 * 60 * 1000;
    let hours = place.watched_ms / hour;
    let total = LEARN_FOR.as_millis() as u64 / hour;
    let (status, color) = if place.is_moving() {
        ("this one moves".to_string(), DIM)
    } else if place.is_learned() {
        ("knows this place".to_string(), data.good())
    } else {
        (format!("learning, {hours} of {total}h"), YELLOW)
    };
    canvas.text(&status, 5, 35, &FONT_6X10, color);
    let width = W - 10;
    canvas.rect(5, 48, width, 6, GRID);
    canvas.rect(
        5,
        48,
        hours.min(total) as i32 * width / total as i32,
        6,
        color,
    );
    let rows = [
        ("towers", place.towers.len().to_string()),
        ("wi-fi names", place.networks.len().to_string()),
        ("phone GPS", phone),
    ];
    for (i, (label, value)) in rows.iter().enumerate() {
        let y = 62 + i as i32 * 14;
        canvas.text(label, 5, y, &FONT_6X10, DIM);
        canvas.text_right(value, W - 5, y, &FONT_6X10, TEXT);
        canvas.rect(5, y + 11, width, 1, PANEL);
    }
}

/// Shows before our pages disappear
pub fn render_stealth_hint() -> Canvas {
    let mut canvas = Canvas::new(BACKGROUND);
    canvas.text_center("STEALTH ON", 10, &FONT_10X20, TEXT);
    canvas.text_center("The screen turns off.", 40, &FONT_6X10, DIM);
    canvas.text_center("Then it looks like", 51, &FONT_6X10, DIM);
    canvas.text_center("a normal hotspot.", 62, &FONT_6X10, DIM);
    canvas.text_center("To get this back:", 82, &FONT_6X10, YELLOW);
    canvas.text_center("tap Menu 5x fast", 96, &FONT_7X13_BOLD, YELLOW);
    canvas
}

pub fn web_address(data: &ScreenData) -> String {
    let ip = data.wifi.ip.as_deref().unwrap_or("192.168.1.1");
    format!("http://{ip}:{}", data.port)
}

pub(super) fn qr(canvas: &mut Canvas, data: &ScreenData) {
    canvas.header("SCAN ME", TEXT, data);
    let address = web_address(data);
    let Ok(code) = QrCode::encode_text(&address, QrCodeEcc::Medium) else {
        canvas.text_center("no QR code", 60, &FONT_6X10, DIM);
        return;
    };
    draw_code(canvas, &code, 18, 103);
}

/// Draws it below `top`, in the middle of `height`.
fn draw_code(canvas: &mut Canvas, code: &QrCode, top: i32, height: i32) {
    // the code must have a white border of four modules
    let modules = code.size() + 8;
    let scale = height / modules;
    let size = modules * scale;
    let (left, top) = ((W - size) / 2, top + (height - size) / 2);
    canvas.rect(left, top, size, size, TEXT);
    for y in 0..code.size() {
        for x in 0..code.size() {
            if code.get_module(x, y) {
                let at = (left + (x + 4) * scale, top + (y + 4) * scale);
                canvas.rect(at.0, at.1, scale, scale, rgb(0));
            }
        }
    }
}

/// `chosen` is the row that's being changed, if any.
pub fn render_settings(data: &ScreenData, chosen: Option<usize>) -> Canvas {
    let mut canvas = Canvas::new(BACKGROUND);
    canvas.header("SETTINGS", TEXT, data);
    let on_off = |on| if on { "on" } else { "off" };
    let settings = &data.settings;
    let rows: [(&str, &str); SETTINGS_ROWS] = [
        ("screen on", settings.stay_on.name()),
        ("auto flip", on_off(settings.auto_flip)),
        ("theme", settings.theme.name()),
        ("new towers", on_off(settings.new_tower_popup)),
        ("odd towers", on_off(settings.unusual_tower_alert)),
        ("night mode", settings.night_mode.name()),
        ("stealth", on_off(settings.stealth)),
        ("Orbic menu", ">"),
        ("done", ""),
    ];
    for (i, (label, value)) in rows.into_iter().enumerate() {
        let y = 17 + i as i32 * 10;
        let is_chosen = chosen == Some(i);
        if is_chosen {
            canvas.rect(2, y, W - 4, 10, BLUE);
        }
        // dark on bright, which is readable in each theme
        let (label_color, value_color) = if is_chosen {
            (BACKGROUND, BACKGROUND)
        } else {
            (DIM, TEXT)
        };
        canvas.text(label, 6, y, &FONT_6X10, label_color);
        canvas.text_right(value, W - 6, y, &FONT_6X10, value_color);
    }
    let hint = match chosen {
        None => "hold Menu to change",
        Some(_) => "tap: next  hold: change",
    };
    canvas.text_center(hint, 110, &FONT_5X8, YELLOW);
    canvas.dots(Page::Settings);
    canvas.themed(settings.theme)
}

/// A list to go through with the button. Each row has a name, something short
/// on the right and whether it's less important.
fn menu(
    data: &ScreenData,
    title: &str,
    rows: &[(&str, &str, bool)],
    chosen: usize,
    hint: &str,
) -> Canvas {
    const SHOWN: usize = 6;
    let mut canvas = Canvas::new(BACKGROUND);
    canvas.header(title, BLUE, data);
    let first = (chosen + 1).saturating_sub(SHOWN);
    for (i, (name, right, is_minor)) in rows.iter().enumerate().skip(first).take(SHOWN) {
        let y = 18 + (i - first) as i32 * 14;
        let is_chosen = i == chosen;
        if is_chosen {
            canvas.rect(2, y, W - 4, 14, BLUE);
        }
        let color = match is_minor {
            _ if is_chosen => BACKGROUND,
            true => DIM,
            false => TEXT,
        };
        let room = if right.is_empty() { 17 } else { 13 };
        for line in wrap(name, room, 1) {
            canvas.text(&line, 6, y + 1, &FONT_7X13_BOLD, color);
        }
        canvas.text_right(right, W - 6, y + 2, &FONT_6X10, color);
    }
    canvas.text_center("tap: next   hold: choose", 106, &FONT_5X8, YELLOW);
    canvas.text_center(hint, 116, &FONT_5X8, DIM);
    canvas.themed(data.settings.theme)
}

/// The list of modes, and the device's own menu after them
pub fn render_modes(data: &ScreenData, chosen: usize) -> Canvas {
    let mut rows: Vec<_> = data
        .modes
        .iter()
        .map(|mode| {
            let right = if *mode == data.mode { "now" } else { "" };
            (mode.name(), right, false)
        })
        .collect();
    rows.push(("Orbic menu", "", true));
    let hint = if chosen == data.modes.len() {
        "hold to open"
    } else {
        "sets itself in 3 seconds"
    };
    menu(data, "WHERE ARE YOU?", &rows, chosen, hint)
}

/// What the VPN's menu offers, whether it's what's used now, and what it does
pub fn vpn_choices(vpn: &VpnInfo) -> Vec<(&str, bool, Request)> {
    if vpn.server.is_none() {
        return vec![];
    }
    let toggle = if vpn.is_on { "Turn off" } else { "Turn on" };
    let mut choices = vec![(toggle, false, Request::Toggle)];
    if vpn.first_stop.is_some() {
        let double = if vpn.is_double {
            "Double: turn off"
        } else {
            "Double: turn on"
        };
        choices.push((double, false, Request::ToggleDouble));
    }
    for server in vpn.server.iter().chain(&vpn.favorites).chain(&vpn.files) {
        let request = Request::Location(server.host.clone());
        if choices.iter().all(|(_, _, other)| *other != request) {
            let is_current = vpn.server.as_ref().is_some_and(|s| s.host == server.host);
            choices.push((&server.name, is_current, request));
        }
    }
    choices
}

pub fn render_vpn_menu(data: &ScreenData, chosen: usize) -> Canvas {
    let choices = vpn_choices(&data.vpn);
    let rows: Vec<_> = choices
        .iter()
        .map(|(name, is_current, _)| (*name, if *is_current { "now" } else { "" }, false))
        .collect();
    menu(data, "VPN", &rows, chosen, "wait to go back")
}

/// Such as "1.3 GB"
fn bytes_text(bytes: u64) -> String {
    match bytes as f64 {
        b if b < 1e3 => format!("{bytes} B"),
        b if b < 1e6 => format!("{:.0} KB", b / 1e3),
        b if b < 1e9 => format!("{:.1} MB", b / 1e6),
        b => format!("{:.1} GB", b / 1e9),
    }
}

/// Whether the hotspot goes through the VPN
pub(super) fn vpn(canvas: &mut Canvas, data: &ScreenData) {
    let vpn = &data.vpn;
    canvas.header("VPN", BLUE, data);
    let Some(server) = &vpn.server else {
        canvas.text_center("Not set up", 36, &FONT_7X13_BOLD, TEXT);
        canvas.text_center("Add it on the web", 58, &FONT_6X10, DIM);
        canvas.text_center("page, under Network.", 69, &FONT_6X10, DIM);
        return;
    };
    let (state, color) = match vpn.state {
        VpnState::Off => ("Off", DIM),
        VpnState::Connecting => ("Connecting...", YELLOW),
        VpnState::Connected => ("Connected", data.good()),
        VpnState::Failed => ("Can't connect", RED),
    };
    canvas.text(state, 5, 20, &FONT_7X13_BOLD, color);
    for line in wrap(&server.name, 20, 1) {
        canvas.text(&line, 5, 36, &FONT_6X10, TEXT);
    }
    let mut top = 54;
    if let Some(first) = vpn.first_stop.as_ref().filter(|_| vpn.is_double) {
        for line in wrap(&format!("via {}", first.name), 20, 1) {
            canvas.text(&line, 5, 47, &FONT_6X10, DIM);
        }
        top = 64;
    }
    if let Some(secs) = vpn.connected_secs {
        let rows = [
            ("for", duration_text(Duration::from_secs(secs))),
            ("down", bytes_text(vpn.down_bytes)),
            ("up", bytes_text(vpn.up_bytes)),
        ];
        for (i, (label, value)) in rows.iter().enumerate() {
            let y = top + i as i32 * 14;
            canvas.text(label, 5, y, &FONT_6X10, DIM);
            canvas.text_right(value, W - 5, y, &FONT_6X10, TEXT);
            canvas.rect(5, y + 11, W - 10, 1, PANEL);
        }
    } else {
        let lines = match vpn.is_on {
            true if vpn.kill_switch => ["Internet is paused", "until it connects."],
            true => ["Internet goes around", "the VPN meanwhile."],
            false => ["Internet doesn't use", "the VPN."],
        };
        for (i, line) in lines.into_iter().enumerate() {
            canvas.text(line, 5, top + 4 + i as i32 * 11, &FONT_6X10, DIM);
        }
    }
    canvas.text_center("hold Menu: change", 110, &FONT_5X8, YELLOW);
}

/// Joins the guest Wi-Fi when a phone scans it
fn wifi_code(guest: &GuestInfo) -> String {
    let escaped = |text: &str| {
        let mut out = String::new();
        for c in text.chars() {
            if matches!(c, '\\' | ';' | ',' | ':' | '"') {
                out.push('\\');
            }
            out.push(c);
        }
        out
    };
    let name = escaped(&guest.name);
    match &guest.password {
        Some(password) => format!("WIFI:T:WPA;S:{name};P:{};;", escaped(password)),
        None => format!("WIFI:T:nopass;S:{name};;"),
    }
}

/// The guest Wi-Fi, with a code that lets phones join
pub(super) fn guest(canvas: &mut Canvas, data: &ScreenData) {
    let guest = &data.guest;
    canvas.header("GUEST WI-FI", BLUE, data);
    let (state, hint) = match guest.state {
        GuestState::On => ("", ""),
        GuestState::Off => ("Off", "hold Menu: change"),
        GuestState::Starting => ("Starting...", ""),
        GuestState::Failed => ("Can't start", "hold Menu: change"),
    };
    if guest.state != GuestState::On {
        canvas.text_center(state, 36, &FONT_7X13_BOLD, TEXT);
        canvas.text_center("Internet for guests,", 58, &FONT_6X10, DIM);
        canvas.text_center("away from your stuff", 69, &FONT_6X10, DIM);
        canvas.text_center(hint, 110, &FONT_5X8, YELLOW);
        return;
    }
    if let Ok(code) = QrCode::encode_text(&wifi_code(guest), QrCodeEcc::Low) {
        draw_code(canvas, &code, 17, 76);
    }
    for line in wrap(&guest.name, 20, 1) {
        canvas.text_center(&line, 94, &FONT_6X10, TEXT);
    }
    let count = match guest.guests {
        1 => "1 guest".to_string(),
        n => format!("{n} guests"),
    };
    let line = match &guest.code {
        Some(code) => format!("code {code}   {count}"),
        None => count,
    };
    canvas.text_center(&line, 105, &FONT_5X8, YELLOW);
    canvas.text_center("hold Menu: change", 114, &FONT_5X8, DIM);
}

/// What the menu of the guest Wi-Fi does. The hotspot is there too, as without
/// it the web page may be out of reach.
pub const GUEST_CHOICES: [Request; 3] = [
    Request::ToggleGuests,
    Request::NewGuestCode,
    Request::ToggleHotspot,
];

pub fn render_guest_menu(data: &ScreenData, chosen: usize) -> Canvas {
    let state = |is_on| if is_on { "on" } else { "off" };
    let rows = [
        ("Guest Wi-Fi", state(data.guest.is_on), false),
        ("New code", "", false),
        ("Hotspot", state(data.is_hotspot_on), false),
    ];
    menu(data, "WI-FI", &rows, chosen, "wait to go back")
}

/// Confirms the mode
pub fn render_mode_set(data: &ScreenData) -> Canvas {
    let mut canvas = Canvas::new(BACKGROUND);
    let text = match data.mode {
        Mode::Auto => ["Finds out by itself", "where you are."],
        Mode::Travel => ["No tower is odd", "while you travel."],
        Mode::Place(_) => ["Learns the towers here", "and spots odd ones."],
    };
    canvas.text_center("mode", 26, &FONT_6X10, DIM);
    for line in wrap(data.mode.name(), 12, 2).iter().take(1) {
        canvas.text_center(line, 42, &FONT_10X20, GREEN);
    }
    for (i, line) in text.into_iter().enumerate() {
        canvas.text_center(line, 74 + i as i32 * 12, &FONT_5X8, TEXT);
    }
    canvas.themed(data.settings.theme)
}

/// How long both buttons must be held to restart the device
pub const RESTART_HELD: Duration = Duration::from_secs(3);

/// Counts down while both buttons are held.
pub fn render_restart(left: Duration) -> Canvas {
    let mut canvas = Canvas::new(BACKGROUND);
    if left.is_zero() {
        canvas.text_center("Restarting", 44, &FONT_10X20, ORANGE);
        canvas.text_center("back in a minute", 70, &FONT_6X10, DIM);
        return canvas;
    }
    canvas.text_center("Restart in", 18, &FONT_10X20, TEXT);
    let seconds = left.as_secs_f32().ceil();
    canvas.text_center(&seconds.to_string(), 46, &FONT_10X20, ORANGE);
    let held = 1.0 - left.as_secs_f32() / RESTART_HELD.as_secs_f32();
    let width = W - 24;
    canvas.rect(12, 76, width, 8, PANEL);
    canvas.rect(12, 76, (width as f32 * held) as i32, 8, ORANGE);
    canvas.text_center("keep holding both", 94, &FONT_6X10, DIM);
    canvas.text_center("or let go to cancel", 106, &FONT_6X10, DIM);
    canvas
}

/// Celebrates a tower that was never seen before.
pub fn render_new_tower(data: &ScreenData, frame: u32) -> Canvas {
    let mut canvas = Canvas::new(rgb(0x0a2440));
    for i in 0..18_i32 {
        let x = (i * 47 + 11) % W;
        let y = (i * 31 + frame as i32 * (3 + i % 3)) % W;
        let color = [YELLOW, GREEN, BLUE, ORANGE][i as usize % 4];
        canvas.rect(x, y, 3, 3, color);
    }
    canvas.rect(6, 30, W - 12, 66, PANEL);
    let color = if frame.is_multiple_of(2) {
        YELLOW
    } else {
        TEXT
    };
    canvas.text_center("NEW TOWER!", 35, &FONT_10X20, color);
    if let Some(tower) = &data.tower {
        let name = carrier(&tower.plmn).unwrap_or(&tower.plmn);
        canvas.text_center(name, 57, &FONT_7X13_BOLD, TEXT);
        canvas.text_center(&(tower.cell >> 8).to_string(), 71, &FONT_6X10, DIM);
    }
    let count = format!("#{} in your collection", data.collected);
    canvas.text_center(&count, 84, &FONT_5X8, YELLOW);
    canvas.themed(data.settings.theme)
}

/// Tells that a tower isn't normal for this place, which is often harmless.
pub fn render_unusual_tower(data: &ScreenData, frame: u32) -> Canvas {
    let mut canvas = Canvas::new(rgb(0x33290a));
    let border = if frame % 8 < 4 { YELLOW } else { PANEL };
    canvas.rect(0, 0, W, 3, border);
    canvas.rect(0, W - 3, W, 3, border);
    canvas.text_center("UNUSUAL", 10, &FONT_10X20, YELLOW);
    canvas.text_center("TOWER HERE", 30, &FONT_7X13_BOLD, YELLOW);
    if let Some(tower) = &data.tower {
        let name = carrier(&tower.plmn).unwrap_or(&tower.plmn);
        canvas.text_center(name, 50, &FONT_7X13_BOLD, TEXT);
        let site = format!("site {}", tower.cell >> 8);
        canvas.text_center(&site, 64, &FONT_6X10, TEXT);
    }
    canvas.text_center("Never seen at this place.", 82, &FONT_5X8, TEXT);
    canvas.text_center("Often harmless.", 92, &FONT_5X8, TEXT);
    canvas.text_center("press Menu to close", 110, &FONT_5X8, DIM);
    canvas
}

pub fn render_marked(data: &ScreenData) -> Canvas {
    let mut canvas = Canvas::new(BACKGROUND);
    canvas.text_center("Bookmarked", 36, &FONT_10X20, YELLOW);
    let text = match data.recording_for {
        Some(_) => "in this recording",
        None => "but not recording",
    };
    canvas.text_center(text, 64, &FONT_6X10, TEXT);
    canvas.themed(data.settings.theme)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_trend() {
        let signal = |old: f32, new: f32| {
            let point = |age, rsrp| (Duration::from_secs(age), rsrp);
            [point(25, old), point(15, old), point(6, new), point(1, new)]
        };
        assert_eq!(trend(&signal(-100.0, -90.0)), 1);
        assert_eq!(trend(&signal(-90.0, -100.0)), -1);
        assert_eq!(trend(&signal(-90.0, -91.0)), 0);
        assert_eq!(trend(&[]), 0);
    }
}
