//! Decoding and manipulation of Govee scene parameters.
//!
//! The `scenceParam` blob that Govee publishes via their light-effect-libraries
//! endpoint is a sequence of layers; each layer encodes the colors and
//! movement/animation parameters for a scene.  This module implements
//! enough of the format to locate and patch the speed fields.
//!
//! The format is:
//! ```text
//! [num_layers: u8]
//! for each layer:
//!   [len: u8]
//!   [applied_area: u8]
//!   [select_type: u8]
//!   [select_param_1: u8]
//!   [select_param_2: u8]
//!   [layer_flags: u8]
//!   [num_brightness_blocks: u8]
//!   for each brightness block:
//!     [scope_start, scope_end, order, change_speed,
//!      brightest_retention, darkest_retention: 6 * u8]
//!   [direction_distribution: u8]
//!   [colour_speed: u8]
//!   [colour_retention: u8]
//!   [num_palette: u8]
//!   for each palette entry:
//!     [r, g, b: 3 * u8]
//!   [selected_area_movement: packed, interval, speed = 3 * u8]
//!   [overall_movement: packed, interval, speed = 3 * u8]
//!   [priority: u8]
//! [padding: 0x00 ...]
//! ```
//! For reference, see:
//! <https://github.com/AlgoClaw/Govee/blob/main/decoded/v1.2/explanation_v1.2.md>
//! <https://github.com/teh-hippo/ha-govee-led-ble/blob/master/tools/ble/kaitai/govee_shared.ksy>
use anyhow::Context;
use serde_json::Value as JsonValue;

/// The speed control information that Govee publishes for a scene in
/// the `speedInfo` field of their light-effect-libraries endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneSpeedConfig {
    pub pages: Vec<SceneSpeedPage>,
    /// Set instead of `pages` for scenes whose layers each have a
    /// single speed
    pub layer_speeds: Option<LayerSpeeds>,
}

/// The speed control of a scene in the format used by the H6022.
/// Each layer has one speed, and the catalog lists the role of each
/// layer in layer order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerSpeeds {
    /// The slowest and fastest speed that the control offers
    pub range: (u8, u8),
    pub roles: Vec<LayerSpeedRole>,
}

/// The catalog tags each layer with a number whose meaning isn't
/// documented. These roles are inferred from its data: the speed of a
/// layer tagged 1 is always within the range of the control, that of a
/// layer tagged 2 often isn't, and layers tagged 0 are mostly static.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerSpeedRole {
    /// The layer keeps its speed
    Fixed,
    /// The control sets the speed of the layer
    Primary,
    /// The layer keeps its speed relative to that of the primary layer
    Relative,
}

/// Speed control info for a single layer of a scene.  The `page`
/// field is the layer index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneSpeedPage {
    pub page: usize,
    /// The index of the default speed option for this page
    pub default_index: usize,
    /// The values for the `selected_area_movement.speed` field
    pub move_in: Vec<u8>,
    /// The values for the `overall_movement.speed` field
    pub move_all: Vec<u8>,
    /// The values for the `colour_speed` field
    pub colour_speed: Vec<u8>,
    /// The values for the `brightness_blocks[*].change_speed` fields
    pub brightness: Vec<SceneBrightnessSpeed>,
    /// The values for the `movement_speed` field of the ripple record
    /// with this index. Only combined scenes have ripple records.
    pub ripple_movement: Vec<u8>,
    /// The values for the `colour_speed` field of that ripple record
    pub ripple_colour: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneBrightnessSpeed {
    /// The index of the brightness block within the layer
    pub block: usize,
    /// The values for the `change_speed` field
    pub values: Vec<u8>,
}

impl SceneSpeedConfig {
    /// The number of discrete speed settings that are available.
    /// This is the maximum number of options across all pages;
    /// pages with fewer options are clamped when applying a speed.
    pub fn option_count(&self) -> usize {
        self.pages
            .iter()
            .flat_map(|p| {
                [
                    &p.move_in,
                    &p.move_all,
                    &p.colour_speed,
                    &p.ripple_movement,
                    &p.ripple_colour,
                ]
                .into_iter()
                .chain(p.brightness.iter().map(|b| &b.values))
                .map(|v| v.len())
            })
            .max()
            .unwrap_or(0)
    }

    /// Returns true if this scene has a usable speed control
    pub fn has_speed_control(&self) -> bool {
        self.option_count() >= 2 || self.layer_speeds.is_some()
    }

    /// Restricts the config to the speed fields that exist in the scene.
    /// The catalog lists ripple speeds for scenes of models that have no
    /// ripple engine; those can't be applied.
    /// Returns `None` if no usable speed control remains.
    pub fn for_scene(mut self, scence_param: &str) -> Option<Self> {
        let data = data_encoding::BASE64.decode(scence_param.as_bytes()).ok()?;
        if let Some(speeds) = &self.layer_speeds {
            let layers = single_speed_offsets(&data).ok()?;
            if layers.len() != speeds.roles.len() {
                return None;
            }
        }
        if !is_combined_scene(&data) {
            for page in &mut self.pages {
                page.ripple_movement.clear();
                page.ripple_colour.clear();
            }
        }
        self.has_speed_control().then_some(self)
    }

    /// The default speed index for the scene; derived from the
    /// first page that reports a default.
    #[cfg(test)]
    pub fn default_index(&self) -> usize {
        self.pages.first().map(|p| p.default_index).unwrap_or(0)
    }
}

fn parse_byte_array(value: Option<&JsonValue>) -> Vec<u8> {
    value
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_u64())
                .map(|n| n as u8)
                .collect()
        })
        .unwrap_or_default()
}

