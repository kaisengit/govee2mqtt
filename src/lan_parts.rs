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
        // A vertical bar of 8, an upper ring of 4 and a lower ring of 5
        "H16B0" => Some(17),
        _ => None,
    }
}

/// What a segment is called in Home Assistant, for those models whose
/// segments belong to distinct parts of the device
pub fn segment_name(sku: &str, segment: u32) -> Option<String> {
    match (sku, segment) {
        ("H16B0", 0..=7) => Some(format!("Bar {}", segment + 1)),
        ("H16B0", 8..=11) => Some(format!("Upper Ring {}", segment - 7)),
        ("H16B0", 12..=16) => Some(format!("Lower Ring {}", segment - 11)),
        _ => None,
    }
}

fn segment_mask(segment: u32) -> u32 {
    1u32 << segment
}

/// The mask that addresses every segment of a device that has `count`
pub fn all_segments_mask(count: u32) -> u32 {
    (1u32 << count) - 1
}

/// The segments are selected by a mask of up to 24 bits, least
/// significant byte first
pub fn segments_color(mask: u32, color: DeviceColor) -> Vec<u8> {
    let [m0, m1, m2, _] = mask.to_le_bytes();
    vec![
        0x33, 0x05, 0x15, 0x01, color.r, color.g, color.b, 0, 0, 0, 0, 0, m0, m1, m2,
    ]
}

pub fn segments_brightness(mask: u32, percent: u8) -> Vec<u8> {
    let [m0, m1, m2, _] = mask.to_le_bytes();
    vec![0x33, 0x05, 0x15, 0x02, percent.min(100), m0, m1, m2]
}

pub fn segment_color(segment: u32, color: DeviceColor) -> Vec<u8> {
    segments_color(segment_mask(segment), color)
}

pub fn segment_brightness(segment: u32, percent: u8) -> Vec<u8> {
    segments_brightness(segment_mask(segment), percent)
}

