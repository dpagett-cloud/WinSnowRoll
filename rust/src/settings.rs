//! User settings and their persistence (`%LOCALAPPDATA%\WinSnowRoll\settings.txt`).

use std::collections::HashMap;
use std::fs;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub flake_amount: f32,
    pub fall_speed: f32,
    pub flake_size: f32,
    pub wind_enabled: bool,
    pub wind_strength: f32,
    pub max_pile_height: f32,
    pub build_up_speed: f32,
    pub snowball_growth_rate: f32,
    pub max_snowball_size: f32,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            flake_amount: 140.0,
            fall_speed: 75.0,
            flake_size: 3.0,
            wind_enabled: true,
            wind_strength: 25.0,
            max_pile_height: 32.0,
            build_up_speed: 1.2,
            snowball_growth_rate: 1.0,
            max_snowball_size: 28.0,
        }
    }
}

/// The valid range of each setting, as offered by the settings window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    FlakeAmount,
    FallSpeed,
    FlakeSize,
    WindEnabled,
    WindStrength,
    MaxPileHeight,
    BuildUpSpeed,
    SnowballGrowthRate,
    MaxSnowballSize,
}

impl Setting {
    pub const ALL: [Setting; 9] = [
        Setting::FlakeAmount,
        Setting::FallSpeed,
        Setting::FlakeSize,
        Setting::WindEnabled,
        Setting::WindStrength,
        Setting::MaxPileHeight,
        Setting::BuildUpSpeed,
        Setting::SnowballGrowthRate,
        Setting::MaxSnowballSize,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Setting::FlakeAmount => "flake_amount",
            Setting::FallSpeed => "fall_speed",
            Setting::FlakeSize => "flake_size",
            Setting::WindEnabled => "wind_enabled",
            Setting::WindStrength => "wind_strength",
            Setting::MaxPileHeight => "max_pile_height",
            Setting::BuildUpSpeed => "build_up_speed",
            Setting::SnowballGrowthRate => "snowball_growth_rate",
            Setting::MaxSnowballSize => "max_snowball_size",
        }
    }

    /// Minimum and maximum of the slider for this setting. Zero snowfall keeps what is on
    /// screen but adds nothing new.
    pub fn range(self) -> (f32, f32) {
        match self {
            Setting::FlakeAmount => (0.0, 600.0),
            Setting::FallSpeed => (20.0, 250.0),
            Setting::FlakeSize => (1.0, 10.0),
            Setting::WindEnabled => (0.0, 1.0),
            Setting::WindStrength => (0.0, 150.0),
            Setting::MaxPileHeight => (5.0, 100.0),
            Setting::BuildUpSpeed => (0.1, 5.0),
            Setting::SnowballGrowthRate => (0.1, 5.0),
            Setting::MaxSnowballSize => (10.0, 80.0),
        }
    }

    pub fn get(self, s: &Settings) -> f32 {
        match self {
            Setting::FlakeAmount => s.flake_amount,
            Setting::FallSpeed => s.fall_speed,
            Setting::FlakeSize => s.flake_size,
            Setting::WindEnabled => if s.wind_enabled { 1.0 } else { 0.0 },
            Setting::WindStrength => s.wind_strength,
            Setting::MaxPileHeight => s.max_pile_height,
            Setting::BuildUpSpeed => s.build_up_speed,
            Setting::SnowballGrowthRate => s.snowball_growth_rate,
            Setting::MaxSnowballSize => s.max_snowball_size,
        }
    }

    pub fn set(self, s: &mut Settings, value: f32) {
        let (min, max) = self.range();
        let value = if value.is_finite() { value.clamp(min, max) } else { min };
        match self {
            Setting::FlakeAmount => s.flake_amount = value,
            Setting::FallSpeed => s.fall_speed = value,
            Setting::FlakeSize => s.flake_size = value,
            Setting::WindEnabled => s.wind_enabled = value >= 0.5,
            Setting::WindStrength => s.wind_strength = value,
            Setting::MaxPileHeight => s.max_pile_height = value,
            Setting::BuildUpSpeed => s.build_up_speed = value,
            Setting::SnowballGrowthRate => s.snowball_growth_rate = value,
            Setting::MaxSnowballSize => s.max_snowball_size = value,
        }
    }

    /// Places after the decimal point to show for this setting.
    pub fn decimals(self) -> usize {
        match self {
            Setting::BuildUpSpeed | Setting::SnowballGrowthRate => 1,
            _ => 0,
        }
    }
}

impl Settings {
    /// Brings every value back into its slider range (after loading a hand-edited file).
    pub fn clamp(&mut self) {
        for setting in Setting::ALL {
            let value = setting.get(self);
            setting.set(self, value);
        }
    }

    /// The persisted settings, or None when there is no readable file.
    pub fn load(path: &Path) -> Option<Settings> {
        let text = fs::read_to_string(path).ok()?;
        let values: HashMap<&str, &str> = text
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(k, v)| (k.trim(), v.trim()))
            .collect();
        if values.is_empty() {
            return None;
        }

