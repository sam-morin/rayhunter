//! Full-screen pages for 128x128 color screens: home, tower, signal, warnings
//! and an alert. Drawing is separate from collecting the data, so that pages
//! can be previewed on a computer (see the `write_previews` test).

use std::sync::Arc;
use std::time::Duration;

use crate::network::VpnInfo;
use crate::network::guest::GuestInfo;
use embedded_graphics::{
    mono_font::{
        MonoFont, MonoTextStyle,
        ascii::{FONT_5X8, FONT_6X10, FONT_7X13_BOLD, FONT_10X20},
    },
    pixelcolor::Rgb888,
    prelude::*,
    primitives::{Circle, Line, PrimitiveStyle, Rectangle},
    text::{Alignment, Baseline, Text, TextStyleBuilder},
};
use rayhunter::analysis::analyzer::EventType;
use serde::{Deserialize, Serialize};
use wifi_station::WifiStatus;

use crate::battery::{BatteryState, LOW_BATTERY_LEVEL};
use crate::display::DisplayState;
use crate::display::collection::SeenTower;
use crate::display::journal::{Dropout, Today};
use crate::display::layout::ScreenLayout;
use crate::display::live::Disk;
use crate::display::places::{Mode, Place};
use crate::display::score::Score;
use crate::display::settings::{ScreenSettings, Theme};

mod extra;
mod own;
pub use extra::{
    GUEST_CHOICES, RESTART_HELD, SETTINGS_ROWS, render_guest_menu, render_marked, render_mode_set,
    render_modes, render_new_tower, render_restart, render_settings, render_stealth_hint,
    render_unusual_tower, render_vpn_menu, vpn_choices,
};
pub use own::{Area, render_own};

pub const SIZE: u32 = 128;
const W: i32 = SIZE as i32;
/// How much time the signal graph covers
pub const GRAPH_SPAN: Duration = Duration::from_secs(5 * 60);
const RSRP_BEST: f32 = -70.0;
const RSRP_WORST: f32 = -125.0;

