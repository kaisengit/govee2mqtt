use crate::hass_mqtt::base::{Device, EntityConfig, Origin};
use crate::hass_mqtt::instance::EntityInstance;
use crate::hass_mqtt::number::NumberConfig;
use crate::service::device::Device as ServiceDevice;
use crate::service::hass::{availability_topic, topic_safe_id, HassClient, IdParameter};
use crate::service::state::{StateHandle, DEFAULT_SPEED_PERCENT};
use crate::undoc_api::GoveeUndocumentedApi;
use anyhow::Context;
use async_trait::async_trait;
use mosquitto_rs::router::{Params, Payload, State};

/// Home Assistant shows a number entity as unknown when its state is this
/// (the default `payload_reset`). It ignores an empty state, which would
/// leave the previous value on display.
const UNKNOWN_NUMBER: &str = "None";

/// The "Effect Speed" number entity for lights that support scene
/// speed control.  The value is a percentage: 50 is the active scene's
/// default speed, and 0 and 100 go beyond its slowest and fastest
/// catalog options; see [`crate::scene_param::value_for_percent`].
pub struct EffectSpeedNumber {
    number: NumberConfig,
    device_id: String,
    state: StateHandle,
}

impl EffectSpeedNumber {
    /// Create the entity for the given device.  Returns `None` if
    /// none of the scenes for the device support speed control.
    pub async fn new(device: &ServiceDevice, state: &StateHandle) -> anyhow::Result<Option<Self>> {
        let categories = match GoveeUndocumentedApi::get_scenes_for_device(&device.sku).await {
            Ok(categories) => categories,
            Err(err) => {
                log::error!(
                    "Unable to list scenes for {device} to determine speed support: {err:#}"
                );
                return Ok(None);
            }
        };

        let supports_speed = categories.iter().any(|category| {
            category.scenes.iter().any(|scene| {
                scene
                    .light_effects
                    .iter()
                    .any(|effect| effect.speed_config().is_some())
            })
        });
        if !supports_speed {
            return Ok(None);
        }

        let id = topic_safe_id(device);
        let availability_topic = availability_topic();

        Ok(Some(Self {
            number: NumberConfig {
                base: EntityConfig {
                    availability_topic,
                    name: Some("Effect Speed".to_string()),
                    device_class: None,
                    origin: Origin::default(),
                    device: Device::for_device(device),
                    unique_id: format!("gv2mqtt-{id}-effect-speed"),
                    entity_category: None,
                    icon: Some("mdi:speedometer".to_string()),
                },
                command_topic: format!("gv2mqtt/effect-speed/{id}/command"),
                state_topic: Some(format!("gv2mqtt/effect-speed/{id}/state")),
                min: Some(0.),
                max: Some(100.),
                step: 1.,
                unit_of_measurement: Some("%"),
            },
            device_id: device.id.to_string(),
            state: state.clone(),
        }))
    }
}

#[async_trait]
impl EntityInstance for EffectSpeedNumber {
    async fn publish_config(&self, state: &StateHandle, client: &HassClient) -> anyhow::Result<()> {
        self.number.publish(state, client).await
    }

    async fn notify_state(&self, client: &HassClient) -> anyhow::Result<()> {
        let state_topic = self
            .number
            .state_topic
            .as_deref()
            .expect("effect speed has a state topic");

        let device = self
            .state
            .device_by_id(&self.device_id)
            .await
            .expect("device to exist");

        let Some(scene_name) = device.active_scene_name() else {
            // No active scene: report unknown
            client.publish(state_topic, UNKNOWN_NUMBER).await?;
            return Ok(());
        };
        let scene_name = scene_name.to_string();

        // Prefer the speed that we last set; otherwise a scene that
        // supports speed control is running at its default, which is 50%
        let percent = match device.active_scene_speed() {
            Some(percent) => Some(percent),
            None => match crate::undoc_api::find_scene_for_device(&device.sku, &scene_name).await {
                Ok(Some(scene)) if scene.speed.is_some() => Some(50),
                _ => None,
            },
        };

        match percent {
            Some(percent) => client.publish(state_topic, percent.to_string()).await?,
            // The active scene doesn't support speed control
            None => client.publish(state_topic, UNKNOWN_NUMBER).await?,
        }

        Ok(())
    }
}

/// HASS is requesting that the speed of the active scene be changed
pub async fn mqtt_effect_speed_command(
    Payload(value): Payload<f64>,
    Params(IdParameter { id }): Params<IdParameter>,
    State(state): State<StateHandle>,
) -> anyhow::Result<()> {
    log::info!("Effect speed for {id}: {value}%");
    if !(0.0..=100.0).contains(&value) {
        anyhow::bail!("invalid speed {value} for {id}");
    }
    let device = state.resolve_device_for_part_control(&id).await?;

    state
        .device_set_scene_speed(&device, value.round() as u8)
        .await
        .context("mqtt_effect_speed_command")?;

    Ok(())
}

/// The "Default Effect Speed" number entity: the effect speed that newly
/// selected scenes start at, as a percentage on the same scale as
/// [`EffectSpeedNumber`]. It is created alongside that entity.
pub struct DefaultEffectSpeedNumber {
    number: NumberConfig,
    device_id: String,
    state: StateHandle,
}

impl DefaultEffectSpeedNumber {
    pub fn new(device: &ServiceDevice, state: &StateHandle) -> Self {
        let id = topic_safe_id(device);

        Self {
            number: NumberConfig {
                base: EntityConfig {
                    availability_topic: availability_topic(),
                    name: Some("Default Effect Speed".to_string()),
                    device_class: None,
                    origin: Origin::default(),
                    device: Device::for_device(device),
                    unique_id: format!("gv2mqtt-{id}-default-effect-speed"),
                    entity_category: Some("config".to_string()),
                    icon: Some("mdi:speedometer-slow".to_string()),
                },
                command_topic: format!("gv2mqtt/default-effect-speed/{id}/command"),
                state_topic: Some(format!("gv2mqtt/default-effect-speed/{id}/state")),
                min: Some(0.),
                max: Some(100.),
                step: 1.,
                unit_of_measurement: Some("%"),
            },
            device_id: device.id.to_string(),
            state: state.clone(),
        }
    }
}

#[async_trait]
impl EntityInstance for DefaultEffectSpeedNumber {
    async fn publish_config(&self, state: &StateHandle, client: &HassClient) -> anyhow::Result<()> {
        self.number.publish(state, client).await
    }

    async fn notify_state(&self, client: &HassClient) -> anyhow::Result<()> {
        let percent = self
            .state
            .default_effect_speed(&self.device_id)
            .await
            .unwrap_or(DEFAULT_SPEED_PERCENT);
        self.number.notify_state(client, &percent.to_string()).await
    }
}

/// HASS is changing the speed that newly selected scenes start at
pub async fn mqtt_default_effect_speed_command(
    Payload(value): Payload<f64>,
    Params(IdParameter { id }): Params<IdParameter>,
    State(state): State<StateHandle>,
) -> anyhow::Result<()> {
    let device = state.resolve_device_read_only(&id).await?;
    log::info!("Default effect speed for {device}: {value}%");
    if !(0.0..=100.0).contains(&value) {
        anyhow::bail!("invalid speed {value} for {device}");
    }

    state
        .set_default_effect_speed(&device.id, value.round() as u8)
        .await
        .context("mqtt_default_effect_speed_command")?;
    state.notify_of_state_change(&device.id).await
}
