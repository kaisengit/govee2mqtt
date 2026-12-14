use crate::hass_mqtt::base::{Device, EntityConfig, Origin};
use crate::hass_mqtt::instance::EntityInstance;
use crate::hass_mqtt::light::LightConfig;
use crate::hass_mqtt::number::NumberConfig;
use crate::lan_api::DeviceColor;
use crate::lan_parts::{self, LightZone, ZoneKind};
use crate::platform_api::from_json;
use crate::service::device::Device as ServiceDevice;
use crate::service::hass::{
    availability_topic, kelvin_to_mired, mired_to_kelvin, topic_safe_id, HassClient, IdParameter,
};
use crate::service::state::StateHandle;
use async_trait::async_trait;
use mosquitto_rs::router::{Params, Payload, State};
use serde::Deserialize;
use serde_json::json;

fn zone_state_topic(device: &ServiceDevice, zone: &str) -> String {
    format!("gv2mqtt/zone/{id}/{zone}/state", id = topic_safe_id(device))
}

/// A light entity for one of the light sources of a lamp that has
/// several of them; see [`crate::lan_parts`].
///
/// The LAN API doesn't report the state of the zones, so we report what
/// we last set them to, and "off" while the device as a whole is off.
pub struct ZoneLight {
    light: LightConfig,
    device_id: String,
    state: StateHandle,
    zone: &'static LightZone,
}

impl ZoneLight {
    pub fn new(device: &ServiceDevice, state: &StateHandle, zone: &'static LightZone) -> Self {
        let id = topic_safe_id(device);

        let (color_modes, min_mireds, max_mireds) = match zone.kind {
            ZoneKind::Color | ZoneKind::MaskedColor(_) => {
                let (min, max) = lan_parts::COLOR_ZONE_KELVIN_RANGE;
                (
                    vec!["rgb", "color_temp"],
                    Some(kelvin_to_mired(max)),
                    Some(kelvin_to_mired(min)),
                )
            }
            ZoneKind::Segments(_) => {
                match device
                    .get_color_temperature_range()
                    .filter(|_| lan_parts::segments_have_color_temperature(&device.sku))
                {
                    Some((min, max)) => (
                        vec!["rgb", "color_temp"],
                        Some(kelvin_to_mired(max)),
                        Some(kelvin_to_mired(min)),
                    ),
                    None => (vec!["rgb"], None, None),
                }
            }
            ZoneKind::White {
                min_kelvin,
                max_kelvin,
            } => (
                vec!["color_temp"],
                // Note that min and max are swapped by the translation
                // from kelvin to mired
                Some(kelvin_to_mired(max_kelvin)),
                Some(kelvin_to_mired(min_kelvin)),
            ),
        };

        Self {
            light: LightConfig {
                base: EntityConfig {
                    availability_topic: availability_topic(),
                    name: Some(zone.name.to_string()),
                    device_class: None,
                    origin: Origin::default(),
                    device: Device::for_device(device),
                    unique_id: format!("gv2mqtt-{id}-zone-{zone}", zone = zone.id),
                    entity_category: None,
                    icon: None,
                },
                schema: "json".to_string(),
                command_topic: format!("gv2mqtt/zone/{id}/{zone}/command", zone = zone.id),
                state_topic: zone_state_topic(device, zone.id),
                optimistic: false,
                supported_color_modes: color_modes.into_iter().map(String::from).collect(),
                brightness: true,
                brightness_scale: 100,
                icon: Some(zone.icon.to_string()),
                effect: false,
                effect_list: vec![],
                min_mireds,
                max_mireds,
                payload_available: "online".to_string(),
            },
            device_id: device.id.to_string(),
            state: state.clone(),
            zone,
        }
    }
}

#[async_trait]
impl EntityInstance for ZoneLight {
    async fn publish_config(&self, state: &StateHandle, client: &HassClient) -> anyhow::Result<()> {
        self.light.publish(state, client).await
    }