/// Parse the `speedInfo` field from Govee's light-effect-libraries
/// endpoint into a typed speed config.  Returns `None` if the scene
/// doesn't support speed control, or if the metadata is malformed.
pub fn scene_speed_config(speed_info: &JsonValue) -> Option<SceneSpeedConfig> {
    if !speed_info.get("supSpeed")?.as_bool()? {
        return None;
    }

    // The config is JSON that has itself been serialized as a string
    let config_text = speed_info.get("config")?.as_str()?;
    let pages_json: JsonValue = serde_json::from_str(config_text).ok()?;
    if pages_json.is_object() {
        return Some(SceneSpeedConfig {
            pages: vec![],
            layer_speeds: Some(parse_layer_speeds(&pages_json)?),
        });
    }
    let pages = pages_json.as_array()?;

    let mut result = vec![];
    for page_json in pages {
        let page = page_json.get("page")?.as_u64()? as usize;
        let default_index = page_json
            .get("defaultIndex")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;

        let brightness = page_json
            .get("bright")
            .and_then(|v| v.as_array())
            .map(|blocks| {
                blocks
                    .iter()
                    .filter_map(|block| {
                        let index = match block.get("brightPage") {
                            Some(JsonValue::Number(n)) => n.as_u64()? as usize,
                            Some(JsonValue::String(s)) => s.parse::<usize>().ok()?,
                            _ => return None,
                        };
                        Some(SceneBrightnessSpeed {
                            block: index,
                            values: parse_byte_array(block.get("brightValue")),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        result.push(SceneSpeedPage {
            page,
            default_index,
            move_in: parse_byte_array(page_json.get("moveIn")),
            move_all: parse_byte_array(page_json.get("moveAll")),
            colour_speed: parse_byte_array(page_json.get("color")),
            brightness,
            ripple_movement: parse_byte_array(page_json.get("shuiBoWenLiudongSpeed")),
            ripple_colour: parse_byte_array(page_json.get("shuiBoWenColorSpeed")),
        });
    }

    let config = SceneSpeedConfig {
        pages: result,
        layer_speeds: None,
    };

    if !config.has_speed_control() {
        return None;
    }

    Some(config)
}

/// Parses a config of the form
/// `{"speed":{"speeds":[[60,0],[55,2],[75,1]],"range":[2,90]},"speedType":2}`.
/// `speeds` holds the speed and the role of each layer, in layer order.
fn parse_layer_speeds(config: &JsonValue) -> Option<LayerSpeeds> {
    let speed = config.get("speed")?;

    let range = parse_byte_array(speed.get("range"));
    let &[min, max] = range.as_slice() else {
        return None;
    };
    if min >= max {
        return None;
    }

    let mut roles = vec![];
    for entry in speed.get("speeds")?.as_array()? {
        roles.push(match entry.get(1)?.as_u64()? {
            0 => LayerSpeedRole::Fixed,
            1 => LayerSpeedRole::Primary,
            2 => LayerSpeedRole::Relative,
            _ => return None,
        });
    }
    if !roles.contains(&LayerSpeedRole::Primary) {
        return None;
    }

    Some(LayerSpeeds {
        range: (min, max),
        roles,
    })
}

/// Locates the speed of each layer of a scene in the format used by the
/// H6022:
/// ```text
/// [0x41]
/// [background: r, g, b] [brightness: u8] [show_type: u8] [num_layers: u8]
/// for each layer:
///   [len: u16 LE]
///   [kind: u8]
///   [len of the colour groups, including their count: u16 LE]
///   [num_groups: u8]
///   for each colour group:
///     [num_pixels: u8] [r, g, b] [pixel index: u8 * num_pixels]
///   [speed: u8]
///   [brightness, action, priority, duration and padding: 10 * u8]
/// ```
/// Govee doesn't document this format. The layout was derived from the
/// scenes in their catalog, all of which it fits; the speed listed for a
/// layer in the catalog's `speedInfo` is the value of its speed byte.
fn single_speed_offsets(data: &[u8]) -> anyhow::Result<Vec<usize>> {
    let [0x41, _, _, _, _, _, num_layers, ..] = data else {
        anyhow::bail!("not a scene with one speed per layer");
    };

    let mut off = 7usize;
    let mut speeds = vec![];
    for i in 0..*num_layers as usize {
        let u16_at = |at: usize| {
            data.get(at..at + 2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]) as usize)
                .with_context(|| format!("layer {i} is truncated"))
        };

        let body_start = off + 2;
        let body_end = body_start + u16_at(off)?;
        let speed = body_start + 3 + u16_at(body_start + 1)?;

        // Walk the colour groups to verify that they end where
        // their overall length says that they do
        let mut group = body_start + 4;
        for _ in 0..*data
            .get(body_start + 3)
            .with_context(|| format!("layer {i} is truncated"))?
        {
            group += 4 + *data
                .get(group)
                .with_context(|| format!("layer {i} is truncated"))?
                as usize;
        }
        if group != speed || speed >= body_end || body_end > data.len() {
            anyhow::bail!("layer {i} is malformed");
        }

        speeds.push(speed);
        off = body_end;
    }

    if off != data.len() {
        anyhow::bail!("scene param has unexpected trailing data");
    }

    Ok(speeds)
}

/// Map a speed percentage onto the range of a speed control: 50% is
/// `default`, 0% and 100% are the ends of the range.
fn speed_in_range(default: u8, (min, max): (u8, u8), percent: u8) -> u8 {
    let default = default.clamp(min, max) as i32;
    let percent = percent.min(100) as i32;
    let (from, to, step) = if percent <= 50 {
        (min as i32, default, percent)
    } else {
        (default, max as i32, percent - 50)
    };
    (from + ((to - from) * step * 2 + 50).div_euclid(100)) as u8
}

/// Rewrites the speed of each layer according to its role, returning the
/// updated base64 encoded parameter. Every other byte is preserved.
fn apply_layer_speeds(
    scence_param: &str,
    speeds: &LayerSpeeds,
    percent: u8,
) -> anyhow::Result<String> {
    let mut data = data_encoding::BASE64
        .decode(scence_param.as_bytes())
        .context("scence_param is not valid base64")?;

    let offsets = single_speed_offsets(&data).context("unable to parse scence_param")?;
    if offsets.len() != speeds.roles.len() {
        anyhow::bail!(
            "speed config lists {} layers, but the scene has {}",
            speeds.roles.len(),
            offsets.len()
        );
    }

    let primary = offsets
        .iter()
        .zip(&speeds.roles)
        .find(|(_, role)| **role == LayerSpeedRole::Primary)
        .map(|(offset, _)| data[*offset])
        .context("speed config has no primary layer")?;
    let target = speed_in_range(primary, speeds.range, percent);

    for (&offset, role) in offsets.iter().zip(&speeds.roles) {
        let current = data[offset];
        data[offset] = match role {
            LayerSpeedRole::Fixed => current,
            LayerSpeedRole::Primary => speed_in_range(current, speeds.range, percent),
            LayerSpeedRole::Relative if primary == 0 || current == 0 => current,
            LayerSpeedRole::Relative => {
                let scaled = (current as u32 * target as u32 + primary as u32 / 2) / primary as u32;
                scaled.clamp(1, 100) as u8
            }
        };
    }

    Ok(data_encoding::BASE64.encode(&data))
}

/// The absolute byte offsets of the speed fields within a layer body
#[derive(Debug, PartialEq, Eq)]
struct LayerSpeedOffsets {
    colour_speed: usize,
    selected_movement_speed: usize,
    overall_movement_speed: usize,
    brightness_speeds: Vec<usize>,
}

fn parse_layer_speed_offsets(body: &[u8]) -> anyhow::Result<LayerSpeedOffsets> {
    if body.len() < 6 {
        anyhow::bail!("layer body is too short: {body:?}");
    }
    let num_brightness_blocks = body[5] as usize;

    // direction_distribution is the byte that follows the
    // brightness blocks
    let dir_distribution_offset = 6 + 6 * num_brightness_blocks;

    let mut brightness_speeds = vec![];
    for i in 0..num_brightness_blocks {
        // change_speed is the 4th byte in each brightness block
        brightness_speeds.push(6 + 6 * i + 3);
    }

    let colour_speed = dir_distribution_offset + 1;
    let num_palette_offset = dir_distribution_offset + 3;
    if num_palette_offset >= body.len() {
        anyhow::bail!("layer body is truncated: {body:?}");
    }
    let num_palette = body[num_palette_offset] as usize;

    let selected_area_movement = dir_distribution_offset + 4 + 3 * num_palette;
    let overall_movement = selected_area_movement + 3;

    // Each movement is 3 bytes: packed, interval, speed
    let selected_movement_speed = selected_area_movement + 2;
    let overall_movement_speed = overall_movement + 2;

    // +1 for the priority byte that follows the movements
    if overall_movement_speed + 1 >= body.len() {
        anyhow::bail!("layer body is truncated: {body:?}");
    }

    Ok(LayerSpeedOffsets {
        colour_speed,
        selected_movement_speed,
        overall_movement_speed,
        brightness_speeds,
    })
}

fn parse_layers(data: &[u8]) -> anyhow::Result<Vec<(usize, LayerSpeedOffsets)>> {
    let num_layers = *data.first().context("scene param is empty")? as usize;
    let mut off = 1usize;
    let mut layers = vec![];

    for i in 0..num_layers {
        let len = *data
            .get(off)
            .with_context(|| format!("layer {i} is missing its length"))?
            as usize;
        off += 1;
        let body_end = off
            .checked_add(len)
            .with_context(|| format!("layer {i} length overflow"))?;
        let body = data
            .get(off..body_end)
            .with_context(|| format!("layer {i} is truncated"))?;

        layers.push((
            off,
            parse_layer_speed_offsets(body).with_context(|| format!("layer {i} is malformed"))?,
        ));

        off = body_end;
    }

    // The bytes that follow the layers must be zero padding
    if let Some(non_zero) = data[off..].iter().find(|b| **b != 0) {
        anyhow::bail!("scene param has unexpected non-zero padding byte: {non_zero:#x}");
    }

    Ok(layers)
}

/// The offsets of the speed fields within a ripple record body
const RIPPLE_MOVEMENT_SPEED: usize = 3;
const RIPPLE_COLOUR_SPEED: usize = 6;

/// A combined scene (H60B0) holds the layers behind two markers, followed
/// by a section of ripple records for the second light engine:
/// ```text
/// [0x51]
/// [len: u16 BE] [0x0a] [layers, as described above]
/// [len: u16 BE] [num_ripples: u8]
/// for each ripple record:
///   [len: u8]
///   [effect: u8] [duration: u16] [movement_speed: u8] [movement: u8]
///   [colour_mode: u8] [colour_speed: u8] ...
/// ```
/// For reference, see:
/// <https://github.com/teh-hippo/ha-govee-led-ble/blob/master/tools/ble/kaitai/speculative/h60b0_scene_body.ksy>
fn is_combined_scene(data: &[u8]) -> bool {
    matches!(data, [0x51, _, _, 0x0a, ..])
}

/// Where the speed fields of a scene are
struct SceneSpeedOffsets {
    /// The start of each layer body, and the offsets within it
    layers: Vec<(usize, LayerSpeedOffsets)>,
    /// The start of each ripple record body
    ripples: Vec<usize>,
}

fn parse_scene(data: &[u8]) -> anyhow::Result<SceneSpeedOffsets> {
    if !is_combined_scene(data) {
        let layers = match (parse_layers(data), data) {
            (Ok(layers), _) => layers,
            // The layers of some models (eg: H16B0) are behind the same
            // 0x0a marker as those of a combined scene, with nothing else
            // around them
            (Err(err), [0x0a, layers @ ..]) => {
                let mut layers = parse_layers(layers).map_err(|_| err)?;
                for (body_start, _) in &mut layers {
                    *body_start += 1;
                }
                layers
            }
            (Err(err), _) => return Err(err),
        };
        return Ok(SceneSpeedOffsets {
            layers,
            ripples: vec![],
        });
    }

    const LAYERS_START: usize = 4;
    let layers_end = 3 + u16::from_be_bytes([data[1], data[2]]) as usize;
    let mut layers = parse_layers(
        data.get(LAYERS_START..layers_end)
            .context("layer section is truncated")?,
    )?;
    for (body_start, _) in &mut layers {
        *body_start += LAYERS_START;
    }

    let ripples_start = layers_end + 2;
    let ripples_len = data
        .get(layers_end..ripples_start)
        .context("ripple section is missing its length")?;
    let ripples_len = u16::from_be_bytes([ripples_len[0], ripples_len[1]]) as usize;
    let section = data
        .get(ripples_start..ripples_start + ripples_len)
        .context("ripple section is truncated")?;

    let num_ripples = *section.first().context("ripple section is empty")? as usize;
    let mut off = 1usize;
    let mut ripples = vec![];
    for i in 0..num_ripples {
        let len = *section
            .get(off)
            .with_context(|| format!("ripple record {i} is missing its length"))?
            as usize;
        off += 1;
        if len <= RIPPLE_COLOUR_SPEED || off + len > section.len() {
            anyhow::bail!("ripple record {i} is truncated");
        }
        ripples.push(ripples_start + off);
        off += len;
    }

    Ok(SceneSpeedOffsets { layers, ripples })
}

/// A requested speed for a scene
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneSpeed {
    /// One of the discrete options from Govee's catalog (0-based)
    Option(usize),
    /// A percentage (0-100) where 50 is the scene's default speed;
    /// see [`value_for_percent`]
    Percent(u8),
}

impl SceneSpeed {
    pub fn apply(&self, scence_param: &str, config: &SceneSpeedConfig) -> anyhow::Result<String> {
        if let Some(speeds) = &config.layer_speeds {
            return match *self {
                Self::Percent(percent) => apply_layer_speeds(scence_param, speeds, percent),
                Self::Option(_) => anyhow::bail!(
                    "this scene has a continuous speed range rather than \
                     speed options; use a percentage"
                ),
            };
        }
        match *self {
            Self::Option(index) => apply_scene_speed(scence_param, config, index),
            Self::Percent(percent) => apply_scene_speed_percent(scence_param, config, percent),
        }
    }
}

/// The catalog's speed options rarely span the full range that the
/// device accepts; percentages extend past the slowest and fastest
/// options by the width of that span, but by at least this much.
const MIN_PERCENT_EXTENSION: i32 = 64;

/// Map a speed percentage onto a byte value for a single speed field.
///
/// 50% is the scene's default option. 0% and 100% extend below the
/// slowest and above the fastest catalog options respectively (higher
/// values animate faster), clamped to the valid 0-255 byte range.
/// Values in between are linearly interpolated.
pub fn value_for_percent(values: &[u8], default_index: usize, percent: u8) -> u8 {
    let Some(&default) = values.get(default_index.min(values.len().saturating_sub(1))) else {
        return 0;
    };
    let lo = *values.iter().min().expect("non-empty") as i32;
    let hi = *values.iter().max().expect("non-empty") as i32;
    let default = default as i32;
    let margin = (hi - lo).max(MIN_PERCENT_EXTENSION);
    let slowest = (lo - margin).max(0);
    let fastest = (hi + margin).min(255);

    let percent = percent.min(100) as i32;
    let (from, to, step) = if percent <= 50 {
        (slowest, default, percent)
    } else {
        (default, fastest, percent - 50)
    };
    // round to the nearest integer
    (from + ((to - from) * step * 2 + 50).div_euclid(100)) as u8
}

/// Rewrites the speed fields in the supplied `scence_param` (base64
/// encoded) so that they correspond to the supplied speed option
/// index, returning the updated base64 encoded parameter.
///
/// Only the speed fields indicated by the `config` are modified;
/// every other byte in the parameter is preserved.
pub fn apply_scene_speed(
    scence_param: &str,
    config: &SceneSpeedConfig,
    index: usize,
) -> anyhow::Result<String> {
    apply_scene_speed_with(scence_param, config, |values, _default_index| {
        values[index.min(values.len() - 1)]
    })
}

/// Like [`apply_scene_speed`], but sets each speed field to the value
/// computed by [`value_for_percent`]
pub fn apply_scene_speed_percent(
    scence_param: &str,
    config: &SceneSpeedConfig,
    percent: u8,
) -> anyhow::Result<String> {
    apply_scene_speed_with(scence_param, config, |values, default_index| {
        value_for_percent(values, default_index, percent)
    })
}

/// Rewrites every speed field listed in `config`, using `pick` to
/// choose a value from that field's catalog options and the page's
/// default option index.
fn apply_scene_speed_with(
    scence_param: &str,
    config: &SceneSpeedConfig,
    pick: impl Fn(&[u8], usize) -> u8,
) -> anyhow::Result<String> {
    let mut data = data_encoding::BASE64
        .decode(scence_param.as_bytes())
        .context("scence_param is not valid base64")?;

    let scene = parse_scene(&data).context("unable to parse scence_param")?;

    for page in &config.pages {
        let has_layer_speeds = !page.move_in.is_empty()
            || !page.move_all.is_empty()
            || !page.colour_speed.is_empty()
            || page.brightness.iter().any(|block| !block.values.is_empty());

        // In a combined scene, the page is the index of both a layer
        // and a ripple record; either may be absent
        if let Some(ripple_start) = scene.ripples.get(page.page) {
            if !page.ripple_movement.is_empty() {
                data[ripple_start + RIPPLE_MOVEMENT_SPEED] =
                    pick(&page.ripple_movement, page.default_index);
            }
            if !page.ripple_colour.is_empty() {
                data[ripple_start + RIPPLE_COLOUR_SPEED] =
                    pick(&page.ripple_colour, page.default_index);
            }
        }
        if !has_layer_speeds {
            continue;
        }

        let (body_start, offsets) = scene
            .layers
            .get(page.page)
            .with_context(|| format!("speed config references missing layer {}", page.page))?;

        if !page.move_in.is_empty() {
            data[body_start + offsets.selected_movement_speed] =
                pick(&page.move_in, page.default_index);
        }
        if !page.move_all.is_empty() {
            data[body_start + offsets.overall_movement_speed] =
                pick(&page.move_all, page.default_index);
        }
        if !page.colour_speed.is_empty() {
            data[body_start + offsets.colour_speed] = pick(&page.colour_speed, page.default_index);
        }
        for block in &page.brightness {
            if block.values.is_empty() {
                continue;
            }
            let offset = offsets
                .brightness_speeds
                .get(block.block)
                .with_context(|| {
                    format!(
                        "speed config references missing brightness block {} in layer {}",
                        block.block, page.page
                    )
                })?;
            data[body_start + offset] = pick(&block.values, page.default_index);
        }
    }

    Ok(data_encoding::BASE64.encode(&data))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// River (H61F2): 3 layers; the speed control is the
    /// selected_movement.speed of layer 0
    const RIVER_PARAM: &str = "AyMAAAABAAGbmwKAFBQDgBQEIf53Vf6mPP72Mv+5FADyAACAACAAAgEBAAEyAADJFKoAgBQD/3xL/0FO/+kyEwD0AACAACMAAAABAAExEQCAFBQDgBQEG0L/KJT/PP72Mv+5EAD5AACAAA==";
    const RIVER_SPEED_INFO: &str = r#"{
        "config": "[{\"page\":0,\"defaultIndex\":2,\"moveIn\":[242,249,252]}]",
        "speedIndex": 0,
        "supSpeed": true
    }"#;

    /// Forest (H61F2): 3 layers; the speed control is the brightness
    /// block change_speed of layers 0 and 2
    const FOREST_PARAM: &str = "AyMAAgcDAgH/FAPMAQEB+goEBP8A/89kR////+kWAAAAAAAAACAAAAABAgH/KAHIFBQD7hQDAP8ALP9/AMA/AAAAAAAAACMAAgMCAgH/FAPOAQEB+goE/95dlf7/R////23mAAAAAAAAAA==";
    const FOREST_SPEED_INFO: &str = r#"{
        "config": "[{\"bright\":[{\"brightPage\":\"0\",\"brightValue\":[204,204,216,234]}],\"defaultIndex\":1,\"page\":0},{\"page\":2,\"bright\":[{\"brightPage\":\"0\",\"brightValue\":[206,211,216,234]}],\"defaultIndex\":1}]",
        "speedIndex": 0,
        "supSpeed": true
    }"#;

    fn decode(param: &str) -> Vec<u8> {
        data_encoding::BASE64.decode(param.as_bytes()).unwrap()
    }

    #[test]
    fn test_parse_layers_river() {
        let data = decode(RIVER_PARAM);
        let layers = parse_layers(&data).unwrap();
        assert_eq!(layers.len(), 3);

        // layer 0 has 1 brightness block, 4 palette entries
        let (body_start, offsets) = &layers[0];
        assert_eq!(*body_start, 2);
        assert_eq!(
            offsets,
            &LayerSpeedOffsets {
                // 6 fixed + 6 block + 1 for direction_distribution
                colour_speed: 13,
                // 6 + 6 + 4 + 12 palette + 2
                selected_movement_speed: 30,
                overall_movement_speed: 33,
                brightness_speeds: vec![9],
            }
        );

        // The current speed value of layer 0's selected movement
        assert_eq!(data[body_start + offsets.selected_movement_speed], 242);
    }

    #[test]
    fn test_parse_layers_forest() {
        let data = decode(FOREST_PARAM);
        let layers = parse_layers(&data).unwrap();
        assert_eq!(layers.len(), 3);

        // layer 0 has 1 brightness block, 4 palette entries
        let (body_start, offsets) = &layers[0];
        assert_eq!(offsets.brightness_speeds, vec![9],);
        assert_eq!(data[body_start + offsets.brightness_speeds[0]], 204);

        // layer 2: the same layout
        let (body_start, offsets) = &layers[2];
        assert_eq!(data[body_start + offsets.brightness_speeds[0]], 206);
    }

    #[test]
    fn test_speed_config_parsing() {
        let speed_info: JsonValue = serde_json::from_str(RIVER_SPEED_INFO).unwrap();
        let config = scene_speed_config(&speed_info).expect("have config");
        assert_eq!(config.option_count(), 3);
        assert_eq!(config.default_index(), 2);
        assert_eq!(config.pages.len(), 1);
        assert_eq!(config.pages[0].move_in, vec![242, 249, 252]);

        let forest_info: JsonValue = serde_json::from_str(FOREST_SPEED_INFO).unwrap();
        let config = scene_speed_config(&forest_info).expect("have config");
        assert_eq!(config.option_count(), 4);
        assert_eq!(config.pages.len(), 2);
        assert_eq!(config.pages[0].brightness[0].block, 0);
        assert_eq!(
            config.pages[0].brightness[0].values,
            vec![204, 204, 216, 234]
        );
    }

    #[test]
    fn test_speed_config_no_support() {
        let speed_info = json!({
            "config": "",
            "speedIndex": 0,
            "supSpeed": false,
        });
        assert_eq!(scene_speed_config(&speed_info), None);

        // supSpeed with an empty config is not usable either
        let speed_info = json!({
            "config": "[]",
            "speedIndex": 0,
            "supSpeed": true,
        });
        assert_eq!(scene_speed_config(&speed_info), None);

        // pages without speed option lists are not usable
        let speed_info = json!({
            "config": "[{\"page\":0,\"defaultIndex\":1}]",
            "speedIndex": 0,
            "supSpeed": true,
        });
        assert_eq!(scene_speed_config(&speed_info), None);
    }

    /// The catalog lists the options for the colour speed as `color`
    #[test]
    fn test_speed_config_colour_speed() {
        let speed_info = json!({
            "config": "[{\"page\":0,\"defaultIndex\":1,\"color\":[128,154,180]}]",
            "speedIndex": 0,
            "supSpeed": true,
        });
        let config = scene_speed_config(&speed_info).unwrap();
        assert_eq!(config.pages[0].colour_speed, vec![128, 154, 180]);
    }

    #[test]
    fn test_apply_speed_changes_only_speed_fields() {
        let speed_info: JsonValue = serde_json::from_str(RIVER_SPEED_INFO).unwrap();
        let config = scene_speed_config(&speed_info).unwrap();

        let original = decode(RIVER_PARAM);
        let modified = decode(&apply_scene_speed(RIVER_PARAM, &config, 2).unwrap());

        assert_eq!(original.len(), modified.len());

        let layers = parse_layers(&original).unwrap();
        let mut changed = vec![];
        for (i, (a, b)) in original.iter().zip(modified.iter()).enumerate() {
            if a != b {
                changed.push(i);
            }
        }

        // Only the selected_movement.speed field of layer 0 changes
        let (body_start, offsets) = &layers[0];
        assert_eq!(changed, vec![body_start + offsets.selected_movement_speed]);
        assert_eq!(modified[body_start + offsets.selected_movement_speed], 252);
    }

    #[test]
    fn test_apply_speed_forest() {
        let speed_info: JsonValue = serde_json::from_str(FOREST_SPEED_INFO).unwrap();
        let config = scene_speed_config(&speed_info).unwrap();

        let original = decode(FOREST_PARAM);
        let modified = decode(&apply_scene_speed(FOREST_PARAM, &config, 3).unwrap());
        assert_eq!(original.len(), modified.len());

        let layers = parse_layers(&original).unwrap();

        // Only the change_speed field of the brightness blocks in
        // layers 0 and 2 changes
        let mut changed = vec![];
        for (i, (a, b)) in original.iter().zip(modified.iter()).enumerate() {
            if a != b {
                changed.push(i);
            }
        }
        let (body_start_0, offsets_0) = &layers[0];
        let (body_start_2, offsets_2) = &layers[2];
        let mut expected = vec![
            body_start_0 + offsets_0.brightness_speeds[0],
            body_start_2 + offsets_2.brightness_speeds[0],
        ];
        expected.sort_unstable();
        assert_eq!(changed, expected);
        assert_eq!(modified[*expected.first().unwrap()], 234);
        assert_eq!(modified[*expected.last().unwrap()], 234);
    }

    #[test]
    fn test_apply_speed_index_clamping() {
        let speed_info: JsonValue = serde_json::from_str(RIVER_SPEED_INFO).unwrap();
        let config = scene_speed_config(&speed_info).unwrap();

        // An out of range index is clamped to the last option
        let modified = decode(&apply_scene_speed(RIVER_PARAM, &config, 99).unwrap());
        let layers = parse_layers(&decode(RIVER_PARAM)).unwrap();
        let (body_start, offsets) = &layers[0];
        assert_eq!(modified[body_start + offsets.selected_movement_speed], 252);
    }

    #[test]
    fn test_apply_speed_bad_param() {
        let speed_info: JsonValue = serde_json::from_str(RIVER_SPEED_INFO).unwrap();
        let config = scene_speed_config(&speed_info).unwrap();

        assert!(apply_scene_speed("not base64", &config, 0).is_err());

        // A param with a truncated layer
        let truncated = data_encoding::BASE64.encode(&[2, 30, 0, 0, 0]);
        assert!(apply_scene_speed(&truncated, &config, 0).is_err());

        // A param with non-zero padding after the layers
        let mut data = decode(RIVER_PARAM);
        data.push(1);
        let bad_padding = data_encoding::BASE64.encode(&data);
        assert!(apply_scene_speed(&bad_padding, &config, 0).is_err());

        // A config that references a missing layer
        let bad_config = SceneSpeedConfig {
            pages: vec![SceneSpeedPage {
                page: 99,
                default_index: 0,
                move_in: vec![1, 2],
                move_all: vec![],
                colour_speed: vec![],
                brightness: vec![],
                ripple_movement: vec![],
                ripple_colour: vec![],
            }],
            layer_speeds: None,
        };
        assert!(apply_scene_speed(RIVER_PARAM, &bad_config, 0).is_err());
    }

    /// Firefly (H6022): three layers with one speed each. The catalog
    /// lists them as fixed, relative and primary, in that order.
    const FIREFLY_PARAM: &str = "QQBbJDIAAxgAAwoAAQXj5RYOF05VdTxQAAAC//8AAAAAFwADCQABBL/SAA4iYWg3MgcAAf//AAAAABYAAwgAAQP/0gAfSV9LWgQAAf//AAAAAA==";
    const FIREFLY_SPEED_INFO: &str = r#"{
        "config": "{\"speed\":{\"speeds\":[[60,0],[55,2],[75,1]],\"range\":[2,90]},\"speedType\":2}",
        "speedIndex": 0,
        "supSpeed": true
    }"#;

    #[test]
    fn test_apply_layer_speeds() {
        const SPEEDS: [usize; 3] = [22, 47, 71];
        let speeds_of = |param: &str| {
            let data = decode(param);
            SPEEDS.map(|offset| data[offset])
        };

        let speed_info: JsonValue = serde_json::from_str(FIREFLY_SPEED_INFO).unwrap();
        let config = scene_speed_config(&speed_info)
            .unwrap()
            .for_scene(FIREFLY_PARAM)
            .unwrap();
        assert_eq!(
            config.layer_speeds,
            Some(LayerSpeeds {
                range: (2, 90),
                roles: vec![
                    LayerSpeedRole::Fixed,
                    LayerSpeedRole::Relative,
                    LayerSpeedRole::Primary
                ],
            })
        );

        assert_eq!(speeds_of(FIREFLY_PARAM), [60, 55, 75]);

        let apply = |percent| SceneSpeed::Percent(percent).apply(FIREFLY_PARAM, &config);
        assert_eq!(apply(50).unwrap(), FIREFLY_PARAM);
        // The primary layer takes the ends of the range, and the
        // relative layer keeps its 55:75 ratio to it
        assert_eq!(speeds_of(&apply(100).unwrap()), [60, 66, 90]);
        assert_eq!(speeds_of(&apply(0).unwrap()), [60, 1, 2]);
        assert_eq!(speeds_of(&apply(75).unwrap()), [60, 61, 83]);

        let original = decode(FIREFLY_PARAM);
        let fastest = decode(&apply(100).unwrap());
        let changed: Vec<usize> = (0..original.len())
            .filter(|&i| original[i] != fastest[i])
            .collect();
        assert_eq!(changed, vec![47, 71]);

        // There are no discrete options to pick from
        assert!(SceneSpeed::Option(1).apply(FIREFLY_PARAM, &config).is_err());

        // The config must describe the layers that the scene has
        assert_eq!(config.clone().for_scene(RIVER_PARAM), None);
        let mut truncated = original.clone();
        truncated.truncate(SPEEDS[2]);
        let truncated = data_encoding::BASE64.encode(&truncated);
        assert_eq!(config.clone().for_scene(&truncated), None);
        assert!(SceneSpeed::Percent(100).apply(&truncated, &config).is_err());
    }

    /// Some H6022 scenes are flagged as supporting speed, but list no
    /// speeds to choose from
    #[test]
    fn test_layer_speeds_need_a_primary_layer() {
        for config in [
            r#"{"speeds":[{"speeds":[],"defIndex":0}]}"#,
            r#"{"speed":{"speeds":[[60,0],[55,2]],"range":[2,90]},"speedType":2}"#,
            r#"{"speed":{"speeds":[[75,1]],"range":[90,90]},"speedType":2}"#,
        ] {
            let speed_info = json!({ "config": config, "supSpeed": true });
            assert_eq!(scene_speed_config(&speed_info), None, "{config}");
        }
    }

    /// Fire (H16B0): six layers behind a 0x0a marker, with nothing else
    /// around them
    const H16B0_FIRE_PARAM: &str = "CgYmIgAAAgIB5pUAABQUAPQUA/8qAP8AAP88ABcA9xMA+QAAAwABAv8gMgAAAQIB5pUAABQUAgAUAf8WABcA+QMA+QAAAwABAv8pAAAAAgACrzEDzBQU2VkDzBQUA/QUAv8AAP8tAAAAgAAAgAAAAwABAv8gJgAAAQIB5pUAgBQUAgAUAf83ABcA9wMA9wAAAwABAv8mNgAAAgIB5lUAgBQUAPQUA/8qAP8AAP8xABUA9xEA+QAAAwABAv8mAAIIBAIB5lUAABQUAPQUA/8qAP8AAP8xABUA9xMA+QAAAwABAv8=";
    const H16B0_FIRE_SPEED_INFO: &str = r#"{"config": "[{\"page\":0,\"moveIn\":[237,244,247,252],\"moveAll\":[239,247,249,255],\"defaultIndex\":2},{\"moveIn\":[237,244,249,252],\"page\":1,\"defaultIndex\":2},{\"defaultIndex\":2,\"bright\":[{\"brightValue\":[201,201,204,204],\"brightPage\":\"0\"},{\"brightValue\":[201,204,204,204],\"brightPage\":\"1\"}],\"page\":2},{\"page\":3,\"moveIn\":[237,242,247,249],\"defaultIndex\":2},{\"defaultIndex\":2,\"moveAll\":[237,244,249,255],\"page\":4,\"moveIn\":[234,242,247,252]},{\"moveIn\":[234,242,247,249],\"defaultIndex\":2,\"page\":5,\"moveAll\":[237,244,249,252]}]", "speedIndex": 0, "supSpeed": true}"#;

    #[test]
    fn test_apply_speed_marked_layers() {
        let speed_info: JsonValue = serde_json::from_str(H16B0_FIRE_SPEED_INFO).unwrap();
        let config = scene_speed_config(&speed_info)
            .unwrap()
            .for_scene(H16B0_FIRE_PARAM)
            .unwrap();

        // The catalog holds the scene at its default speed, so applying
        // that changes nothing if we have found the right bytes
        let original = decode(H16B0_FIRE_PARAM);
        assert_eq!(
            decode(&apply_scene_speed(H16B0_FIRE_PARAM, &config, 2).unwrap()),
            original
        );

        let slowest = decode(&apply_scene_speed(H16B0_FIRE_PARAM, &config, 0).unwrap());
        assert_eq!(slowest.len(), original.len());
        let changed: Vec<(u8, u8)> = original
            .iter()
            .zip(&slowest)
            .filter(|(a, b)| a != b)
            .map(|(a, b)| (*a, *b))
            .collect();
        // moveIn and moveAll of the first layer are among them
        assert!(changed.contains(&(247, 237)), "{changed:?}");
        assert!(changed.contains(&(249, 239)), "{changed:?}");
        assert_eq!(slowest[0], 0x0a);
    }

    /// Dusk (H60B0): a combined scene with one layer and one ripple
    /// record; all of its four speed fields are in page 0
    const DUSK_PARAM: &str =
        "UQAlCgEiAAAAAQAB/3sDlxQUAJoUAgAA/0wR/gAAgAAAgAAAAgAB/wASARABAAErWAErAAEC////AP//";
    const DUSK_SPEED_INFO: &str = r#"{
        "config": "[{\"defaultIndex\":1,\"page\":0,\"bright\":[{\"brightPage\":\"0\",\"brightValue\":[128,151,173]}],\"color\":[128,154,180],\"shuiBoWenColorSpeed\":[28,43,66],\"shuiBoWenLiudongSpeed\":[30,43,67]}]",
        "speedIndex": 0,
        "supSpeed": true
    }"#;

    #[test]
    fn test_apply_speed_combined_scene() {
        const BRIGHTNESS: usize = 15;
        const COLOUR: usize = 19;
        const RIPPLE_MOVEMENT: usize = 47;
        const RIPPLE_COLOUR: usize = 50;

        let speed_info: JsonValue = serde_json::from_str(DUSK_SPEED_INFO).unwrap();
        let config = scene_speed_config(&speed_info)
            .unwrap()
            .for_scene(DUSK_PARAM)
            .unwrap();

        // The catalog holds the scene at its default speed
        let original = decode(DUSK_PARAM);
        assert_eq!(
            [
                original[BRIGHTNESS],
                original[COLOUR],
                original[RIPPLE_MOVEMENT],
                original[RIPPLE_COLOUR]
            ],
            [151, 154, 43, 43]
        );

        let fastest = decode(&apply_scene_speed(DUSK_PARAM, &config, 2).unwrap());
        assert_eq!(
            [
                fastest[BRIGHTNESS],
                fastest[COLOUR],
                fastest[RIPPLE_MOVEMENT],
                fastest[RIPPLE_COLOUR]
            ],
            [173, 180, 67, 66]
        );

        let changed: Vec<usize> = (0..original.len())
            .filter(|&i| original[i] != fastest[i])
            .collect();
        assert_eq!(
            changed,
            vec![BRIGHTNESS, COLOUR, RIPPLE_MOVEMENT, RIPPLE_COLOUR]
        );

        let mut truncated = original.clone();
        truncated.truncate(RIPPLE_COLOUR);
        let truncated = data_encoding::BASE64.encode(&truncated);
        assert!(apply_scene_speed(&truncated, &config, 2).is_err());
    }

    /// The catalog lists ripple speeds for scenes of models that have no
    /// ripple engine. Those must not count as a speed control.
    #[test]
    fn test_ripple_speeds_need_a_combined_scene() {
        let speed_info = json!({
            "config": "[{\"page\":0,\"defaultIndex\":1,\"shuiBoWenLiudongSpeed\":[30,43,67]}]",
            "supSpeed": true,
        });
        let config = scene_speed_config(&speed_info).unwrap();

        assert!(config.clone().for_scene(DUSK_PARAM).is_some());
        assert_eq!(config.for_scene(RIVER_PARAM), None);
    }

    #[test]
    fn test_value_for_percent_anchors() {
        // H619Z Moonlight brightness: the default is the fastest option
        let moonlight = [20, 86, 100];
        assert_eq!(value_for_percent(&moonlight, 2, 50), 100);
        assert_eq!(value_for_percent(&moonlight, 2, 0), 0);
        assert_eq!(value_for_percent(&moonlight, 2, 25), 50);
        assert_eq!(value_for_percent(&moonlight, 2, 100), 180);

        // H619Z Party brightness: options 1 and 2 are identical, so the
        // catalog has nothing slower than the default
        let party = [20, 20, 204];
        assert_eq!(value_for_percent(&party, 1, 0), 0);
        assert_eq!(value_for_percent(&party, 1, 50), 20);
        assert_eq!(value_for_percent(&party, 1, 100), 255);

        // A narrow span still extends by at least MIN_PERCENT_EXTENSION
        let warm = [250, 252, 255];
        assert_eq!(value_for_percent(&warm, 0, 0), 186);
        assert_eq!(value_for_percent(&warm, 0, 50), 250);
        assert_eq!(value_for_percent(&warm, 0, 100), 255);
    }

    #[test]
    fn test_value_for_percent_edge_cases() {
        // Non-monotonic catalog values use the min/max for the range
        let flower_field = [204, 201, 207];
        assert_eq!(value_for_percent(&flower_field, 1, 50), 201);
        assert_eq!(value_for_percent(&flower_field, 1, 0), 137);

        // Out of range inputs are clamped
        assert_eq!(value_for_percent(&[20, 86, 100], 2, 200), 180);
        assert_eq!(value_for_percent(&[20, 86, 100], 9, 50), 100);

        // Nothing to pick from
        assert_eq!(value_for_percent(&[], 0, 50), 0);

        // Every percentage is monotonic non-decreasing
        let mut last = 0;
        for percent in 0..=100 {
            let value = value_for_percent(&[183, 214, 214], 2, percent);
            assert!(value >= last, "{percent}% went backwards");
            last = value;
        }
    }

    #[test]
    fn test_apply_speed_percent_river() {
        let speed_info: JsonValue = serde_json::from_str(RIVER_SPEED_INFO).unwrap();
        let config = scene_speed_config(&speed_info).unwrap();
        let layers = parse_layers(&decode(RIVER_PARAM)).unwrap();
        let (body_start, offsets) = &layers[0];
        let speed_at = |param: String| decode(&param)[body_start + offsets.selected_movement_speed];

        // 50% is the same as the catalog's default option
        assert_eq!(
            apply_scene_speed_percent(RIVER_PARAM, &config, 50).unwrap(),
            apply_scene_speed(RIVER_PARAM, &config, config.default_index()).unwrap()
        );
        assert_eq!(
            speed_at(apply_scene_speed_percent(RIVER_PARAM, &config, 0).unwrap()),
            178
        );
        assert_eq!(
            speed_at(apply_scene_speed_percent(RIVER_PARAM, &config, 100).unwrap()),
            255
        );

        // SceneSpeed dispatches to the matching function
        assert_eq!(
            SceneSpeed::Percent(0).apply(RIVER_PARAM, &config).unwrap(),
            apply_scene_speed_percent(RIVER_PARAM, &config, 0).unwrap()
        );
        assert_eq!(
            SceneSpeed::Option(1).apply(RIVER_PARAM, &config).unwrap(),
            apply_scene_speed(RIVER_PARAM, &config, 1).unwrap()
        );
    }
}