/// The color that Govee's apps send along with a color temperature, for
/// every 100K from 1000K to 10000K; from `protocol_commands.py` of
/// <https://github.com/teh-hippo/ha-govee-led-ble>
const KELVIN_COLORS: [[u8; 3]; 91] = [
    [0xff, 0x33, 0x00],
    [0xff, 0x45, 0x00],
    [0xff, 0x52, 0x00],
    [0xff, 0x5d, 0x00],
    [0xff, 0x66, 0x00],
    [0xff, 0x6f, 0x00],
    [0xff, 0x76, 0x00],
    [0xff, 0x7c, 0x00],
    [0xff, 0x82, 0x00],
    [0xff, 0x87, 0x00],
    [0xff, 0x8d, 0x0b],
    [0xff, 0x92, 0x1d],
    [0xff, 0x98, 0x29],
    [0xff, 0x9d, 0x33],
    [0xff, 0xa2, 0x3c],
    [0xff, 0xa6, 0x45],
    [0xff, 0xaa, 0x4d],
    [0xff, 0xae, 0x54],
    [0xff, 0xb2, 0x5b],
    [0xff, 0xb6, 0x62],
    [0xff, 0xb9, 0x69],
    [0xff, 0xbd, 0x6f],
    [0xff, 0xc0, 0x76],
    [0xff, 0xc3, 0x7c],
    [0xff, 0xc6, 0x82],
    [0xff, 0xc9, 0x87],
    [0xff, 0xcb, 0x8d],
    [0xff, 0xce, 0x92],
    [0xff, 0xd0, 0x97],
    [0xff, 0xd3, 0x9c],
    [0xff, 0xd5, 0xa1],
    [0xff, 0xd7, 0xa6],
    [0xff, 0xd9, 0xab],
    [0xff, 0xdb, 0xaf],
    [0xff, 0xdd, 0xb4],
    [0xff, 0xdf, 0xb8],
    [0xff, 0xe1, 0xbc],
    [0xff, 0xe2, 0xc0],
    [0xff, 0xe4, 0xc4],
    [0xff, 0xe5, 0xc8],
    [0xff, 0xe7, 0xcc],
    [0xff, 0xe8, 0xd0],
    [0xff, 0xea, 0xd3],
    [0xff, 0xeb, 0xd7],
    [0xff, 0xed, 0xda],
    [0xff, 0xee, 0xde],
    [0xff, 0xef, 0xe1],
    [0xff, 0xf0, 0xe4],
    [0xff, 0xf1, 0xe7],
    [0xff, 0xf3, 0xea],
    [0xff, 0xf4, 0xed],
    [0xff, 0xf5, 0xf0],
    [0xff, 0xf6, 0xf3],
    [0xff, 0xf7, 0xf7],
    [0xff, 0xf8, 0xf8],
    [0xff, 0xf9, 0xfb],
    [0xff, 0xf9, 0xfd],
    [0xfe, 0xfa, 0xff],
    [0xfc, 0xf8, 0xff],
    [0xfa, 0xf7, 0xff],
    [0xf7, 0xf5, 0xff],
    [0xf5, 0xf4, 0xff],
    [0xf3, 0xf3, 0xff],
    [0xf1, 0xf1, 0xff],
    [0xef, 0xf0, 0xff],
    [0xee, 0xef, 0xff],
    [0xec, 0xee, 0xff],
    [0xea, 0xed, 0xff],
    [0xe9, 0xec, 0xff],
    [0xe7, 0xea, 0xff],
    [0xe5, 0xe9, 0xff],
    [0xe4, 0xe9, 0xff],
    [0xe3, 0xe8, 0xff],
    [0xe1, 0xe7, 0xff],
    [0xe0, 0xe6, 0xff],
    [0xdf, 0xe5, 0xff],
    [0xdd, 0xe4, 0xff],
    [0xdc, 0xe3, 0xff],
    [0xdb, 0xe2, 0xff],
    [0xda, 0xe2, 0xff],
    [0xd9, 0xe1, 0xff],
    [0xd8, 0xe0, 0xff],
    [0xd7, 0xdf, 0xff],
    [0xd6, 0xdf, 0xff],
    [0xd5, 0xde, 0xff],
    [0xd4, 0xdd, 0xff],
    [0xd3, 0xdd, 0xff],
    [0xd2, 0xdc, 0xff],
    [0xd1, 0xdc, 0xff],
    [0xd0, 0xdb, 0xff],
    [0xcf, 0xda, 0xff],
];

/// Whether the segments of the model take a color temperature
pub fn segments_have_color_temperature(sku: &str) -> bool {
    sku == "H16B0"
}

/// The device accepts multiples of 100K
fn kelvin_step(kelvin: u32) -> u32 {
    (kelvin.clamp(1000, 10000) + 50) / 100 * 100
}

/// The color that is closest to the white of the color temperature
pub fn kelvin_color(kelvin: u32) -> DeviceColor {
    let [r, g, b] = KELVIN_COLORS[(kelvin_step(kelvin) as usize - 1000) / 100];
    DeviceColor { r, g, b }
}

pub fn segments_color_temperature(mask: u32, kelvin: u32) -> Vec<u8> {
    let kelvin = kelvin_step(kelvin);
    let [r, g, b] = KELVIN_COLORS[(kelvin as usize - 1000) / 100];
    let [hi, lo] = (kelvin as u16).to_be_bytes();
    let [m0, m1, m2, _] = mask.to_le_bytes();
    vec![
        0x33, 0x05, 0x15, 0x01, 0xff, 0xff, 0xff, hi, lo, r, g, b, m0, m1, m2,
    ]
}

/// Whether the model has the setting that blends the colors of
/// neighbouring segments into one another
pub fn has_gradient_toggle(sku: &str) -> bool {
    sku == "H16B0"
}

pub fn gradient(on: bool) -> Vec<u8> {
    vec![0x33, 0xa3, on as u8]
}

/// The positions that can be painted individually, from the top of the
/// device to its bottom, for those models that we know to accept a
/// painting via the LAN API. On the H16B0, found by painting on the
/// device, the bar has 6 for each of its segments, counted from its
/// bottom, and below the bar the upper and then the lower ring have 2
/// for each of theirs.
pub fn paint_order(sku: &str) -> Option<Vec<u8>> {
    match sku {
        "H16B0" => Some((0..48).rev().chain(48..66).collect()),
        _ => None,
    }
}

