use crate::ble::{Base64HexBytes, SetHumidifierMode, SetHumidifierNightlightParams};
use crate::lan_api::{Client as LanClient, DeviceStatus as LanDeviceStatus, LanDevice};
use crate::lan_parts::{SegmentLevel, ZoneState};
use crate::platform_api::{DeviceCapability, DeviceType, GoveeApiClient};
use crate::service::coordinator::Coordinator;
use crate::service::device::Device;
use crate::service::hass::{topic_safe_id, HassClient};
use crate::service::iot::IotClient;
use crate::service::settings::Settings;
use crate::temperature::{TemperatureScale, TemperatureValue};
use crate::undoc_api::GoveeUndocumentedApi;
use anyhow::Context;
use serde_json::Value as JsonValue;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::{MappedMutexGuard, Mutex, MutexGuard, Semaphore};
use tokio::time::{sleep, Duration};

#[derive(Default)]
pub struct State {
    devices_by_id: Mutex<HashMap<String, Device>>,
    semaphore_by_id: Mutex<HashMap<String, Arc<Semaphore>>>,
    /// Counts the control requests made for each device, so that a
    /// brightness transition can tell when a newer request supersedes it.
    control_generation_by_id: Mutex<HashMap<String, u64>>,
    /// When each device was last asked to power off as a whole
    power_off_requested_by_id: Mutex<HashMap<String, Instant>>,
    /// When each device last received a command for it as a whole
    device_command_by_id: Mutex<HashMap<String, Instant>>,
    /// What we last asked of each segment that we control via the LAN API
    segment_levels: Mutex<HashMap<(String, u32), SegmentLevel>>,
    /// What we last asked of each zone that we control via the LAN API
    zone_states: Mutex<HashMap<(String, String), ZoneState>>,
    /// Whether we last switched the blending of segment colors on
    gradient_by_id: Mutex<HashMap<String, bool>>,
    lan_client: Mutex<Option<LanClient>>,
    platform_client: Mutex<Option<GoveeApiClient>>,
    undoc_client: Mutex<Option<GoveeUndocumentedApi>>,
    iot_client: Mutex<Option<IotClient>>,
    hass_client: Mutex<Option<HassClient>>,
    hass_discovery_prefix: Mutex<String>,
    temperature_scale: Mutex<TemperatureScale>,
    /// Loaded on first use
    settings: Mutex<Option<Settings>>,
}

pub type StateHandle = Arc<State>;

/// How long the "off" for a part of a device waits for an "off" for the
/// device itself that was sent at the same time
const PART_OFF_SETTLE: Duration = Duration::from_millis(500);
/// How long after a device was asked to power off we still consider
/// an "off" for one of its parts to belong to that request
const POWER_OFF_WINDOW: Duration = Duration::from_secs(10);
/// How long after a command for a device we still consider an "on" for
/// one of its parts to have been sent together with it
const PART_ON_WINDOW: Duration = Duration::from_secs(2);
/// How long a device is given to report that it has switched on or off
/// before it is asked again
const LAN_TURN_SETTLE: Duration = Duration::from_millis(1500);
/// The effect speed percentage that corresponds to a scene's own
/// default speed; see `scene_param::value_for_percent`
pub const DEFAULT_SPEED_PERCENT: u8 = 50;

impl State {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn set_temperature_scale(&self, scale: TemperatureScale) {
        *self.temperature_scale.lock().await = scale;
    }

    pub async fn get_temperature_scale(&self) -> TemperatureScale {
        *self.temperature_scale.lock().await
    }

    pub async fn set_hass_disco_prefix(&self, prefix: String) {
        *self.hass_discovery_prefix.lock().await = prefix;
    }

    pub async fn get_hass_disco_prefix(&self) -> String {
        self.hass_discovery_prefix.lock().await.to_string()
    }

