//! Controls for what the segments of a light show as a whole, for those
//! models that we know to accept them via the LAN API; see
//! [`crate::lan_parts`].
use crate::hass_mqtt::base::{Device, EntityConfig, Origin};
use crate::hass_mqtt::instance::EntityInstance;
use crate::hass_mqtt::light::LightConfig;
use crate::hass_mqtt::switch::SwitchConfig;
use crate::lan_api::DeviceColor;
use crate::lan_parts;
use crate::platform_api::from_json;
use crate::service::device::Device as ServiceDevice;
use crate::service::hass::{availability_topic, topic_safe_id, HassClient, IdParameter};
use crate::service::state::StateHandle;
use async_trait::async_trait;
use mosquitto_rs::router::{Params, Payload, State};
use serde::Deserialize;
use serde_json::json;

/// Switches the blending of the colors of neighbouring segments into
/// one another. The device doesn't report it via the LAN API, so we
/// report what we last set.
pub struct GradientSwitch {
    switch: SwitchConfig,
    device_id: String,
    state: StateHandle,
}

impl GradientSwitch {
    pub fn new(device: &ServiceDevice, state: &StateHandle) -> Self {
        let id = topic_safe_id(device);
        Self {
            switch: SwitchConfig {
                base: EntityConfig {
                    availability_topic: availability_topic(),
                    name: Some("Gradient".to_string()),
                    device_class: None,
                    origin: Origin::default(),
                    device: Device::for_device(device),
                    unique_id: format!("gv2mqtt-{id}-gradient"),
                    entity_category: None,
                    icon: Some("mdi:gradient-horizontal".to_string()),
                },
                command_topic: format!("gv2mqtt/gradient/{id}/command"),
                state_topic: format!("gv2mqtt/gradient/{id}/state"),
            },
            device_id: device.id.to_string(),
            state: state.clone(),
        }
    }
}

#[async_trait]
impl EntityInstance for GradientSwitch {
    async fn publish_config(&self, state: &StateHandle, client: &HassClient) -> anyhow::Result<()> {
        self.switch.publish(state, client).await
    }

    async fn notify_state(&self, client: &HassClient) -> anyhow::Result<()> {
        match self.state.lan_gradient(&self.device_id).await {
            Some(on) => {
                client
                    .publish(&self.switch.state_topic, if on { "ON" } else { "OFF" })
                    .await
            }
            None => Ok(()),
        }
    }
}

pub async fn mqtt_gradient_command(
    Payload(payload): Payload<String>,
    Params(IdParameter { id }): Params<IdParameter>,
    State(state): State<StateHandle>,
) -> anyhow::Result<()> {
    let on = match payload.as_str() {
        "ON" => true,
        "OFF" => false,
        _ => anyhow::bail!("invalid gradient state {payload} for {id}"),
    };
    let device = state.resolve_device_for_part_control(&id).await?;
    if !lan_parts::has_gradient_toggle(&device.sku) {
        anyhow::bail!("{device} has no gradient setting that we know of");
    }
    log::info!("Gradient for {device}: {payload}");

    state
        .device_send_lan_packets(&device, vec![lan_parts::gradient(on)])
        .await?;
    state.set_lan_gradient(&device.id, on).await;
    state.notify_of_state_change(&device.id).await
}

/// One of the colors that the "Vibrant" effect blends, as a light so
/// that it gets a color picker in Home Assistant. Switching it off
/// leaves the color out of the blend.
pub struct VibrantColorLight {
    light: LightConfig,
    device_id: String,
    state: StateHandle,
    slot: usize,
}