    async fn notify_state(&self, client: &HassClient) -> anyhow::Result<()> {
        let device = self
            .state
            .device_by_id(&self.device_id)
            .await
            .expect("device to exist");
        let zone = self
            .state
            .lan_zone_state(&self.device_id, self.zone.id)
            .await;

        let light_state = if device.device_state().is_some_and(|s| !s.on) {
            json!({"state": "OFF"})
        } else {
            match zone {
                // eg: we have been restarted since it was last set
                None => json!({"state": null}),
                Some(zone) if !zone.on => json!({"state": "OFF"}),
                Some(zone) => {
                    let mut light_state = json!({"state": "ON"});
                    if let Some(brightness) = zone.brightness {
                        light_state["brightness"] = json!(brightness);
                    }
                    if let Some(color) = zone.color {
                        light_state["color_mode"] = json!("rgb");
                        light_state["color"] = json!({"r": color.r, "g": color.g, "b": color.b});
                    }
                    if let Some(color_temp) = zone.color_temp {
                        light_state["color_mode"] = json!("color_temp");
                        light_state["color_temp"] = json!(color_temp);
                    }
                    light_state
                }
            }
        };

        client
            .publish_obj(&self.light.state_topic, &light_state)
            .await
    }
}

#[derive(Deserialize)]
pub struct IdAndZone {
    id: String,
    zone: String,
}

#[derive(Deserialize, Debug)]
struct ZoneLightCommand {
    state: String,
    color_temp: Option<u32>,
    color: Option<DeviceColor>,
    brightness: Option<u8>,
}

/// The packets that switch a zone on or off, and that put back the zone
/// that the device switches along with it, if there is one
async fn power_packets(
    state: &StateHandle,
    device: &ServiceDevice,
    zone: &LightZone,
    on: bool,
) -> Vec<Vec<u8>> {
    let mut packets = vec![zone.power(on)];
    if let Some(other) = zone
        .restores
        .and_then(|id| lan_parts::zone(&device.sku, id))
    {
        // A zone that we know nothing of is on, as that is how the
        // device starts out
        let other_on = state
            .lan_zone_state(&device.id, other.id)
            .await
            .is_none_or(|other| other.on);
        if other_on != on {
            packets.push(other.power(other_on));
        }
    }
    packets
}

/// HASS is sending a command to one of the zones of a light
pub async fn mqtt_zone_light_command(
    Payload(payload): Payload<String>,
    Params(IdAndZone { id, zone }): Params<IdAndZone>,
    State(state): State<StateHandle>,
) -> anyhow::Result<()> {
    let command: ZoneLightCommand = from_json(&payload)?;

    if command.state == "OFF" {
        let Some(device) = state.resolve_device_for_part_off(&id).await? else {
            log::info!("Ignoring OFF for zone {zone} of {id}: the device is off");
            return Ok(());
        };
        let zone = lan_parts::zone(&device.sku, &zone)
            .ok_or_else(|| anyhow::anyhow!("{device} has no zone named {zone}"))?;
        log::info!("Command for {device} {}: {payload}", zone.name);

        let packets = power_packets(&state, &device, zone, false).await;
        state.device_send_lan_packets(&device, packets).await?;
        state
            .update_lan_zone_state(&device.id, zone.id, |zone| zone.on = false)
            .await;
        return state.notify_of_state_change(&device.id).await;
    }

    // Switching on without saying how is what a group of lights gets
    // when it is switched on or toggled as a whole
    let plain_on =
        command.color.is_none() && command.color_temp.is_none() && command.brightness.is_none();
    if plain_on && state.part_on_belongs_to_device_command(&id).await {
        log::info!("Ignoring ON for zone {zone} of {id}: the device was just commanded");
        return Ok(());
    }

    let device = state.resolve_device_for_part_control(&id).await?;
    let zone = lan_parts::zone(&device.sku, &zone)
        .ok_or_else(|| anyhow::anyhow!("{device} has no zone named {zone}"))?;
    log::info!("Command for {device} {}: {payload}", zone.name);

    // The zones can only light up while the device as a whole is on
    if device.device_state().is_some_and(|s| !s.on) {
        state.device_light_power_on(&device, true).await?;
    }

    // Switching a zone that takes another one along with it makes that
    // one flash, so don't when we know that there is no need
    let known_on = state
        .lan_zone_state(&device.id, zone.id)
        .await
        .is_some_and(|zone| zone.on);
    let mut packets = if zone.restores.is_some() && known_on {
        vec![]
    } else {
        power_packets(&state, &device, zone, true).await
    };
    if let Some(color) = command.color {
        packets.extend(zone.color(color));
    }
    if let Some(color_temp) = command.color_temp {
        packets.extend(zone.color_temperature(mired_to_kelvin(color_temp)));
    }
    if let Some(brightness) = command.brightness {
        packets.push(zone.brightness(brightness));
    }
    if !packets.is_empty() {
        state.device_send_lan_packets(&device, packets).await?;
    }
    // Setting segments ends a running scene
    let sets_segments =
        command.color.is_some() || command.color_temp.is_some() || command.brightness.is_some();
    if zone.segments().is_some() && sets_segments {
        state
            .device_mut(&device.sku, &device.id)
            .await
            .set_active_scene(None);
    }
    // A zone has either a color or a color temperature; not every
    // zone can take both
    let color = command.color.filter(|c| zone.color(*c).is_some());
    let color_temp = command
        .color_temp
        .filter(|t| zone.color_temperature(mired_to_kelvin(*t)).is_some());
    if let Some(mask) = zone.segments() {
        state
            .note_lan_segments_set(
                &device.id,
                mask,
                color,
                color_temp.map(mired_to_kelvin),
                command.brightness,
            )
            .await;
    }

    state
        .update_lan_zone_state(&device.id, zone.id, |zone| {
            zone.on = true;
            if color_temp.is_some() {
                zone.color_temp = color_temp;
                zone.color = None;
            } else if color.is_some() {
                zone.color = color;
                zone.color_temp = None;
            }
            zone.brightness = command.brightness.or(zone.brightness);
        })
        .await;
    if let Some(excluded) = zone.excludes {
        state
            .update_lan_zone_state(&device.id, excluded, |zone| zone.on = false)
            .await;
    }

    state.notify_of_state_change(&device.id).await
}

