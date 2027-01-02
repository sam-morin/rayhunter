//! Draws the pages that the user made.

use qrcodegen::{QrCode, QrCodeEcc};

use super::*;
use crate::display::layout::{Align, Block, Color, Gauge, OwnPage, TextSize};
use crate::network::VpnState;

/// Left, top, width and height
pub type Area = [i32; 4];

fn paint(color: Color) -> Rgb888 {
    rgb(color.0)
}

/// What a name in braces stands for. Unknown names have no value, and values
/// that aren't known yet are a dash.
fn value(name: &str, data: &ScreenData) -> Option<String> {
    let now = || rayhunter::clock::get_adjusted_now();
    let on = |is_on| Some(if is_on { "on" } else { "off" }.to_string());
    let tower = data.tower.as_ref();
    let rsrp = data.signal.last().map(|(_, rsrp)| *rsrp);
    let band = tower.and_then(|t| band(t.earfcn));
    let value = match name {
        "time" => Some(now().format("%H:%M").to_string()),
        "time12" => Some(now().format("%-I:%M %p").to_string()),
        "seconds" => Some(now().format("%S").to_string()),
        "date" => Some(now().format("%b %-d").to_string()),
        "weekday" => Some(now().format("%A").to_string()),
        "battery" => data.battery.as_ref().map(|b| format!("{}%", b.level)),
        "status" => Some(data.status().0.to_string()),
        "recording" => data.recording_for.map(duration_text),
        "score" => Some(data.score.total.to_string()),
        "score_word" => Some(data.score.level().to_string()),
        "warnings" => Some(data.warning_count.to_string()),
        "carrier" => tower.map(|t| carrier(&t.plmn).unwrap_or(&t.plmn).to_string()),
        "site" => tower.map(|t| (t.cell >> 8).to_string()),
        "sector" => tower.map(|t| (t.cell & 0xff).to_string()),
        "area" => tower.map(|t| t.tac.to_string()),
        "band" => band.map(|(band, _)| band.to_string()),
        "mhz" => band.map(|(_, mhz)| format!("{mhz:.0}")),
        "signal" => rsrp.map(|rsrp| format!("{rsrp:.0}")),
        "signal_word" => rsrp.map(|rsrp| quality(rsrp).0.to_string()),
        "nearby" => Some(data.neighbors.len().to_string()),
        "visits" => data.visits.map(|visits| visits.to_string()),
        "towers" => Some(data.collected.to_string()),
        "towers_today" => Some(data.today.towers.len().to_string()),
        "new_today" => Some(data.today.new_towers.to_string()),
        "dropouts_today" => Some(data.today.dropouts.to_string()),
        "warnings_today" => Some(data.today.warnings.to_string()),
        "place" => data.place.as_ref().map(|place| place.name.clone()),
        "mode" => Some(data.mode.name().to_string()),
        "wifi" => data.wifi.ssid.clone(),
        "address" => data.wifi.ip.clone(),
        "web" => Some(extra::web_address(data)),
        "vpn" => Some(
            match data.vpn.state {
                VpnState::Off => "off",
                VpnState::Connecting => "connecting",
                VpnState::Connected => "on",
                VpnState::Failed => "down",
            }
            .to_string(),
        ),
        "vpn_location" => data.vpn.server.as_ref().map(|server| server.name.clone()),
        "hotspot" => on(data.is_hotspot_on),
        "guest_wifi" => on(data.guest.is_on),
        "guests" => Some(data.guest.guests.to_string()),
        "guest_code" => data.guest.code.clone(),
        "free_space" => (data.storage.as_ref()).map(|s| format!("{} MB", s.disk.free >> 20)),
        "recordings" => data.storage.as_ref().map(|s| s.recordings.to_string()),
        _ => return None,
    };
    Some(value.unwrap_or_else(|| "-".to_string()))
}

/// Replaces the names in braces. Anything else in braces stays.
fn fill(text: &str, data: &ScreenData) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        let (before, from) = rest.split_at(start);
        out.push_str(before);
        let found = from
            .find('}')
            .and_then(|end| Some((end, value(&from[1..end], data)?)));
        rest = match found {
            Some((end, value)) => {
                out.push_str(&value);
                &from[end + 1..]
            }
            None => {
                out.push('{');
                &from[1..]
            }
        };
    }
    out + rest
}

fn font(size: TextSize) -> &'static MonoFont<'static> {
    match size {
        TextSize::Tiny => &FONT_5X8,
        TextSize::Small => &FONT_6X10,
        TextSize::Bold => &FONT_7X13_BOLD,
        TextSize::Large => &FONT_10X20,
    }
}

