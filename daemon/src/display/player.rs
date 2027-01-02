//! Decides which page is on the screen, and keeps it up to date.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::network::NetworkControl;
use chrono::Timelike;
use log::{info, warn};
use rayhunter::analysis::analyzer::EventType;
use tokio::sync::mpsc::Receiver;
use tokio::sync::{Notify, RwLock};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use wifi_station::{WifiState, WifiStatus};

use crate::battery::get_battery_status;
use crate::config::{Config, GpsMode};
use crate::display::DisplayState;
use crate::display::buttons::{Key, KeyEvent, run_button_threads};
use crate::display::collection;
use crate::display::generic_framebuffer::GenericFramebuffer;
use crate::display::layout::ScreenLayout;
use crate::display::live::{Disk, SharedLiveData, Surroundings};
use crate::display::pages::{
    GUEST_CHOICES, Page, RESTART_HELD, SETTINGS_ROWS, SIZE, Warning, render, render_alert,
    render_guest_menu, render_marked, render_menu_hint, render_mode_set, render_modes,
    render_new_tower, render_restart, render_settings, render_stealth_hint, render_unusual_tower,
    render_vpn_menu, vpn_choices,
};
use crate::display::settings::{ScreenSettings, SettingsStore, StayOn};
use crate::display::stock_screen::StockScreen;
use crate::stats::DiskStats;

/// How long until the next page after a menu or a message
const ROTATE_EVERY: Duration = Duration::from_secs(10);
/// How long a page stays after someone chose it
const CHOSEN_FOR: Duration = Duration::from_secs(60);
/// How long the device's own screen shows after the last press
const ASIDE_FOR: Duration = Duration::from_secs(20);
const LONG_PRESS: Duration = Duration::from_millis(700);
/// Shorter presses are the button's contacts bouncing
const SHORTEST_PRESS: Duration = Duration::from_millis(20);
const FAST_FRAME: Duration = Duration::from_millis(250);
const SLOW_FRAME: Duration = Duration::from_secs(1);
const BATTERY_REFRESH: Duration = Duration::from_secs(15);
/// Enough to read a warning
const ALERT_FOR: Duration = Duration::from_secs(120);
const NEW_TOWER_FOR: Duration = Duration::from_secs(6);
/// How long settings can be changed after the last press
const SETTINGS_FOR: Duration = Duration::from_secs(20);
/// A mode is set this long after the last press
const MODE_SETS_AFTER: Duration = Duration::from_secs(3);
const VPN_MENU_FOR: Duration = Duration::from_secs(10);
const MODE_SET_FOR: Duration = Duration::from_secs(2);
const MARKED_FOR: Duration = Duration::from_secs(3);
/// In case that restarting fails
const RESTARTS_WITHIN: Duration = Duration::from_secs(40);
const POWER_HELD: Duration = Duration::from_secs(1);
const SAME_POWER_PRESS: Duration = Duration::from_millis(200);
/// This many quick taps of Menu end the stealth mode
const SECRET_TAPS: usize = 5;
const SECRET_TAPS_WITHIN: Duration = Duration::from_secs(4);
const STEALTH_HINT_FOR: Duration = Duration::from_secs(6);
const SAVE_EVERY: Duration = Duration::from_secs(60);
/// The Orbic's display. `sleep_mode` turns its chip on (1) and off (0), and
/// `bl_gpio` the backlight. Nothing is visible unless both are on.
const DISPLAY_PATH: &str = "/sys/devices/78b6000.spi/spi_master/spi1/spi1.0";

#[derive(Clone, Copy, Debug, PartialEq)]
enum View {
    Page(Page),
    Alert(EventType),
    /// Changing settings, with the number of the chosen row
    Settings(usize),
    NewTower,
    /// A tower that isn't normal at this place, until it's dismissed
    UnusualTower,
    Marked,
    /// Choosing a mode, with the number of the chosen one
    Modes(usize),
    ModeSet,
    /// The switch of the VPN and its locations, with the number of the chosen row
    Vpn(usize),
    /// The menu of the guest Wi-Fi, with the number of the chosen row
    Guest(usize),
    /// Both buttons are held, for this much longer until the device restarts
    Restart(Duration),
    /// Tells how to end the stealth mode
    StealthHint,
    /// Tells how to use the device's own menu, which shows once it's used
    MenuHint,
    /// Leaves the screen to the device's own software
    Aside,
}

#[derive(Default)]
struct Held {
    menu: Option<Instant>,
    power: Option<Instant>,
}

struct Player {
    page: Page,
    layout: Arc<ScreenLayout>,
    /// A hidden page that the web page asked for
    peeked: Option<Page>,
    /// A page that shows even if it's hidden
    needed: Option<Page>,
    next_page_at: Instant,
    alert: Option<EventType>,
    aside_until: Option<Instant>,
    hint: bool,
    menu_down_at: Option<Instant>,
    power_down_at: Option<Instant>,
    power_used_at: Option<Instant>,
    /// Which buttons are down and since when, whatever else is going on
    held: Held,
    /// Since when both are down
    both_held_at: Option<Instant>,
    restarting_at: Option<Instant>,
    /// Whether to restart the device
    wants_restart: bool,
    settings: ScreenSettings,
    /// Whether `settings` must be saved
    settings_changed: bool,
    chosen_setting: Option<usize>,
    /// A new tower is shown once the screen is on
    new_tower: bool,
    new_tower_until: Option<Instant>,
    unusual_tower: bool,
    /// Whether to bookmark this moment
    wants_mark: bool,
    /// How many modes there are, and the number of the current one
    modes: (usize, usize),
    /// While choosing a mode, its number. The one after the last mode opens the
    /// device's own menu.
    chosen_mode: Option<usize>,
    /// The mode to set
    wants_mode: Option<usize>,
    mode_set_until: Option<Instant>,
    /// How many rows the VPN's menu has, or 0 if it isn't set up
    vpn_rows: usize,
    chosen_vpn: Option<usize>,
    /// The row to act on
    wants_vpn: Option<usize>,
    /// Whether this device can have a guest Wi-Fi
    has_guests: bool,
    chosen_guest: Option<usize>,
    wants_guest: Option<usize>,
    marked_until: Option<Instant>,
    stealth_hint_until: Option<Instant>,
    /// Whether to leave an empty, dark screen to the device's own software
    must_blank: bool,
    secret_taps: Vec<Instant>,
    is_night: bool,
    is_plugged_in: bool,
    /// Whether we can turn the screen on and off
    controls_screen: bool,
    is_on: bool,
    turned_off_by_user: bool,
    last_used: Instant,
}

