//! Persistent application configuration, custom equalizer profile storage,
//! and Windows autostart registry management.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ, RegCloseKey, RegDeleteValueW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};

use crate::ak820_protocol::{Ak820LightingConfig, Ak820Settings};

/// Registry subkey used by Windows to launch user-scoped applications at sign-in.
const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

/// Registry value name identifying this application in the Run subkey.
const AUTOSTART_VALUE_NAME: &str = "SoundcoreQ21iTray";

/// Persistent preferences and lighting/hardware state for the Ajazz AK820 Pro keyboard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyboardConfig {
    /// Automatically synchronize Windows date & time to the keyboard on startup, reconnect, wake, time change, and hourly.
    pub auto_sync_clock: bool,
    /// Show Windows low-battery notifications when keyboard battery falls to <=20% or <=10%.
    pub notify_low_battery: bool,
    /// Most recently applied RGB lighting configuration.
    pub lighting: Ak820LightingConfig,
    /// Most recently applied hardware settings (sleep timer, key locks, debounce, Fn toggle).
    pub settings: Ak820Settings,
    /// 16 custom `COLORREF` palette slots remembered for the native Win32 `ChooseColorW` dialog.
    pub custom_colors: [u32; 16],
}

impl Default for KeyboardConfig {
    fn default() -> Self {
        Self {
            auto_sync_clock: true,
            notify_low_battery: true,
            lighting: Ak820LightingConfig::default(),
            settings: Ak820Settings::default(),
            custom_colors: [0x00FF_FFFF; 16],
        }
    }
}

/// Named custom 8-band equalizer profile saved locally by the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomEqProfile {
    /// Display name chosen by the user for this profile.
    pub name: String,
    /// Eight band gain values in tenths of a decibel (e.g., `+35` = `+3.5 dB`, range `-60..=60`).
    pub bands_tenths_db: [i16; 8],
}

/// User-configurable preferences persisted to `%APPDATA%\SoundcoreQ21iTray\config.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// Last discovered Bluetooth MAC address of the soundcore Q21i NC (for fast reconnect).
    pub last_mac_address: Option<u64>,
    /// Show Windows notifications when battery drops to 20% or 10%.
    pub notify_low_battery: bool,
    /// Show Windows notifications when the headset's physical NC button changes the ambient mode.
    pub notify_anc_change: bool,
    /// Locally saved named custom equalizer profiles.
    pub custom_eq_profiles: Vec<CustomEqProfile>,
    /// Currently selected custom profile name, if a saved custom profile was applied.
    pub active_custom_profile: Option<String>,
    /// Ajazz AK820 Pro configuration and Windows clock synchronization preferences.
    pub keyboard: KeyboardConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            last_mac_address: None,
            notify_low_battery: true,
            notify_anc_change: true,
            custom_eq_profiles: Vec::new(),
            active_custom_profile: None,
            keyboard: KeyboardConfig::default(),
        }
    }
}

impl AppConfig {
    /// Resolves the path to the configuration file inside `%APPDATA%\SoundcoreQ21iTray\config.json`.
    pub fn config_path() -> PathBuf {
        let base_dir = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base_dir.join("SoundcoreQ21iTray").join("config.json")
    }

    /// Loads configuration from disk, returning defaults if the file does not exist or is invalid.
    pub fn load() -> Self {
        let path = Self::config_path();
        match fs::read_to_string(&path) {
            Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    /// Saves the current configuration atomically to disk.
    pub fn save(&self) -> Result<(), String> {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Failed to create config dir: {e}"))?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize config: {e}"))?;
        let tmp_path = path.with_extension("json.tmp");
        fs::write(&tmp_path, json).map_err(|e| format!("Failed to write temp config: {e}"))?;
        fs::rename(&tmp_path, &path).map_err(|e| format!("Failed to replace config file: {e}"))?;
        Ok(())
    }