/// How full a bar is, from 0 to 1
fn part(gauge: Gauge, data: &ScreenData) -> f32 {
    let part = match gauge {
        Gauge::Battery => data.battery.as_ref().map(|b| b.level as f32 / 100.0),
        Gauge::Signal => {
            (data.signal.last()).map(|(_, rsrp)| (rsrp - RSRP_WORST) / (RSRP_BEST - RSRP_WORST))
        }
        Gauge::Score => Some(data.score.total as f32 / 100.0),
        Gauge::Storage => {
            (data.storage.as_ref()).map(|s| 1.0 - s.disk.free as f32 / s.disk.total.max(1) as f32)
        }
    };
    part.unwrap_or(0.0).clamp(0.0, 1.0)
}

fn draw(canvas: &mut Canvas, block: &Block, data: &ScreenData, frame: u32) -> Area {
    match block {
        Block::Text {
            x,
            y,
            text,
            size,
            align,
            color,
        } => {
            let font = font(*size);
            // the fonts only have ASCII
            let text: String = fill(text, data)
                .chars()
                .map(|c| if matches!(c, ' '..='~') { c } else { '?' })
                .collect();
            let width = text.len() as i32 * font.character_size.width as i32;
            let height = font.character_size.height as i32;
            let (left, side) = match align {
                Align::Left => (*x, Alignment::Left),
                Align::Center => (x - width / 2, Alignment::Center),
                Align::Right => (x - width, Alignment::Right),
            };
            canvas.aligned(&text, *x, *y, font, paint(*color), side);
            // an empty one can still be grabbed
            [left, *y, width.max(6), height]
        }
        Block::Bar {
            x,
            y,
            width,
            height,
            value,
            color,
        } => {
            canvas.rect(*x, *y, *width, *height, GRID);
            let filled = (part(*value, data) * *width as f32).round() as i32;
            canvas.rect(*x, *y, filled, *height, paint(*color));
            [*x, *y, *width, *height]
        }
        Block::Graph {
            x,
            y,
            width,
            height,
            color,
        } => {
            let points: Vec<(i32, i32)> = data
                .signal
                .iter()
                .filter(|(age, _)| *age <= GRAPH_SPAN)
                .map(|(age, rsrp)| {
                    let back = age.as_secs_f32() / GRAPH_SPAN.as_secs_f32();
                    let down = (RSRP_BEST - rsrp) / (RSRP_BEST - RSRP_WORST);
                    (
                        x + ((1.0 - back) * (width - 1) as f32) as i32,
                        y + (down.clamp(0.0, 1.0) * (height - 1) as f32) as i32,
                    )
                })
                .collect();
            canvas.rect(*x, y + height - 1, *width, 1, GRID);
            for pair in points.windows(2) {
                canvas.line(pair[0], pair[1], 2, paint(*color));
            }
            [*x, *y, *width, *height]
        }
        Block::Reception { x, y, color } => {
            let count = data.signal.last().map_or(0, |(_, rsrp)| quality(*rsrp).1);
            canvas.bars(*x, *y, count, paint(*color));
            [*x, *y, 19, 13]
        }
        Block::Shape {
            x,
            y,
            width,
            height,
            is_filled,
            color,
        } => {
            let color = paint(*color);
            if *is_filled {
                canvas.rect(*x, *y, *width, *height, color);
            } else {
                canvas.rect(*x, *y, *width, 1, color);
                canvas.rect(*x, y + height - 1, *width, 1, color);
                canvas.rect(*x, *y, 1, *height, color);
                canvas.rect(x + width - 1, *y, 1, *height, color);
            }
            [*x, *y, *width, *height]
        }
        Block::Orca { x, y } => {
            let bob = ((frame as f32 / 3.0).sin() * 2.0).round() as i32;
            let (mood, bob) = match data.state {
                DisplayState::Paused => (Mood::Sleeping, 0),
                DisplayState::WarningDetected { event_type }
                    if event_type != EventType::Informational =>
                {
                    (Mood::Alarmed, frame as i32 % 2)
                }
                _ => (Mood::Swimming, bob),
            };
            canvas.orca(*x, y + bob, mood, frame);
            [*x, *y, 60, 32]
        }
        Block::Qr { x, y, width, text } => {
            canvas.rect(*x, *y, *width, *width, TEXT);
            if let Ok(code) = QrCode::encode_text(&fill(text, data), QrCodeEcc::Low) {
                // scanning needs an empty border
                let scale = width / (code.size() + 4);
                let start = (width - code.size() * scale) / 2;
                for row in 0..code.size() {
                    for column in (0..code.size()).filter(|column| code.get_module(*column, row)) {
                        let (left, top) = (x + start + column * scale, y + start + row * scale);
                        canvas.rect(left, top, scale, scale, rgb(0));
                    }
                }
            }
            [*x, *y, *width, *width]
        }
        Block::Picture {
            x,
            y,
            width,
            height,
            columns,
            pixels,
        } => {
            let columns = *columns as i32;
            let rows = pixels.len() as i32 / 4 / columns.max(1);
            for top in 0..*height {
                for left in 0..*width {
                    let at = (top * rows / height * columns + left * columns / width) as usize * 4;
                    let hex = pixels.get(at..at + 4);
                    let Some(color) = hex.and_then(|hex| u16::from_str_radix(hex, 16).ok()) else {
                        continue;
                    };
                    let scaled = |value: u16, most: u16| (value as u32 * 255 / most as u32) as u8;
                    let color = Rgb888::new(
                        scaled(color >> 11, 31),
                        scaled(color >> 5 & 63, 63),
                        scaled(color & 31, 31),
                    );
                    let at = Point::new(x + left, y + top);
                    let Ok(()) = Pixel(at, color).draw(canvas);
                }
            }
            [*x, *y, *width, *height]
        }
    }
}