        let mut settings = Settings::default();
        for setting in Setting::ALL {
            if let Some(raw) = values.get(setting.key()) {
                if let Ok(value) = raw.parse::<f32>() {
                    setting.set(&mut settings, value);
                }
            }
        }
        settings.clamp();
        Some(settings)
    }

    /// `load`, falling back to the `settings.json` the C# version wrote next to it, so switching
    /// between the two keeps the user's settings.
    pub fn load_or_migrate(path: &Path) -> Option<Settings> {
        if let Some(settings) = Settings::load(path) {
            return Some(settings);
        }
        let legacy = path.with_file_name("settings.json");
        if legacy == *path {
            return None;
        }
        let text = fs::read_to_string(legacy).ok()?;
        let mut settings = Settings::default();
        let mut found = false;
        for setting in Setting::ALL {
            if let Some(value) = json_number(&text, &json_name(setting.key())) {
                setting.set(&mut settings, value);
                found = true;
            }
        }
        if !found {
            return None;
        }
        settings.clamp();
        Some(settings)
    }

    pub fn save(&self, path: &Path) {
        let mut text = String::from("# WinSnowRoll settings. Values are clamped to their slider ranges.\n");
        for setting in Setting::ALL {
            text.push_str(&format!("{}={}\n", setting.key(), format_value(setting.get(self), setting.decimals())));
        }
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(path, text);
    }
}

pub fn format_value(value: f32, decimals: usize) -> String {
    format!("{:.*}", decimals, value)
}

/// The C# property name of a settings key: `flake_amount` -> `"FlakeAmount"`.
fn json_name(key: &str) -> String {
    let mut name = String::from("\"");
    for part in key.split('_') {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            name.extend(first.to_uppercase());
            name.push_str(chars.as_str());
        }
    }
    name.push('"');
    name
}

/// The number after `"Name":` in JSON text; true and false count as 1 and 0. Enough for the file
/// the C# version writes, not a JSON parser.
fn json_number(text: &str, name: &str) -> Option<f32> {
    let start = text.find(name)? + name.len();
    let rest = text[start..].trim_start().strip_prefix(':')?.trim_start();
    let end = rest.find([',', '}', '\n']).unwrap_or(rest.len());
    let raw = rest[..end].trim().trim_matches('"');
    if raw.eq_ignore_ascii_case("true") {
        return Some(1.0);
    }
    if raw.eq_ignore_ascii_case("false") {
        return Some(0.0);
    }
    raw.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_the_file() {
        let path = std::env::temp_dir().join(format!("winsnowroll-settings-{}.txt", std::process::id()));
        let mut settings = Settings::default();
        settings.flake_amount = 0.0;
        settings.fall_speed = 111.0;
        settings.wind_enabled = false;
        settings.build_up_speed = 0.4;
        settings.save(&path);
        let loaded = Settings::load(&path).expect("settings file");
        let _ = fs::remove_file(&path);
        assert_eq!(loaded, settings);
    }

    #[test]
    fn loading_clamps_and_ignores_junk() {
        let path = std::env::temp_dir().join(format!("winsnowroll-settings-junk-{}.txt", std::process::id()));
        fs::write(&path, "flake_amount=99999\nfall_speed=not-a-number\nwind_enabled=1\n").unwrap();
        let loaded = Settings::load(&path).expect("settings file");
        let _ = fs::remove_file(&path);
        assert_eq!(loaded.flake_amount, 600.0); // clamped to the slider maximum
        assert_eq!(loaded.fall_speed, 75.0); // unparsable: default
        assert!(loaded.wind_enabled);
    }

    #[test]
    fn missing_file_is_none() {
        assert!(Settings::load(Path::new(r"D:\this\path\does\not\exist\settings.txt")).is_none());
    }

    #[test]
    fn snowfall_can_be_switched_off_by_setting_the_amount_to_zero() {
        let mut settings = Settings::default();
        Setting::FlakeAmount.set(&mut settings, 0.0);
        settings.clamp();
        assert_eq!(settings.flake_amount, 0.0, "zero survives clamping");
        assert_eq!(Setting::FlakeAmount.range(), (0.0, 600.0));
    }

    #[test]
    fn migrates_the_csharp_json_once() {
        let dir = std::env::temp_dir().join(format!("winsnowroll-migrate-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let json = dir.join("settings.json");
        fs::write(&json, "{\n  \"FlakeAmount\": 300,\n  \"FallSpeed\": 90,\n  \"FlakeSize\": 4,\n  \"WindEnabled\": false,\n  \"WindStrength\": 60,\n  \"MaxPileHeight\": 50,\n  \"BuildUpSpeed\": 2.5,\n  \"SnowballGrowthRate\": 1.5,\n  \"MaxSnowballSize\": 40\n}\n").unwrap();

        let txt = dir.join("settings.txt");
        let migrated = Settings::load_or_migrate(&txt).expect("migrated settings");
        assert_eq!(migrated.flake_amount, 300.0);
        assert!(!migrated.wind_enabled);
        assert_eq!(migrated.build_up_speed, 2.5);
        assert_eq!(migrated.max_snowball_size, 40.0);

        // Once the native file exists it wins.
        let mut native = Settings::default();
        native.flake_amount = 77.0;
        native.save(&txt);
        let loaded = Settings::load_or_migrate(&txt).unwrap();
        assert_eq!(loaded.flake_amount, 77.0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn partial_or_foreign_json_falls_back_to_defaults_per_key() {
        assert_eq!(json_number("{\"FallSpeed\": 120, \"X\": 1}", &json_name("fall_speed")), Some(120.0));
        assert_eq!(json_number("{\"WindEnabled\": false}", &json_name("wind_enabled")), Some(0.0));
        assert_eq!(json_number("{\"FlakeAmount\": \"abc\"}", &json_name("flake_amount")), None);
        assert_eq!(json_number("{\"Other\": 1}", &json_name("flake_amount")), None);
    }
}
