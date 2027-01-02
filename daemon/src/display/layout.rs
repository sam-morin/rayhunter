//! Which pages the screen shows, in which order, and the user's own pages

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use log::warn;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::display::DisplayState;
use crate::display::live::Surroundings;
use crate::display::pages::Page;
use crate::display::settings::write_file;

const MAX_OWN_PAGES: usize = 12;
const MAX_BLOCKS: usize = 30;
const MAX_TEXT: usize = 200;
const MAX_NAME: usize = 16;
/// How long each page shows if nobody presses anything
pub const DEFAULT_SECONDS: u16 = 10;

/// Written as "#rrggbb"
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color(pub u32);

impl Serialize for Color {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&format!("#{:06x}", self.0 & 0xffffff))
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.strip_prefix('#')
            .filter(|hex| hex.len() == 6 && hex.bytes().all(|c| c.is_ascii_hexdigit()))
            .and_then(|hex| u32::from_str_radix(hex, 16).ok())
            .map(Color)
            .ok_or_else(|| serde::de::Error::custom("a color must look like #12ab9f"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub enum TextSize {
    Tiny,
    Small,
    Bold,
    Large,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub enum Align {
    Left,
    Center,
    Right,
}

/// What fills a bar
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub enum Gauge {
    Battery,
    Signal,
    Score,
    Storage,
}

/// Something on a page. Positions are in pixels, from the top left.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub enum Block {
    /// Names in braces, such as `{time}`, become their value. `x` is the side or
    /// the middle, depending on `align`.
    Text {
        x: i32,
        y: i32,
        text: String,
        size: TextSize,
        align: Align,
        #[cfg_attr(feature = "apidocs", schema(value_type = String))]
        color: Color,
    },
    /// How full something is
    Bar {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        value: Gauge,
        #[cfg_attr(feature = "apidocs", schema(value_type = String))]
        color: Color,
    },
    /// The signal of the last five minutes
    Graph {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        #[cfg_attr(feature = "apidocs", schema(value_type = String))]
        color: Color,
    },
    /// The signal as four bars, like on a phone
    Reception {
        x: i32,
        y: i32,
        #[cfg_attr(feature = "apidocs", schema(value_type = String))]
        color: Color,
    },
    Shape {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        is_filled: bool,
        #[cfg_attr(feature = "apidocs", schema(value_type = String))]
        color: Color,
    },
    /// It swims, sleeps while nothing is recorded, and panics with a warning.
    Orca { x: i32, y: i32 },
    /// `text` is like that of the kind `text`.
    Qr {
        x: i32,
        y: i32,
        width: i32,
        text: String,
    },
    Picture {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        /// How many pixels are in each row of `pixels`
        columns: u32,
        /// Row by row, each as 4 hex digits in RGB565, or `----` if it's
        /// transparent
        pixels: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct OwnPage {
    pub id: u8,
    pub name: String,
    #[cfg_attr(feature = "apidocs", schema(value_type = String))]
    pub background: Color,
    /// Whether the name and the battery are at the top, like on other pages
    pub has_header: bool,
    /// Of the line below the header
    #[cfg_attr(feature = "apidocs", schema(value_type = String))]
    pub accent: Color,
    /// Whether the dots at the bottom show which page it is
    pub has_dots: bool,
    /// Later ones cover earlier ones
    pub blocks: Vec<Block>,
}

impl OwnPage {
    pub fn is_animated(&self) -> bool {
        self.blocks.iter().any(|b| matches!(b, Block::Orca { .. }))
    }

    fn clean(&mut self) {
        self.name = self.name.trim().chars().take(MAX_NAME).collect();
        if self.name.is_empty() {
            self.name = format!("Page {}", self.id);
        }
        self.blocks.truncate(MAX_BLOCKS);
        for block in &mut self.blocks {
            block.clean();
        }
    }
}

impl Block {
    /// Drawing huge things would take forever.
    fn clean(&mut self) {
        let place = |x: &mut i32, y: &mut i32| {
            *x = (*x).clamp(-128, 256);
            *y = (*y).clamp(-128, 256);
        };
        let size = |length: &mut i32| *length = (*length).clamp(1, 128);
        let shorten = |text: &mut String| {
            if let Some((end, _)) = text.char_indices().nth(MAX_TEXT) {
                text.truncate(end);
            }
        };
        match self {
            Block::Text { x, y, text, .. } => {
                place(x, y);
                shorten(text);
            }
            Block::Reception { x, y, .. } | Block::Orca { x, y } => place(x, y),
            Block::Qr { x, y, width, text } => {
                place(x, y);
                size(width);
                shorten(text);
            }
            Block::Bar {
                x,
                y,
                width,
                height,
                ..
            }
            | Block::Graph {
                x,
                y,
                width,
                height,
                ..
            }
            | Block::Shape {
                x,
                y,
                width,
                height,
                ..
            } => {
                place(x, y);
                size(width);
                size(height);
            }
            Block::Picture {
                x,
                y,
                width,
                height,
                columns,
                pixels,
            } => {
                place(x, y);
                size(width);
                size(height);
                *columns = (*columns).clamp(1, 128);
                if pixels.len() > 128 * 128 * 4 || !pixels.is_ascii() {
                    pixels.clear();
                }
            }
        }
    }
}

/// A page in the order of the screen
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct Slot {
    pub page: Page,
    pub is_shown: bool,
    /// Whether it also shows up without a button press
    pub flips: bool,
    /// How long it then stays
    pub seconds: u16,
}

impl Slot {
    fn new(page: Page) -> Self {
        Slot {
            page,
            is_shown: true,
            flips: page.flips_by_default(),
            seconds: DEFAULT_SECONDS,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct ScreenLayout {
    pub pages: Vec<Slot>,
    pub own: Vec<OwnPage>,
}

impl Default for ScreenLayout {
    fn default() -> Self {
        ScreenLayout {
            pages: Page::ALL.into_iter().map(Slot::new).collect(),
            own: vec![],
        }
    }
}

impl ScreenLayout {
    pub fn own_page(&self, id: u8) -> Option<&OwnPage> {
        self.own.iter().find(|page| page.id == id)
    }

    /// Makes sure that each page is there once, and that the settings show.
    pub fn clean(mut self) -> Self {
        let mut ids = vec![];
        self.own.retain(|page| {
            let is_new = !ids.contains(&page.id);
            ids.push(page.id);
            is_new
        });
        self.own.truncate(MAX_OWN_PAGES);
        self.own.iter_mut().for_each(OwnPage::clean);

        let own = self.own.iter().map(|page| Page::Own(page.id));
        let all: Vec<Page> = Page::ALL.into_iter().chain(own).collect();
        let mut pages: Vec<Slot> = vec![];
        for slot in self.pages {
            if all.contains(&slot.page) && !pages.iter().any(|s| s.page == slot.page) {
                pages.push(slot);
            }
        }
        // such as those that came with an update
        for page in all {
            if !pages.iter().any(|slot| slot.page == page) {
                pages.push(Slot::new(page));
            }
        }
        for slot in &mut pages {
            slot.seconds = slot.seconds.clamp(3, 600);
            slot.is_shown |= slot.page == Page::Settings;
        }
        self.pages = pages;
        self
    }

    /// `needed` always shows.
    pub fn shown(&self, needed: Option<Page>) -> Vec<Page> {
        self.pages
            .iter()
            .filter(|slot| slot.is_shown || needed == Some(slot.page))
            .map(|slot| slot.page)
            .collect()
    }

    fn after(&self, page: Page, fits: impl Fn(&Slot) -> bool) -> Option<Page> {
        let at = self.pages.iter().position(|slot| slot.page == page);
        let first = at.map_or(0, |at| at + 1);
        let (before, after) = self.pages.split_at(first);
        let mut all = after.iter().chain(before);
        all.find(|slot| fits(slot)).map(|slot| slot.page)
    }

    /// The page after this one, which may itself be hidden
    pub fn next(&self, page: Page, needed: Option<Page>) -> Page {
        self.after(page, |slot| slot.is_shown || needed == Some(slot.page))
            .unwrap_or(Page::Settings)
    }

    /// The next one that shows up without being asked to
    pub fn next_automatic(&self, page: Page) -> Page {
        self.after(page, |slot| slot.is_shown && slot.flips)
            .unwrap_or(page)
    }

    pub fn first(&self) -> Page {
        let slot = self.pages.iter().find(|slot| slot.is_shown);
        slot.map_or(Page::Settings, |slot| slot.page)
    }

    /// How long a page stays if nobody presses anything
    pub fn time_for(&self, page: Page) -> Duration {
        let slot = self.pages.iter().find(|slot| slot.page == page);
        Duration::from_secs(slot.map_or(DEFAULT_SECONDS, |slot| slot.seconds).into())
    }
}

struct Shared {
    layout: Arc<ScreenLayout>,
    /// The page to show now, whether or not it's hidden
    wanted: Option<Page>,
    /// What the screen last showed, for previews
    latest: Option<(DisplayState, Surroundings)>,
}

#[derive(Clone)]
pub struct LayoutStore {
    path: PathBuf,
    shared: Arc<Mutex<Shared>>,
}

impl LayoutStore {
    pub fn load(path: PathBuf) -> Self {
        let layout = match std::fs::read(&path) {
            Ok(json) => serde_json::from_slice(&json).unwrap_or_else(|e| {
                warn!("using the default pages, as {path:?} is broken: {e}");
                ScreenLayout::default()
            }),
            Err(_) => ScreenLayout::default(),
        };
        let shared = Shared {
            layout: Arc::new(layout.clean()),
            wanted: None,
            latest: None,
        };
        LayoutStore {
            path,
            shared: Arc::new(Mutex::new(shared)),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn get(&self) -> Arc<ScreenLayout> {
        self.lock().layout.clone()
    }

    /// Returns what's really used.
    pub async fn set(&self, layout: ScreenLayout) -> std::io::Result<Arc<ScreenLayout>> {
        let layout = Arc::new(layout.clean());
        write_file(&self.path, serde_json::to_vec(&*layout)?).await?;
        self.lock().layout = layout.clone();
        Ok(layout)
    }

    pub fn show(&self, page: Page) {
        self.lock().wanted = Some(page);
    }

    pub fn take_wanted(&self) -> Option<Page> {
        self.lock().wanted.take()
    }

    pub fn showing(&self, state: DisplayState, around: Surroundings) {
        self.lock().latest = Some((state, around));
    }

    pub fn latest(&self) -> Option<(DisplayState, Surroundings)> {
        self.lock().latest.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own(id: u8) -> OwnPage {
        OwnPage {
            id,
            name: "Mine".to_string(),
            background: Color(0),
            has_header: true,
            accent: Color(0x4aa8ff),
            has_dots: true,
            blocks: vec![],
        }
    }

    #[test]
    fn test_default_order() {
        let layout = ScreenLayout::default();
        assert_eq!(layout.clone().clean(), layout);
        let mut page = Page::Home;
        for _ in Page::ALL {
            page = layout.next(page, None);
        }
        assert_eq!(page, Page::Home);
        assert_eq!(layout.next_automatic(Page::Warnings), Page::Home);
        assert_eq!(layout.next_automatic(Page::Radar), Page::Collection);
    }

    #[test]
    fn test_hidden_pages() {
        let mut layout = ScreenLayout {
            own: vec![own(3)],
            ..Default::default()
        };
        layout.pages.insert(0, Slot::new(Page::Own(3)));
        for slot in &mut layout.pages {
            slot.is_shown = matches!(slot.page, Page::Own(3) | Page::Today);
        }
        let layout = layout.clean();
        assert_eq!(layout.first(), Page::Own(3));
        let shown = [Page::Own(3), Page::Today, Page::Settings];
        assert_eq!(layout.shown(None), shown);
        // from one that was just hidden
        assert_eq!(layout.next(Page::Home, None), Page::Today);
        assert_eq!(layout.next(Page::Today, None), Page::Settings);
        assert_eq!(layout.next(Page::Today, Some(Page::Guest)), Page::Guest);
        assert_eq!(layout.next_automatic(Page::Today), Page::Own(3));
    }

    #[test]
    fn test_nothing_flips() {
        let mut layout = ScreenLayout::default();
        layout.pages.iter_mut().for_each(|slot| slot.flips = false);
        assert_eq!(layout.next_automatic(Page::Radar), Page::Radar);
    }

    #[test]
    fn test_clean() {
        let mut page = own(1);
        page.name = " ".to_string();
        page.blocks = vec![
            Block::Shape {
                x: i32::MIN,
                y: 5,
                width: i32::MAX,
                height: -1,
                is_filled: true,
                color: Color(1),
            },
            Block::Text {
                x: 0,
                y: 0,
                text: "\u{e9}".repeat(500),
                size: TextSize::Small,
                align: Align::Left,
                color: Color(1),
            },
        ];
        let layout = ScreenLayout {
            // one twice, one that's gone, and the rest missing
            pages: [Page::Today, Page::Today, Page::Own(9)]
                .map(Slot::new)
                .to_vec(),
            own: vec![page, own(1)],
        }
        .clean();
        assert_eq!(layout.own.len(), 1);
        assert_eq!(layout.own[0].name, "Page 1");
        assert!(matches!(
            layout.own[0].blocks[0],
            Block::Shape {
                x: -128,
                width: 128,
                height: 1,
                ..
            }
        ));
        assert_eq!(layout.pages.len(), Page::ALL.len() + 1);
        assert_eq!(layout.pages[0].page, Page::Today);
        assert_eq!(layout.clone().clean(), layout);
    }

    #[tokio::test]
    async fn test_layout_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layout.json");
        let store = LayoutStore::load(path.clone());
        let mut layout = ScreenLayout {
            own: vec![own(2)],
            ..Default::default()
        };
        layout.pages[1].is_shown = false;
        let saved = store.set(layout).await.unwrap();
        assert!(!saved.pages[1].is_shown && saved.own.len() == 1);
        assert_eq!(LayoutStore::load(path.clone()).get(), saved);
        std::fs::write(&path, "nonsense").unwrap();
        assert_eq!(*LayoutStore::load(path).get(), ScreenLayout::default());
    }

    #[test]
    fn test_json() {
        let json = r##"{"kind":"orca","x":1,"y":2}"##;
        let block: Block = serde_json::from_str(json).unwrap();
        assert_eq!(block, Block::Orca { x: 1, y: 2 });
        let page = serde_json::to_string(&Page::Own(4)).unwrap();
        assert_eq!(page, r#"{"own":4}"#);
        assert_eq!(serde_json::to_string(&Color(0xab)).unwrap(), "\"#0000ab\"");
        for wrong in ["\"red\"", "\"#12345\"", "\"#+12345\""] {
            assert!(serde_json::from_str::<Color>(wrong).is_err());
        }
    }
}