    /// Returns a mutable version of the specified device, creating
    /// an entry for it if necessary.
    pub async fn device_mut(&self, sku: &str, id: &str) -> MappedMutexGuard<'_, Device> {
        let devices = self.devices_by_id.lock().await;
        MutexGuard::map(devices, |devices| {
            devices
                .entry(id.to_string())
                .or_insert_with(|| Device::new(sku, id))
        })
    }

    pub async fn devices(&self) -> Vec<Device> {
        self.devices_by_id.lock().await.values().cloned().collect()
    }

    /// Returns an immutable copy of the specified Device
    pub async fn device_by_id(&self, id: &str) -> Option<Device> {
        let devices = self.devices_by_id.lock().await;
        devices.get(id).cloned()
    }

    async fn semaphore_for_device(&self, device: &Device) -> Arc<Semaphore> {
        self.semaphore_by_id
            .lock()
            .await
            .entry(device.id.clone())
            .or_insert_with(|| Arc::new(Semaphore::new(1)))
            .clone()
    }

    pub async fn resolve_device_read_only(self: &Arc<Self>, label: &str) -> anyhow::Result<Device> {
        self.resolve_device(label)
            .await
            .ok_or_else(|| anyhow::anyhow!("device '{label}' not found"))
    }

    /// Resolve a device based on its label.
    /// Assuming the device is found, returns a Coordinator, which is a
    /// struct that ensures that only one task at a time can be processing
    /// control requests for a device.
    /// This method will not return until the calling task is permitted
    /// to proceed with its control attempt.
    pub async fn resolve_device_for_control(
        self: &Arc<Self>,
        label: &str,
    ) -> anyhow::Result<Coordinator> {
        let device = self
            .resolve_device(label)
            .await
            .ok_or_else(|| anyhow::anyhow!("device '{label}' not found"))?;

        // Advance the generation before waiting for the permit, so that
        // a running transition stops at its next step instead of making
        // this request wait for the whole transition to finish.
        let generation = {
            let mut generations = self.control_generation_by_id.lock().await;
            let generation = generations.entry(device.id.clone()).or_insert(0);
            *generation += 1;
            *generation
        };

        self.coordinate(device, generation).await
    }

    /// Resolve a device in order to control one of its parts or settings,
    /// such as a segment, a zone or the speed of its effects.
    /// Unlike `resolve_device_for_control`, this leaves a running
    /// transition of the device as a whole alone: Home Assistant sends a
    /// command for a group of lights to the device and to each of its
    /// parts, and those for the parts must not stop the transition that
    /// the one for the device has started.
    pub async fn resolve_device_for_part_control(
        self: &Arc<Self>,
        label: &str,
    ) -> anyhow::Result<Coordinator> {
        let device = self
            .resolve_device(label)
            .await
            .ok_or_else(|| anyhow::anyhow!("device '{label}' not found"))?;
        let generation = self
            .control_generation_by_id
            .lock()
            .await
            .get(&device.id)
            .copied()
            .unwrap_or(0);
        self.coordinate(device, generation).await
    }

    /// Records that a command for the device as a whole has arrived, and
    /// whether it asks the device to power off.
    /// Call this as soon as the command is known, before waiting for the
    /// device; see `part_on_belongs_to_device_command`.
    pub async fn note_device_command(&self, label: &str, off: bool) {
        if let Some(device) = self.resolve_device(label).await {
            {
                // A command other than "off" takes back an earlier "off"
                let mut requested = self.power_off_requested_by_id.lock().await;
                if off {
                    requested.insert(device.id.clone(), Instant::now());
                } else {
                    requested.remove(&device.id);
                }
            }
            self.device_command_by_id
                .lock()
                .await
                .insert(device.id, Instant::now());
        }
    }

    /// Whether an "on" for a part of a device, such as a segment or a
    /// zone, that doesn't say what to set it to was sent together with a
    /// command for the device itself, in which case the part must be
    /// left as it is.
    ///
    /// When Home Assistant switches on or toggles a group of lights, it
    /// sends that to the device and to each of its parts, in no
    /// particular order. The parts come back as they were when the device
    /// powers on, whereas acting on their "on" could power the device on
    /// when it was just switched off, or make the outcome depend on the
    /// order for parts that exclude one another.
    pub async fn part_on_belongs_to_device_command(&self, label: &str) -> bool {
        // Allow for the command for the device to arrive after this one
        sleep(PART_OFF_SETTLE).await;
        let Some(device) = self.resolve_device(label).await else {
            return false;
        };
        self.device_command_by_id
            .lock()
            .await
            .get(&device.id)
            .is_some_and(|at| at.elapsed() < PART_ON_WINDOW)
    }

    /// Resolve a device in order to switch off one of its parts, such as
    /// a segment or a zone.
    /// Returns None if the device as a whole is off or is being powered
    /// off, in which case the part must be left as it is.
    ///
    /// When Home Assistant turns off a group of lights, it sends "off" to
    /// the device and to each of its parts, in no particular order. If we
    /// acted on those for the parts, they would still be off when the
    /// device is next powered on.
    pub async fn resolve_device_for_part_off(
        self: &Arc<Self>,
        label: &str,
    ) -> anyhow::Result<Option<Coordinator>> {
        // Allow for the request for the device to arrive after this one
        sleep(PART_OFF_SETTLE).await;
        let coordinator = self.resolve_device_for_part_control(label).await?;

        let requested = self
            .power_off_requested_by_id
            .lock()
            .await
            .get(&coordinator.id)
            .copied();
        if requested.is_some_and(|at| at.elapsed() < POWER_OFF_WINDOW) {
            return Ok(None);
        }

        // Look at the current state, rather than that from before we
        // waited for our turn to control the device
        let is_off = self
            .device_by_id(&coordinator.id)
            .await
            .and_then(|device| device.device_state())
            .is_some_and(|state| !state.on);
        if is_off {
            return Ok(None);
        }

        Ok(Some(coordinator))
    }

    /// Resolve a device on behalf of a transition that was started by
    /// the control request identified by `generation`.
    /// Returns None if a newer control request has been made for the
    /// device since then, in which case the transition must stop.
    pub async fn resolve_device_for_transition(
        self: &Arc<Self>,
        id: &str,
        generation: u64,
    ) -> anyhow::Result<Option<Coordinator>> {
        let device = self
            .device_by_id(id)
            .await
            .ok_or_else(|| anyhow::anyhow!("device '{id}' not found"))?;
        let coordinator = self.coordinate(device, generation).await?;

        // Check only once we hold the permit: a newer request may have
        // arrived while we were waiting for it.
        let current = self.control_generation_by_id.lock().await.get(id).copied();
        if current != Some(generation) {
            return Ok(None);
        }
        Ok(Some(coordinator))
    }

    async fn coordinate(
        self: &Arc<Self>,
        device: Device,
        generation: u64,
    ) -> anyhow::Result<Coordinator> {
        let semaphore = self.semaphore_for_device(&device).await;
        let permit = semaphore.acquire_owned().await?;
        let (tx, rx) = tokio::sync::oneshot::channel();

        // Schedule a task that will poll the device a short
        // time after the Coordinator is dropped, to reconcile
        // any changed state
        let state = self.clone();
        let device_id = device.id.to_string();
        tokio::spawn(async move {
            let _ = rx.await;
            state.poll_after_control(device_id).await
        });

        Ok(Coordinator::new(device, generation, permit, tx))
    }

    /// Resolve a device using its name, computed name, id or label,
    /// ignoring case.
    pub async fn resolve_device(&self, label: &str) -> Option<Device> {
        let devices = self.devices_by_id.lock().await;

        // Try by id first
        if let Some(device) = devices.get(label) {
            return Some(device.clone());
        }

        for d in devices.values() {
            if d.name().eq_ignore_ascii_case(label)
                || d.id.eq_ignore_ascii_case(label)
                || topic_safe_id(d).eq_ignore_ascii_case(label)
                || d.ip_addr()
                    .map(|ip| ip.to_string().eq_ignore_ascii_case(label))
                    .unwrap_or(false)
                || d.computed_name().eq_ignore_ascii_case(label)
            {
                return Some(d.clone());
            }
        }

        None
    }

    pub async fn set_hass_client(&self, client: HassClient) {
        self.hass_client.lock().await.replace(client);
    }

    pub async fn get_hass_client(&self) -> Option<HassClient> {
        self.hass_client.lock().await.clone()
    }

    pub async fn set_iot_client(&self, client: IotClient) {
        self.iot_client.lock().await.replace(client);
    }

    pub async fn get_iot_client(&self) -> Option<IotClient> {
        self.iot_client.lock().await.clone()
    }

    pub async fn set_lan_client(&self, client: LanClient) {
        self.lan_client.lock().await.replace(client);
    }

    pub async fn get_lan_client(&self) -> Option<LanClient> {
        self.lan_client.lock().await.clone()
    }

    pub async fn set_platform_client(&self, client: GoveeApiClient) {
        self.platform_client.lock().await.replace(client);
    }

    pub async fn get_platform_client(&self) -> Option<GoveeApiClient> {
        self.platform_client.lock().await.clone()
    }

    pub async fn set_undoc_client(&self, client: GoveeUndocumentedApi) {
        self.undoc_client.lock().await.replace(client);
    }

    #[allow(dead_code)]
    pub async fn get_undoc_client(&self) -> Option<GoveeUndocumentedApi> {
        self.undoc_client.lock().await.clone()
    }

    pub async fn poll_iot_api(self: &Arc<Self>, device: &Device) -> anyhow::Result<bool> {
        if let Some(iot) = self.get_iot_client().await {
            if let Some(info) = device.undoc_device_info.clone() {
                if iot.is_device_compatible(&info.entry) {
                    let device_state = device.device_state();
                    log::info!("requesting update via IoT MQTT {device} {device_state:?}");
                    match iot
                        .request_status_update(&info.entry)
                        .await
                        .context("iot.request_status_update")
                    {
                        Err(err) => {
                            log::error!("Failed: {err:#}");
                        }
                        Ok(()) => {
                            // The response will come in async via the mqtt loop in iot.rs
                            // However, if the device is offline, nothing will change our state.
                            // Let's explicitly mark the device as having been polled so that
                            // we don't keep sending a request every minute.
                            self.device_mut(&device.sku, &device.id)
                                .await
                                .set_last_polled();

                            return Ok(true);
                        }
                    }
                }
            }
        }
        Ok(false)
    }

    pub async fn poll_platform_api(self: &Arc<Self>, device: &Device) -> anyhow::Result<bool> {
        if let Some(client) = self.get_platform_client().await {
            if let DeviceType::Other(other) = &device.device_type() {
                // Cannot poll an unknown device
                // <https://github.com/wez/govee2mqtt/issues/391>
                // <https://github.com/wez/govee2mqtt/issues/501>
                // <https://github.com/wez/govee2mqtt/issues/394>
                log::trace!("device {device} cannot be polled because it has type Other: {other}");
                return Ok(false);
            }

            let device_state = device.device_state();
            log::info!("requesting update via Platform API {device} {device_state:?}");
            if let Some(info) = &device.http_device_info {
                let http_state = client
                    .get_device_state(info)
                    .await
                    .context("get_device_state")?;
                log::trace!("updated state for {device}");

                {
                    let mut device = self.device_mut(&device.sku, &device.id).await;
                    device.set_http_device_state(http_state);
                    device.set_last_polled();
                }
                self.notify_of_state_change(&device.id)
                    .await
                    .context("state.notify_of_state_change")?;
                return Ok(true);
            }
        } else {
            log::trace!(
                "device {device} wanted a status update, but there is no platform client available"
            );
        }
        Ok(false)
    }

    async fn poll_lan_api<F: Fn(&LanDeviceStatus) -> bool>(
        self: &Arc<Self>,
        device: &LanDevice,
        acceptor: F,
    ) -> anyhow::Result<()> {
        self.poll_lan_api_for(device, acceptor, Duration::from_secs(5))
            .await?;
        Ok(())
    }

    /// Polls the device until it reports a status that `acceptor` is
    /// satisfied with, for at most `timeout`. Returns whether it did.
    async fn poll_lan_api_for<F: Fn(&LanDeviceStatus) -> bool>(
        self: &Arc<Self>,
        device: &LanDevice,
        acceptor: F,
        timeout: Duration,
    ) -> anyhow::Result<bool> {
        match self.get_lan_client().await {
            Some(client) => {
                let deadline = Instant::now() + timeout;
                let mut accepted = false;
                while Instant::now() <= deadline {
                    let status = client.query_status(device).await?;
                    accepted = (acceptor)(&status);
                    self.device_mut(&device.sku, &device.device)
                        .await
                        .set_lan_device_status(status);
                    if accepted {
                        break;
                    }
                    sleep(Duration::from_millis(100)).await;
                }
                self.notify_of_state_change(&device.device).await?;
                Ok(accepted)
            }
            None => anyhow::bail!("no lan client"),
        }
    }

    /// Switches a device on or off via the LAN API.
    ///
    /// The request is a single datagram that the device doesn't
    /// acknowledge, and now and then one has no effect, most noticeably
    /// when several devices are switched at once. The device does report
    /// its power state though, so we ask again until it has changed.
    async fn lan_turn(
        self: &Arc<Self>,
        device: &Device,
        lan_dev: &LanDevice,
        on: bool,
    ) -> anyhow::Result<()> {
        const ATTEMPTS: usize = 3;
        for attempt in 1..=ATTEMPTS {
            lan_dev.send_turn(on).await?;
            let timeout = if attempt < ATTEMPTS {
                LAN_TURN_SETTLE
            } else {
                Duration::from_secs(5)
            };
            if self
                .poll_lan_api_for(lan_dev, |status| status.on == on, timeout)
                .await?
            {
                return Ok(());
            }
            if attempt < ATTEMPTS {
                log::warn!(
                    "{device} still reports power {} after being switched {}; \
                     sending the request again (attempt {} of {ATTEMPTS})",
                    if on { "off" } else { "on" },
                    if on { "on" } else { "off" },
                    attempt + 1
                );
            }
        }
        log::warn!(
            "{device} did not switch {} after {ATTEMPTS} attempts",
            if on { "on" } else { "off" }
        );
        Ok(())
    }

    pub async fn device_control<V: Into<JsonValue>>(
        self: &Arc<Self>,
        device: &Device,
        capability: &DeviceCapability,
        value: V,
    ) -> anyhow::Result<()> {
        let value: JsonValue = value.into();
        if let Some(client) = self.get_platform_client().await {
            if let Some(info) = &device.http_device_info {
                log::info!("Using Platform API to send {value:?} control to {device}");
                client.control_device(info, capability, value).await?;
                return Ok(());
            }
        }

        anyhow::bail!("Unable to use Platform API to control {device}");
    }

    pub async fn device_light_power_on(
        self: &Arc<Self>,
        device: &Device,
        on: bool,
    ) -> anyhow::Result<()> {
        if self
            .try_humidifier_set_nightlight(device, |p| p.on = on)
            .await?
        {
            return Ok(());
        }

        let instance_name = device
            .get_light_power_toggle_instance_name()
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Don't know how to toggle just the light portion of {device}. \
                     Please share the device metadata and state if you report this issue"
                )
            })?;

        if let Some(lan_dev) = &device.lan_device {
            log::info!("Using LAN API to set {device} light power state");
            self.lan_turn(device, lan_dev, on).await?;
            return Ok(());
        }

        if device.iot_api_supported() {
            if let Some(iot) = self.get_iot_client().await {
                if let Some(info) = &device.undoc_device_info {
                    log::info!("Using IoT API to set {device} light power state");
                    iot.set_power_state(&info.entry, on).await?;
                    return Ok(());
                }
            }
        }

        if let Some(client) = self.get_platform_client().await {
            if let Some(info) = &device.http_device_info {
                log::info!("Using Platform API to set {device} light {instance_name} state");
                client.set_toggle_state(info, instance_name, on).await?;
                return Ok(());
            }
        }

        anyhow::bail!("Unable to control light power state for {device}");
    }

    pub async fn device_power_on(
        self: &Arc<Self>,
        device: &Device,
        on: bool,
    ) -> anyhow::Result<()> {
        if let Some(lan_dev) = &device.lan_device {
            log::info!("Using LAN API to set {device} power state");
            self.lan_turn(device, lan_dev, on).await?;
            return Ok(());
        }

        if device.iot_api_supported() {
            if let Some(iot) = self.get_iot_client().await {
                if let Some(info) = &device.undoc_device_info {
                    log::info!("Using IoT API to set {device} power state");
                    iot.set_power_state(&info.entry, on).await?;
                    return Ok(());
                }
            }
        }

        if let Some(client) = self.get_platform_client().await {
            if let Some(info) = &device.http_device_info {
                log::info!("Using Platform API to set {device} power state");
                client.set_power_state(info, on).await?;
                return Ok(());
            }
        }

        anyhow::bail!("Unable to control power state for {device}");
    }

    pub async fn device_set_brightness(
        self: &Arc<Self>,
        device: &Device,
        percent: u8,
    ) -> anyhow::Result<()> {
        if self
            .try_humidifier_set_nightlight(device, |p| {
                p.brightness = percent;
                p.on = true;
            })
            .await?
        {
            return Ok(());
        }

        if let Some(lan_dev) = &device.lan_device {
            log::info!("Using LAN API to set {device} brightness");
            lan_dev.send_brightness(percent).await?;
            self.poll_lan_api(lan_dev, |status| status.brightness == percent)
                .await?;
            return Ok(());
        }

        if device.iot_api_supported() {
            if let Some(iot) = self.get_iot_client().await {
                if let Some(info) = &device.undoc_device_info {
                    log::info!("Using IoT API to set {device} brightness");
                    iot.set_brightness(&info.entry, percent).await?;
                    return Ok(());
                }
            }
        }

        if let Some(client) = self.get_platform_client().await {
            if let Some(info) = &device.http_device_info {
                log::info!("Using Platform API to set {device} brightness");
                client.set_brightness(info, percent).await?;
                return Ok(());
            }
        }
        anyhow::bail!("Unable to control brightness for {device}");
    }

    pub async fn device_set_color_temperature(
        self: &Arc<Self>,
        device: &Device,
        kelvin: u32,
    ) -> anyhow::Result<()> {
        if let Some(lan_dev) = &device.lan_device {
            log::info!("Using LAN API to set {device} color temperature");
            lan_dev.send_color_temperature_kelvin(kelvin).await?;
            self.poll_lan_api(lan_dev, |status| status.color_temperature_kelvin == kelvin)
                .await?;
            self.device_mut(&device.sku, &device.id)
                .await
                .set_active_scene(None);
            return Ok(());
        }

        if device.iot_api_supported() {
            if let Some(iot) = self.get_iot_client().await {
                if let Some(info) = &device.undoc_device_info {
                    log::info!("Using IoT API to set {device} color temperature");
                    iot.set_color_temperature(&info.entry, kelvin).await?;
                    return Ok(());
                }
            }
        }

        if let Some(client) = self.get_platform_client().await {
            if let Some(info) = &device.http_device_info {
                log::info!("Using Platform API to set {device} color temperature");
                client.set_color_temperature(info, kelvin).await?;
                self.device_mut(&device.sku, &device.id)
                    .await
                    .set_active_scene(None);
                return Ok(());
            }
        }
        anyhow::bail!("Unable to control color temperature for {device}");
    }

    // FIXME: this function probably shouldn't exist here
    async fn try_humidifier_set_nightlight<F: Fn(&mut SetHumidifierNightlightParams)>(
        self: &Arc<Self>,
        device: &Device,
        apply: F,
    ) -> anyhow::Result<bool> {
        let mut params: SetHumidifierNightlightParams =
            device.nightlight_state.unwrap_or_default().into();
        (apply)(&mut params);

        if let Ok(command) = Base64HexBytes::encode_for_sku(&device.sku, &params) {
            if let Some(iot) = self.get_iot_client().await {
                if let Some(info) = &device.undoc_device_info {
                    log::info!("Using IoT API to set {device} color");
                    iot.send_real(&info.entry, command.base64()).await?;
                    return Ok(true);
                }
            }
        }

        Ok(false)
    }

    pub async fn humidifier_set_parameter(
        self: &Arc<Self>,
        device: &Device,
        work_mode: i64,
        value: i64,
    ) -> anyhow::Result<()> {
        if let Ok(command) = Base64HexBytes::encode_for_sku(
            &device.sku,
            &SetHumidifierMode {
                mode: work_mode as u8,
                param: value as u8,
            },
        ) {
            if let Some(iot) = self.get_iot_client().await {
                if let Some(info) = &device.undoc_device_info {
                    iot.send_real(&info.entry, command.base64()).await?;
                    return Ok(());
                }
            }
        }

        if let Some(client) = self.get_platform_client().await {
            if let Some(info) = &device.http_device_info {
                client.set_work_mode(info, work_mode, value).await?;
                return Ok(());
            }
        }
        anyhow::bail!("Unable to control humidifier parameter work_mode={work_mode} for {device}");
    }

    pub async fn device_set_color_rgb(
        self: &Arc<Self>,
        device: &Device,
        r: u8,
        g: u8,
        b: u8,
    ) -> anyhow::Result<()> {
        if self
            .try_humidifier_set_nightlight(device, |p| {
                p.r = r;
                p.g = g;
                p.b = b;
                p.on = true;
            })
            .await?
        {
            return Ok(());
        }

        if let Some(lan_dev) = &device.lan_device {
            let color = crate::lan_api::DeviceColor { r, g, b };
            log::info!("Using LAN API to set {device} color");
            lan_dev.send_color_rgb(color).await?;
            self.poll_lan_api(lan_dev, |status| status.color == color)
                .await?;
            self.device_mut(&device.sku, &device.id)
                .await
                .set_active_scene(None);
            return Ok(());
        }

        if device.iot_api_supported() {
            if let Some(iot) = self.get_iot_client().await {
                if let Some(info) = &device.undoc_device_info {
                    log::info!("Using IoT API to set {device} color");
                    iot.set_color_rgb(&info.entry, r, g, b).await?;
                    return Ok(());
                }
            }
        }

        if let Some(client) = self.get_platform_client().await {
            if let Some(info) = &device.http_device_info {
                log::info!("Using Platform API to set {device} color");
                client.set_color_rgb(info, r, g, b).await?;
                self.device_mut(&device.sku, &device.id)
                    .await
                    .set_active_scene(None);
                return Ok(());
            }
        }
        anyhow::bail!("Unable to control color for {device}");
    }

    pub async fn poll_after_control(self: &Arc<Self>, id: String) {
        let Some(device) = self.device_by_id(&id).await else {
            return;
        };

        let iot_available = self.get_iot_client().await.is_some();

        if device.pollable_via_iot() && iot_available {
            return;
        }
        if device.pollable_via_lan() {
            return;
        }

        // Add a slight delay, as the status returned
        // by the platform API isn't guaranteed to be
        // coherent with the command we just issued
        // right away :-/
        sleep(Duration::from_secs(5)).await;

        log::info!("Polling {device} to get latest state after control");
        if let Err(err) = self.poll_platform_api(&device).await {
            log::error!("Polling {device} failed: {err:#}");
        }
    }

    pub async fn device_list_scenes(&self, device: &Device) -> anyhow::Result<Vec<String>> {
        // TODO: some plumbing to maintain offline scene controls for preferred-LAN control
        if let Some(client) = self.get_platform_client().await {
            if let Some(info) = &device.http_device_info {
                return Ok(sort_and_dedup_scenes(client.list_scene_names(info).await?));
            }
        }

        if let Ok(categories) = GoveeUndocumentedApi::get_scenes_for_device(&device.sku).await {
            let mut names = vec![];
            for cat in categories {
                for scene in cat.scenes {
                    for effect in scene.light_effects {
                        if effect.scene_code != 0 {
                            names.push(scene.scene_name);
                            break;
                        }
                    }
                }
            }
            return Ok(sort_and_dedup_scenes(names));
        }

        log::trace!("Platform API unavailable: Don't know how to list scenes for {device}");

        Ok(vec![])
    }

    pub async fn device_set_target_temperature(
        self: &Arc<Self>,
        device: &Device,
        instance_name: &str,
        target: TemperatureValue,
    ) -> anyhow::Result<()> {
        if let Some(client) = self.get_platform_client().await {
            if let Some(info) = &device.http_device_info {
                log::info!("Using Platform API to set {device} target temperature to {target}");
                client
                    .set_target_temperature(info, instance_name, target)
                    .await?;
                return Ok(());
            }
        }

        anyhow::bail!("Unable to set temperature for {device}");
    }

    pub async fn device_set_scene(
        self: &Arc<Self>,
        device: &Device,
        scene: &str,
    ) -> anyhow::Result<()> {
        if scene == crate::lan_parts::VIBRANT_EFFECT
            && device.lan_device.is_some()
            && crate::lan_parts::paint_positions(&device.sku).is_some()
        {
            return self.device_lan_paint_vibrant(device).await;
        }

        // TODO: some plumbing to maintain offline scene controls for preferred-LAN control
        let avoid_platform_api = device.avoid_platform_api();

        if !avoid_platform_api {
            if let Some(client) = self.get_platform_client().await {
                if let Some(info) = &device.http_device_info {
                    log::info!("Using Platform API to set {device} to scene {scene}");
                    client.set_scene_by_name(info, scene).await?;
                    self.device_mut(&device.sku, &device.id)
                        .await
                        .set_active_scene(Some(scene));
                    return Ok(());
                }
            }
        }

        if let Some(lan_dev) = &device.lan_device {
            log::info!("Using LAN API to set {device} to scene {scene}");

            // Start the scene at the speed chosen in Home Assistant, if
            // that differs from its default speed and the scene has one
            let mut speed = None;
            if let Some(percent) = self
                .default_effect_speed(&device.id)
                .await
                .filter(|percent| *percent != DEFAULT_SPEED_PERCENT)
            {
                match crate::undoc_api::find_scene_for_device(&device.sku, scene).await {
                    Ok(effect) => {
                        if effect.is_some_and(|effect| effect.speed.is_some()) {
                            speed = Some(percent);
                        }
                    }
                    Err(err) => log::warn!(
                        "Unable to look up the speed of scene {scene} for {device}, \
                         starting it at its default speed: {err:#}"
                    ),
                }
            }

            if let Some(percent) = speed {
                log::info!("Starting scene {scene} for {device} at {percent}% speed");
                if let Err(err) = lan_dev
                    .set_scene_by_name_with_speed(
                        scene,
                        Some(crate::scene_param::SceneSpeed::Percent(percent)),
                    )
                    .await
                {
                    // Not every scene that says it has a speed is in a
                    // form that we know how to change the speed of
                    log::warn!(
                        "Unable to start scene {scene} for {device} at {percent}% speed, \
                         starting it at its default speed: {err:#}"
                    );
                    speed = None;
                }
            }
            if speed.is_none() {
                lan_dev.set_scene_by_name(scene).await?;
            }

            {
                let mut device = self.device_mut(&device.sku, &device.id).await;
                device.set_active_scene(Some(scene));
                device.set_active_scene_speed(speed);
            }
            // The LAN API has no notion of the scene, so nothing else
            // will prompt us to report it and the speed of the new scene
            self.notify_of_state_change(&device.id).await?;
            return Ok(());
        }

        anyhow::bail!("Unable to set scene for {device}");
    }

    /// Applies a speed percentage (0-100, 50 being the scene's default
    /// speed) to the currently active scene.
    ///
    /// The Govee Platform API doesn't have a way to control scene
    /// speed, so this sends the scene with the patched speed
    /// parameters via LAN, falling back to the IoT API.
    pub async fn device_set_scene_speed(
        self: &Arc<Self>,
        device: &Device,
        percent: u8,
    ) -> anyhow::Result<()> {
        let speed = crate::scene_param::SceneSpeed::Percent(percent);
        let scene_name = device
            .active_scene_name()
            .ok_or_else(|| anyhow::anyhow!("No active scene to apply speed to for {device}"))?
            .to_string();

        if let Some(lan_dev) = &device.lan_device {
            log::info!("Using LAN API to set {device} scene {scene_name} speed to {percent}%");
            lan_dev
                .set_scene_by_name_with_speed(&scene_name, Some(speed))
                .await?;
        } else if let Some(iot) = self.get_iot_client().await {
            let info = device
                .undoc_device_info
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("No IoT device info for {device}"))?;
            let commands =
                crate::undoc_api::scene_commands_for_device(&device.sku, &scene_name, Some(speed))
                    .await?
                    .ok_or_else(|| {
                        anyhow::anyhow!("Unable to find scene {scene_name} for {device}")
                    })?;
            log::info!("Using IoT API to set {device} scene {scene_name} speed to {percent}%");
            iot.send_real(&info.entry, commands).await?;
        } else {
            anyhow::bail!(
                "Unable to set scene speed for {device}: neither LAN nor IoT is available"
            );
        }

        self.device_mut(&device.sku, &device.id)
            .await
            .set_active_scene_speed(Some(percent));
        self.notify_of_state_change(&device.id).await?;

        Ok(())
    }

    /// Sends BLE-style packets to the device via the LAN API.
    /// Each packet is padded and has its checksum applied.
    pub async fn device_send_lan_packets(
        &self,
        device: &Device,
        packets: Vec<Vec<u8>>,
    ) -> anyhow::Result<()> {
        let lan_dev = device
            .lan_device
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("{device} is not available via the LAN API"))?;

        let encoded: Vec<String> = packets
            .into_iter()
            .flat_map(|packet| Base64HexBytes::with_bytes(packet).base64())
            .collect();
        log::info!("Using LAN API to send {encoded:?} to {device}");
        lan_dev.send_real(encoded).await
    }

    /// The effect speed (0-100%) that newly selected scenes start at,
    /// if one has been chosen for the device
    pub async fn default_effect_speed(&self, device_id: &str) -> Option<u8> {
        let mut settings = self.settings.lock().await;
        settings
            .get_or_insert_with(|| Settings::load(&crate::cache::settings_file_name()))
            .default_effect_speed
            .get(device_id)
            .copied()
    }

    pub async fn set_default_effect_speed(
        &self,
        device_id: &str,
        percent: u8,
    ) -> anyhow::Result<()> {
        let path = crate::cache::settings_file_name();
        let mut settings = self.settings.lock().await;
        let settings = settings.get_or_insert_with(|| Settings::load(&path));
        settings
            .default_effect_speed
            .insert(device_id.to_string(), percent.min(100));
        settings.save(&path)
    }

    /// Applies a Home Assistant light command to a segment of a device
    /// via the LAN API
    pub async fn device_lan_segment_command(
        self: &Arc<Self>,
        device: &Device,
        segment: u32,
        on: bool,
        color: Option<crate::lan_api::DeviceColor>,
        brightness: Option<u8>,
        kelvin: Option<u32>,
    ) -> anyhow::Result<()> {
        let key = (device.id.clone(), segment);
        let previous = self.segment_levels.lock().await.get(&key).copied();

        let (packets, level) =
            crate::lan_parts::segment_command(segment, previous, on, color, brightness, kelvin);
        if !packets.is_empty() {
            self.device_send_lan_packets(device, packets).await?;
            // Setting a segment ends a running scene
            self.device_mut(&device.sku, &device.id)
                .await
                .set_active_scene(None);
        }
        self.segment_levels.lock().await.insert(key, level);
        self.notify_of_state_change(&device.id).await
    }

    /// Makes the segments of a device that we control via the LAN API
    /// uniform again, after the device as a whole has been given a new
    /// color or brightness: they are set to full brightness relative to
    /// the device, and if `color` is set, to that color.
    /// `kelvin` is the color temperature that the device was given
    /// instead of a color, which the segments then have as well.
    pub async fn device_lan_reset_segments(
        self: &Arc<Self>,
        device: &Device,
        count: u32,
        color: Option<crate::lan_api::DeviceColor>,
        kelvin: Option<u32>,
    ) -> anyhow::Result<()> {
        self.device_send_lan_packets(device, crate::lan_parts::reset_segments(count, color))
            .await?;

        let segments_have_kelvin = crate::lan_parts::segments_have_color_temperature(&device.sku);
        let mut levels = self.segment_levels.lock().await;
        for segment in 0..count {
            let key = (device.id.clone(), segment);
            // Keep the color that we know a segment to have when the
            // device was only given a new brightness
            let previous = levels.get(&key).copied();
            let mut level = SegmentLevel::reset(previous.and_then(|level| level.color));
            level.kelvin = previous.and_then(|level| level.kelvin);
            match kelvin {
                Some(kelvin) if !segments_have_kelvin => {
                    // The segments have that white now, but only have
                    // a color to say so with
                    level.color = Some(crate::lan_parts::kelvin_color(kelvin));
                    level.kelvin = None;
                }
                _ => level.set_color(color, kelvin),
            }
            levels.insert(key, level);
        }
        drop(levels);

        // The same goes for the zones that are made up of segments
        let mut zones = self.zone_states.lock().await;
        for zone in crate::lan_parts::zones(&device.sku) {
            if zone.segments().is_none() {
                continue;
            }
            if let Some(state) = zones.get_mut(&(device.id.clone(), zone.id.to_string())) {
                if let Some(kelvin) = kelvin {
                    state.color_temp = Some(crate::service::hass::kelvin_to_mired(kelvin));
                    state.color = None;
                } else if color.is_some() {
                    state.color = color;
                    state.color_temp = None;
                }
                state.brightness = Some(100);
            }
        }
        Ok(())
    }

    /// Records that the segments in `mask` have been given a color,
    /// color temperature or brightness other than through
    /// `device_lan_segment_command`
    pub async fn note_lan_segments_set(
        &self,
        device_id: &str,
        mask: u32,
        color: Option<crate::lan_api::DeviceColor>,
        kelvin: Option<u32>,
        brightness: Option<u8>,
    ) {
        if color.is_none() && kelvin.is_none() && brightness.is_none() {
            return;
        }
        let mut levels = self.segment_levels.lock().await;
        for segment in (0..24).filter(|segment| mask & (1 << segment) != 0) {
            let level = levels
                .entry((device_id.to_string(), segment))
                .or_insert(SegmentLevel::reset(None));
            level.set_color(color, kelvin);
            if let Some(brightness) = brightness {
                level.brightness = brightness.max(1);
                level.off = false;
            }
        }
    }

    /// Forgets what we set the segments of a device to, because
    /// something else now decides what they show
    pub async fn forget_lan_segments(&self, device_id: &str) {
        self.segment_levels
            .lock()
            .await
            .retain(|(id, _), _| id != device_id);
    }

    /// Whether we last switched the blending of segment colors on, if
    /// we have switched it at all
    pub async fn lan_gradient(&self, device_id: &str) -> Option<bool> {
        self.gradient_by_id.lock().await.get(device_id).copied()
    }

    pub async fn set_lan_gradient(&self, device_id: &str, on: bool) {
        self.gradient_by_id
            .lock()
            .await
            .insert(device_id.to_string(), on);
    }

    /// The colors that the "Vibrant" effect blends for the device
    pub async fn vibrant_slots(&self, device_id: &str) -> Vec<crate::lan_parts::VibrantSlot> {
        let mut settings = self.settings.lock().await;
        let mut slots = settings
            .get_or_insert_with(|| Settings::load(&crate::cache::settings_file_name()))
            .vibrant_colors
            .get(device_id)
            .cloned()
            .unwrap_or_default();
        let defaults = crate::lan_parts::default_vibrant_slots();
        slots.truncate(defaults.len());
        let missing = defaults.into_iter().skip(slots.len());
        slots.extend(missing);
        slots
    }

    /// Changes one of the colors that the "Vibrant" effect blends.
    /// The last one that is on stays on, as there is no painting
    /// without a color.
    pub async fn set_vibrant_slot(
        &self,
        device_id: &str,
        index: usize,
        color: Option<crate::lan_api::DeviceColor>,
        on: bool,
    ) -> anyhow::Result<()> {
        let mut slots = self.vibrant_slots(device_id).await;
        let slot = slots
            .get_mut(index)
            .ok_or_else(|| anyhow::anyhow!("there is no vibrant color {}", index + 1))?;
        if let Some(color) = color {
            slot.color = color;
        }
        slot.on = on;
        if !slots.iter().any(|slot| slot.on) {
            slots[index].on = true;
        }

        let path = crate::cache::settings_file_name();
        let mut settings = self.settings.lock().await;
        let settings = settings.get_or_insert_with(|| Settings::load(&path));
        settings.vibrant_colors.insert(device_id.to_string(), slots);
        settings.save(&path)
    }

    /// Paints the device with a blend of its vibrant colors, which is
    /// then its active effect
    pub async fn device_lan_paint_vibrant(self: &Arc<Self>, device: &Device) -> anyhow::Result<()> {
        let positions = crate::lan_parts::paint_order(&device.sku)
            .ok_or_else(|| anyhow::anyhow!("we don't know how to paint {device}"))?;
        let colors: Vec<_> = self
            .vibrant_slots(&device.id)
            .await
            .into_iter()
            .filter(|slot| slot.on)
            .map(|slot| slot.color)
            .collect();
        log::info!("Painting {device} with a blend of {} colors", colors.len());

        if device.device_state().is_some_and(|s| !s.on) {
            self.device_light_power_on(device, true).await?;
        }
        self.device_send_lan_packets(device, crate::lan_parts::paint_blend(&colors, &positions))
            .await?;

        // The painting replaces what the segments were set to
        self.forget_lan_segments(&device.id).await;
        self.device_mut(&device.sku, &device.id)
            .await
            .set_active_scene(Some(crate::lan_parts::VIBRANT_EFFECT));
        self.notify_of_state_change(&device.id).await
    }

    /// What we last set a segment of a device to, if we know
    pub async fn lan_segment_level(&self, device_id: &str, segment: u32) -> Option<SegmentLevel> {
        self.segment_levels
            .lock()
            .await
            .get(&(device_id.to_string(), segment))
            .copied()
    }

    /// What we last set a zone of a device to, if we know
    pub async fn lan_zone_state(&self, device_id: &str, zone: &str) -> Option<ZoneState> {
        self.zone_states
            .lock()
            .await
            .get(&(device_id.to_string(), zone.to_string()))
            .copied()
    }

    /// Records what we have just asked of a zone of a device
    pub async fn update_lan_zone_state<F: FnOnce(&mut ZoneState)>(
        &self,
        device_id: &str,
        zone: &str,
        apply: F,
    ) {
        let mut states = self.zone_states.lock().await;
        apply(
            states
                .entry((device_id.to_string(), zone.to_string()))
                .or_default(),
        );
    }

    // Take care not to call this while you hold a mutable device
    // reference, as that will deadlock!
    pub async fn notify_of_state_change(self: &Arc<Self>, device_id: &str) -> anyhow::Result<()> {
        let Some(canonical_device) = self.device_by_id(device_id).await else {
            anyhow::bail!("cannot find device {device_id}!?");
        };

        if let Some(hass) = self.get_hass_client().await {
            hass.advise_hass_of_light_state(&canonical_device, self)
                .await?;
        }

        Ok(())
    }
}