const fn rgb(hex: u32) -> Rgb888 {
    Rgb888::new((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}
const BACKGROUND: Rgb888 = rgb(0x050a14);
const PANEL: Rgb888 = rgb(0x12203a);
const GRID: Rgb888 = rgb(0x24344f);
const TEXT: Rgb888 = rgb(0xffffff);
const DIM: Rgb888 = rgb(0x9db2d0);
const GREEN: Rgb888 = rgb(0x2ee67a);
const BLUE: Rgb888 = rgb(0x4aa8ff);
const YELLOW: Rgb888 = rgb(0xffe03a);
const ORANGE: Rgb888 = rgb(0xff9a1f);
const RED: Rgb888 = rgb(0xff3b3b);

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub enum Page {
    Home,
    Score,
    Tower,
    Signal,
    Radar,
    Hunt,
    Collection,
    Place,
    Today,
    Dropouts,
    Warnings,
    Storage,
    Network,
    Vpn,
    Guest,
    Qr,
    Settings,
    /// One that the user made, with its ID
    Own(u8),
}

impl Page {
    /// Those that are always there
    pub const ALL: [Page; 17] = [
        Page::Home,
        Page::Score,
        Page::Tower,
        Page::Signal,
        Page::Radar,
        Page::Hunt,
        Page::Collection,
        Page::Place,
        Page::Today,
        Page::Dropouts,
        Page::Warnings,
        Page::Storage,
        Page::Network,
        Page::Vpn,
        Page::Guest,
        Page::Qr,
        Page::Settings,
    ];

    /// Whether it's worth showing without being asked to
    pub fn flips_by_default(self) -> bool {
        !matches!(
            self,
            Page::Hunt
                | Page::Storage
                | Page::Network
                | Page::Vpn
                | Page::Guest
                | Page::Qr
                | Page::Settings
        )
    }

    pub fn is_animated(self, layout: &ScreenLayout) -> bool {
        match self {
            Page::Own(id) => layout.own_page(id).is_some_and(|page| page.is_animated()),
            _ => matches!(self, Page::Home | Page::Radar | Page::Hunt),
        }
    }
}

#[derive(Clone)]
pub struct Warning {
    pub event_type: EventType,
    /// Local time such as "20:14"
    pub time: String,
    pub message: String,
}

#[derive(Clone)]
pub struct Tower {
    /// Country and network code, digits only
    pub plmn: String,
    pub tac: u32,
    pub cell: u32,
    pub earfcn: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Neighbor {
    pub pci: u16,
    /// dBm
    pub rsrp: f32,
}

#[derive(Clone)]
pub struct Storage {
    pub disk: Disk,
    pub recordings: usize,
    pub recordings_bytes: u64,
    /// How fast the current recording grows, once that's known
    pub bytes_per_hour: Option<f64>,
}

impl Storage {
    /// How long until old recordings are deleted, or recording stops
    fn time_left(&self) -> Option<Duration> {
        let bytes = self.disk.free.saturating_sub(self.disk.limit) as f64;
        let hours = bytes / self.bytes_per_hour.filter(|rate| *rate > 0.0)?;
        // no more than ten years, as a Duration can't be endless
        Some(Duration::from_secs_f64(hours.min(87_600.0) * 3600.0))
    }
}

pub struct ScreenData {
    pub state: DisplayState,
    pub battery: Option<BatteryState>,
    pub recording_for: Option<Duration>,
    pub tower: Option<Tower>,
    /// Age and RSRP in dBm of the serving cell, newest last
    pub signal: Vec<(Duration, f32)>,
    pub serving_pci: Option<u16>,
    /// Strongest first
    pub neighbors: Vec<Neighbor>,
    /// How often the current tower was visited
    pub visits: Option<u32>,
    /// How many towers were ever seen
    pub collected: usize,
    /// Latest visit first
    pub latest_towers: Vec<SeenTower>,
    pub wifi: WifiStatus,
    pub vpn: VpnInfo,
    pub guest: GuestInfo,
    pub is_hotspot_on: bool,
    /// Of the web page
    pub port: u16,
    pub settings: ScreenSettings,
    pub layout: Arc<ScreenLayout>,
    pub storage: Option<Storage>,
    pub today: Today,
    /// Latest first
    pub dropouts: Vec<Dropout>,
    /// Whether the latest dropout is still going on
    pub is_dropped: bool,
    /// Where the device is, if that's known
    pub place: Option<Place>,
    pub mode: Mode,
    /// All modes to choose from
    pub modes: Vec<Mode>,
    /// Whether the device seems to be elsewhere than the mode says
    pub is_away: bool,
    /// How long ago a phone sent its location
    pub location_age: Option<Duration>,
    /// Whether a phone may send its location
    pub uses_location: bool,
    pub score: Score,
    /// Newest first
    pub warnings: Vec<Warning>,
    /// How many there were, including those not listed above
    pub warning_count: usize,
    pub colorblind_mode: bool,
}

impl ScreenData {
    /// The page that shows even if it's hidden: without the hotspot, its menu may
    /// be the only way to turn that on again.
    fn needed_page(&self) -> Option<Page> {
        (!self.is_hotspot_on).then_some(Page::Guest)
    }

    fn good(&self) -> Rgb888 {
        if self.colorblind_mode { BLUE } else { GREEN }
    }

    fn score_color(&self) -> Rgb888 {
        match self.score.total {
            0..15 => self.good(),
            15..40 => YELLOW,
            40..70 => ORANGE,
            _ => RED,
        }
    }

    fn status(&self) -> (&'static str, Rgb888) {
        match self.state {
            DisplayState::Paused => ("PAUSED", DIM),
            DisplayState::Recording => ("ALL CLEAR", self.good()),
            DisplayState::WarningDetected { event_type } => match event_type {
                EventType::Informational => ("ALL CLEAR", self.good()),
                _ => (severity_name(event_type), severity_color(event_type)),
            },
        }
    }
}

fn severity_name(event_type: EventType) -> &'static str {
    match event_type {
        EventType::Informational => "INFO",
        EventType::Low => "LOW WARNING",
        EventType::Medium => "MED WARNING",
        EventType::High => "HIGH WARNING",
    }
}

fn severity_color(event_type: EventType) -> Rgb888 {
    match event_type {
        EventType::Informational => BLUE,
        EventType::Low => YELLOW,
        EventType::Medium => ORANGE,
        EventType::High => RED,
    }
}

pub fn carrier(plmn: &str) -> Option<&'static str> {
    Some(match plmn {
        "311480" | "310004" | "310012" | "311270" => "Verizon",
        "310410" | "310280" | "310380" => "AT&T",
        "313100" => "FirstNet",
        "310260" | "310120" | "312250" => "T-Mobile",
        "311580" | "311220" => "UScellular",
        _ => return None,
    })
}

/// LTE band and downlink frequency in MHz (3GPP TS 36.101, table 5.7.3-1), for
/// the bands used in North America.
pub fn band(earfcn: u32) -> Option<(u32, f32)> {
    // band, first channel, last channel, lowest frequency
    const BANDS: [(u32, u32, u32, f32); 17] = [
        (1, 0, 599, 2110.0),
        (2, 600, 1199, 1930.0),
        (3, 1200, 1949, 1805.0),
        (4, 1950, 2399, 2110.0),
        (5, 2400, 2649, 869.0),
        (7, 2750, 3449, 2620.0),
        (12, 5010, 5179, 729.0),
        (13, 5180, 5279, 746.0),
        (14, 5280, 5379, 758.0),
        (17, 5730, 5849, 734.0),
        (25, 8040, 8689, 1930.0),
        (26, 8690, 9039, 859.0),
        (29, 9660, 9769, 717.0),
        (30, 9770, 9869, 2350.0),
        (41, 39650, 41589, 2496.0),
        (66, 66436, 67335, 2110.0),
        (71, 68586, 68935, 617.0),
    ];
    let (band, first, _, low) = BANDS
        .into_iter()
        .find(|(_, first, last, _)| (*first..=*last).contains(&earfcn))?;
    Some((band, low + 0.1 * (earfcn - first) as f32))
}

fn quality(rsrp: f32) -> (&'static str, u32) {
    match rsrp {
        r if r >= -85.0 => ("great", 4),
        r if r >= -100.0 => ("good", 3),
        r if r >= -110.0 => ("fair", 2),
        _ => ("weak", 1),
    }
}

fn duration_text(duration: Duration) -> String {
    let minutes = duration.as_secs() / 60;
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m}m"),
        (h, m) if h < 24 => format!("{h}h {m:02}m"),
        (h, _) => format!("{}d {}h", h / 24, h % 24),
    }
}

/// Breaks text into lines, with "..." if it needs more than `max_lines`.
fn wrap(text: &str, columns: usize, max_lines: usize) -> Vec<String> {
    // the fonts only have ASCII
    let text: String = text
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() || c == ' ' {
                c
            } else {
                ' '
            }
        })
        .collect();
    let mut lines: Vec<String> = vec![String::new()];
    for word in text.split_whitespace() {
        let mut word = word;
        loop {
            let line = lines.last_mut().unwrap();
            let space = usize::from(!line.is_empty());
            if line.len() + space + word.len() <= columns {
                if space == 1 {
                    line.push(' ');
                }
                line.push_str(word);
                break;
            }
            if line.is_empty() {
                // longer than a whole line
                let (start, rest) = word.split_at(columns);
                line.push_str(start);
                word = rest;
            }
            lines.push(String::new());
        }
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines);
        if let Some(last) = lines.last_mut() {
            last.truncate(columns.saturating_sub(3));
            last.push_str("...");
        }
    }
    lines
}