impl Player {
    fn new(now: Instant) -> Self {
        Player {
            page: Page::Home,
            layout: Default::default(),
            peeked: None,
            needed: None,
            next_page_at: now + ROTATE_EVERY,
            alert: None,
            aside_until: None,
            hint: false,
            menu_down_at: None,
            power_down_at: None,
            power_used_at: None,
            held: Held::default(),
            both_held_at: None,
            restarting_at: None,
            wants_restart: false,
            settings: ScreenSettings::default(),
            settings_changed: false,
            chosen_setting: None,
            new_tower: false,
            new_tower_until: None,
            unusual_tower: false,
            wants_mark: false,
            modes: (1, 0),
            chosen_mode: None,
            wants_mode: None,
            mode_set_until: None,
            vpn_rows: 0,
            chosen_vpn: None,
            wants_vpn: None,
            has_guests: false,
            chosen_guest: None,
            wants_guest: None,
            marked_until: None,
            stealth_hint_until: None,
            must_blank: false,
            secret_taps: vec![],
            is_night: false,
            is_plugged_in: false,
            controls_screen: true,
            is_on: true,
            turned_off_by_user: false,
            last_used: now,
        }
    }

    fn state_changed(&mut self, state: DisplayState, now: Instant) {
        self.alert = match state {
            DisplayState::WarningDetected { event_type } if event_type >= EventType::Medium => {
                self.wake(now);
                Some(event_type)
            }
            _ => None,
        };
    }

    fn wake(&mut self, now: Instant) {
        self.is_on = true;
        self.turned_off_by_user = false;
        self.last_used = now;
    }

    fn unusual_tower_found(&mut self, now: Instant) {
        self.unusual_tower = true;
        // it says more than that the tower is new
        self.new_tower = false;
        if !self.is_night {
            self.wake(now);
        }
    }

    fn step_aside(&mut self, now: Instant, hint: bool) {
        self.aside_until = Some(now + ASIDE_FOR);
        self.hint = hint;
        self.chosen_setting = None;
        self.chosen_mode = None;
        self.chosen_vpn = None;
    }

    /// Notices both buttons being held. Returns whether the event was about that.
    fn pressed_both(&mut self, event: KeyEvent, now: Instant) -> bool {
        if self.restarting_at.is_some() {
            return true;
        }
        let button = match event.key {
            Key::Power => &mut self.held.power,
            Key::Menu { .. } => &mut self.held.menu,
        };
        let held_since = *button;
        if event.down {
            button.get_or_insert(now);
        } else {
            *button = None;
        }
        if self.both_held_at.is_some() {
            if event.down {
                return true;
            }
            self.both_held_at = None;
            let power_since = match event.key {
                Key::Power => held_since,
                Key::Menu { .. } => self.held.power,
            };
            // letting go of the other one doesn't count as a press
            self.power_used_at = Some(now);
            // the device asks whether to turn it off
            if power_since.is_some_and(|at| now.duration_since(at) >= POWER_HELD)
                && !self.settings.stealth
            {
                self.step_aside(now, false);
            }
            return true;
        }
        if self.held.menu.is_none() || self.held.power.is_none() {
            return false;
        }
        self.both_held_at = Some(now);
        self.menu_down_at = None;
        self.power_down_at = None;
        self.secret_taps.clear();
        self.chosen_mode = None;
        self.chosen_vpn = None;
        self.chosen_guest = None;
        self.chosen_setting = None;
        if !self.settings.stealth {
            self.wake(now);
        }
        true
    }

    fn pressed(&mut self, event: KeyEvent, now: Instant) {
        if self.pressed_both(event, now) {
            return;
        }
        if self.settings.stealth {
            self.pressed_in_stealth(event, now);
            return;
        }
        let can_use_screen = self.is_on || !self.controls_screen;
        if self.alert.is_some() && can_use_screen {
            if event.down {
                self.alert = None;
                self.menu_down_at = None;
                self.power_down_at = None;
                self.wake(now);
            }
            return;
        }
        if self.aside_until.is_some() {
            // the press that got us here may still be going on
            if event.down {
                self.step_aside(now, false);
            }
            return;
        }
        match (event.key, event.down) {
            (Key::Power, true) => {
                self.power_down_at.get_or_insert(now);
            }
            (Key::Power, false) => {
                // the device has two power buttons that report the same press
                let is_repeated = self
                    .power_used_at
                    .is_some_and(|at| now.duration_since(at) < SAME_POWER_PRESS);
                if self.power_down_at.take().is_some() && !is_repeated {
                    self.power_used_at = Some(now);
                    if self.is_on {
                        self.is_on = false;
                        self.turned_off_by_user = true;
                        self.chosen_setting = None;
                        self.chosen_mode = None;
                        self.chosen_vpn = None;
                    } else {
                        self.wake(now);
                    }
                }
            }
            // the device's menu reacts too, so it must be visible
            (Key::Menu { can_grab: false }, true) => self.step_aside(now, false),
            (Key::Menu { can_grab: false }, false) => {}
            (Key::Menu { can_grab: true }, true) => {
                let closes_popup = can_use_screen
                    && (std::mem::take(&mut self.unusual_tower)
                        || self.new_tower_until.take().is_some());
                if can_use_screen && !closes_popup {
                    self.menu_down_at = Some(now);
                }
                self.wake(now);
            }
            (Key::Menu { can_grab: true }, false) => {
                if let Some(at) = self.menu_down_at.take()
                    && now.duration_since(at) >= SHORTEST_PRESS
                {
                    self.menu_tapped(now);
                }
            }
        }
    }

    fn pressed_in_stealth(&mut self, event: KeyEvent, now: Instant) {
        if !event.down || event.key == Key::Power {
            return;
        }
        let is_bounce = self
            .secret_taps
            .last()
            .is_some_and(|at| now.duration_since(*at) < Duration::from_millis(60));
        if is_bounce {
            return;
        }
        self.secret_taps
            .retain(|at| now.duration_since(*at) <= SECRET_TAPS_WITHIN);
        self.secret_taps.push(now);
        if self.secret_taps.len() >= SECRET_TAPS {
            self.settings.stealth = false;
            self.settings_changed = true;
            self.page = self.layout.first();
            self.next_page_at = now + CHOSEN_FOR;
            self.stealth_changed(now);
        }
    }

    /// Forgets everything that was going on, except for alerts
    fn stealth_changed(&mut self, now: Instant) {
        self.secret_taps.clear();
        self.stealth_hint_until = None;
        self.chosen_setting = None;
        self.chosen_mode = None;
        self.chosen_vpn = None;
        self.chosen_guest = None;
        self.aside_until = None;
        self.menu_down_at = None;
        self.power_down_at = None;
        self.must_blank = self.settings.stealth;
        self.wake(now);
    }

    /// Applies settings that may have been changed on the web page.
    fn set_settings(&mut self, settings: ScreenSettings, now: Instant) {
        let changed = settings.stealth != self.settings.stealth;
        self.settings = settings;
        if changed {
            self.stealth_changed(now);
        }
    }

