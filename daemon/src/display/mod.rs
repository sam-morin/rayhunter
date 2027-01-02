use rayhunter::analysis::analyzer::EventType;
use serde::{Deserialize, Serialize};

pub mod ask_signal;
mod buttons;
pub mod collection;
pub mod coverage;
pub mod encounters;
mod generic_framebuffer;
pub mod identify;
pub mod journal;
pub mod layout;
pub mod layout_api;
pub mod live;
mod pages;
pub mod places;
pub mod player;
pub mod score;
pub mod settings;
pub mod splash;
mod stock_screen;
mod text;
pub mod traffic;
pub mod trail;
pub mod web;

pub mod headless;
pub mod orbic;
pub mod tmobile;
pub mod tplink;
pub mod tplink_framebuffer;
pub mod tplink_onebit;
pub mod uz801;
pub mod wingtech;

/// A list of available display states
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub enum DisplayState {
    /// We're recording but no warning has been found yet.
    Recording,
    /// We're not recording.
    Paused,
    /// A non-informational event has been detected.
    ///
    /// Note that EventType::Informational is never sent through this. If it is, it's the same as
    /// Recording
    WarningDetected { event_type: EventType },
}