pub struct Canvas {
    pub pixels: Vec<(u8, u8, u8)>,
}

impl OriginDimensions for Canvas {
    fn size(&self) -> Size {
        Size::new(SIZE, SIZE)
    }
}

impl DrawTarget for Canvas {
    type Color = Rgb888;
    type Error = std::convert::Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Self::Color>>,
    {
        for Pixel(at, color) in pixels {
            if (0..W).contains(&at.x) && (0..W).contains(&at.y) {
                self.pixels[(at.y * W + at.x) as usize] = (color.r(), color.g(), color.b());
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mood {
    Swimming,
    Sleeping,
    Alarmed,
}

// K: black, W: white, G: gray, E: eye
const ORCA: [&str; 16] = [
    "..............KK..............",
    "..............KKK.............",
    ".............KKKK...........K.",
    ".............KKKKK.........KKK",
    "......KKKKKKKKKKKKKK......KKK.",
    "....KKKKKKKKKKKKKKKKKK...KKK..",
    "...KKKKWWWKKKKKKKKKKKKKKKKKK..",
    "..KKKKWWWWWKKKKKKGGGKKKKKKKK..",
    ".KKKEKKWWWKKKKKKGGGGKKKKK.KKK.",
    ".KKKKKKKKKKKKKKKKKKKKKK....KK.",
    ".WWWKKKKKKKKKKKKKKKKK.........",
    "..WWWWWWWKKKKKKWWWKK..........",
    "...WWWWWWWWWWWWWWWK...........",
    ".....WWWKKKKWWWW..............",
    ".........KKKK.................",
    "..........KKK.................",
];

impl Canvas {
    fn new(color: Rgb888) -> Self {
        Canvas {
            pixels: vec![(color.r(), color.g(), color.b()); (SIZE * SIZE) as usize],
        }
    }

    fn rect(&mut self, x: i32, y: i32, width: i32, height: i32, color: Rgb888) {
        let size = Size::new(width.max(0) as u32, height.max(0) as u32);
        let Ok(()) = Rectangle::new(Point::new(x, y), size)
            .into_styled(PrimitiveStyle::with_fill(color))
            .draw(self);
    }

    fn line(&mut self, from: (i32, i32), to: (i32, i32), width: u32, color: Rgb888) {
        let Ok(()) = Line::new(from.into(), to.into())
            .into_styled(PrimitiveStyle::with_stroke(color, width))
            .draw(self);
    }

    fn aligned(
        &mut self,
        text: &str,
        x: i32,
        y: i32,
        font: &MonoFont,
        color: Rgb888,
        align: Alignment,
    ) {
        let style = TextStyleBuilder::new()
            .alignment(align)
            .baseline(Baseline::Top)
            .build();
        let font = MonoTextStyle::new(font, color);
        let Ok(_) = Text::with_text_style(text, Point::new(x, y), font, style).draw(self);
    }

    fn text(&mut self, text: &str, x: i32, y: i32, font: &MonoFont, color: Rgb888) {
        self.aligned(text, x, y, font, color, Alignment::Left);
    }

    fn text_right(&mut self, text: &str, x: i32, y: i32, font: &MonoFont, color: Rgb888) {
        self.aligned(text, x, y, font, color, Alignment::Right);
    }

    fn text_center(&mut self, text: &str, y: i32, font: &MonoFont, color: Rgb888) {
        self.aligned(text, W / 2, y, font, color, Alignment::Center);
    }

    fn header(&mut self, title: &str, color: Rgb888, data: &ScreenData) {
        self.rect(0, 0, W, 15, PANEL);
        self.rect(0, 15, W, 1, color);
        self.rect(3, 4, 4, 7, color);
        self.text(title, 11, 3, &FONT_6X10, TEXT);
        if let Some(battery) = &data.battery {
            let low = battery.level <= LOW_BATTERY_LEVEL && !battery.is_plugged_in;
            let color = if low { RED } else { TEXT };
            let charging = if battery.is_plugged_in { "+" } else { "" };
            let level = format!("{}%{charging}", battery.level);
            self.text_right(&level, W - 3, 4, &FONT_5X8, color);
        }
    }

    /// Shows which page this is.
    fn dots(&mut self, page: Page, data: &ScreenData) {
        let pages = data.layout.shown(data.needed_page());
        // all of them must fit next to each other
        let step = ((W - 4) / pages.len().max(1) as i32).min(7);
        let size = (step - 3).max(2);
        let left = W / 2 - (pages.len() as i32 * step - 3) / 2;
        for (i, p) in pages.into_iter().enumerate() {
            let color = if p == page { TEXT } else { GRID };
            let at = Point::new(left + i as i32 * step, W - 5);
            let Ok(()) = Circle::new(at, size as u32)
                .into_styled(PrimitiveStyle::with_fill(color))
                .draw(self);
        }
    }

    /// Swaps the colors for shades of one.
    fn themed(mut self, settings: &ScreenSettings) -> Self {
        let theme = settings.theme;
        const GAME_BOY: [(u8, u8, u8); 4] = [
            (0x9b, 0xbc, 0x0f),
            (0x7a, 0xa0, 0x1c),
            (0x30, 0x62, 0x30),
            (0x0f, 0x38, 0x0f),
        ];
        if theme == Theme::Ocean {
            return self;
        }
        for pixel in &mut self.pixels {
            // not the usual brightness, for which blue and red are too dark to read
            let light = pixel.0.max(pixel.1).max(pixel.2);
            let shade = |full: u32| (full * light as u32 / 255) as u8;
            *pixel = match theme {
                Theme::Ocean => *pixel,
                Theme::GameBoy => {
                    GAME_BOY[match light {
                        0..=45 => 0,
                        46..=110 => 1,
                        111..=215 => 2,
                        _ => 3,
                    }]
                }
                Theme::Matrix => (shade(0x30), shade(0xff), shade(0x50)),
                Theme::Amber => (shade(0xff), shade(0xb0), shade(0x10)),
                Theme::Own => {
                    let mix = |shift: u32| {
                        let (from, to) = (settings.dark.0 >> shift, settings.light.0 >> shift);
                        let (from, to) = (from as i32 & 255, to as i32 & 255);
                        (from + (to - from) * light as i32 / 255) as u8
                    };
                    (mix(16), mix(8), mix(0))
                }
            };
        }
        self
    }

    fn bars(&mut self, x: i32, y: i32, count: u32, color: Rgb888) {
        for i in 0..4 {
            let height = 4 + i * 3;
            let color = if (i as u32) < count { color } else { GRID };
            self.rect(x + i * 5, y + 13 - height, 4, height, color);
        }
    }

    /// Water from `top` to `bottom`, with waves that move with `frame`.
    fn sea(&mut self, top: i32, bottom: i32, light: u32, dark: u32, frame: u32) {
        let mix = |shift: u32, part: i32| {
            let (a, b) = ((light >> shift) as u8 as i32, (dark >> shift) as u8 as i32);
            (a + (b - a) * part / (bottom - top).max(1)) as u8
        };
        for y in top..bottom {
            let part = y - top;
            self.rect(
                0,
                y,
                W,
                1,
                Rgb888::new(mix(16, part), mix(8, part), mix(0, part)),
            );
        }
        let foam = Rgb888::new(mix(16, 0), mix(8, 0), mix(0, 0));
        for x in 0..W {
            let phase = (x as f32 + frame as f32 * 3.0) / 7.0;
            let y = top - 2 + (phase.sin() * 2.0).round() as i32;
            self.rect(x, y, 1, top - y + 1, foam);
            self.rect(x, y, 1, 1, rgb(0xd6f4ff));
        }
    }

    fn orca(&mut self, x: i32, y: i32, mood: Mood, frame: u32) {
        const SCALE: i32 = 2;
        for (row, line) in ORCA.iter().enumerate() {
            for (column, c) in line.chars().enumerate() {
                let color = match c {
                    'K' => rgb(0x070b16),
                    'W' => TEXT,
                    'G' => rgb(0x8d9bb0),
                    'E' if mood == Mood::Alarmed => RED,
                    'E' if mood == Mood::Sleeping => rgb(0x4d5a70),
                    'E' => rgb(0xbfe8ff),
                    _ => continue,
                };
                // the tail swings
                let swing = if column >= 22 && mood != Mood::Sleeping {
                    [0, 1, 0, -1][(frame / 2 % 4) as usize] * (column as i32 - 20) / 4
                } else {
                    0
                };
                let left = x + column as i32 * SCALE;
                let top = y + row as i32 * SCALE + swing;
                self.rect(left, top, SCALE, SCALE, color);
            }
        }
    }
}

/// Draws a page. `frame` counts up to move things.
pub fn render(page: Page, data: &ScreenData, frame: u32) -> Canvas {
    let mut canvas = Canvas::new(BACKGROUND);
    match page {
        Page::Home => home(&mut canvas, data, frame),
        Page::Score => extra::score(&mut canvas, data),
        Page::Tower => tower(&mut canvas, data),
        Page::Signal => signal(&mut canvas, data),
        Page::Radar => extra::radar(&mut canvas, data, frame),
        Page::Hunt => extra::hunt(&mut canvas, data, frame),
        Page::Collection => extra::collection(&mut canvas, data),
        Page::Place => extra::place(&mut canvas, data),
        Page::Today => extra::today(&mut canvas, data),
        Page::Dropouts => extra::dropouts(&mut canvas, data),
        Page::Warnings => warnings(&mut canvas, data),
        Page::Storage => extra::storage(&mut canvas, data),
        Page::Network => extra::network(&mut canvas, data),
        Page::Vpn => extra::vpn(&mut canvas, data),
        Page::Guest => {
            extra::guest(&mut canvas, data);
            canvas.dots(page, data);
            return canvas;
        }
        Page::Qr => {
            extra::qr(&mut canvas, data);
            canvas.dots(page, data);
            // scanning needs the contrast
            return canvas;
        }
        Page::Settings => return render_settings(data, None),
        Page::Own(id) => {
            if let Some(own) = data.layout.own_page(id) {
                return render_own(own, data, frame).0;
            }
        }
    }
    canvas.dots(page, data);
    canvas.themed(&data.settings)
}

fn home(canvas: &mut Canvas, data: &ScreenData, frame: u32) {
    let (status, color) = data.status();
    let bob = ((frame as f32 / 3.0).sin() * 2.0).round() as i32;
    match data.state {
        DisplayState::Paused => {
            canvas.sea(48, 94, 0x31456b, 0x0b1428, frame / 3);
            canvas.orca(32, 52 + bob / 2, Mood::Sleeping, 0);
            let drift = (frame / 4 % 3) as i32;
            canvas.text("z", 31, 36 - drift, &FONT_5X8, DIM);
            canvas.text("Z", 22, 28 - drift, &FONT_6X10, DIM);
            canvas.text("Z", 11, 19 - drift, &FONT_7X13_BOLD, TEXT);
        }
        DisplayState::WarningDetected { event_type } if event_type != EventType::Informational => {
            let (light, dark) = match event_type {
                EventType::High => (0xd83a3a, 0x3a0710),
                EventType::Medium => (0xd9822b, 0x3d1c06),
                _ => (0xc9ac2c, 0x33290a),
            };
            canvas.sea(48, 94, light, dark, frame * 2);
            let shake = if frame.is_multiple_of(2) { 1 } else { -1 };
            canvas.orca(33 + shake, 50, Mood::Alarmed, frame * 2);
            canvas.text("!", 20, 24, &FONT_10X20, color);
        }
        _ => {
            canvas.sea(48, 94, 0x2f9fd6, 0x07305c, frame);
            canvas.orca(34, 50 + bob, Mood::Swimming, frame);
            for i in 0..3 {
                let rise = (frame as i32 + i * 7) % 20;
                canvas.rect(24 - i * 5, 74 - rise, 2, 2, rgb(0xd6f4ff));
            }
        }
    }
    canvas.header(status, color, data);
    if data.recording_for.is_some() {
        let total = data.score.total.to_string();
        canvas.text_right(&total, W - 5, 18, &FONT_10X20, data.score_color());
        canvas.text_right("score", W - 8 - total.len() as i32 * 10, 26, &FONT_5X8, DIM);
    }

    canvas.rect(0, 94, W, W - 94, BACKGROUND);
    let recording = match data.recording_for {
        Some(duration) => format!("REC {}", duration_text(duration)),
        None => "not recording".to_string(),
    };
    if data.recording_for.is_some() {
        canvas.rect(5, 101, 5, 5, RED);
        canvas.text(&recording, 14, 98, &FONT_6X10, TEXT);
    } else {
        canvas.text(&recording, 5, 98, &FONT_6X10, DIM);
    }
    let (count, count_color) = match data.warning_count {
        0 => ("no warnings".to_string(), DIM),
        1 => ("1 warning".to_string(), color),
        n => (format!("{n} warnings"), color),
    };
    canvas.text(&count, 5, 110, &FONT_6X10, count_color);
    if let Some((_, rsrp)) = data.signal.last() {
        canvas.bars(W - 25, 102, quality(*rsrp).1, data.good());
    }
}

fn tower(canvas: &mut Canvas, data: &ScreenData) {
    canvas.header("TOWER", BLUE, data);
    let Some(tower) = &data.tower else {
        canvas.text_center("Listening...", 48, &FONT_7X13_BOLD, TEXT);
        canvas.text_center("no tower heard yet", 66, &FONT_6X10, DIM);
        return;
    };
    let unknown = format!("Net {}", tower.plmn);
    let name = carrier(&tower.plmn).unwrap_or(&unknown);
    canvas.text(name, 5, 21, &FONT_10X20, TEXT);

    let mut rows = vec![
        ("site", (tower.cell >> 8).to_string()),
        ("sector", (tower.cell & 0xff).to_string()),
        ("area", tower.tac.to_string()),
    ];
    rows.push(match band(tower.earfcn) {
        Some((band, mhz)) => ("band", format!("{band} ({mhz:.0} MHz)")),
        None => ("channel", tower.earfcn.to_string()),
    });
    if let Some(visits) = data.visits {
        rows.push(("visits", visits.to_string()));
    }
    for (i, (label, value)) in rows.iter().enumerate() {
        let y = 42 + i as i32 * 12;
        canvas.text(label, 5, y, &FONT_6X10, DIM);
        canvas.text_right(value, W - 5, y, &FONT_6X10, TEXT);
        canvas.rect(5, y + 10, W - 10, 1, PANEL);
    }
    if let Some((_, rsrp)) = data.signal.last() {
        let (quality, bars) = quality(*rsrp);
        canvas.bars(5, 103, bars, data.good());
        let text = format!("{rsrp:.0} dBm {quality}");
        canvas.text_right(&text, W - 5, 105, &FONT_6X10, TEXT);
    }
}

fn signal(canvas: &mut Canvas, data: &ScreenData) {
    const LEFT: i32 = 23;
    const TOP: i32 = 34;
    const HEIGHT: i32 = 50;
    canvas.header("SIGNAL", data.good(), data);

    let Some((_, now)) = data.signal.last() else {
        canvas.text_center("Listening...", 48, &FONT_7X13_BOLD, TEXT);
        canvas.text_center("no signal data yet", 66, &FONT_6X10, DIM);
        return;
    };
    let (word, _) = quality(*now);
    canvas.text(&format!("{now:.0} dBm"), 5, 19, &FONT_7X13_BOLD, TEXT);
    canvas.text_right(word, W - 5, 21, &FONT_6X10, data.good());

    let height_of = |rsrp: f32| {
        let part = (RSRP_BEST - rsrp) / (RSRP_BEST - RSRP_WORST);
        TOP + (part.clamp(0.0, 1.0) * HEIGHT as f32) as i32
    };
    for level in [-80, -100, -120] {
        let y = height_of(level as f32);
        canvas.text_right(&level.to_string(), LEFT - 2, y - 4, &FONT_5X8, DIM);
        canvas.rect(LEFT, y, W - LEFT - 3, 1, GRID);
    }
    let width = W - LEFT - 4;
    let points: Vec<(i32, i32)> = data
        .signal
        .iter()
        .filter(|(age, _)| *age <= GRAPH_SPAN)
        .map(|(age, rsrp)| {
            let part = age.as_secs_f32() / GRAPH_SPAN.as_secs_f32();
            (
                LEFT + width - (part * width as f32) as i32,
                height_of(*rsrp),
            )
        })
        .collect();
    for pair in points.windows(2) {
        canvas.line(pair[0], pair[1], 2, data.good());
    }
    canvas.text("5 min", LEFT, 86, &FONT_5X8, DIM);
    canvas.text_right("now", W - 3, 86, &FONT_5X8, DIM);

    let label = format!("{} nearby", data.neighbors.len());
    canvas.text(&label, 5, 104, &FONT_6X10, DIM);
    for (i, neighbor) in data.neighbors.iter().take(7).enumerate() {
        let height = ((height_of(RSRP_WORST) - height_of(neighbor.rsrp)) / 3).max(2);
        canvas.rect(W - 53 + i as i32 * 7, 116 - height, 5, height, BLUE);
    }
}

fn warnings(canvas: &mut Canvas, data: &ScreenData) {
    let color = data
        .warnings
        .iter()
        .map(|w| w.event_type)
        .max()
        .map_or(data.good(), severity_color);
    canvas.header("WARNINGS", color, data);
    if data.warnings.is_empty() {
        canvas.text_center("All quiet", 48, &FONT_7X13_BOLD, data.good());
        canvas.text_center("nothing suspicious", 66, &FONT_6X10, DIM);
        canvas.text_center("in this recording", 77, &FONT_6X10, DIM);
        return;
    }
    const SHOWN: usize = 3;
    for (i, warning) in data.warnings.iter().take(SHOWN).enumerate() {
        let y = 19 + i as i32 * 32;
        canvas.rect(3, y, W - 6, 30, PANEL);
        canvas.rect(3, y, 3, 30, severity_color(warning.event_type));
        let level = severity_name(warning.event_type)
            .split(' ')
            .next()
            .unwrap_or_default();
        canvas.text(
            level,
            9,
            y + 2,
            &FONT_5X8,
            severity_color(warning.event_type),
        );
        canvas.text_right(&warning.time, W - 6, y + 2, &FONT_5X8, DIM);
        for (n, line) in wrap(&warning.message, 23, 2).iter().enumerate() {
            canvas.text(line, 9, y + 11 + n as i32 * 9, &FONT_5X8, TEXT);
        }
    }
    if data.warnings.len() > SHOWN {
        let more = format!("+{} more", data.warnings.len() - SHOWN);
        canvas.text_right(&more, W - 3, 117, &FONT_5X8, DIM);
    }
}

/// Shows while the device's own menu waits to be used.
pub fn render_menu_hint() -> Canvas {
    let mut canvas = Canvas::new(BACKGROUND);
    canvas.text_center("Orbic menu", 34, &FONT_10X20, TEXT);
    canvas.text_center("press Menu to open", 62, &FONT_6X10, DIM);
    canvas.text_center("or wait to go back", 74, &FONT_6X10, DIM);
    canvas
}

/// Covers the whole screen until it's dismissed.
pub fn render_alert(warning: &Warning, frame: u32) -> Canvas {
    let bright = frame % 8 < 4;
    let (background, border) = match warning.event_type {
        EventType::High => (0x8c0f16, 0xff3b3b),
        EventType::Medium => (0x7a3d05, 0xff9a1f),
        _ => (0x5e4f06, 0xffe03a),
    };
    let mut canvas = Canvas::new(rgb(if bright { border } else { background }));
    canvas.rect(4, 4, W - 8, W - 8, rgb(background));
    let shake = if frame.is_multiple_of(2) { 1 } else { -1 };
    canvas.orca(34 + shake, 10, Mood::Alarmed, frame * 2);
    canvas.text_center(severity_name(warning.event_type), 46, &FONT_7X13_BOLD, TEXT);
    canvas.text_center(&warning.time, 61, &FONT_6X10, rgb(0xffd9d9));
    for (i, line) in wrap(&warning.message, 22, 3).iter().enumerate() {
        canvas.text_center(line, 75 + i as i32 * 10, &FONT_5X8, TEXT);
    }
    canvas.text_center("press to dismiss", 112, &FONT_5X8, rgb(0xffd9d9));
    canvas
}

#[cfg(test)]
pub fn save_preview(name: &str, canvas: &Canvas) {
    let dir = std::path::PathBuf::from(std::env::var("PREVIEW_DIR").unwrap());
    let bytes = canvas.pixels.iter().flat_map(|p| [p.0, p.1, p.2]);
    image::RgbImage::from_raw(SIZE, SIZE, bytes.collect())
        .unwrap()
        .save(dir.join(format!("{name}.png")))
        .unwrap();
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::display::score::{Reason, Sign};
    use crate::network::guest::GuestState;
    use crate::network::{Favorite, VpnState};

    fn warning(event_type: EventType, time: &str, message: &str) -> Warning {
        Warning {
            event_type,
            time: time.to_string(),
            message: message.to_string(),
        }
    }

    fn favorite(name: &str) -> Favorite {
        Favorite {
            host: format!("{name}.example.com"),
            name: name.to_string(),
        }
    }

    pub(in crate::display) fn sample() -> ScreenData {
        let signal = (0..=60)
            .map(|i| {
                let t = i as f32;
                let rsrp = -92.0 + (t / 6.0).sin() * 9.0 + (t / 2.3).cos() * 3.0 + t / 8.0;
                (Duration::from_secs(300 - i * 5), rsrp)
            })
            .collect();
        ScreenData {
            state: DisplayState::Recording,
            battery: Some(BatteryState {
                level: 75,
                is_plugged_in: false,
            }),
            recording_for: Some(Duration::from_secs(102 * 60)),
            tower: Some(Tower {
                plmn: "311480".to_string(),
                tac: 4021,
                cell: (123456 << 8) | 12,
                earfcn: 5230,
            }),
            signal,
            serving_pci: Some(33),
            neighbors: [(12, -88.0), (160, -97.0), (301, -104.0), (77, -112.0)]
                .map(|(pci, rsrp)| Neighbor { pci, rsrp })
                .to_vec(),
            visits: Some(212),
            collected: 47,
            latest_towers: [
                ("311480", 123456, 212),
                ("310410", 803306, 38),
                ("310260", 40117, 6),
                ("313100", 9120, 1),
            ]
            .map(|(plmn, site, visits)| SeenTower {
                plmn: plmn.to_string(),
                site,
                visits,
                first_seen: "2026-12-30".to_string(),
            })
            .to_vec(),
            wifi: WifiStatus {
                state: wifi_station::WifiState::Connected,
                ssid: Some("My home Wi-Fi".to_string()),
                ip: Some("192.168.1.196".to_string()),
                ..Default::default()
            },
            vpn: VpnInfo {
                is_on: true,
                kill_switch: true,
                is_double: false,
                first_stop: None,
                state: VpnState::Connected,
                server: Some(favorite("New York")),
                files: vec![favorite("New York"), favorite("US-FREE#12")],
                can_pick_location: true,
                favorites: ["New York", "Chicago", "London", "Frankfurt"]
                    .map(favorite)
                    .to_vec(),
                connected_secs: Some(15_120),
                down_bytes: 1_376_281_725,
                up_bytes: 108_892_620,
                error: None,
            },
            is_hotspot_on: true,
            guest: GuestInfo {
                is_on: true,
                state: GuestState::On,
                name: "Sam's guests".to_string(),
                password: Some("sample-password".to_string()),
                code: Some("4821".to_string()),
                guests: 2,
            },
            port: 8080,
            settings: ScreenSettings::default(),
            layout: Default::default(),
            storage: Some(Storage {
                disk: Disk {
                    total: 215 << 20,
                    free: 189 << 20,
                    limit: 40 << 20,
                    deletes_old: true,
                },
                recordings: 32,
                recordings_bytes: 3_670_000,
                bytes_per_hour: Some(650_000.0),
            }),
            today: Today {
                day: "2026-12-30".to_string(),
                recorded_ms: 11_520_000,
                towers: vec![("311480".to_string(), 1); 9],
                new_towers: 2,
                warnings: 0,
                dropouts: 3,
                marks: 1,
            },
            dropouts: [
                ("12-30 18:42", 45),
                ("12-30 17:05", 312),
                ("12-29 09:13", 61),
            ]
            .map(|(at, secs)| Dropout {
                at: at.to_string(),
                secs,
                last: Some(("311480".to_string(), 123456, -121.0)),
            })
            .to_vec(),
            is_dropped: false,
            mode: Mode::Auto,
            modes: ["Home", "Work", "Cabin"]
                .map(|name| Mode::Place(name.to_string()))
                .into_iter()
                .chain([Mode::Travel])
                .collect(),
            is_away: false,
            place: Some(Place {
                name: "My home Wi-Fi".to_string(),
                watched_ms: 30 * 60 * 60 * 1000,
                towers: vec![("311480".to_string(), 1); 6],
                networks: vec![String::new(); 23],
                spot: Some((0.0, 0.0)),
                ..Default::default()
            }),
            location_age: Some(Duration::from_secs(130)),
            uses_location: true,
            score: Score::default(),
            warnings: vec![],
            warning_count: 0,
            colorblind_mode: false,
        }
    }

    fn paused() -> ScreenData {
        ScreenData {
            state: DisplayState::Paused,
            recording_for: None,
            ..sample()
        }
    }

    fn alarmed() -> ScreenData {
        ScreenData {
            state: DisplayState::WarningDetected {
                event_type: EventType::High,
            },
            warnings: vec![
                warning(
                    EventType::High,
                    "20:14",
                    "Tower asked for your IMSI, then dropped you",
                ),
                warning(EventType::Medium, "19:52", "Connection moved down to 2G"),
                warning(EventType::Low, "19:31", "Incomplete tower information"),
                warning(EventType::Low, "19:02", "Incomplete tower information"),
            ],
            warning_count: 4,
            score: Score {
                total: 100,
                reasons: [
                    (Sign::Warning(EventType::High), 70, 60),
                    (Sign::OddTower, 25, 300),
                    (Sign::StrongTower, 12, 1900),
                    (Sign::Dropout, 3, 3900),
                ]
                .map(|(sign, points, age)| Reason {
                    sign,
                    points,
                    age: Duration::from_secs(age),
                })
                .to_vec(),
            },
            place: Some(Place {
                name: "Cafe upstairs".to_string(),
                watched_ms: 5 * 60 * 60 * 1000,
                towers: vec![("311480".to_string(), 1); 3],
                networks: vec![String::new(); 9],
                spot: None,
                ..Default::default()
            }),
            location_age: None,
            ..sample()
        }
    }

    pub(super) fn empty() -> ScreenData {
        ScreenData {
            battery: None,
            tower: None,
            signal: vec![],
            serving_pci: None,
            neighbors: vec![],
            visits: None,
            collected: 0,
            latest_towers: vec![],
            wifi: WifiStatus::default(),
            vpn: VpnInfo::default(),
            is_hotspot_on: false,
            guest: GuestInfo::default(),
            storage: None,
            today: Today::default(),
            dropouts: vec![],
            place: None,
            uses_location: false,
            location_age: None,
            ..sample()
        }
    }

    /// No space left, and nothing is deleted
    fn full() -> ScreenData {
        let mut data = sample();
        let storage = data.storage.as_mut().unwrap();
        storage.disk.free = 0;
        storage.disk.limit = 1 << 20;
        storage.disk.deletes_old = false;
        data
    }

    #[test]
    fn test_time_left() {
        let mut storage = sample().storage.unwrap();
        storage.disk.free = 41 << 20;
        storage.bytes_per_hour = Some((1 << 20) as f64 / 2.0);
        assert_eq!(storage.time_left(), Some(Duration::from_secs(7200)));
        storage.disk.free = 0;
        assert_eq!(storage.time_left(), Some(Duration::ZERO));
        storage.bytes_per_hour = Some(f64::MIN_POSITIVE);
        storage.disk.free = u64::MAX;
        assert!(storage.time_left().is_some());
        storage.bytes_per_hour = None;
        assert_eq!(storage.time_left(), None);
    }

    #[test]
    fn test_every_page_draws_with_any_data() {
        for data in [sample(), paused(), alarmed(), empty(), full()] {
            for page in Page::ALL {
                for frame in [0, 1, 7, u32::MAX / 4] {
                    let canvas = render(page, &data, frame);
                    assert_eq!(canvas.pixels.len(), 128 * 128);
                }
            }
        }
    }

    #[test]
    fn test_band() {
        assert_eq!(band(5230), Some((13, 751.0)));
        assert_eq!(band(66786), Some((66, 2145.0)));
        assert_eq!(band(65535), None);
    }

    #[test]
    fn test_wrap() {
        assert_eq!(wrap("one two three", 7, 3), ["one two", "three"]);
        assert_eq!(wrap("one two three", 7, 1), ["one ..."]);
        assert_eq!(wrap("abcdefghij", 4, 5), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("caf\u{e9} \u{1f433}", 9, 2), ["caf"]);
        assert_eq!(wrap("", 9, 2), [""]);
    }

    #[test]
    fn test_duration_text() {
        assert_eq!(duration_text(Duration::from_secs(59)), "0m");
        assert_eq!(duration_text(Duration::from_secs(102 * 60)), "1h 42m");
        assert_eq!(duration_text(Duration::from_secs(50 * 3600)), "2d 2h");
    }

    /// Saves pictures of all pages, with made-up data:
    /// `PREVIEW_DIR=/some/folder cargo test -p rayhunter-daemon --lib write_previews -- --ignored`
    #[test]
    #[ignore]
    fn write_previews() {
        let save = |name: &str, canvas: Canvas| save_preview(name, &canvas);
        save("tower", render(Page::Tower, &sample(), 0));
        save("signal", render(Page::Signal, &sample(), 0));
        save("warnings", render(Page::Warnings, &alarmed(), 0));
        save("hint", render_menu_hint());
        for left in [2.9, 1.7, 0.4, 0.0] {
            let name = format!("restart-{left}");
            save(&name, render_restart(Duration::from_secs_f32(left)));
        }
        save("score", render(Page::Score, &alarmed(), 0));
        save("score-calm", render(Page::Score, &sample(), 0));
        save("place", render(Page::Place, &sample(), 0));
        save("place-learning", render(Page::Place, &alarmed(), 0));
        save("place-none", render(Page::Place, &empty(), 0));
        save("vpn", render(Page::Vpn, &sample(), 0));
        save("vpn-none", render(Page::Vpn, &empty(), 0));
        save("guest", render(Page::Guest, &sample(), 0));
        save("guest-off", render(Page::Guest, &empty(), 0));
        save("guest-menu", render_guest_menu(&sample(), 0));
        save("guest-menu-off", render_guest_menu(&empty(), 2));
        let mut double = sample();
        double.vpn.is_double = true;
        double.vpn.first_stop = Some(favorite("London"));
        save("vpn-double", render(Page::Vpn, &double, 0));
        save("vpn-double-menu", render_vpn_menu(&double, 1));
        double.vpn.state = VpnState::Connecting;
        double.vpn.connected_secs = None;
        save("vpn-double-connecting", render(Page::Vpn, &double, 0));
        save("vpn-menu", render_vpn_menu(&sample(), 2));
        for (name, state) in [
            ("vpn-off", VpnState::Off),
            ("vpn-connecting", VpnState::Connecting),
            ("vpn-failed", VpnState::Failed),
        ] {
            let mut data = sample();
            data.vpn.state = state;
            data.vpn.is_on = state != VpnState::Off;
            data.vpn.connected_secs = None;
            save(name, render(Page::Vpn, &data, 0));
        }
        let mut picking = sample();
        picking.modes.insert(0, Mode::Auto);
        save("modes", render_modes(&picking, 2));
        picking.mode = Mode::Place("Work".to_string());
        save("mode-set", render_mode_set(&picking));
        for (name, mode, is_away) in [
            ("home", Mode::Place("Home".to_string()), false),
            ("away", Mode::Place("Home".to_string()), true),
            ("travel", Mode::Travel, false),
        ] {
            let mut data = sample();
            data.mode = mode;
            data.is_away = is_away;
            data.place = data.place.filter(|_| name == "home").map(|place| Place {
                name: "Home".to_string(),
                ..place
            });
            save(&format!("place-{name}"), render(Page::Place, &data, 0));
        }
        save("stealth", render_stealth_hint());
        save("collection", render(Page::Collection, &sample(), 0));
        save("today", render(Page::Today, &sample(), 0));
        save("dropouts", render(Page::Dropouts, &sample(), 0));
        save("unusual", render_unusual_tower(&sample(), 0));
        save("marked", render_marked(&sample()));
        save("storage", render(Page::Storage, &sample(), 0));
        save("storage-full", render(Page::Storage, &full(), 0));
        save("network", render(Page::Network, &sample(), 0));
        save("qr", render(Page::Qr, &sample(), 0));
        save("settings", render_settings(&sample(), Some(0)));
        for (name, theme) in [
            ("gameboy", Theme::GameBoy),
            ("matrix", Theme::Matrix),
            ("amber", Theme::Amber),
            ("own", Theme::Own),
        ] {
            let mut data = sample();
            data.settings.theme = theme;
            save(&format!("{name}-home"), render(Page::Home, &data, 4));
            save(&format!("{name}-tower"), render(Page::Tower, &data, 4));
            save(&format!("{name}-radar"), render(Page::Radar, &data, 4));
            save(&format!("{name}-settings"), render_settings(&data, Some(2)));
        }
        let encounter = warning(
            EventType::High,
            "20:31",
            "Unusual tower asked for your ID, never proved itself",
        );
        save("encounter", render_alert(&encounter, 0));
        save("quiet", render(Page::Warnings, &sample(), 0));
        for frame in 0..24 {
            for (name, page) in [("radar", Page::Radar), ("hunt", Page::Hunt)] {
                save(
                    &format!("{name}-{frame:02}"),
                    render(page, &sample(), frame),
                );
            }
            save(
                &format!("new-{frame:02}"),
                render_new_tower(&sample(), frame),
            );
            save(
                &format!("home-{frame:02}"),
                render(Page::Home, &sample(), frame),
            );
            save(
                &format!("paused-{frame:02}"),
                render(Page::Home, &paused(), frame),
            );
            save(
                &format!("warned-{frame:02}"),
                render(Page::Home, &alarmed(), frame),
            );
            save(
                &format!("alert-{frame:02}"),
                render_alert(&alarmed().warnings[0], frame),
            );
        }
    }
}
