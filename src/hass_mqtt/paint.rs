//! Controls for what the segments of a light show as a whole, for those
//! models that we know to accept them via the LAN API; see
//! [`crate::lan_parts`].
use crate::hass_mqtt::base::{Device, EntityConfig, Origin};
use crate::hass_mqtt::instance::{publish_entity_config, EntityInstance};
use crate::hass_mqtt::switch::SwitchConfig;
use crate::lan_parts;
use crate::service::device::Device as ServiceDevice;
use crate::service::hass::{availability_topic, topic_safe_id, HassClient, IdParameter};
use crate::service::state::StateHandle;
use async_trait::async_trait;
use mosquitto_rs::router::{Params, Payload, State};
use serde::Serialize;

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
    let device = state.resolve_device_for_control(&id).await?;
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

/// <https://www.home-assistant.io/integrations/text.mqtt/>
#[derive(Serialize, Clone, Debug)]
pub struct TextConfig {
    #[serde(flatten)]
    pub base: EntityConfig,
    pub command_topic: String,
    pub state_topic: String,
}

/// Paints the whole device with a blend of a list of colors, which is
/// what the Govee app calls "Vibrant". The colors are given as text,
/// such as `#ff0000, #00ff00, #0000ff`.
pub struct VibrantText {
    text: TextConfig,
    device_id: String,
    state: StateHandle,
}

impl VibrantText {
    pub fn new(device: &ServiceDevice, state: &StateHandle) -> Self {
        let id = topic_safe_id(device);
        Self {
            text: TextConfig {
                base: EntityConfig {
                    availability_topic: availability_topic(),
                    name: Some("Vibrant Colors".to_string()),
                    device_class: None,
                    origin: Origin::default(),
                    device: Device::for_device(device),
                    unique_id: format!("gv2mqtt-{id}-vibrant"),
                    entity_category: None,
                    icon: Some("mdi:palette".to_string()),
                },
                command_topic: format!("gv2mqtt/vibrant/{id}/command"),
                state_topic: format!("gv2mqtt/vibrant/{id}/state"),
            },
            device_id: device.id.to_string(),
            state: state.clone(),
        }
    }
}

#[async_trait]
impl EntityInstance for VibrantText {
    async fn publish_config(&self, state: &StateHandle, client: &HassClient) -> anyhow::Result<()> {
        publish_entity_config("text", state, client, &self.text.base, &self.text).await
    }

    async fn notify_state(&self, client: &HassClient) -> anyhow::Result<()> {
        match self.state.lan_painted_colors(&self.device_id).await {
            Some(colors) => client.publish(&self.text.state_topic, colors).await,
            None => Ok(()),
        }
    }
}

pub async fn mqtt_vibrant_command(
    Payload(payload): Payload<String>,
    Params(IdParameter { id }): Params<IdParameter>,
    State(state): State<StateHandle>,
) -> anyhow::Result<()> {
    let colors = lan_parts::parse_colors(&payload)?;
    let device = state.resolve_device_for_control(&id).await?;
    let positions = lan_parts::paint_positions(&device.sku)
        .ok_or_else(|| anyhow::anyhow!("we don't know how to paint {device}"))?;
    log::info!("Vibrant colors for {device}: {payload}");

    if device.device_state().is_some_and(|s| !s.on) {
        state.device_light_power_on(&device, true).await?;
    }
    state
        .device_send_lan_packets(&device, lan_parts::paint_blend(&colors, positions))
        .await?;

    // The painting replaces any scene, and what the segments were set to
    state
        .device_mut(&device.sku, &device.id)
        .await
        .set_active_scene(None);
    state.forget_lan_segments(&device.id).await;
    state.set_lan_painted_colors(&device.id, &payload).await;
    state.notify_of_state_change(&device.id).await
}
