//! Settings of the screen's pages. They're separate from the main config so
//! that they can change without restarting the daemon.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use log::warn;
use serde::{Deserialize, Serialize};

use crate::display::layout::{Color, LayoutStore};
use crate::display::pages::Page;

/// How long the screen stays on after a button press
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub enum StayOn {
    #[default]
    HalfMinute,
    FiveMinutes,
    /// Always while charging, otherwise half a minute
    Charging,
    Always,
}

impl StayOn {
    /// None means forever
    pub fn timeout(self, is_plugged_in: bool) -> Option<Duration> {
        match self {
            StayOn::Always => None,
            StayOn::Charging if is_plugged_in => None,
            StayOn::HalfMinute | StayOn::Charging => Some(Duration::from_secs(30)),
            StayOn::FiveMinutes => Some(Duration::from_secs(300)),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            StayOn::HalfMinute => "30 sec",
            StayOn::FiveMinutes => "5 min",
            StayOn::Charging => "charging",
            StayOn::Always => "always",
        }
    }

    pub fn next(self) -> Self {
        match self {
            StayOn::HalfMinute => StayOn::FiveMinutes,
            StayOn::FiveMinutes => StayOn::Charging,
            StayOn::Charging => StayOn::Always,
            StayOn::Always => StayOn::HalfMinute,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub enum Theme {
    #[default]
    Ocean,
    GameBoy,
    Matrix,
    Amber,
    /// Shades between two colors of the user
    Own,
}

impl Theme {
    pub fn name(self) -> &'static str {
        match self {
            Theme::Ocean => "ocean",
            Theme::GameBoy => "game boy",
            Theme::Matrix => "matrix",
            Theme::Amber => "amber",
            Theme::Own => "my own",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Theme::Ocean => Theme::GameBoy,
            Theme::GameBoy => Theme::Matrix,
            Theme::Matrix => Theme::Amber,
            Theme::Amber => Theme::Own,
            Theme::Own => Theme::Ocean,
        }
    }
}

/// Hours in which only a serious warning turns the screen on by itself
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub enum NightMode {
    #[default]
    Off,
    From22,
    From23,
    FromMidnight,
}

impl NightMode {
    const UNTIL: u32 = 7;

    pub fn is_night(self, hour: u32) -> bool {
        match self {
            NightMode::Off => false,
            NightMode::From22 => !(Self::UNTIL..22).contains(&hour),
            NightMode::From23 => !(Self::UNTIL..23).contains(&hour),
            NightMode::FromMidnight => hour < Self::UNTIL,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            NightMode::Off => "off",
            NightMode::From22 => "22-7",
            NightMode::From23 => "23-7",
            NightMode::FromMidnight => "0-7",
        }
    }

    pub fn next(self) -> Self {
        match self {
            NightMode::Off => NightMode::From22,
            NightMode::From22 => NightMode::From23,
            NightMode::From23 => NightMode::FromMidnight,
            NightMode::FromMidnight => NightMode::Off,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct ScreenSettings {
    pub stay_on: StayOn,
    /// Change pages without a button press
    pub auto_flip: bool,
    pub theme: Theme,
    /// The colors of the user's own theme, from the background to bright text
    #[cfg_attr(feature = "apidocs", schema(value_type = String))]
    pub dark: Color,
    #[cfg_attr(feature = "apidocs", schema(value_type = String))]
    pub light: Color,
    /// Show a pop-up for towers that were never seen before
    pub new_tower_popup: bool,
    /// Tell when a tower shows up that was never seen at this place
    pub unusual_tower_alert: bool,
    pub night_mode: NightMode,
    /// Show nothing of ours, only the device's own screen
    pub stealth: bool,
}

impl Default for ScreenSettings {
    fn default() -> Self {
        ScreenSettings {
            stay_on: StayOn::default(),
            auto_flip: true,
            theme: Theme::default(),
            dark: Color(0x1a0b2e),
            light: Color(0xff9de2),
            new_tower_popup: true,
            unusual_tower_alert: true,
            night_mode: NightMode::default(),
            stealth: false,
        }
    }
}

#[derive(Clone)]
pub struct SettingsStore {
    path: PathBuf,
    settings: Arc<Mutex<ScreenSettings>>,
    pub layout: LayoutStore,
}

impl SettingsStore {
    pub fn load(path: PathBuf) -> Self {
        let settings = match std::fs::read(&path) {
            Ok(json) => serde_json::from_slice(&json).unwrap_or_else(|e| {
                warn!("using default screen settings, as {path:?} is broken: {e}");
                ScreenSettings::default()
            }),
            Err(_) => ScreenSettings::default(),
        };
        SettingsStore {
            layout: LayoutStore::load(path.with_file_name("screen-layout.json")),
            path,
            settings: Arc::new(Mutex::new(settings)),
        }
    }

    pub fn page_store(&self) -> PageStore {
        PageStore::load(self.path.with_file_name("screen-page.json"))
    }

    pub fn get(&self) -> ScreenSettings {
        *self.settings.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub async fn set(&self, settings: ScreenSettings) -> std::io::Result<()> {
        *self.settings.lock().unwrap_or_else(PoisonError::into_inner) = settings;
        write_file(&self.path, serde_json::to_vec(&settings)?).await
    }
}

/// Remembers the page to stay on. It isn't one of the settings, as the web page
/// would put back an old one whenever it saves those.
pub struct PageStore {
    path: PathBuf,
    saved: Option<Page>,
    /// The page that's showing, and since when
    showing: Option<(Page, Instant)>,
}

impl PageStore {
    /// Flipping through pages shouldn't write each one
    const SAVE_AFTER: Duration = Duration::from_secs(5);

    pub fn load(path: PathBuf) -> Self {
        let saved = std::fs::read(&path)
            .ok()
            .and_then(|json| serde_json::from_slice(&json).ok());
        PageStore {
            path,
            saved,
            showing: None,
        }
    }

    pub fn get(&self) -> Option<Page> {
        self.saved
    }

    pub async fn showing(&mut self, page: Page, now: Instant) {
        let since = match self.showing {
            Some((showing, since)) if showing == page => since,
            _ => now,
        };
        self.showing = Some((page, since));
        if now.duration_since(since) >= Self::SAVE_AFTER {
            self.save(page).await;
        }
    }

    pub async fn save(&mut self, page: Page) {
        if self.saved == Some(page) {
            return;
        }
        // also after an error, to not try again all the time
        self.saved = Some(page);
        let result = match serde_json::to_vec(&page) {
            Ok(json) => write_file(&self.path, json).await,
            Err(e) => Err(e.into()),
        };
        if let Err(e) = result {
            warn!("couldn't remember the page: {e}");
        }
    }
}

/// Replaces a file in one step, so that losing power can't leave half of it.
pub async fn write_file(path: &std::path::Path, content: Vec<u8>) -> std::io::Result<()> {
    let new = path.with_extension("new");
    tokio::fs::write(&new, content).await?;
    tokio::fs::File::open(&new).await?.sync_all().await?;
    tokio::fs::rename(&new, path).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_settings_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("screen.json");
        let store = SettingsStore::load(path.clone());
        assert_eq!(store.get(), ScreenSettings::default());
        let settings = ScreenSettings {
            stay_on: StayOn::Always,
            theme: Theme::GameBoy,
            ..Default::default()
        };
        store.set(settings).await.unwrap();
        assert_eq!(SettingsStore::load(path.clone()).get(), settings);

        std::fs::write(&path, r#"{"stay_on": "charging"}"#).unwrap();
        let loaded = SettingsStore::load(path.clone()).get();
        assert_eq!((loaded.stay_on, loaded.auto_flip), (StayOn::Charging, true));
        std::fs::write(&path, "nonsense").unwrap();
        assert_eq!(SettingsStore::load(path).get(), ScreenSettings::default());
    }

    #[tokio::test]
    async fn test_page_is_remembered_once_settled() {
        let dir = tempfile::tempdir().unwrap();
        let settings = SettingsStore::load(dir.path().join("screen.json"));
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut store = settings.page_store();
        assert_eq!(store.get(), None);
        store.showing(Page::Tower, at(0)).await;
        store.showing(Page::Radar, at(4)).await;
        store.showing(Page::Radar, at(8)).await;
        assert_eq!(settings.page_store().get(), None);
        store.showing(Page::Radar, at(9)).await;
        assert_eq!(settings.page_store().get(), Some(Page::Radar));
        // right away, as when shutting down
        store.save(Page::Hunt).await;
        assert_eq!(settings.page_store().get(), Some(Page::Hunt));
    }

    #[test]
    fn test_night() {
        assert!(!NightMode::Off.is_night(3));
        assert!(NightMode::From23.is_night(23));
        assert!(NightMode::From23.is_night(6));
        assert!(!NightMode::From23.is_night(7));
        assert!(!NightMode::From23.is_night(22));
        assert!(!NightMode::FromMidnight.is_night(23));
    }

    #[test]
    fn test_timeout() {
        assert_eq!(StayOn::Always.timeout(false), None);
        assert_eq!(StayOn::Charging.timeout(true), None);
        assert!(StayOn::Charging.timeout(false).is_some());
        assert!(StayOn::HalfMinute.timeout(true).is_some());
    }
}