impl VibrantColorLight {
    pub fn new(device: &ServiceDevice, state: &StateHandle, slot: usize) -> Self {
        let id = topic_safe_id(device);
        let number = slot + 1;
        Self {
            light: LightConfig {
                base: EntityConfig {
                    availability_topic: availability_topic(),
                    name: Some(format!("Vibrant Color {number}")),
                    device_class: None,
                    origin: Origin::default(),
                    device: Device::for_device(device),
                    unique_id: format!("gv2mqtt-{id}-vibrant-color-{number}"),
                    entity_category: Some("config".to_string()),
                    icon: Some("mdi:palette".to_string()),
                },
                schema: "json".to_string(),
                command_topic: format!("gv2mqtt/vibrant-color/{id}/{slot}/command"),
                state_topic: format!("gv2mqtt/vibrant-color/{id}/{slot}/state"),
                optimistic: false,
                supported_color_modes: vec!["rgb".to_string()],
                brightness: false,
                brightness_scale: 100,
                icon: Some("mdi:palette".to_string()),
                effect: false,
                effect_list: vec![],
                min_mireds: None,
                max_mireds: None,
                payload_available: "online".to_string(),
            },
            device_id: device.id.to_string(),
            state: state.clone(),
            slot,
        }
    }
}

#[async_trait]
impl EntityInstance for VibrantColorLight {
    async fn publish_config(&self, state: &StateHandle, client: &HassClient) -> anyhow::Result<()> {
        self.light.publish(state, client).await
    }

    async fn notify_state(&self, client: &HassClient) -> anyhow::Result<()> {
        let slots = self.state.vibrant_slots(&self.device_id).await;
        let Some(slot) = slots.get(self.slot) else {
            return Ok(());
        };
        let light_state = if slot.on {
            json!({
                "state": "ON",
                "color_mode": "rgb",
                "color": {"r": slot.color.r, "g": slot.color.g, "b": slot.color.b},
            })
        } else {
            json!({"state": "OFF"})
        };
        client
            .publish_obj(&self.light.state_topic, &light_state)
            .await
    }
}

#[derive(Deserialize)]
pub struct IdAndSlot {
    id: String,
    slot: String,
}

#[derive(Deserialize, Debug)]
struct VibrantColorCommand {
    state: String,
    color: Option<DeviceColor>,
}

pub async fn mqtt_vibrant_color_command(
    Payload(payload): Payload<String>,
    Params(IdAndSlot { id, slot }): Params<IdAndSlot>,
    State(state): State<StateHandle>,
) -> anyhow::Result<()> {
    let slot: usize = slot.parse()?;
    let command: VibrantColorCommand = from_json(&payload)?;
    let device = state.resolve_device_for_part_control(&id).await?;
    log::info!("Vibrant color {} for {device}: {payload}", slot + 1);

    state
        .set_vibrant_slot(&device.id, slot, command.color, command.state != "OFF")
        .await?;

    // Show the change at once if the painting is what the device shows
    let painted = state
        .device_by_id(&device.id)
        .await
        .is_some_and(|d| d.active_scene_name() == Some(lan_parts::VIBRANT_EFFECT));
    if painted && device.device_state().is_none_or(|s| s.on) {
        state.device_lan_paint_vibrant(&device).await
    } else {
        state.notify_of_state_change(&device.id).await
    }
}

/// Removes an entity that an earlier version of ours registered with
/// Home Assistant, which would otherwise keep it as unavailable
pub struct RemovedEntity {
    integration: &'static str,
    unique_id: String,
}

impl RemovedEntity {
    pub fn new(device: &ServiceDevice, integration: &'static str, suffix: &str) -> Self {
        Self {
            integration,
            unique_id: format!("gv2mqtt-{id}-{suffix}", id = topic_safe_id(device)),
        }
    }
}

#[async_trait]
impl EntityInstance for RemovedEntity {
    async fn publish_config(&self, state: &StateHandle, client: &HassClient) -> anyhow::Result<()> {
        let disco = state.get_hass_disco_prefix().await;
        client
            .publish(
                format!("{disco}/{}/{}/config", self.integration, self.unique_id),
                "",
            )
            .await
    }

    async fn notify_state(&self, _client: &HassClient) -> anyhow::Result<()> {
        Ok(())
    }
}