    /// Shows a page because the web page asked for it, even a hidden one.
    fn show(&mut self, page: Page, now: Instant) {
        if self.settings.stealth {
            return;
        }
        self.chosen_mode = None;
        self.chosen_vpn = None;
        self.chosen_guest = None;
        self.chosen_setting = None;
        self.aside_until = None;
        self.page = page;
        self.peeked = Some(page);
        self.next_page_at = now + CHOSEN_FOR;
        self.wake(now);
    }

    fn menu_tapped(&mut self, now: Instant) {
        self.last_used = now;
        if let Some(mode) = &mut self.chosen_mode {
            *mode = (*mode + 1) % (self.modes.0 + 1);
        } else if let Some(row) = &mut self.chosen_vpn {
            *row = (*row + 1) % self.vpn_rows.max(1);
        } else if let Some(row) = &mut self.chosen_guest {
            *row = (*row + 1) % GUEST_CHOICES.len();
        } else if let Some(row) = &mut self.chosen_setting {
            *row = (*row + 1) % SETTINGS_ROWS;
        } else {
            self.page = self.layout.next(self.page, self.needed);
            self.next_page_at = now + CHOSEN_FOR;
        }
    }

    fn set_mode(&mut self, mode: usize, now: Instant) {
        self.wants_mode = Some(mode);
        self.mode_set_until = Some(now + MODE_SET_FOR);
        self.next_page_at = now + ROTATE_EVERY;
    }

    fn menu_held(&mut self, now: Instant) {
        self.last_used = now;
        if let Some(mode) = self.chosen_mode.take() {
            if mode < self.modes.0 {
                self.set_mode(mode, now);
            } else {
                self.step_aside(now, true);
            }
            return;
        }
        if let Some(row) = self.chosen_vpn.take() {
            self.wants_vpn = Some(row);
            self.next_page_at = now + CHOSEN_FOR;
            return;
        }
        if let Some(row) = self.chosen_guest.take() {
            self.wants_guest = Some(row);
            self.next_page_at = now + CHOSEN_FOR;
            return;
        }
        let Some(row) = self.chosen_setting else {
            match self.page {
                Page::Settings => self.chosen_setting = Some(0),
                Page::Today => {
                    self.wants_mark = true;
                    self.marked_until = Some(now + MARKED_FOR);
                }
                Page::Vpn if self.vpn_rows > 0 => self.chosen_vpn = Some(0),
                Page::Guest if self.has_guests => self.chosen_guest = Some(0),
                _ => self.chosen_mode = Some(self.modes.1),
            }
            return;
        };
        let settings = &mut self.settings;
        match row {
            0 => settings.stay_on = settings.stay_on.next(),
            1 => settings.auto_flip = !settings.auto_flip,
            2 => settings.theme = settings.theme.next(),
            3 => settings.new_tower_popup = !settings.new_tower_popup,
            4 => settings.unusual_tower_alert = !settings.unusual_tower_alert,
            5 => settings.night_mode = settings.night_mode.next(),
            6 => {
                self.chosen_setting = None;
                self.stealth_hint_until = Some(now + STEALTH_HINT_FOR);
                return;
            }
            7 => return self.step_aside(now, true),
            _ => {
                self.chosen_setting = None;
                self.next_page_at = now + ROTATE_EVERY;
                return;
            }
        }
        self.settings_changed = true;
    }

    fn update_power(&mut self, now: Instant) {
        if !self.controls_screen || self.aside_until.is_some() || self.settings.stealth {
            return;
        }
        let mut timeout = self.settings.stay_on.timeout(self.is_plugged_in);
        if self.is_night {
            let night = StayOn::HalfMinute.timeout(false);
            timeout = timeout.min(night).or(night);
        }
        if self.alert.is_some() {
            timeout = timeout.map(|timeout| timeout.max(ALERT_FOR));
        }
        match timeout {
            Some(timeout) if now.duration_since(self.last_used) >= timeout => self.is_on = false,
            Some(_) => {}
            None => self.is_on = !self.turned_off_by_user,
        }
    }

    fn view(&mut self, now: Instant) -> View {
        if let Some(at) = self.restarting_at {
            if now.duration_since(at) < RESTARTS_WITHIN {
                return View::Restart(Duration::ZERO);
            }
            self.restarting_at = None;
        }
        if let Some(at) = self.both_held_at {
            let left = RESTART_HELD.saturating_sub(now.duration_since(at));
            if left.is_zero() {
                self.both_held_at = None;
                self.held = Held::default();
                self.restarting_at = Some(now);
                self.wants_restart = true;
            }
            return View::Restart(left);
        }
        if let Some(until) = self.stealth_hint_until {
            if now < until {
                return View::StealthHint;
            }
            self.settings.stealth = true;
            self.settings_changed = true;
            self.stealth_changed(now);
        }
        if self.settings.stealth {
            return View::Aside;
        }
        let is_held = |at: Option<Instant>, time| at.is_some_and(|at| now - at >= time);
        if is_held(self.menu_down_at, LONG_PRESS) {
            self.menu_down_at = None;
            self.menu_held(now);
        }
        if is_held(self.power_down_at, POWER_HELD) {
            // the device asks whether to turn it off
            self.power_down_at = None;
            self.step_aside(now, false);
        }
        self.update_power(now);
        if let Some(event_type) = self.alert {
            return View::Alert(event_type);
        }
        if let Some(until) = self.aside_until {
            if now < until {
                return if self.hint {
                    View::MenuHint
                } else {
                    View::Aside
                };
            }
            self.aside_until = None;
            self.next_page_at = now + ROTATE_EVERY;
            self.last_used = now;
        }
        if let Some(mode) = self.chosen_mode {
            // not while the button is down, as that may become a long press
            let is_done = self.menu_down_at.is_none()
                && now.duration_since(self.last_used) >= MODE_SETS_AFTER;
            if !is_done {
                return View::Modes(mode);
            }
            self.chosen_mode = None;
            self.chosen_vpn = None;
            self.chosen_guest = None;
            // the device's own menu only opens on purpose
            if mode < self.modes.0 && mode != self.modes.1 {
                self.set_mode(mode, now);
            }
        }
        if let Some(row) = self.chosen_vpn {
            if now.duration_since(self.last_used) < VPN_MENU_FOR && row < self.vpn_rows {
                return View::Vpn(row);
            }
            self.chosen_vpn = None;
            self.next_page_at = now + ROTATE_EVERY;
        }
        if let Some(row) = self.chosen_guest {
            if now.duration_since(self.last_used) < VPN_MENU_FOR {
                return View::Guest(row);
            }
            self.chosen_guest = None;
            self.next_page_at = now + ROTATE_EVERY;
        }
        if let Some(until) = self.mode_set_until {
            if now < until {
                return View::ModeSet;
            }
            self.mode_set_until = None;
        }
        if let Some(row) = self.chosen_setting {
            if now.duration_since(self.last_used) < SETTINGS_FOR {
                return View::Settings(row);
            }
            self.chosen_setting = None;
            self.next_page_at = now + ROTATE_EVERY;
        }
        if let Some(until) = self.marked_until {
            if now < until {
                return View::Marked;
            }
            self.marked_until = None;
        }
        if self.unusual_tower {
            return View::UnusualTower;
        }
        if self.new_tower && self.is_on {
            self.new_tower = false;
            self.new_tower_until = Some(now + NEW_TOWER_FOR);
        }
        if let Some(until) = self.new_tower_until {
            if now < until {
                return View::NewTower;
            }
            self.new_tower_until = None;
        }
        if now >= self.next_page_at && self.menu_down_at.is_none() {
            if self.settings.auto_flip {
                self.page = self.layout.next_automatic(self.page);
            }
            self.next_page_at = now + self.layout.time_for(self.page);
        }
        if self.peeked != Some(self.page) {
            self.peeked = None;
            if !self.layout.shown(self.needed).contains(&self.page) {
                // it was just hidden or deleted
                self.page = self.layout.next(self.page, self.needed);
            }
        }
        View::Page(self.page)
    }

