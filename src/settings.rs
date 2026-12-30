//! What the user chose, kept in %APPDATA%\Soundflux\settings.json. Volumes live in Windows itself.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::PathBuf,
};

use serde::{Deserialize, Serialize};

/// Bluetooth music usually arrives 150 to 300 ms late.
pub const DEFAULT_LATENCY_MS: u32 = 150;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Outputs that are switched on, by device id.
    pub on: BTreeSet<String>,
    /// How late each Bluetooth device plays, by device id.
    pub latency_ms: BTreeMap<String, u32>,
}

fn path() -> PathBuf {
    let base = if cfg!(test) {
        Some(std::env::temp_dir().into())
    } else {
        std::env::var_os("APPDATA")
    };
    base.map(PathBuf::from)
        .unwrap_or_default()
        .join("Soundflux/settings.json")
}

impl Settings {
    /// Missing or unreadable settings mean a fresh start.
    pub fn load() -> Self {
        fs::read(path())
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> io::Result<()> {
        let path = path();
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, serde_json::to_vec_pretty(self)?)
    }
}