/// The number of positions that can be painted individually
pub fn paint_positions(sku: &str) -> Option<usize> {
    paint_order(sku).map(|order| order.len())
}

/// The name of the effect that paints a device with a blend of colors
pub const VIBRANT_EFFECT: &str = "Vibrant";
/// The number of colors that the painting is blended from, as in the
/// Govee app
pub const VIBRANT_SLOTS: usize = 5;

/// One of the colors that a device is painted with; those that are
/// switched off are left out
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VibrantSlot {
    pub color: DeviceColor,
    pub on: bool,
}

/// The colors that a device is painted with until others are chosen
pub fn default_vibrant_slots() -> Vec<VibrantSlot> {
    [
        (0xff, 0x00, 0x00),
        (0xff, 0xc8, 0x00),
        (0x00, 0xff, 0x40),
        (0x00, 0x60, 0xff),
        (0xff, 0x00, 0xc8),
    ]
    .into_iter()
    .map(|(r, g, b)| VibrantSlot {
        color: DeviceColor { r, g, b },
        on: true,
    })
    .collect()
}

/// Spreads the colors evenly over `count` positions, blending from
/// each to the next
fn blend(colors: &[DeviceColor], count: usize) -> Vec<DeviceColor> {
    (0..count)
        .map(|n| {
            if colors.len() < 2 || count < 2 {
                return colors[0];
            }
            let at = n as f32 / (count - 1) as f32 * (colors.len() - 1) as f32;
            let index = (at as usize).min(colors.len() - 2);
            let fraction = at - index as f32;
            let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * fraction).round() as u8;
            let (a, b) = (colors[index], colors[index + 1]);
            DeviceColor {
                r: mix(a.r, b.r),
                g: mix(a.g, b.g),
                b: mix(a.b, b.b),
            }
        })
        .collect()
}

/// A multi-packet upload of the given kind; the same framing as that of
/// the parameters of a scene
fn upload(kind: u8, body: &[u8]) -> Vec<Vec<u8>> {
    let mut data = vec![0xa3, 0x00, 0x01, 0x00 /* line count */, kind];
    let mut num_lines = 0u8;
    let mut last_line_marker = 1;
    for b in body {
        if data.len().is_multiple_of(19) {
            num_lines += 1;
            data.push(0xa3);
            last_line_marker = data.len();
            data.push(num_lines);
        }
        data.push(*b);
    }
    data[last_line_marker] = 0xff;
    data[3] = num_lines + 1;
    data.chunks(19).map(|line| line.to_vec()).collect()
}

/// The packets that paint the device with a blend of the colors, which
/// is what the Govee app calls "Vibrant": each position is given its
/// own color, and the painting is then selected. The first color is
/// that of the first of the positions, the last that of the last.
///
/// The layout of the painting is that which
/// <https://github.com/teh-hippo/ha-govee-led-ble/blob/master/tools/ble/kaitai/speculative/h607c_paint_body.ksy>
/// assumes for the H607C.
pub fn paint_blend(colors: &[DeviceColor], positions: &[u8]) -> Vec<Vec<u8>> {
    const UPWARD: u8 = 9;
    if colors.is_empty() {
        return vec![];
    }
    const SELECT_PAINTING: u16 = 900;

    let colors = blend(colors, positions.len());
    // direction, speed, then the brightness and color of the background
    let mut body = vec![UPWARD, 0, 100, 0, 0, 0, colors.len() as u8];
    for (position, color) in positions.iter().zip(&colors) {
        body.extend_from_slice(&[1, color.r, color.g, color.b, *position]);
    }

    let [lo, hi] = SELECT_PAINTING.to_le_bytes();
    let mut packets = upload(0x03, &body);
    packets.push(vec![0x33, 0x05, 0x0a, lo, hi]);
    packets
}