/// Also returns where each block is.
pub fn render_own(page: &OwnPage, data: &ScreenData, frame: u32) -> (Canvas, Vec<Area>) {
    let mut canvas = Canvas::new(paint(page.background));
    if page.has_header {
        canvas.header(&page.name, paint(page.accent), data);
    }
    let mut areas: Vec<Area> = page
        .blocks
        .iter()
        .map(|block| draw(&mut canvas, block, data, frame))
        .collect();
    if page.has_dots {
        canvas.dots(Page::Own(page.id), data);
    }
    let mut canvas = canvas.themed(&data.settings);
    // scanning needs the contrast
    for (block, area) in page.blocks.iter().zip(&mut areas) {
        if matches!(block, Block::Qr { .. }) {
            *area = draw(&mut canvas, block, data, frame);
        }
    }
    (canvas, areas)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{empty, sample};
    use super::*;

    #[test]
    fn test_fill() {
        let data = sample();
        let text = "{carrier}: {signal} dBm, {nope} {battery} {";
        let filled = fill(text, &data);
        assert!(filled.starts_with("Verizon: -"), "{filled}");
        assert!(filled.ends_with(" dBm, {nope} 75% {"), "{filled}");
        assert_eq!(fill("{carrier} {visits}", &empty()), "- -");
        assert_eq!(
            fill("{{score}}", &data),
            format!("{{{}}}", data.score.total)
        );
    }

    /// The web page offers these names.
    #[test]
    fn test_web_page_knows_all_values() {
        let web = include_str!("../../../web/src/lib/layout.ts");
        let list = web.split("export const VALUES").nth(1).unwrap();
        let list = list.split("];").next().unwrap();
        let names: Vec<&str> = list
            .split("name: '")
            .skip(1)
            .filter_map(|part| part.split('\'').next())
            .collect();
        assert!(names.len() > 30);
        for name in names {
            assert!(value(name, &sample()).is_some(), "{name}");
        }
    }

    #[test]
    fn test_blocks() {
        let color = Color(0xffffff);
        let (x, y, width, height) = (120, 120, 128, 128);
        let blocks = vec![
            Block::Text {
                x: 64,
                y: 10,
                text: "caf\u{e9}".to_string(),
                size: TextSize::Large,
                align: Align::Center,
                color,
            },
            Block::Bar {
                x,
                y,
                width,
                height,
                value: Gauge::Battery,
                color,
            },
            Block::Graph {
                x,
                y,
                width,
                height,
                color,
            },
            Block::Graph {
                x,
                y,
                width: 1,
                height: 1,
                color,
            },
            Block::Reception { x, y, color },
            Block::Orca { x, y },
            Block::Qr {
                x: -128,
                y: -128,
                width: 1,
                text: "{web}".to_string(),
            },
            Block::Picture {
                x: 2,
                y: 3,
                width: 4,
                height: 4,
                columns: 2,
                pixels: "f800----001fffff".to_string(),
            },
            // too short
            Block::Picture {
                x,
                y,
                width,
                height,
                columns: 50,
                pixels: "f80".to_string(),
            },
        ];
        let page = OwnPage {
            id: 1,
            name: "Mine".to_string(),
            background: Color(0x010203),
            has_header: false,
            accent: color,
            has_dots: true,
            blocks,
        };
        for data in [sample(), empty()] {
            let (canvas, areas) = render_own(&page, &data, u32::MAX);
            assert_eq!(areas[0], [44, 10, 40, 20]);
            let pixel = |x: usize, y: usize| canvas.pixels[y * 128 + x];
            assert_eq!(pixel(2, 3), (255, 0, 0));
            assert_eq!(pixel(4, 3), (1, 2, 3));
            assert_eq!(pixel(3, 6), (0, 0, 255));
            assert_eq!(pixel(5, 6), (255, 255, 255));
        }
    }
}
