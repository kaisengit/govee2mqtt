//! Parts of a light that can be controlled individually via the LAN API.
//!
//! The documented LAN API only controls a device as a whole, but it can
//! carry the packets that the Govee app would send over bluetooth, and
//! those can address the segments of a light, or the separate light
//! sources of a lamp.
//!
//! Govee doesn't document these packets. The layouts used here are those
//! of the bluetooth integration at
//! <https://github.com/teh-hippo/ha-govee-led-ble>
use crate::lan_api::DeviceColor;

/// The number of individually controllable segments of those models
/// that we know to accept segment packets via the LAN API
pub fn segment_count(sku: &str) -> Option<u32> {
    match sku {
        "H7025" => Some(15),
        _ => None,
    }
}

fn segment_mask(segment: u32) -> [u8; 2] {
    (1u16 << segment).to_le_bytes()
}

pub fn segment_color(segment: u32, color: DeviceColor) -> Vec<u8> {
    let [lo, hi] = segment_mask(segment);
    vec![
        0x33, 0x05, 0x15, 0x01, color.r, color.g, color.b, 0, 0, 0, 0, 0, lo, hi,
    ]
}

pub fn segment_brightness(segment: u32, percent: u8) -> Vec<u8> {
    let [lo, hi] = segment_mask(segment);
    vec![0x33, 0x05, 0x15, 0x02, percent.min(100), lo, hi]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoneKind {
    /// A single source of colored light
    Color,
    /// Several positions of colored light, selected by a mask
    MaskedColor(u16),
    /// White light with an adjustable color temperature
    White { min_kelvin: u32, max_kelvin: u32 },
}

/// A light source of a lamp that has several of them
#[derive(Debug, PartialEq, Eq)]
pub struct LightZone {
    /// Identifies the zone in mqtt topics and entity ids
    pub id: &'static str,
    pub name: &'static str,
    pub icon: &'static str,
    pub kind: ZoneKind,
    /// The device switches this zone off when this one is switched on
    pub excludes: Option<&'static str>,
    source: u8,
}

const H60B0_ZONES: &[LightZone] = &[
    LightZone {
        id: "ripple",
        name: "Ripple Light",
        icon: "mdi:waves",
        kind: ZoneKind::Color,
        excludes: Some("lower"),
        source: 1,
    },
    LightZone {
        id: "side",
        name: "Side Light",
        icon: "mdi:led-strip-variant",
        kind: ZoneKind::MaskedColor(0x00ff),
        excludes: None,
        source: 2,
    },
    LightZone {
        id: "lower",
        name: "Lower Light",
        icon: "mdi:floor-lamp",
        kind: ZoneKind::White {
            min_kelvin: 2700,
            max_kelvin: 6500,
        },
        excludes: Some("ripple"),
        source: 3,
    },
];

pub fn zones(sku: &str) -> &'static [LightZone] {
    match sku {
        "H60B0" => H60B0_ZONES,
        _ => &[],
    }
}

pub fn zone(sku: &str, id: &str) -> Option<&'static LightZone> {
    zones(sku).iter().find(|zone| zone.id == id)
}

const SOURCE_CONTROL: [u8; 3] = [0x33, 0x05, 0x2c];
const SET_COLOR: u8 = 1;
const SET_BRIGHTNESS: u8 = 2;
const SET_SECONDARY: u8 = 3;

impl LightZone {
    fn control(&self, operation: u8, value: &[u8]) -> Vec<u8> {
        let mut packet = SOURCE_CONTROL.to_vec();
        packet.push(self.source);
        packet.push(operation);
        packet.extend_from_slice(value);
        if let ZoneKind::MaskedColor(mask) = self.kind {
            packet.extend_from_slice(&mask.to_le_bytes());
        }
        packet
    }

    pub fn power(&self, on: bool) -> Vec<u8> {
        vec![0x33, 0x30, self.source, on as u8]
    }

    pub fn brightness(&self, percent: u8) -> Vec<u8> {
        self.control(SET_BRIGHTNESS, &[percent.min(100)])
    }

    /// Returns None if the zone has no color control
    pub fn color(&self, color: DeviceColor) -> Option<Vec<u8>> {
        match self.kind {
            ZoneKind::Color | ZoneKind::MaskedColor(_) => {
                // The trailing zeros are the color temperature, which
                // would take precedence over the color
                Some(self.control(SET_COLOR, &[color.r, color.g, color.b, 0, 0]))
            }
            ZoneKind::White { .. } => None,
        }
    }

    /// Returns None if the zone has no color temperature control
    pub fn color_temperature(&self, kelvin: u32) -> Option<Vec<u8>> {
        match self.kind {
            ZoneKind::White {
                min_kelvin,
                max_kelvin,
            } => {
                // The device accepts multiples of 100K
                let kelvin = (kelvin.clamp(min_kelvin, max_kelvin) + 50) / 100 * 100;
                Some(self.control(SET_COLOR, &(kelvin as u16).to_be_bytes()))
            }
            ZoneKind::Color | ZoneKind::MaskedColor(_) => None,
        }
    }
}

/// The zone whose animation has an adjustable speed, if the model has one
pub fn ripple_zone(sku: &str) -> Option<&'static LightZone> {
    zones(sku).iter().find(|zone| zone.id == "ripple")
}

pub fn ripple_speed(zone: &LightZone, percent: u8) -> Vec<u8> {
    zone.control(SET_SECONDARY, &[percent.min(100)])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(packet: Vec<u8>) -> String {
        packet.iter().map(|b| format!("{b:02x}")).collect()
    }

    const COLOR: DeviceColor = DeviceColor { r: 1, g: 2, b: 3 };

    #[test]
    fn segment_packets() {
        assert_eq!(hex(segment_color(1, COLOR)), "3305150101020300000000000200");
        // Segments beyond the 8th are in the second byte of the mask
        assert_eq!(
            hex(segment_color(13, COLOR)),
            "3305150101020300000000000020"
        );
        assert_eq!(hex(segment_brightness(2, 40)), "33051502280400");
        assert_eq!(hex(segment_brightness(14, 200)), "33051502640040");
    }

    #[test]
    fn h60b0_zone_packets() {
        let ripple = zone("H60B0", "ripple").unwrap();
        let side = zone("H60B0", "side").unwrap();
        let lower = zone("H60B0", "lower").unwrap();

        assert_eq!(hex(ripple.power(true)), "33300101");
        assert_eq!(hex(side.power(true)), "33300201");
        assert_eq!(hex(lower.power(false)), "33300300");

        assert_eq!(hex(ripple.color(COLOR).unwrap()), "33052c01010102030000");
        assert_eq!(hex(side.color(COLOR).unwrap()), "33052c02010102030000ff00");
        assert_eq!(lower.color(COLOR), None);

        assert_eq!(hex(ripple.brightness(40)), "33052c010228");
        assert_eq!(hex(side.brightness(40)), "33052c020228ff00");
        assert_eq!(hex(lower.brightness(40)), "33052c030228");

        assert_eq!(
            hex(lower.color_temperature(4000).unwrap()),
            "33052c03010fa0"
        );
        // Rounded to 100K and kept within the range of the zone
        assert_eq!(
            hex(lower.color_temperature(4040).unwrap()),
            "33052c03010fa0"
        );
        assert_eq!(
            hex(lower.color_temperature(9000).unwrap()),
            "33052c03011964"
        );
        assert_eq!(ripple.color_temperature(4000), None);

        assert_eq!(hex(ripple_speed(ripple, 30)), "33052c01031e");
    }
}
