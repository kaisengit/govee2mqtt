//! Settings that are made in Home Assistant and must survive a restart
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

#[derive(Serialize, Deserialize, Default, Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The effect speed (0-100%) that newly selected scenes start at,
    /// by device id. Devices without an entry start scenes at their
    /// default speed, which is 50%.
    #[serde(default)]
    pub default_effect_speed: HashMap<String, u8>,
    /// The colors that the "Vibrant" effect blends, by device id
    #[serde(default)]
    pub vibrant_colors: HashMap<String, Vec<crate::lan_parts::VibrantSlot>>,
}

impl Settings {
    /// Loads the settings, falling back to the defaults if the file
    /// doesn't exist or can't be read
    pub fn load(path: &Path) -> Self {
        let data = match std::fs::read(path) {
            Ok(data) => data,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(err) => {
                log::error!("Unable to read settings from {path:?}, using defaults: {err:#}");
                return Self::default();
            }
        };
        serde_json::from_slice(&data).unwrap_or_else(|err| {
            // Keep what is there, as the next save replaces the file
            let kept = path.with_extension("json.bad");
            match std::fs::copy(path, &kept) {
                Ok(_) => log::error!(
                    "Unable to parse settings in {path:?}, using defaults; \
                     a copy is kept as {kept:?}: {err:#}"
                ),
                Err(copy_err) => log::error!(
                    "Unable to parse settings in {path:?}, using defaults, \
                     and unable to keep a copy ({copy_err:#}): {err:#}"
                ),
            }
            Self::default()
        })
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        // Replace the file in one step, so that an interrupted write
        // can't leave a truncated file behind
        let temp = path.with_extension("json.tmp");
        std::fs::write(&temp, serde_json::to_vec_pretty(self)?)
            .with_context(|| format!("writing {temp:?}"))?;
        std::fs::rename(&temp, path).with_context(|| format!("replacing {path:?}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_save_and_load() {
        let path = std::env::temp_dir().join(format!(
            "govee2mqtt-settings-test-{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);

        assert_eq!(Settings::load(&path), Settings::default());

        let mut settings = Settings::default();
        settings
            .default_effect_speed
            .insert("AA:BB:CC:DD:EE:FF:00:11".to_string(), 1);
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path), settings);

        std::fs::write(&path, "not json").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        let kept = path.with_extension("json.bad");
        assert_eq!(std::fs::read(&kept).unwrap(), b"not json");

        std::fs::remove_file(&kept).unwrap();
        std::fs::remove_file(&path).unwrap();
    }
}
