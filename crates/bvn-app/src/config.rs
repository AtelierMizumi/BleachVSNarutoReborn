use std::path::{Path, PathBuf};

use bvn_protocol::{DEFAULT_INPUT_DELAY, MAX_INPUT_DELAY, MIN_INPUT_DELAY};
use bvn_runtime::{KeyBindingSet, RenderQuality};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const DEFAULT_JPEG_QUALITY: u8 = 82;
pub const MIN_JPEG_QUALITY: u8 = 50;
pub const MAX_JPEG_QUALITY: u8 = 95;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("failed to parse TOML config: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("failed to serialize TOML config: {0}")]
    Serialize(#[from] toml::ser::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_input_delay")]
    pub input_delay: u8,
    #[serde(default = "default_jpeg_quality")]
    pub jpeg_quality: u8,
    #[serde(default = "KeyBindingSet::default_p1")]
    pub p1_bindings: KeyBindingSet,
    #[serde(default = "KeyBindingSet::default_p2")]
    pub p2_bindings: KeyBindingSet,
    #[serde(default = "default_show_hud")]
    pub show_hud: bool,
    #[serde(default)]
    pub render_quality: RenderQuality,
    #[serde(default)]
    pub last_swf_path: Option<PathBuf>,
}

const fn default_input_delay() -> u8 {
    DEFAULT_INPUT_DELAY
}

const fn default_jpeg_quality() -> u8 {
    DEFAULT_JPEG_QUALITY
}

const fn default_show_hud() -> bool {
    true
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            input_delay: DEFAULT_INPUT_DELAY,
            jpeg_quality: DEFAULT_JPEG_QUALITY,
            p1_bindings: KeyBindingSet::default_p1(),
            p2_bindings: KeyBindingSet::default_p2(),
            show_hud: true,
            render_quality: RenderQuality::default(),
            last_swf_path: None,
        }
    }
}

impl AppConfig {
    pub fn clamp(&mut self) {
        self.input_delay = self.input_delay.clamp(MIN_INPUT_DELAY, MAX_INPUT_DELAY);
        self.jpeg_quality = self.jpeg_quality.clamp(MIN_JPEG_QUALITY, MAX_JPEG_QUALITY);
    }

    pub fn load_from(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path)?;
        let mut cfg: Self = toml::from_str(&text)?;
        cfg.clamp();
        Ok(cfg)
    }

    pub fn save_to(&self, path: &Path) -> Result<(), ConfigError> {
        let mut clamped = self.clone();
        clamped.clamp();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = toml::to_string_pretty(&clamped)?;
        std::fs::write(path, text)?;
        Ok(())
    }

    pub fn config_path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("bvn-reborn").join("config.toml"))
    }

    pub fn load_or_default() -> Self {
        Self::config_path()
            .and_then(|p| Self::load_from(&p).ok())
            .unwrap_or_default()
    }

    pub fn save_default(&self) {
        if let Some(path) = Self::config_path() {
            let _ = self.save_to(&path);
        }
    }
}
