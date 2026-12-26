//! Persistent user preferences stored in `$XDG_CONFIG_HOME/shadowmonitor/settings.conf`.

use std::fs;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
    System,
}

impl ThemeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::System => "system",
        }
    }

    pub fn from_str_lossy(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "light" => Self::Light,
            "system" => Self::System,
            _ => Self::Dark,
        }
    }

    pub fn index(self) -> u32 {
        match self {
            Self::Dark => 0,
            Self::Light => 1,
            Self::System => 2,
        }
    }

    pub fn from_index(index: u32) -> Self {
        match index {
            1 => Self::Light,
            2 => Self::System,
            _ => Self::Dark,
        }
    }
}

pub const INTERVAL_OPTIONS_MS: [u64; 4] = [500, 1000, 2000, 5000];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub theme: ThemeMode,
    pub interval_ms: u64,
    pub show_kernel: bool,
    pub use_pss: bool,
    pub privacy_mode: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            interval_ms: 1000,
            show_kernel: false,
            use_pss: false,
            privacy_mode: false,
        }
    }
}

impl Config {
    pub fn load() -> Self {
        let Some(path) = config_path() else {
            return Self::default();
        };
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) {
        let Some(path) = config_path() else {
            return;
        };
        let Some(parent) = path.parent() else {
            return;
        };
        if fs::create_dir_all(parent).is_err() {
            return;
        }
        let tmp = path.with_extension("conf.tmp");
        if fs::write(&tmp, self.serialize()).is_ok() {
            let _ = fs::rename(&tmp, &path);
        }
    }

    pub fn parse(text: &str) -> Self {
        let mut cfg = Self::default();
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "theme" => cfg.theme = ThemeMode::from_str_lossy(value),
                "interval_ms" => {
                    if let Ok(ms) = value.parse::<u64>() {
                        cfg.interval_ms = ms.clamp(250, 10_000);
                    }
                }
                "show_kernel" => cfg.show_kernel = parse_bool(value),
                "use_pss" => cfg.use_pss = parse_bool(value),
                "privacy_mode" => cfg.privacy_mode = parse_bool(value),
                _ => {}
            }
        }
        cfg
    }

    pub fn serialize(&self) -> String {
        format!(
            "theme={}\ninterval_ms={}\nshow_kernel={}\nuse_pss={}\nprivacy_mode={}\n",
            self.theme.as_str(),
            self.interval_ms,
            self.show_kernel,
            self.use_pss,
            self.privacy_mode,
        )
    }

    pub fn interval_index(&self) -> u32 {
        INTERVAL_OPTIONS_MS
            .iter()
            .position(|&ms| ms == self.interval_ms)
            .unwrap_or(1) as u32
    }
}

fn parse_bool(value: &str) -> bool {
    matches!(value.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on")
}

fn config_path() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("shadowmonitor").join("settings.conf"));
        }
    }
    let home = std::env::var("HOME").ok()?;
    Some(PathBuf::from(home).join(".config").join("shadowmonitor").join("settings.conf"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_config_and_clamps_interval() {
        let cfg = Config {
            theme: ThemeMode::Light,
            interval_ms: 2000,
            show_kernel: true,
            use_pss: true,
            privacy_mode: true,
        };
        let parsed = Config::parse(&cfg.serialize());
        assert_eq!(parsed, cfg);
        let clamped = Config::parse("interval_ms=10\ntheme=system\n");
        assert_eq!(clamped.interval_ms, 250);
        assert_eq!(clamped.theme, ThemeMode::System);
        assert!(!clamped.show_kernel);
    }
}
