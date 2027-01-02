use std::collections::BTreeSet;

use log::{info, warn};
use thiserror::Error;

use crate::Device;

pub mod generic_at;

#[derive(Error, Debug)]
pub enum SimError {
    #[error("Reading the SIM is not supported for this device")]
    UnsupportedDevice,
    #[error("AT command error: {0}")]
    AtCommandError(String),
    #[error("IO error: {0}")]
    IoError(#[from] std::io::Error),
}

/// The cell that the modem is registered with
#[derive(Clone, Debug, PartialEq)]
pub struct ServingCell {
    /// `"MCC-MNC"`
    pub plmn: String,
    pub tac: u32,
    /// The E-UTRAN cell identity, as in SIB1
    pub cell: u32,
}

/// How well the modem hears the cell that it uses
#[derive(Clone, Debug, PartialEq)]
pub struct ServingSignal {
    pub pci: u16,
    pub earfcn: u32,
    /// dBm
    pub rsrp: f32,
}

/// Ask the modem which LTE cell it is registered with.
pub async fn serving_cell(device: &Device) -> Result<ServingCell, SimError> {
    match device {
        Device::Tplink | Device::Orbic => generic_at::get_serving_cell("/dev/smd7").await,
        _ => Err(SimError::UnsupportedDevice),
    }
}

/// Ask the modem how well it hears its LTE cell, or none if it doesn't hear any.
pub async fn serving_signal(device: &Device) -> Result<Option<ServingSignal>, SimError> {
    match device {
        Device::Tplink | Device::Orbic => generic_at::get_serving_signal("/dev/smd7").await,
        _ => Err(SimError::UnsupportedDevice),
    }
}

/// Read the subscriber's home PLMNs from the SIM, as `"MCC-MNC"`. Empty on any
/// failure, which callers must treat as "unknown".
pub async fn home_plmn(device: &Device) -> BTreeSet<String> {
    let result = match device {
        Device::Tplink | Device::Orbic => generic_at::get_home_plmn("/dev/smd7").await,
        _ => Err(SimError::UnsupportedDevice),
    };

    match result {
        Ok(plmns) => {
            info!("read home PLMNs {plmns:?} from SIM");
            plmns
        }
        Err(SimError::UnsupportedDevice) => {
            info!("reading the home PLMN from the SIM isn't supported for this device");
            BTreeSet::new()
        }
        Err(e) => {
            warn!("couldn't read the home PLMN from the SIM: {e}");
            BTreeSet::new()
        }
    }
}