pub fn sort_and_dedup_scenes(mut scenes: Vec<String>) -> Vec<String> {
    scenes.sort_by_key(|s| s.to_ascii_lowercase());
    scenes.dedup();
    scenes
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "AA:BB:CC:DD:EE:FF:00:11";

    async fn state_with_device() -> StateHandle {
        let state = Arc::new(State::new());
        drop(state.device_mut("H6022", ID).await);
        state
    }

    #[tokio::test]
    async fn newer_control_request_supersedes_transition() {
        let state = state_with_device().await;
        let generation = state
            .resolve_device_for_control(ID)
            .await
            .unwrap()
            .control_generation();

        // The steps of a transition do not supersede the transition itself
        for _ in 0..2 {
            assert!(state
                .resolve_device_for_transition(ID, generation)
                .await
                .unwrap()
                .is_some());
        }

        drop(state.resolve_device_for_control(ID).await.unwrap());
        assert!(state
            .resolve_device_for_transition(ID, generation)
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn part_off_is_skipped_while_device_powers_off() {
        let state = state_with_device().await;
        assert!(state
            .resolve_device_for_part_off(ID)
            .await
            .unwrap()
            .is_some());

        state.note_device_command(ID, true).await;
        assert!(state
            .resolve_device_for_part_off(ID)
            .await
            .unwrap()
            .is_none());

        // Switching the device on again takes the "off" back
        state.note_device_command(ID, false).await;
        assert!(state
            .resolve_device_for_part_off(ID)
            .await
            .unwrap()
            .is_some());
    }

    #[tokio::test]
    async fn part_command_leaves_transition_running() {
        let state = state_with_device().await;
        let generation = state
            .resolve_device_for_control(ID)
            .await
            .unwrap()
            .control_generation();

        drop(state.resolve_device_for_part_control(ID).await.unwrap());
        drop(state.resolve_device_for_part_off(ID).await.unwrap());
        assert!(state
            .resolve_device_for_transition(ID, generation)
            .await
            .unwrap()
            .is_some());
    }

    #[tokio::test]
    async fn part_on_is_skipped_right_after_a_device_command() {
        let state = state_with_device().await;
        assert!(!state.part_on_belongs_to_device_command(ID).await);

        state.note_device_command(ID, false).await;
        assert!(state.part_on_belongs_to_device_command(ID).await);

        sleep(PART_ON_WINDOW).await;
        assert!(!state.part_on_belongs_to_device_command(ID).await);
    }

    #[tokio::test]
    async fn zone_state_is_unknown_until_set() {
        let state = state_with_device().await;
        assert_eq!(state.lan_zone_state(ID, "ripple").await, None);

        state
            .update_lan_zone_state(ID, "ripple", |zone| {
                zone.on = true;
                zone.brightness = Some(40);
            })
            .await;
        state
            .update_lan_zone_state(ID, "ripple", |zone| zone.on = false)
            .await;
        assert_eq!(
            state.lan_zone_state(ID, "ripple").await,
            Some(ZoneState {
                on: false,
                brightness: Some(40),
                ..Default::default()
            })
        );
        assert_eq!(state.lan_zone_state(ID, "lower").await, None);
    }

    /// A control request must not have to wait for a transition to finish:
    /// it gets the device as soon as the step that is in flight completes,
    /// and the transition stops rather than carrying on afterwards.
    #[tokio::test]
    async fn waiting_control_request_stops_transition() {
        let state = state_with_device().await;
        let generation = state
            .resolve_device_for_control(ID)
            .await
            .unwrap()
            .control_generation();

        let step_in_flight = state
            .resolve_device_for_transition(ID, generation)
            .await
            .unwrap()
            .unwrap();

        let waiting = tokio::spawn({
            let state = state.clone();
            async move {
                state
                    .resolve_device_for_control(ID)
                    .await
                    .unwrap()
                    .control_generation()
            }
        });
        while state.control_generation_by_id.lock().await.get(ID) == Some(&generation) {
            tokio::task::yield_now().await;
        }
        assert!(!waiting.is_finished());

        drop(step_in_flight);
        assert_eq!(waiting.await.unwrap(), generation + 1);
        assert!(state
            .resolve_device_for_transition(ID, generation)
            .await
            .unwrap()
            .is_none());
    }
}