/// The speed of the animation of the ripple zone of a lamp.
/// Like [`ZoneLight`], it is optimistic.
pub struct RippleSpeedNumber {
    number: NumberConfig,
}

impl RippleSpeedNumber {
    pub fn new(device: &ServiceDevice) -> Self {
        let id = topic_safe_id(device);

        Self {
            number: NumberConfig {
                base: EntityConfig {
                    availability_topic: availability_topic(),
                    name: Some("Ripple Flow Rate".to_string()),
                    device_class: None,
                    origin: Origin::default(),
                    device: Device::for_device(device),
                    unique_id: format!("gv2mqtt-{id}-ripple-speed"),
                    entity_category: None,
                    icon: Some("mdi:speedometer".to_string()),
                },
                command_topic: format!("gv2mqtt/ripple-speed/{id}/command"),
                state_topic: None,
                min: Some(0.),
                max: Some(100.),
                step: 1.,
                unit_of_measurement: Some("%"),
            },
        }
    }
}

#[async_trait]
impl EntityInstance for RippleSpeedNumber {
    async fn publish_config(&self, state: &StateHandle, client: &HassClient) -> anyhow::Result<()> {
        self.number.publish(state, client).await
    }

    async fn notify_state(&self, _client: &HassClient) -> anyhow::Result<()> {
        Ok(())
    }
}

/// HASS is requesting that the speed of the ripple animation be changed
pub async fn mqtt_ripple_speed_command(
    Payload(value): Payload<f64>,
    Params(IdParameter { id }): Params<IdParameter>,
    State(state): State<StateHandle>,
) -> anyhow::Result<()> {
    let device = state.resolve_device_for_part_control(&id).await?;
    let zone = lan_parts::ripple_zone(&device.sku)
        .ok_or_else(|| anyhow::anyhow!("{device} has no ripple zone"))?;

    log::info!("Ripple speed for {device}: {value}%");
    if !(0.0..=100.0).contains(&value) {
        anyhow::bail!("invalid ripple speed {value} for {device}");
    }

    state
        .device_send_lan_packets(
            &device,
            vec![lan_parts::ripple_speed(zone, value.round() as u8)],
        )
        .await
}
