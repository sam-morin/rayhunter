//! Extracts radio measurements from diag logs that the pcap export can't
//! carry: signal strength, physical cell IDs (PCI) and full channel numbers
//! (EARFCN, which GSMTAP truncates to 14 bits).

use std::collections::BTreeMap;

use serde::Serialize;
use telcom_parser::lte_rrc::{
    BCCH_DL_SCH_MessageType, BCCH_DL_SCH_MessageType_c1, SystemInformationBlockType1,
};

use crate::analysis::information_element::{InformationElement, LteInformationElement};
use crate::diag::Message;
use crate::diag::diaglog::LogBody;
use crate::gsmtap::{GsmtapType, LteRrcSubtype, parser as gsmtap_parser};
use deku::bitvec::*;

const MAX_PCI: u16 = 503;
const MAX_EARFCN: u32 = 262_143;
/// RSRP outside of this range (in dBm) means that we misread the log.
const RSRP_RANGE: std::ops::RangeInclusive<f32> = -145.0..=-20.0;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reading {
    /// A tower identified itself (SIB1). Ties its global identity to the PCI
    /// and EARFCN which the other readings refer to.
    Cell {
        plmn: String,
        tac: u32,
        cell: u32,
        pci: u16,
        earfcn: u32,
    },
    /// Signal of the cell the modem is using
    Serving(Signal),
    /// Signal of another cell in range
    Neighbor(Signal),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Signal {
    pub pci: u16,
    pub earfcn: u32,
    /// dBm
    pub rsrp: f32,
    /// dB
    pub rsrq: f32,
    /// dBm
    pub rssi: f32,
}

impl Signal {
    fn is_plausible(&self) -> bool {
        self.pci <= MAX_PCI && self.earfcn <= MAX_EARFCN && RSRP_RANGE.contains(&self.rsrp)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Measurement {
    /// Unix time in milliseconds by the modem's clock, same as in the pcap
    pub ts_ms: i64,
    #[serde(flatten)]
    pub reading: Reading,
}

/// Returns the measurements in a diag message, if it has any.
pub fn extract(msg: Message) -> Vec<Measurement> {
    let Message::Log {
        timestamp, body, ..
    } = &msg
    else {
        return vec![];
    };
    let ts_ms = timestamp.to_datetime().timestamp_millis();
    let readings = match body {
        LogBody::LteMl1ServingCellMeasurementAndEvaluation { data } => {
            vec![Reading::Serving(Signal {
                pci: data.get_pci(),
                earfcn: data.get_earfcn(),
                rsrp: data.get_meas_rsrp(),
                rsrq: data.get_meas_rsrq(),
                rssi: data.get_meas_rssi(),
            })]
        }
        LogBody::LteMl1NeighborCellsMeasurements { data } => data
            .cells
            .iter()
            .map(|cell| {
                Reading::Neighbor(Signal {
                    pci: cell.pci,
                    earfcn: data.get_earfcn(),
                    rsrp: cell.get_meas_rsrp(),
                    rsrq: cell.get_meas_rsrq(),
                    rssi: cell.get_meas_rssi(),
                })
            })
            .collect(),
        LogBody::LteRrcOtaMessage { packet, .. } => {
            let (pci, earfcn) = (packet.get_phy_cell_id(), packet.get_earfcn());
            parse_sib1(msg, pci, earfcn).into_iter().collect()
        }
        _ => vec![],
    };
    readings
        .into_iter()
        .filter(|reading| match reading {
            Reading::Serving(signal) | Reading::Neighbor(signal) => signal.is_plausible(),
            Reading::Cell { pci, earfcn, .. } => *pci <= MAX_PCI && *earfcn <= MAX_EARFCN,
        })
        .map(|reading| Measurement { ts_ms, reading })
        .collect()
}

fn parse_sib1(msg: Message, pci: u16, earfcn: u32) -> Option<Reading> {
    let (_, gsmtap_msg) = gsmtap_parser::parse(msg).ok()??;
    // decoding is the expensive part, so skip everything that can't be a SIB1:
    // the first two bits choose the message class and then the message type
    if gsmtap_msg.header.gsmtap_type != GsmtapType::LteRrc(LteRrcSubtype::BcchDlSch)
        || gsmtap_msg.payload.first()? >> 6 != 0b01
    {
        return None;
    }
    let InformationElement::LTE(lte) = InformationElement::try_from(&gsmtap_msg).ok()? else {
        return None;
    };
    let LteInformationElement::BcchDlSch(sch_msg) = *lte else {
        return None;
    };
    let BCCH_DL_SCH_MessageType::C1(BCCH_DL_SCH_MessageType_c1::SystemInformationBlockType1(sib1)) =
        sch_msg.message
    else {
        return None;
    };
    let info = &sib1.cell_access_related_info;
    Some(Reading::Cell {
        plmn: first_plmn(&sib1)?,
        tac: info.tracking_area_code.0.as_bitslice().load_be(),
        cell: info.cell_identity.0.as_bitslice().load_be(),
        pci,
        earfcn,
    })
}

fn first_plmn(sib1: &SystemInformationBlockType1) -> Option<String> {
    let plmn = &sib1
        .cell_access_related_info
        .plmn_identity_list
        .0
        .first()?
        .plmn_identity;
    let mcc: String = plmn
        .mcc
        .as_ref()?
        .0
        .iter()
        .map(|d| d.0.to_string())
        .collect();
    let mnc: String = plmn.mnc.0.iter().map(|d| d.0.to_string()).collect();
    Some(format!("{mcc}-{mnc}"))
}

/// The modem measures several times per second. This keeps one reading per cell
/// and interval: the one with the strongest signal.
pub struct Thinner {
    interval_ms: i64,
    bucket: i64,
    held: BTreeMap<(u8, u16, u32, u32), Measurement>,
}

impl Thinner {
    pub fn new(interval_ms: i64) -> Self {
        Self {
            interval_ms: interval_ms.max(1),
            bucket: i64::MIN,
            held: BTreeMap::new(),
        }
    }

    /// Adds a measurement. When it starts a new interval, returns everything
    /// kept from the previous one, oldest first.
    pub fn push(&mut self, measurement: Measurement) -> Vec<Measurement> {
        let bucket = measurement.ts_ms.div_euclid(self.interval_ms);
        let done = if bucket != self.bucket {
            self.bucket = bucket;
            self.finish()
        } else {
            vec![]
        };
        let (key, rsrp) = match &measurement.reading {
            Reading::Cell {
                cell, pci, earfcn, ..
            } => ((0, *pci, *earfcn, *cell), None),
            Reading::Serving(s) => ((1, s.pci, s.earfcn, 0), Some(s.rsrp)),
            Reading::Neighbor(s) => ((2, s.pci, s.earfcn, 0), Some(s.rsrp)),
        };
        let keep = match self.held.get(&key).map(|held| &held.reading) {
            None => true,
            Some(Reading::Serving(held) | Reading::Neighbor(held)) => rsrp > Some(held.rsrp),
            Some(Reading::Cell { .. }) => false,
        };
        if keep {
            self.held.insert(key, measurement);
        }
        done
    }

    /// Returns everything that's still held, oldest first.
    pub fn finish(&mut self) -> Vec<Measurement> {
        let mut done: Vec<_> = std::mem::take(&mut self.held).into_values().collect();
        done.sort_by_key(|measurement| measurement.ts_ms);
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::diaglog::Timestamp;
    use crate::diag::diaglog::rrc::LteRrcOtaPacket;
    use crate::log_codes::{LOG_LTE_ML1_NEIGHBOR_MEAS, LOG_LTE_ML1_SERVING_CELL_MEAS_AND_EVAL_C};
    use crate::test_util::unhexlify;
    use deku::DekuReader;

    fn log(body: LogBody) -> Message {
        Message::Log {
            pending_msgs: 0,
            outer_length: 0,
            inner_length: 0,
            log_type: 0,
            timestamp: Timestamp {
                ts: 72659535985485082,
            },
            body,
        }
    }

    fn ml1(log_code: u32, hex: &str) -> Message {
        let (_, mut reader) = unhexlify(hex);
        log(LogBody::from_reader_with_ctx(&mut reader, (log_code as u16, 0)).unwrap())
    }

    fn rrc(pdu_num: u8, packet: Vec<u8>) -> Message {
        log(LogBody::LteRrcOtaMessage {
            ext_header_version: 20,
            packet: LteRrcOtaPacket::V8 {
                rrc_rel_maj: 14,
                rrc_rel_min: 48,
                bearer_id: 0,
                phy_cell_id: 160,
                earfcn: 66786,
                sfn_subfn: 0,
                pdu_num,
                sib_mask: 0,
                len: packet.len() as u16,
                packet,
            },
        })
    }

    // PLMN 311-480, TAC 12001, cell 20480257, band 13
    const SIB1: [u8; 15] = [
        0x40, 0x4c, 0x46, 0x90, 0x12, 0xee, 0x11, 0x38, 0x81, 0x01, 0x81, 0x8c, 0x03, 0x00, 0x00,
    ];

    #[test]
    fn test_signal() {
        // same samples as in ml1.rs
        let serving = extract(ml1(
            LOG_LTE_ML1_SERVING_CELL_MEAS_AND_EVAL_C,
            "05010000160d0000d40e00004bb444005444450039e514133149070048adfe019f310100a23f0000",
        ));
        assert_eq!(
            serving[0].reading,
            Reading::Serving(Signal {
                pci: 212,
                earfcn: 3350,
                rsrp: -111.3125,
                rsrq: -10.4375,
                rssi: -80.875,
            })
        );
        let neighbors = extract(ml1(
            LOG_LTE_ML1_NEIGHBOR_MEAS,
            "040100009C1847008348E44DDEA44C00CAB4CC32B6D8420300000000FF773301FF77330122020100",
        ));
        assert_eq!(
            neighbors[0].reading,
            Reading::Neighbor(Signal {
                pci: 131,
                earfcn: 6300,
                rsrp: -102.125,
                rsrq: -17.3125,
                rssi: -75.75,
            })
        );
    }

    #[test]
    fn test_implausible_signal_is_dropped() {
        // a sample from ml1.rs that has text where the measurement should be
        let garbage = extract(ml1(
            LOG_LTE_ML1_SERVING_CELL_MEAS_AND_EVAL_C,
            "05010000f424000a4d43434d4e434d41524b45527c307c3236327c317c34323330333233347c7c4d",
        ));
        assert_eq!(garbage, vec![]);
    }

    #[test]
    fn test_cell_identity() {
        let cells = extract(rrc(2, SIB1.to_vec()));
        assert_eq!(cells.len(), 1);
        assert_eq!(
            serde_json::to_value(&cells[0]).unwrap(),
            serde_json::json!({
                "ts_ms": cells[0].ts_ms, "type": "cell", "plmn": "311-480", "tac": 12001,
                "cell": 20480257, "pci": 160, "earfcn": 66786,
            })
        );
        // the same bytes on another channel, and broken ones, are not a SIB1
        assert_eq!(extract(rrc(5, SIB1.to_vec())), vec![]);
        assert_eq!(extract(rrc(2, SIB1[..6].to_vec())), vec![]);
        assert_eq!(extract(rrc(2, vec![])), vec![]);
    }

    #[test]
    fn test_thinner_keeps_the_strongest_per_interval() {
        let at = |ts_ms, pci, rsrp| Measurement {
            ts_ms,
            reading: Reading::Serving(Signal {
                pci,
                earfcn: 1,
                rsrp,
                rsrq: 0.0,
                rssi: 0.0,
            }),
        };
        let mut thinner = Thinner::new(1000);
        assert_eq!(thinner.push(at(1000, 1, -90.0)), vec![]);
        assert_eq!(thinner.push(at(1200, 2, -95.0)), vec![]);
        assert_eq!(thinner.push(at(1400, 1, -80.0)), vec![]);
        assert_eq!(thinner.push(at(1600, 1, -85.0)), vec![]);
        assert_eq!(
            thinner.push(at(2000, 1, -99.0)),
            vec![at(1200, 2, -95.0), at(1400, 1, -80.0)]
        );
        assert_eq!(thinner.finish(), vec![at(2000, 1, -99.0)]);
        assert_eq!(thinner.finish(), vec![]);
    }
}