/// The device has no way to switch a single segment off;
/// this is as dark as a segment gets
const MIN_SEGMENT_BRIGHTNESS: u8 = 1;

/// What we last set a segment to. The brightness is that of the segment
/// relative to the device as a whole; when the segment is off, it is the
/// brightness to restore when it is switched on again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SegmentLevel {
    pub brightness: u8,
    pub off: bool,
    pub color: Option<DeviceColor>,
    /// Set in place of the color when the segment was given a color
    /// temperature
    pub kelvin: Option<u32>,
}

impl SegmentLevel {
    /// The level of every segment after the device as a whole has been
    /// given a new color or brightness; see `reset_segments`
    pub fn reset(color: Option<DeviceColor>) -> Self {
        Self {
            brightness: 100,
            off: false,
            color,
            kelvin: None,
        }
    }

    /// Records a new color or color temperature; one replaces the other
    pub fn set_color(&mut self, color: Option<DeviceColor>, kelvin: Option<u32>) {
        if let Some(kelvin) = kelvin {
            self.kelvin = Some(kelvin_step(kelvin));
            self.color = None;
        } else if color.is_some() {
            self.color = color;
            self.kelvin = None;
        }
    }
}

/// The packets that undo any per-segment brightness, and if `color` is
/// set, give every segment that color, so that the device is uniform
pub fn reset_segments(count: u32, color: Option<DeviceColor>) -> Vec<Vec<u8>> {
    let mask = all_segments_mask(count);
    let mut packets = vec![];
    if let Some(color) = color {
        packets.push(segments_color(mask, color));
    }
    packets.push(segments_brightness(mask, 100));
    packets
}

/// Computes the packets for a Home Assistant light command for a segment.
/// `previous` is the level returned by the previous command for it, if any.
pub fn segment_command(
    segment: u32,
    previous: Option<SegmentLevel>,
    on: bool,
    color: Option<DeviceColor>,
    brightness: Option<u8>,
    kelvin: Option<u32>,
) -> (Vec<Vec<u8>>, SegmentLevel) {
    let remembered = previous.map(|level| level.brightness).unwrap_or(100);
    let mut colored = previous.unwrap_or(SegmentLevel::reset(None));
    colored.set_color(color, kelvin);
    let (color_now, kelvin_now) = (colored.color, colored.kelvin);

    if !on {
        return (
            vec![segment_brightness(segment, MIN_SEGMENT_BRIGHTNESS)],
            SegmentLevel {
                brightness: remembered,
                off: true,
                color: color_now,
                kelvin: kelvin_now,
            },
        );
    }

    let brightness = match (brightness, previous) {
        (Some(brightness), _) => Some(brightness.max(MIN_SEGMENT_BRIGHTNESS)),
        (None, Some(level)) if level.off => Some(level.brightness),
        // We don't know what the segment was set to before, eg: because
        // we have been restarted since, so set a brightness that we know
        (None, None) => Some(100),
        _ => None,
    };

    let mut packets = vec![];
    if let Some(kelvin) = kelvin {
        packets.push(segments_color_temperature(segment_mask(segment), kelvin));
    } else if let Some(color) = color {
        packets.push(segment_color(segment, color));
    }
    if let Some(brightness) = brightness {
        packets.push(segment_brightness(segment, brightness));
    }

    (
        packets,
        SegmentLevel {
            brightness: brightness.unwrap_or(remembered),
            off: false,
            color: color_now,
            kelvin: kelvin_now,
        },
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoneKind {
    /// A single source of colored light
    Color,
    /// Several positions of colored light, selected by a mask
    MaskedColor(u16),
    /// White light with an adjustable color temperature
    White { min_kelvin: u32, max_kelvin: u32 },
    /// A part of the device that is made up of the segments in this
    /// mask: it has its own power state, while its color and brightness
    /// are those of its segments
    Segments(u32),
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
    /// The device switches this zone along with this one, so it has to
    /// be put back to what it was
    pub restores: Option<&'static str>,
    source: u8,
}

const H60B0_ZONES: &[LightZone] = &[
    LightZone {
        id: "ripple",
        name: "Ripple Light",
        icon: "mdi:waves",
        kind: ZoneKind::Color,
        excludes: Some("lower"),
        restores: None,
        source: 1,
    },
    LightZone {
        id: "side",
        name: "Side Light",
        icon: "mdi:led-strip-variant",
        kind: ZoneKind::MaskedColor(0x00ff),
        excludes: None,
        restores: None,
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
        restores: None,
        source: 3,
    },
];

/// What we last asked of a zone. The device doesn't report it, so
/// anything that we haven't set ourselves is unknown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ZoneState {
    pub on: bool,
    pub color: Option<DeviceColor>,
    /// In mireds, as Home Assistant sent it
    pub color_temp: Option<u32>,
    pub brightness: Option<u8>,
}

/// Found by trying the packets of the H60B0 and of the H607C on the
/// device: part 0 is the bar and part 2 the lower ring, while part 1
/// switches both rings.
const H16B0_ZONES: &[LightZone] = &[
    LightZone {
        id: "bar",
        name: "Bar",
        icon: "mdi:led-strip",
        kind: ZoneKind::Segments(0x0000ff),
        excludes: None,
        restores: None,
        source: 0,
    },
    LightZone {
        id: "upper",
        name: "Upper Ring",
        icon: "mdi:circle-outline",
        kind: ZoneKind::Segments(0x000f00),
        excludes: None,
        restores: Some("lower"),
        source: 1,
    },
    LightZone {
        id: "lower",
        name: "Lower Ring",
        icon: "mdi:circle-outline",
        kind: ZoneKind::Segments(0x01f000),
        excludes: None,
        restores: None,
        source: 2,
    },
];

pub fn zones(sku: &str) -> &'static [LightZone] {
    match sku {
        "H60B0" => H60B0_ZONES,
        "H16B0" => H16B0_ZONES,
        _ => &[],
    }
}

