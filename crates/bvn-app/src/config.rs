use std::path::{Path, PathBuf};

use bvn_protocol::{DEFAULT_INPUT_DELAY, MAX_INPUT_DELAY, MIN_INPUT_DELAY};
use bvn_runtime::{KeyBindingSet, RenderQuality};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const DEFAULT_JPEG_QUALITY: u8 = 75;
pub const MIN_JPEG_QUALITY: u8 = 50;
pub const MAX_JPEG_QUALITY: u8 = 98;
pub const DEFAULT_STREAM_FPS: u8 = 30;

/// Host stage capture & video stream resolution presets (preserves 4:3 BVN aspect ratio).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum StreamResolution {
    /// Native 1:1 BVN stage size — lowest latency & ~2.2× fewer pixels than HD.
    #[default]
    Standard,
    Hd,
    FullHd,
}

impl StreamResolution {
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
            Self::Standard => "800×600 (Native)",
            Self::Hd => "1200×900 (HD)",
            Self::FullHd => "1600×1200 (2×)",
        }
    }
}

/// One-click streaming presets balancing responsiveness against image sharpness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamPreset {
    /// Native 800×600, 30 FPS (matches Flash stage), q=75% (4:2:2). Best for online WAN.
    LowLatency,
    /// Native 800×600, 60 FPS, q=82% (4:2:2). Good balance on fast broadband.
    Balanced,
    /// Supersampled 1200×900, 60 FPS, q=90% (4:4:4). Best for LAN / fiber links.
    CrispLan,
    /// User-tuned settings that do not match one of the preset triples.
    Custom,
}

impl StreamPreset {
    pub const SELECTABLE: [Self; 3] = [Self::LowLatency, Self::Balanced, Self::CrispLan];

    pub const fn label(self) -> &'static str {
        match self {
            Self::LowLatency => "Low Latency (WAN)",
            Self::Balanced => "Balanced",
            Self::CrispLan => "Crisp LAN",
            Self::Custom => "Custom",
        }
    }

    pub const fn summary(self) -> &'static str {
        match self {
            Self::LowLatency => "800×600 · 30fps · 75% (matches BVN 30Hz, lowest lag)",
            Self::Balanced => "800×600 · 60fps · 82% (smoother pacing on fast Wi-Fi)",
            Self::CrispLan => "1200×900 · 60fps · 90% 4:4:4 (best on LAN/fiber)",
            Self::Custom => "Custom resolution, FPS, or JPEG quality",
        }
    }
}

/// Corner HUD density mode (F2 toggles Off ↔ last visible mode; F3 toggles Compact ↔ Detailed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum HudMode {
    Off,
    #[default]
    Compact,
    Detailed,
}

impl HudMode {
    pub const ALL: [Self; 3] = [Self::Off, Self::Compact, Self::Detailed];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Compact => "Compact",
            Self::Detailed => "Detailed",
        }
    }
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
pub struct AppConfig {
    #[serde(default = "default_input_delay")]
    pub input_delay: u8,
    #[serde(default = "default_jpeg_quality")]
    pub jpeg_quality: u8,
    #[serde(default = "default_auto_adaptive_quality")]
    pub auto_adaptive_quality: bool,
    #[serde(default = "KeyBindingSet::default_p1")]
    pub p1_bindings: KeyBindingSet,
    #[serde(default = "KeyBindingSet::default_p2")]
    pub p2_bindings: KeyBindingSet,
    #[serde(default = "default_show_hud")]
    pub show_hud: bool,
    #[serde(default)]
    pub hud_mode: HudMode,
    #[serde(default)]
    pub render_quality: RenderQuality,
    #[serde(default)]
    pub stream_resolution: StreamResolution,
    #[serde(default = "default_stream_fps")]
    pub stream_fps: u8,
    #[serde(default)]
    pub last_swf_path: Option<PathBuf>,
}

const fn default_input_delay() -> u8 {
    DEFAULT_INPUT_DELAY
}

const fn default_jpeg_quality() -> u8 {
    DEFAULT_JPEG_QUALITY
}

const fn default_auto_adaptive_quality() -> bool {
    true
}

const fn default_show_hud() -> bool {
    true
}

const fn default_stream_fps() -> u8 {
    DEFAULT_STREAM_FPS
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            input_delay: DEFAULT_INPUT_DELAY,
            jpeg_quality: DEFAULT_JPEG_QUALITY,
            auto_adaptive_quality: true,
            p1_bindings: KeyBindingSet::default_p1(),
            p2_bindings: KeyBindingSet::default_p2(),
            show_hud: true,
            hud_mode: HudMode::default(),
            render_quality: RenderQuality::default(),
            stream_resolution: StreamResolution::default(),
            stream_fps: DEFAULT_STREAM_FPS,
            last_swf_path: None,
        }
    }
}

impl AppConfig {
    pub fn clamp(&mut self) {
        self.input_delay = self.input_delay.clamp(MIN_INPUT_DELAY, MAX_INPUT_DELAY);
        self.jpeg_quality = self.jpeg_quality.clamp(MIN_JPEG_QUALITY, MAX_JPEG_QUALITY);
        self.stream_fps = if self.stream_fps <= 30 { 30 } else { 60 };
        if !self.show_hud && self.hud_mode != HudMode::Off {
            self.hud_mode = HudMode::Off;
        }
    }

    pub fn active_preset(&self) -> StreamPreset {
        match (self.stream_resolution, self.stream_fps, self.jpeg_quality) {
            (StreamResolution::Standard, 30, 75) => StreamPreset::LowLatency,
            (StreamResolution::Standard, 60, 82) => StreamPreset::Balanced,
            (StreamResolution::Hd, 60, 90) => StreamPreset::CrispLan,
            _ => StreamPreset::Custom,
        }
    }

    pub fn apply_preset(&mut self, preset: StreamPreset) {
        match preset {
            StreamPreset::LowLatency => {
                self.stream_resolution = StreamResolution::Standard;
                self.stream_fps = 30;
                self.jpeg_quality = 75;
            }
            StreamPreset::Balanced => {
                self.stream_resolution = StreamResolution::Standard;
                self.stream_fps = 60;
                self.jpeg_quality = 82;
            }
            StreamPreset::CrispLan => {
                self.stream_resolution = StreamResolution::Hd;
                self.stream_fps = 60;
                self.jpeg_quality = 90;
            }
            StreamPreset::Custom => {}
        }
    }

    pub fn set_hud_mode(&mut self, mode: HudMode) {
        self.hud_mode = mode;
        self.show_hud = mode != HudMode::Off;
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