    /// Whether to keep Menu presses from the device's own software
    fn wants_grab(&self) -> bool {
        self.aside_until.is_none() && !self.settings.stealth
    }

    /// Whether the screen should be on. None leaves that to the device's own
    /// software.
    fn wants_screen_on(&self) -> Option<bool> {
        if self.settings.stealth {
            return None;
        }
        (self.controls_screen && (self.aside_until.is_none() || self.alert.is_some()))
            .then_some(self.is_on)
    }
}

/// Turns the screen on and off in the same way as Orbic's own software.
struct ScreenPower {
    chip: PathBuf,
    backlight: PathBuf,
    failures: u32,
    last_logged: Option<bool>,
}

async fn read_switch(path: &Path) -> Option<bool> {
    match tokio::fs::read_to_string(path).await.ok()?.trim() {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

impl ScreenPower {
    const MAX_FAILURES: u32 = 5;

    fn new(display: &Path) -> Self {
        ScreenPower {
            chip: display.join("sleep_mode"),
            backlight: display.join("bl_gpio"),
            failures: 0,
            last_logged: None,
        }
    }

    /// None if it's unknown
    async fn is_on(&self) -> Option<bool> {
        let chip = read_switch(&self.chip).await?;
        let backlight = read_switch(&self.backlight).await?;
        Some(chip && backlight)
    }

    async fn turn(&self, on: bool) -> std::io::Result<()> {
        if on {
            if read_switch(&self.chip).await != Some(true) {
                tokio::fs::write(&self.chip, "1").await?;
            }
            tokio::fs::write(&self.backlight, "1").await
        } else {
            tokio::fs::write(&self.backlight, "0").await?;
            tokio::fs::write(&self.chip, "0").await
        }
    }

    /// Returns whether the screen is on, if that's known.
    async fn update(&mut self, wanted: Option<bool>) -> Option<bool> {
        let is_on = self.is_on().await;
        if is_on != self.last_logged {
            info!("screen is on: {is_on:?}, wanted: {wanted:?}");
            self.last_logged = is_on;
        }
        let (Some(is_on), Some(wanted)) = (is_on, wanted) else {
            return is_on;
        };
        if is_on == wanted {
            self.failures = 0;
            return Some(is_on);
        }
        let result = self.turn(wanted).await;
        let now_on = self.is_on().await;
        info!("turning the screen on: {wanted}, result: {result:?}, now: {now_on:?}");
        self.last_logged = now_on;
        if now_on == Some(wanted) {
            self.failures = 0;
        } else {
            self.failures += 1;
        }
        now_on
    }

    fn works(&self) -> bool {
        self.failures < Self::MAX_FAILURES
    }
}

fn read_disk(config: &Config) -> Option<Disk> {
    let stats = DiskStats::new(&config.qmdl_store_path).ok()?;
    let deletes_old = config.delete_old_recordings_below_mb > 0;
    let limit_mb = if deletes_old {
        config.delete_old_recordings_below_mb
    } else {
        config.min_space_to_continue_recording_mb
    };
    Some(Disk {
        total: stats.total_bytes,
        free: stats.available_bytes?,
        limit: limit_mb * 1024 * 1024,
        deletes_old,
    })
}

/// Where the pages get what they show
pub struct PageSources {
    pub live: SharedLiveData,
    pub wifi: Arc<RwLock<WifiStatus>>,
    pub settings: SettingsStore,
    pub network: Option<Arc<NetworkControl>>,
    /// Tells when to restart the device
    pub wants_reboot: Arc<Notify>,
}

pub fn run_pages(
    task_tracker: &TaskTracker,
    config: &Config,
    mut fb: impl GenericFramebuffer,
    shutdown_token: CancellationToken,
    mut ui_update_rx: Receiver<DisplayState>,
    sources: PageSources,
) {
    let (key_tx, mut key_rx) = mpsc::channel(16);
    let (grab_tx, grab_rx) = watch::channel(false);
    run_button_threads(task_tracker, shutdown_token.clone(), key_tx, grab_rx);

    let config = config.clone();
    let mut around = Surroundings {
        port: config.port,
        colorblind_mode: config.colorblind_mode,
        uses_location: config.gps_mode == GpsMode::Api,
        ..Default::default()
    };
    let PageSources {
        live,
        wifi,
        settings,
        network,
        wants_reboot,
    } = sources;
    task_tracker.spawn(async move {
        let mut state = DisplayState::Paused;
        let mut player = Player::new(Instant::now());
        let mut power = ScreenPower::new(Path::new(DISPLAY_PATH));
        let mut stock_screen = StockScreen::default();
        player.controls_screen = power.is_on().await.is_some();
        info!("can control the screen: {}", player.controls_screen);
        // after a restart in stealth mode, nothing of ours is on the screen yet
        player.settings = settings.get();
        let mut page_store = settings.page_store();
        player.layout = settings.layout.get();
        player.page = player.layout.first();
        if !settings.get().auto_flip
            && let Some(page) = page_store.get()
        {
            info!("staying on the {page:?} page, as before");
            player.page = page;
        }
        let mut battery_read_at: Option<Instant> = None;
        let mut saved_at = Instant::now();
        let mut frame: u32 = 0;
        loop {
            let now = Instant::now();
            if battery_read_at.is_none_or(|at| at.elapsed() >= BATTERY_REFRESH) {
                // the battery worker already logs errors
                around.battery = get_battery_status(&config.device).await.ok();
                player.is_plugged_in = around.battery.as_ref().is_some_and(|b| b.is_plugged_in);
                around.disk = read_disk(&config);
                battery_read_at = Some(now);
            }
            // a press may just have changed them
            if !player.settings_changed {
                player.set_settings(settings.get(), now);
            }
            player.layout = settings.layout.get();
            around.layout = player.layout.clone();
            if let Some(page) = settings.layout.take_wanted() {
                player.show(page, now);
            }
            around.wifi = wifi.read().await.clone();
            if let Some(network) = &network {
                let screen = network.screen();
                (around.vpn, around.guest) = (screen.vpn, screen.guest);
                around.is_hotspot_on = screen.is_hotspot_on;
                player.needed = (!screen.is_hotspot_on).then_some(Page::Guest);
                player.has_guests = true;
                player.vpn_rows = vpn_choices(&around.vpn).len();
            }
            let hour = rayhunter::clock::get_adjusted_now().hour();
            player.is_night = player.settings.night_mode.is_night(hour);
            {
                let mut live = live.lock();
                live.places.connected(match around.wifi.state {
                    WifiState::Connected => around.wifi.ssid.clone(),
                    _ => None,
                });
                live.tick(now);
                let modes = live.places.all_modes();
                let current = modes.iter().position(|mode| mode == live.places.mode());
                player.modes = (modes.len(), current.unwrap_or(0));
                if std::mem::take(&mut live.found_new_tower) && player.settings.new_tower_popup {
                    player.new_tower = true;
                }
                if std::mem::take(&mut live.found_unusual_tower)
                    && player.settings.unusual_tower_alert
                {
                    info!("found a tower that's unusual here");
                    player.unusual_tower_found(now);
                }
            }

            around.settings = player.settings;
            settings.layout.showing(state, around.clone());
            let view = player.view(now);
            stock_screen.set_hidden(view != View::Aside).await;
            if std::mem::take(&mut player.wants_restart) {
                wants_reboot.notify_one();
            }
            if std::mem::take(&mut player.wants_mark) {
                let mark = live.lock().mark(now);
                info!("bookmarked {mark:?}");
            }
            if let Some(row) = player.wants_vpn.take()
                && let Some(network) = &network
            {
                let choices = vpn_choices(&around.vpn);
                let request = choices.get(row).map(|(_, _, request)| request.clone());
                if let Some(request) = request {
                    network.request(request);
                }
            }
            if let Some(row) = player.wants_guest.take()
                && let Some(network) = &network
            {
                network.request(GUEST_CHOICES[row].clone());
            }
            if let Some(index) = player.wants_mode.take() {
                let places = &mut live.lock().places;
                if let Some(mode) = places.all_modes().into_iter().nth(index) {
                    info!("changing to the mode {}", mode.name());
                    if let Err(e) = places.set_mode(mode, now) {
                        warn!("couldn't change the mode: {e}");
                    }
                }
            }
            if std::mem::take(&mut player.settings_changed)
                && let Err(e) = settings.set(player.settings).await
            {
                warn!("couldn't save the screen settings: {e}");
            }
            grab_tx.send_if_modified(|grab| {
                let changed = *grab != player.wants_grab();
                *grab = player.wants_grab();
                changed
            });
            if std::mem::take(&mut player.must_blank) {
                // the device draws its own screen once Power turns it on
                info!("going into stealth mode");
                fb.write_buffer(vec![(0, 0, 0); (SIZE * SIZE) as usize])
                    .await;
                if player.controls_screen {
                    power.update(Some(false)).await;
                }
            }
            let is_on = power.update(player.wants_screen_on()).await;
            if player.controls_screen && !power.works() {
                warn!("the screen doesn't obey, leaving it to the device's own software");
                player.controls_screen = false;
            }
            if !player.controls_screen {
                player.is_on = is_on.unwrap_or(true);
            }

            if view != View::Aside && is_on != Some(false) {
                around.settings = player.settings;
                let data = live.lock().snapshot(state, around.clone(), now);
                let canvas = match view {
                    View::Page(page) => render(page, &data, frame),
                    View::Settings(row) => render_settings(&data, Some(row)),
                    View::NewTower => render_new_tower(&data, frame),
                    View::UnusualTower => render_unusual_tower(&data, frame),
                    View::Marked => render_marked(&data),
                    View::Modes(mode) => render_modes(&data, mode),
                    View::ModeSet => render_mode_set(&data),
                    View::Vpn(row) => render_vpn_menu(&data, row),
                    View::Guest(row) => render_guest_menu(&data, row),
                    View::Restart(left) => render_restart(left),
                    View::StealthHint => render_stealth_hint(),
                    View::MenuHint => render_menu_hint(),
                    View::Alert(event_type) => {
                        let warning = data
                            .warnings
                            .iter()
                            .find(|w| w.event_type == event_type)
                            .cloned();
                        let warning = warning.unwrap_or_else(|| Warning {
                            event_type,
                            time: String::new(),
                            message: "Something suspicious happened".to_string(),
                        });
                        render_alert(&warning, frame)
                    }
                    View::Aside => unreachable!(),
                };
                fb.write_buffer(canvas.pixels).await;
            }
            frame = frame.wrapping_add(1);
            if !player.settings.auto_flip {
                page_store.showing(player.page, now).await;
            }
            if saved_at.elapsed() >= SAVE_EVERY {
                let unsaved = live.lock().unsaved(false);
                collection::save(unsaved).await;
                saved_at = Instant::now();
            }

            let is_moving = match view {
                View::Page(page) => page.is_animated(&player.layout),
                View::Alert(_) | View::NewTower | View::UnusualTower => true,
                _ => false,
            };
            // the device's own software may change the screen after a press
            let just_used = player
                .power_used_at
                .is_some_and(|at| at.elapsed() < Duration::from_secs(2));
            let mut delay = if (is_moving && is_on != Some(false)) || just_used {
                FAST_FRAME
            } else {
                SLOW_FRAME
            };
            if player.menu_down_at.is_some()
                || player.power_down_at.is_some()
                || player.both_held_at.is_some()
            {
                delay = delay.min(Duration::from_millis(100));
            }
            tokio::select! {
                _ = shutdown_token.cancelled() => {
                    info!("received UI shutdown");
                    break;
                }
                new_state = ui_update_rx.recv() => match new_state {
                    Some(new_state) => {
                        state = new_state;
                        player.state_changed(state, Instant::now());
                    }
                    None => {
                        warn!("no more display updates, stopping the pages");
                        break;
                    }
                },
                Some(event) = key_rx.recv() => player.pressed(event, Instant::now()),
                _ = tokio::time::sleep(delay) => {}
            }
        }
        // it may ask whether to turn the device off, which is no longer a question
        if player.restarting_at.is_none() {
            stock_screen.set_hidden(false).await;
        }
        if !player.settings.auto_flip {
            page_store.save(player.page).await;
        }
        let unsaved = live.lock().unsaved(true);
        collection::save(unsaved).await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::settings::NightMode;

    const MENU: Key = Key::Menu { can_grab: true };
    const SHARED_MENU: Key = Key::Menu { can_grab: false };

    struct Test {
        player: Player,
        now: Instant,
    }

    impl Test {
        fn new() -> Self {
            let now = Instant::now();
            Test {
                player: Player::new(now),
                now,
            }
        }

        fn wait(&mut self, ms: u64) -> View {
            self.now += Duration::from_millis(ms);
            self.player.view(self.now)
        }

        fn press(&mut self, key: Key, ms: u64) -> View {
            self.player.pressed(KeyEvent { key, down: true }, self.now);
            self.wait(ms);
            self.player.pressed(KeyEvent { key, down: false }, self.now);
            self.wait(1)
        }

        /// Holds Menu, goes to the last entry and chooses it.
        fn open_own_menu(&mut self) -> View {
            self.press(MENU, 800);
            self.press(MENU, 100);
            self.press(MENU, 800)
        }

        fn warn(&mut self, event_type: EventType) -> View {
            self.player
                .state_changed(DisplayState::WarningDetected { event_type }, self.now);
            self.wait(1)
        }
    }

    #[test]
    fn test_rotates_and_flips() {
        let mut test = Test::new();
        assert_eq!(test.wait(9_000), View::Page(Page::Home));
        assert_eq!(test.wait(1_000), View::Page(Page::Score));
        assert_eq!(test.press(MENU, 100), View::Page(Page::Tower));
        assert_eq!(test.wait(50_000), View::Page(Page::Tower));
        assert_eq!(test.wait(10_000), View::Page(Page::Signal));
        // bouncing contacts and the power button don't count
        assert_eq!(test.press(MENU, 3), View::Page(Page::Signal));
        assert_eq!(test.press(Key::Power, 100), View::Page(Page::Signal));
        assert_eq!(test.wait(10_000), View::Page(Page::Radar));
        // pages that aren't worth showing without being asked are skipped
        assert_eq!(test.wait(10_000), View::Page(Page::Collection));
        test.player.settings.auto_flip = false;
        assert_eq!(test.wait(100_000), View::Page(Page::Collection));
    }

    #[test]
    fn test_long_press_gives_way_to_own_menu() {
        let mut test = Test::new();
        assert!(test.player.wants_grab());
        assert_eq!(test.open_own_menu(), View::MenuHint);
        assert!(!test.player.wants_grab());
        assert_eq!(test.press(MENU, 100), View::Aside);
        assert_eq!(test.wait(15_000), View::Aside);
        assert_eq!(test.press(Key::Power, 100), View::Aside);
        assert_eq!(test.wait(15_000), View::Aside);
        assert_eq!(test.wait(10_000), View::Page(Page::Home));
        assert!(test.player.wants_grab());
    }

    #[test]
    fn test_holding_both_buttons_restarts() {
        let down = |key| KeyEvent { key, down: true };
        let up = |key| KeyEvent { key, down: false };
        // also in stealth mode, where Menu isn't ours alone
        for stealth in [false, true] {
            let mut test = Test::new();
            let before = test.wait(1);
            test.player.settings.auto_flip = false;
            test.player.settings.stealth = stealth;
            let before = if stealth { View::Aside } else { before };
            test.player.is_on = stealth;
            test.player.pressed(down(MENU), test.now);
            test.wait(100);
            test.player.pressed(down(Key::Power), test.now);
            // letting go early changes nothing
            assert_eq!(test.wait(500), View::Restart(Duration::from_millis(2500)));
            assert!(test.player.is_on);
            test.player.pressed(up(Key::Power), test.now);
            assert_eq!(test.wait(50), before);
            // the second power button reports the same press
            test.player.pressed(down(Key::Power), test.now);
            test.player.pressed(up(Key::Power), test.now);
            test.player.pressed(up(MENU), test.now);
            assert_eq!(test.wait(1_000), before);
            assert!(test.player.is_on && !test.player.wants_restart);

            test.player.pressed(down(Key::Power), test.now);
            test.wait(200);
            test.player.pressed(down(MENU), test.now);
            assert!(matches!(test.wait(2_900), View::Restart(left) if !left.is_zero()));
            assert!(!test.player.wants_restart);
            assert_eq!(test.wait(100), View::Restart(Duration::ZERO));
            assert!(std::mem::take(&mut test.player.wants_restart));
            test.player.pressed(up(Key::Power), test.now);
            test.player.pressed(up(MENU), test.now);
            assert_eq!(test.wait(10_000), View::Restart(Duration::ZERO));
            assert!(!test.player.wants_restart);
            // it didn't work
            assert_eq!(test.wait(40_000), before);
        }
    }

    #[test]
    fn test_letting_go_shows_the_question_of_the_device() {
        let mut test = Test::new();
        for key in [MENU, Key::Power] {
            test.player.pressed(KeyEvent { key, down: true }, test.now);
        }
        assert!(matches!(test.wait(1_500), View::Restart(_)));
        let key = Key::Power;
        test.player.pressed(KeyEvent { key, down: false }, test.now);
        assert_eq!(test.wait(1), View::Aside);
        assert!(!test.player.wants_restart);
    }

    #[test]
    fn test_choosing_a_mode() {
        let mut test = Test::new();
        test.player.modes = (4, 1);
        test.press(MENU, 100);
        // from any page, and it starts with the current one
        assert_eq!(test.press(MENU, 800), View::Modes(1));
        assert_eq!(test.press(MENU, 100), View::Modes(2));
        assert_eq!(test.press(MENU, 100), View::Modes(3));
        assert_eq!(test.wait(2_500), View::Modes(3));
        assert_eq!(test.player.wants_mode, None);
        // it sets itself
        assert_eq!(test.wait(600), View::ModeSet);
        assert_eq!(test.player.wants_mode.take(), Some(3));
        test.player.modes.1 = 3;
        assert_eq!(test.wait(2_000), View::Page(Page::Score));
        // the last entry only opens when it's held
        test.press(MENU, 800);
        assert_eq!(test.press(MENU, 100), View::Modes(4));
        assert_eq!(test.wait(3_000), View::Page(Page::Score));
        assert_eq!(test.player.wants_mode, None);
        // after it comes the first one, and holding doesn't wait
        test.press(MENU, 800);
        test.press(MENU, 100);
        assert_eq!(test.press(MENU, 100), View::Modes(0));
        assert_eq!(test.press(MENU, 800), View::ModeSet);
        assert_eq!(test.player.wants_mode, Some(0));
    }

    #[test]
    fn test_vpn_menu() {
        let mut test = Test::new();
        test.player.settings.auto_flip = false;
        test.player.page = Page::Vpn;
        // without a VPN, it's the same as elsewhere
        assert_eq!(test.press(MENU, 800), View::Modes(0));
        test.wait(5_000);
        test.player.vpn_rows = 3;
        assert_eq!(test.press(MENU, 800), View::Vpn(0));
        assert_eq!(test.press(MENU, 100), View::Vpn(1));
        // waiting changes nothing
        assert_eq!(test.wait(10_000), View::Page(Page::Vpn));
        assert_eq!(test.player.wants_vpn, None);
        test.press(MENU, 800);
        for row in [1, 2, 0, 1] {
            assert_eq!(test.press(MENU, 100), View::Vpn(row));
        }
        assert_eq!(test.press(MENU, 800), View::Page(Page::Vpn));
        assert_eq!(test.player.wants_vpn, Some(1));
    }

    #[test]
    fn test_own_layout() {
        let mut test = Test::new();
        let mut layout = ScreenLayout::default();
        for slot in &mut layout.pages {
            slot.is_shown = matches!(slot.page, Page::Home | Page::Radar | Page::Settings);
            slot.seconds = if slot.page == Page::Radar { 30 } else { 5 };
        }
        test.player.layout = Arc::new(layout.clean());
        test.player.next_page_at = test.now + Duration::from_secs(5);
        assert_eq!(test.wait(5_000), View::Page(Page::Radar));
        assert_eq!(test.wait(29_000), View::Page(Page::Radar));
        assert_eq!(test.wait(1_000), View::Page(Page::Home));
        // hidden while it's showing
        test.player.wake(test.now);
        test.player.page = Page::Tower;
        assert_eq!(test.wait(100), View::Page(Page::Radar));
        assert_eq!(test.press(MENU, 100), View::Page(Page::Settings));
        // the web page may still show it
        test.player.show(Page::Tower, test.now);
        assert_eq!(test.wait(100), View::Page(Page::Tower));
        assert_eq!(test.press(MENU, 100), View::Page(Page::Radar));
        // the way to turn the hotspot on
        test.player.needed = Some(Page::Guest);
        assert_eq!(test.press(MENU, 100), View::Page(Page::Guest));
    }

    #[test]
    fn test_guest_menu() {
        let mut test = Test::new();
        test.player.settings.auto_flip = false;
        test.player.page = Page::Guest;
        test.player.has_guests = true;
        assert_eq!(test.press(MENU, 800), View::Guest(0));
        assert_eq!(test.wait(10_000), View::Page(Page::Guest));
        assert_eq!(test.player.wants_guest, None);
        test.press(MENU, 800);
        for row in [1, 2, 0, 1] {
            assert_eq!(test.press(MENU, 100), View::Guest(row));
        }
        assert_eq!(test.press(MENU, 800), View::Page(Page::Guest));
        assert_eq!(test.player.wants_guest, Some(1));
    }

    #[test]
    fn test_shared_menu_button_always_gives_way() {
        let mut test = Test::new();
        assert_eq!(test.press(SHARED_MENU, 100), View::Aside);
        assert_eq!(test.wait(20_000), View::Page(Page::Home));
    }

    #[test]
    fn test_alert_stays_until_dismissed() {
        let mut test = Test::new();
        assert_eq!(test.warn(EventType::Low), View::Page(Page::Home));
        assert_eq!(test.warn(EventType::High), View::Alert(EventType::High));
        assert_eq!(test.wait(100_000), View::Alert(EventType::High));
        // dismissing it doesn't also flip the page
        let page = test.player.page;
        test.player.next_page_at = test.now + CHOSEN_FOR;
        assert_eq!(test.press(MENU, 100), View::Page(page));
    }

    #[test]
    fn test_alert_covers_own_menu() {
        let mut test = Test::new();
        test.open_own_menu();
        assert_eq!(test.warn(EventType::Medium), View::Alert(EventType::Medium));
        assert_eq!(test.press(Key::Power, 100), View::MenuHint);
    }

    #[test]
    fn test_screen_turns_off_and_menu_wakes_it() {
        let mut test = Test::new();
        test.player.settings.auto_flip = false;
        test.wait(25_000);
        test.press(MENU, 100);
        test.wait(25_000);
        assert_eq!(test.player.wants_screen_on(), Some(true));
        test.wait(10_000);
        assert_eq!(test.player.wants_screen_on(), Some(false));
        // the press that wakes it does nothing else
        assert_eq!(test.press(MENU, 100), View::Page(Page::Score));
        assert_eq!(test.player.wants_screen_on(), Some(true));
        assert_eq!(test.press(MENU, 100), View::Page(Page::Tower));
    }

    #[test]
    fn test_always_on_until_power_is_pressed() {
        let mut test = Test::new();
        test.player.settings.stay_on = StayOn::Always;
        test.wait(9_000_000);
        assert_eq!(test.player.wants_screen_on(), Some(true));
        // both power buttons report the same press
        for down in [true, true, false, false] {
            let event = KeyEvent {
                key: Key::Power,
                down,
            };
            test.player.pressed(event, test.now);
            test.wait(30);
        }
        assert_eq!(test.player.wants_screen_on(), Some(false));
        test.wait(9_000_000);
        assert_eq!(test.player.wants_screen_on(), Some(false));
        test.press(Key::Power, 100);
        assert_eq!(test.player.wants_screen_on(), Some(true));
    }

    #[test]
    fn test_charging_keeps_the_screen_on() {
        let mut test = Test::new();
        test.player.settings.stay_on = StayOn::Charging;
        test.wait(40_000);
        assert_eq!(test.player.wants_screen_on(), Some(false));
        test.player.is_plugged_in = true;
        test.wait(400_000);
        assert_eq!(test.player.wants_screen_on(), Some(true));
    }

    #[test]
    fn test_holding_power_shows_the_devices_own_question() {
        let mut test = Test::new();
        let event = KeyEvent {
            key: Key::Power,
            down: true,
        };
        test.player.pressed(event, test.now);
        assert_eq!(test.wait(500), View::Page(Page::Home));
        assert_eq!(test.wait(600), View::Aside);
        assert_eq!(test.player.wants_screen_on(), None);
    }

    #[test]
    fn test_alert_wakes_the_screen() {
        let mut test = Test::new();
        test.wait(40_000);
        assert_eq!(test.player.wants_screen_on(), Some(false));
        assert_eq!(test.warn(EventType::High), View::Alert(EventType::High));
        assert_eq!(test.player.wants_screen_on(), Some(true));
        test.wait(130_000);
        assert_eq!(test.player.wants_screen_on(), Some(false));
        // waking it shows the warning again, and the next press dismisses it
        assert_eq!(test.press(MENU, 100), View::Alert(EventType::High));
        assert!(matches!(test.press(MENU, 100), View::Page(_)));
        assert_eq!(test.player.wants_screen_on(), Some(true));
    }

    #[test]
    fn test_changing_settings() {
        let mut test = Test::new();
        test.player.page = Page::Qr;
        assert_eq!(test.press(MENU, 100), View::Page(Page::Settings));
        assert_eq!(test.press(MENU, 800), View::Settings(0));
        assert!(!test.player.settings_changed);
        test.press(MENU, 800);
        assert_eq!(test.player.settings.stay_on, StayOn::FiveMinutes);
        assert!(test.player.settings_changed);
        assert_eq!(test.press(MENU, 100), View::Settings(1));
        test.press(MENU, 800);
        assert!(!test.player.settings.auto_flip);
        for _ in 0..4 {
            test.press(MENU, 100);
        }
        test.press(MENU, 800);
        assert_eq!(test.player.settings.night_mode, NightMode::From22);
        for _ in 0..3 {
            test.press(MENU, 100);
        }
        assert_eq!(test.press(MENU, 800), View::Page(Page::Settings));

        test.press(MENU, 800);
        assert_eq!(test.wait(19_000), View::Settings(0));
        assert_eq!(test.wait(2_000), View::Page(Page::Settings));
        test.press(MENU, 800);
        for _ in 0..7 {
            test.press(MENU, 100);
        }
        assert_eq!(test.press(MENU, 800), View::MenuHint);
    }

    #[test]
    fn test_stealth() {
        let mut test = Test::new();
        test.player.page = Page::Settings;
        test.press(MENU, 800);
        for _ in 0..6 {
            test.press(MENU, 100);
        }
        assert_eq!(test.press(MENU, 800), View::StealthHint);
        assert!(!test.player.settings.stealth);
        assert_eq!(test.wait(6_000), View::Aside);
        assert!(test.player.settings.stealth && test.player.settings_changed);
        assert!(std::mem::take(&mut test.player.must_blank));

        // nothing gives it away, not even a warning
        assert_eq!(test.warn(EventType::High), View::Aside);
        test.player.unusual_tower_found(test.now);
        assert_eq!(test.press(Key::Power, 1_500), View::Aside);
        assert_eq!(test.press(MENU, 800), View::Aside);
        assert_eq!(test.wait(900_000), View::Aside);
        assert_eq!(test.player.wants_screen_on(), None);
        assert!(!test.player.wants_grab());

        // slow taps don't end it
        for _ in 0..8 {
            test.press(MENU, 100);
            assert_eq!(test.wait(1_500), View::Aside);
        }
        test.wait(10_000);
        for _ in 0..4 {
            assert_eq!(test.press(MENU, 100), View::Aside);
            test.wait(200);
        }
        // and then it shows what was missed
        assert_eq!(test.press(MENU, 100), View::Alert(EventType::High));
        assert!(!test.player.settings.stealth);
        assert_eq!(test.player.wants_screen_on(), Some(true));
    }

    #[test]
    fn test_stealth_from_the_web_page() {
        let mut test = Test::new();
        let settings = ScreenSettings {
            stealth: true,
            ..Default::default()
        };
        test.player.set_settings(settings, test.now);
        assert_eq!(test.wait(1), View::Aside);
        assert!(test.player.must_blank);
        test.player
            .set_settings(ScreenSettings::default(), test.now);
        assert_eq!(test.wait(1), View::Page(Page::Home));
        assert_eq!(test.player.wants_screen_on(), Some(true));
    }

    #[test]
    fn test_night_mode() {
        let mut test = Test::new();
        test.player.settings.stay_on = StayOn::Always;
        test.player.is_night = true;
        test.wait(40_000);
        assert_eq!(test.player.wants_screen_on(), Some(false));
        test.player.unusual_tower_found(test.now);
        test.wait(1);
        assert_eq!(test.player.wants_screen_on(), Some(false));
        // a press still works, and shows what was missed
        assert_eq!(test.press(MENU, 100), View::UnusualTower);
        assert_eq!(test.player.wants_screen_on(), Some(true));
        test.wait(40_000);
        assert_eq!(test.player.wants_screen_on(), Some(false));
        test.warn(EventType::High);
        assert_eq!(test.player.wants_screen_on(), Some(true));
        test.press(MENU, 100);
        test.wait(200_000);
        // back on in the morning
        test.player.is_night = false;
        test.wait(1);
        assert_eq!(test.player.wants_screen_on(), Some(true));
    }

    #[test]
    fn test_unusual_tower_wakes_the_screen_and_stays() {
        let mut test = Test::new();
        test.wait(40_000);
        assert_eq!(test.player.wants_screen_on(), Some(false));
        test.player.unusual_tower_found(test.now);
        assert_eq!(test.wait(20_000), View::UnusualTower);
        assert_eq!(test.player.wants_screen_on(), Some(true));
        assert!(matches!(test.press(MENU, 100), View::Page(_)));
    }

    #[test]
    fn test_holding_menu_on_today_bookmarks() {
        let mut test = Test::new();
        test.player.page = Page::Today;
        // the page doesn't change under the finger
        test.wait(9_900);
        assert_eq!(test.press(MENU, 800), View::Marked);
        assert!(std::mem::take(&mut test.player.wants_mark));
        test.wait(1_000);
        assert!(!test.player.wants_mark);
    }

    #[test]
    fn test_new_tower_waits_for_the_screen() {
        let mut test = Test::new();
        test.wait(40_000);
        test.player.new_tower = true;
        assert!(matches!(test.wait(1_000), View::Page(_)));
        assert_eq!(test.press(MENU, 100), View::NewTower);
        let page = test.player.page;
        assert_eq!(test.press(MENU, 100), View::Page(page));
    }

    #[tokio::test]
    async fn test_screen_power() {
        let dir = tempfile::tempdir().unwrap();
        let (chip, backlight) = (dir.path().join("sleep_mode"), dir.path().join("bl_gpio"));
        let read = || [&chip, &backlight].map(|path| std::fs::read_to_string(path).unwrap());
        let mut power = ScreenPower::new(dir.path());
        assert_eq!(power.update(Some(true)).await, None);
        std::fs::write(&chip, "0\n").unwrap();
        std::fs::write(&backlight, "0\n").unwrap();
        assert_eq!(power.update(None).await, Some(false));
        assert_eq!(power.update(Some(true)).await, Some(true));
        assert_eq!(read(), ["1", "1"]);
        // without its backlight, the screen isn't on
        std::fs::write(&backlight, "0\n").unwrap();
        assert_eq!(power.is_on().await, Some(false));
        assert_eq!(power.update(Some(true)).await, Some(true));
        assert_eq!(read(), ["1", "1"]);
        assert_eq!(power.update(Some(false)).await, Some(false));
        assert_eq!(read(), ["0", "0"]);
        assert!(power.works());
    }
}
