use std::path::{Path, PathBuf};

use bvn_protocol::{DEFAULT_INPUT_DELAY, MAX_INPUT_DELAY, MIN_INPUT_DELAY};
use bvn_runtime::{KeyBindingSet, RenderQuality};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Internal rendering resolution; the game itself always works on an 800×600 stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum StageResolution {
    Standard,
    #[default]
    Hd,
    FullHd,
}

impl StageResolution {
    pub const ALL: [Self; 3] = [Self::Standard, Self::Hd, Self::FullHd];

    pub const fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Standard => (800, 600),
            Self::Hd => (1200, 900),
            Self::FullHd => (1600, 1200),
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Standard => "800×600",
            Self::Hd => "1200×900",
            Self::FullHd => "1600×1200",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Language {
    #[default]
    Vietnamese,
    English,
}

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
#[serde(default)]
pub struct AppConfig {
    /// Pick the input delay from the measured connection when hosting.
    pub auto_delay: bool,
    /// Input delay used when `auto_delay` is off.
    pub input_delay: u8,
    /// Skip internet relays and connect strictly over LAN, Tailscale/ZeroTier, or direct IP.
    pub direct_only: bool,
    /// Optional custom `iroh-relay` HTTPS URL used instead of public n0 relays.
    pub custom_relay_url: Option<String>,
    pub p1_bindings: KeyBindingSet,
    pub p2_bindings: KeyBindingSet,
    pub show_hud: bool,
    /// The first-run tour was finished or skipped.
    pub tour_done: bool,
    pub render_quality: RenderQuality,
    pub stage_resolution: StageResolution,
    pub language: Language,
    pub last_swf_path: Option<PathBuf>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            auto_delay: true,
            input_delay: DEFAULT_INPUT_DELAY,
            direct_only: false,
            custom_relay_url: None,
            p1_bindings: KeyBindingSet::default_p1(),
            p2_bindings: KeyBindingSet::default_p2(),
            show_hud: true,
            tour_done: false,
            render_quality: RenderQuality::default(),
            stage_resolution: StageResolution::default(),
            language: Language::default(),
            last_swf_path: None,
        }
    }
}

impl AppConfig {
    pub fn clamp(&mut self) {
        self.input_delay = self.input_delay.clamp(MIN_INPUT_DELAY, MAX_INPUT_DELAY);
        self.custom_relay_url = self
            .custom_relay_url
            .take()
            .map(|url| url.trim().to_owned())
            .filter(|url| !url.is_empty());
    }

    pub fn load_from(path: &Path) -> Result<Self, ConfigError> {
        let mut cfg: Self = toml::from_str(&std::fs::read_to_string(path)?)?;
        cfg.clamp();
        Ok(cfg)
    }

    pub fn save_to(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, toml::to_string_pretty(self)?)?;
        Ok(())
    }

    pub fn config_path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("bvn-reborn").join("config.toml"))
    }

    pub fn load_or_default() -> Self {
        Self::config_path().and_then(|p| Self::load_from(&p).ok()).unwrap_or_default()
    }
}