    /// Inserts or updates a named custom equalizer profile and marks it active.
    pub fn upsert_custom_profile(&mut self, name: String, bands_tenths_db: [i16; 8]) {
        let trimmed = name.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        if let Some(existing) = self
            .custom_eq_profiles
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(&trimmed))
        {
            existing.name = trimmed.clone();
            existing.bands_tenths_db = bands_tenths_db;
        } else {
            self.custom_eq_profiles.push(CustomEqProfile {
                name: trimmed.clone(),
                bands_tenths_db,
            });
        }
        self.active_custom_profile = Some(trimmed);
    }

    /// Deletes a custom equalizer profile by name. Returns true if a profile was removed.
    pub fn delete_custom_profile(&mut self, name: &str) -> bool {
        let prev_len = self.custom_eq_profiles.len();
        self.custom_eq_profiles
            .retain(|p| !p.name.eq_ignore_ascii_case(name));
        if self
            .active_custom_profile
            .as_deref()
            .is_some_and(|active| active.eq_ignore_ascii_case(name))
        {
            self.active_custom_profile = None;
        }
        self.custom_eq_profiles.len() != prev_len
    }
}

/// Converts a Rust string slice into a null-terminated UTF-16 vector for Win32 APIs.
pub fn to_wide_null(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Checks whether the application is currently registered to launch at Windows sign-in.
pub fn is_autostart_enabled() -> bool {
    let subkey = to_wide_null(RUN_SUBKEY);
    let value_name = to_wide_null(AUTOSTART_VALUE_NAME);
    let mut hkey: HKEY = std::ptr::null_mut();

    // SAFETY: Standard Win32 registry open/query with null-terminated UTF-16 strings.
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey)
            != ERROR_SUCCESS
        {
            return false;
        }
        let mut data_type = 0u32;
        let mut data_size = 0u32;
        let status = RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            std::ptr::null_mut(),
            &mut data_type,
            std::ptr::null_mut(),
            &mut data_size,
        );
        RegCloseKey(hkey);
        status == ERROR_SUCCESS && data_size > 2
    }
}

/// Enables or disables launching this executable automatically when Windows starts.
pub fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    let subkey = to_wide_null(RUN_SUBKEY);
    let value_name = to_wide_null(AUTOSTART_VALUE_NAME);
    let mut hkey: HKEY = std::ptr::null_mut();

    // SAFETY: Registry operations use valid null-terminated UTF-16 buffers and always close hkey.
    unsafe {
        let open_status = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_WRITE,
            &mut hkey,
        );
        if open_status != ERROR_SUCCESS {
            return Err(format!("RegOpenKeyExW failed with code {open_status}"));
        }

        let result = if enabled {
            let mut exe_buf = [0u16; 1024];
            let len = GetModuleFileNameW(
                std::ptr::null_mut(),
                exe_buf.as_mut_ptr(),
                exe_buf.len() as u32,
            ) as usize;
            if len == 0 {
                Err("Failed to resolve executable path".to_string())
            } else {
                let exe_path = String::from_utf16_lossy(&exe_buf[..len]);
                let quoted = format!("\"{exe_path}\"");
                let quoted_wide = to_wide_null(&quoted);
                let byte_len = (quoted_wide.len() * std::mem::size_of::<u16>()) as u32;
                let status = RegSetValueExW(
                    hkey,
                    value_name.as_ptr(),
                    0,
                    REG_SZ,
                    quoted_wide.as_ptr() as *const u8,
                    byte_len,
                );
                if status == ERROR_SUCCESS {
                    Ok(())
                } else {
                    Err(format!("RegSetValueExW failed with code {status}"))
                }
            }
        } else {
            let status = RegDeleteValueW(hkey, value_name.as_ptr());
            // ERROR_FILE_NOT_FOUND (2) is fine when disabling an already absent key.
            if status == ERROR_SUCCESS || status == 2 {
                Ok(())
            } else {
                Err(format!("RegDeleteValueW failed with code {status}"))
            }
        };

        RegCloseKey(hkey);
        result
    }
}