pub fn zone(sku: &str, id: &str) -> Option<&'static LightZone> {
    zones(sku).iter().find(|zone| zone.id == id)
}

/// The color temperatures that a zone of colored light can show
pub const COLOR_ZONE_KELVIN_RANGE: (u32, u32) = (2700, 6500);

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
        match self.kind {
            ZoneKind::Segments(mask) => segments_brightness(mask, percent),
            _ => self.control(SET_BRIGHTNESS, &[percent.min(100)]),
        }
    }

    /// The segments that make up the zone, if that is what it is
    pub fn segments(&self) -> Option<u32> {
        match self.kind {
            ZoneKind::Segments(mask) => Some(mask),
            _ => None,
        }
    }

    /// Returns None if the zone has no color control
    pub fn color(&self, color: DeviceColor) -> Option<Vec<u8>> {
        match self.kind {
            ZoneKind::Color | ZoneKind::MaskedColor(_) => {
                // The trailing zeros are the color temperature, which
                // would take precedence over the color
                Some(self.control(SET_COLOR, &[color.r, color.g, color.b, 0, 0]))
            }
            ZoneKind::Segments(mask) => Some(segments_color(mask, color)),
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
            ZoneKind::Segments(mask) => Some(segments_color_temperature(mask, kelvin)),
            ZoneKind::Color | ZoneKind::MaskedColor(_) => {
                // Found by trying it on the H60B0: the color is ignored
                // when a color temperature follows it, and outside of
                // this range the zone goes dark
                let (min, max) = COLOR_ZONE_KELVIN_RANGE;
                let kelvin = (kelvin.clamp(min, max) + 50) / 100 * 100;
                let [hi, lo] = (kelvin as u16).to_be_bytes();
                Some(self.control(SET_COLOR, &[0xff, 0xff, 0xff, hi, lo]))
            }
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
        assert_eq!(
            hex(segment_color(1, COLOR)),
            "330515010102030000000000020000"
        );
        // Segments beyond the 8th are in the second byte of the mask
        assert_eq!(
            hex(segment_color(13, COLOR)),
            "330515010102030000000000002000"
        );
        assert_eq!(hex(segment_brightness(2, 40)), "3305150228040000");
        assert_eq!(hex(segment_brightness(14, 200)), "3305150264004000");
    }

    #[test]
    fn segment_off_is_lowest_brightness_and_on_restores() {
        let hexes = |packets: Vec<Vec<u8>>| packets.into_iter().map(hex).collect::<Vec<_>>();

        let (packets, level) = segment_command(2, None, true, None, Some(40), None);
        assert_eq!(hexes(packets), ["3305150228040000"]);

        let (packets, level) = segment_command(2, Some(level), false, None, None, None);
        assert_eq!(hexes(packets), ["3305150201040000"]);

        // Off twice must not lose the brightness to restore
        let (_, level) = segment_command(2, Some(level), false, None, None, None);

        let (packets, level) = segment_command(2, Some(level), true, Some(COLOR), None, None);
        assert_eq!(
            hexes(packets),
            ["330515010102030000000000040000", "3305150228040000"]
        );

        // Already on: a color leaves the brightness alone, and
        // switching on again has nothing to do
        let (packets, level) = segment_command(2, Some(level), true, Some(COLOR), None, None);
        assert_eq!(hexes(packets), ["330515010102030000000000040000"]);
        let (packets, level) = segment_command(2, Some(level), true, None, None, None);
        assert!(packets.is_empty());
        assert_eq!(
            level,
            SegmentLevel {
                brightness: 40,
                off: false,
                color: Some(COLOR),
                kelvin: None,
            }
        );

        // With no record of the segment, we set a brightness that we know
        let (packets, _) = segment_command(2, None, true, None, None, None);
        assert_eq!(hexes(packets), ["3305150264040000"]);
        let (packets, _) = segment_command(2, None, true, Some(COLOR), None, None);
        assert_eq!(
            hexes(packets),
            ["330515010102030000000000040000", "3305150264040000"]
        );
    }

    #[test]
    fn reset_segments_addresses_all_of_them() {
        let hexes = |packets: Vec<Vec<u8>>| packets.into_iter().map(hex).collect::<Vec<_>>();

        assert_eq!(
            hexes(reset_segments(15, Some(COLOR))),
            ["330515010102030000000000ff7f00", "3305150264ff7f00"]
        );
        assert_eq!(hexes(reset_segments(15, None)), ["3305150264ff7f00"]);
    }

    #[test]
    fn h16b0_parts() {
        assert_eq!(segment_count("H16B0"), Some(17));
        assert_eq!(all_segments_mask(17), 0x01ffff);
        // The last segment is in the third byte of the mask
        assert_eq!(hex(segment_brightness(16, 5)), "3305150205000001");
        assert_eq!(segment_name("H16B0", 0).unwrap(), "Bar 1");
        assert_eq!(segment_name("H16B0", 8).unwrap(), "Upper Ring 1");
        assert_eq!(segment_name("H16B0", 16).unwrap(), "Lower Ring 5");
        assert_eq!(segment_name("H7025", 0), None);

        let bar = zone("H16B0", "bar").unwrap();
        let upper = zone("H16B0", "upper").unwrap();
        let lower = zone("H16B0", "lower").unwrap();
        assert_eq!(hex(bar.power(false)), "33300000");
        assert_eq!(hex(upper.power(true)), "33300101");
        assert_eq!(hex(lower.power(true)), "33300201");
        assert_eq!(upper.restores, Some("lower"));

        // Color and brightness address the segments of the part, which
        // between them are all the segments of the device
        assert_eq!(hex(bar.brightness(40)), "3305150228ff0000");
        assert_eq!(
            hex(upper.color(COLOR).unwrap()),
            "330515010102030000000000000f00"
        );
        assert_eq!(
            hex(lower.color(COLOR).unwrap()),
            "33051501010203000000000000f001"
        );
        // A color temperature goes into the segment packet along with
        // the color that stands for it
        assert_eq!(
            hex(lower.color_temperature(2710).unwrap()),
            "33051501ffffff0a8cffae5400f001"
        );
        assert_eq!(
            zones("H16B0")
                .iter()
                .filter_map(|z| z.segments())
                .sum::<u32>(),
            all_segments_mask(17)
        );
    }

    #[test]
    fn segment_color_temperature_replaces_color() {
        let (packets, level) = segment_command(0, None, true, Some(COLOR), None, None);
        assert_eq!(packets.len(), 2);
        assert_eq!((level.color, level.kelvin), (Some(COLOR), None));

        let (packets, level) = segment_command(0, Some(level), true, None, None, Some(6500));
        assert_eq!(
            packets.into_iter().map(hex).collect::<Vec<_>>(),
            ["33051501ffffff1964fff9fb010000"]
        );
        assert_eq!((level.color, level.kelvin), (None, Some(6500)));

        let (_, level) = segment_command(0, Some(level), true, Some(COLOR), None, None);
        assert_eq!((level.color, level.kelvin), (Some(COLOR), None));
    }

    #[test]
    fn colors_are_blended() {
        let red = DeviceColor { r: 255, g: 0, b: 0 };
        let blue = DeviceColor { r: 0, g: 0, b: 255 };
        let blended = blend(&[red, blue], 3);
        assert_eq!(blended[0], red);
        assert_eq!(
            blended[1],
            DeviceColor {
                r: 128,
                g: 0,
                b: 128
            }
        );
        assert_eq!(blended[2], blue);
        assert_eq!(blend(&[red], 3), vec![red; 3]);
        assert_eq!(default_vibrant_slots().len(), VIBRANT_SLOTS);
        assert!(paint_blend(&[], &[0, 1]).is_empty());
        // Warm white has more red than blue, and the range is clamped
        let warm = kelvin_color(2700);
        assert!(warm.r == 255 && warm.b < warm.g && warm.g < warm.r);
        assert_eq!(kelvin_color(100), kelvin_color(1000));
    }

    /// The framing is that of a painting that the H16B0 has shown
    #[test]
    fn upload_framing() {
        let mut body = vec![9, 0, 100, 0, 0, 0, 2];
        body.extend([10, 0xff, 0, 0]);
        body.extend(0..10u8);
        body.extend([10, 0, 0, 0xff]);
        body.extend(10..20u8);
        assert_eq!(
            upload(0x03, &body).into_iter().map(hex).collect::<Vec<_>>(),
            [
                "a300010303090064000000020aff0000000102",
                "a301030405060708090a0000ff0a0b0c0d0e0f",
                "a3ff10111213",
            ]
        );
    }

    #[test]
    fn paint_blend_gives_each_position_a_color() {
        let colors = [
            DeviceColor { r: 255, g: 0, b: 0 },
            DeviceColor { r: 0, g: 0, b: 255 },
        ];
        let order = paint_order("H16B0").unwrap();
        // From the top of the bar down to its bottom, then the rings
        assert_eq!(order[..2], [47, 46]);
        assert_eq!(order[46..50], [1, 0, 48, 49]);
        assert_eq!(order[65], 65);
        let packets = paint_blend(&colors, &order);
        assert_eq!(hex(packets.last().unwrap().clone()), "33050a8403");
        // The first color is at the top of the bar
        assert_eq!(packets[0][12..17], [1, 255, 0, 0, 47]);
        // 7 bytes of header and 5 for each of the 66 positions, in lines
        // of 17 after the first, which also holds the kind
        let body: usize = 7 + 5 * 66;
        assert_eq!(packets.len() - 1, 1 + (body - 14).div_ceil(17));
        assert_eq!(
            &packets[0][..12],
            [0xa3, 0, 1, 20, 3, 9, 0, 100, 0, 0, 0, 66]
        );
        assert_eq!(gradient(true), [0x33, 0xa3, 1]);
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
        // The zones of colored light take a color temperature as well
        assert_eq!(
            hex(ripple.color_temperature(4000).unwrap()),
            "33052c0101ffffff0fa0"
        );
        assert_eq!(
            hex(side.color_temperature(2000).unwrap()),
            "33052c0201ffffff0a8cff00"
        );

        assert_eq!(hex(ripple_speed(ripple, 30)), "33052c01031e");
    }
}
