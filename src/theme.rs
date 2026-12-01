//! Windows 11 system theme detection (Light/Dark mode and accent color)
//! and Fluent color palette definitions for the flyout and tray renderer.

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::Graphics::Dwm::DwmGetColorizationColor;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
};

use crate::config::to_wide_null;

/// Registry path holding Windows 10/11 personalization theme preferences.
const PERSONALIZE_SUBKEY: &str =
    "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";

/// ARGB color helper (`0xAARRGGBB`, matching GDI+ `Color` representation).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Argb(pub u32);

impl Argb {
    /// Constructs an opaque ARGB color from RGB components.
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self((0xFFu32 << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32))
    }

    /// Constructs a semi-transparent ARGB color.
    pub const fn rgba(a: u8, r: u8, g: u8, b: u8) -> Self {
        Self(((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32))
    }

    /// Converts this color to a Win32 `COLORREF` (`0x00BBGGRR`).
    pub const fn to_colorref(self) -> u32 {
        let r = (self.0 >> 16) & 0xFF;
        let g = (self.0 >> 8) & 0xFF;
        let b = self.0 & 0xFF;
        (b << 16) | (g << 8) | r
    }

    /// Blends a new alpha value onto the existing RGB channels.
    pub const fn with_alpha(self, a: u8) -> Self {
        Self((self.0 & 0x00FF_FFFF) | ((a as u32) << 24))
    }
}

/// Complete Windows 11 Fluent color palette tailored to the active system theme.
#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    /// True when Windows Dark Mode is active for applications.
    pub is_dark: bool,
    /// True when the Windows taskbar itself uses dark theme (used to pick tray icon contrast).
    pub taskbar_is_dark: bool,
    /// Main flyout window background fill.
    pub window_bg: Argb,
    /// Outer window border color passed to DWM.
    pub window_border: Argb,
    /// Card/section surface fill.
    pub card_bg: Argb,
    /// Subtle hairline border for cards and controls.
    pub card_border: Argb,
    /// Control fill at rest.
    pub control_bg: Argb,
    /// Control fill when hovered by the pointer.
    pub control_hover_bg: Argb,
    /// Primary high-contrast foreground text color.
    pub text_primary: Argb,
    /// Secondary muted foreground text color.
    pub text_secondary: Argb,
    /// Disabled text color.
    pub text_disabled: Argb,
    /// Accent color for active states (ANC, sliders, active tab).
    pub accent: Argb,
    /// Foreground color drawn on top of accent-filled controls.
    pub accent_text: Argb,
    /// Distinct color for Transparency mode indicator.
    pub transparency_color: Argb,
    /// Success / healthy battery / connected pill color.
    pub success_color: Argb,
    /// Warning / medium-low battery color.
    pub warning_color: Argb,
    /// Danger / low battery / error color.
    pub danger_color: Argb,
    /// Horizontal divider line color.
    pub divider: Argb,
}

impl ThemePalette {
    /// Detects the active Windows Light/Dark preference and accent color, returning a Fluent palette.
    pub fn detect() -> Self {
        let apps_light = read_dword_registry(PERSONALIZE_SUBKEY, "AppsUseLightTheme").unwrap_or(0);
        let sys_light = read_dword_registry(PERSONALIZE_SUBKEY, "SystemUsesLightTheme").unwrap_or(0);
        let is_dark = apps_light == 0;
        let taskbar_is_dark = sys_light == 0;
        let accent = detect_windows_accent(is_dark);

        if is_dark {
            Self {
                is_dark: true,
                taskbar_is_dark,
                window_bg: Argb::rgb(0x20, 0x20, 0x20),
                window_border: Argb::rgb(0x3D, 0x3D, 0x3D),
                card_bg: Argb::rgb(0x2B, 0x2B, 0x2B),
                card_border: Argb::rgb(0x3A, 0x3A, 0x3A),
                control_bg: Argb::rgb(0x33, 0x33, 0x33),
                control_hover_bg: Argb::rgb(0x3E, 0x3E, 0x3E),
                text_primary: Argb::rgb(0xF5, 0xF5, 0xF5),
                text_secondary: Argb::rgb(0xA6, 0xA6, 0xA6),
                text_disabled: Argb::rgb(0x6E, 0x6E, 0x6E),
                accent,
                accent_text: Argb::rgb(0x10, 0x10, 0x10),
                transparency_color: Argb::rgb(0x34, 0xD3, 0x99),
                success_color: Argb::rgb(0x4A, 0xDE, 0x80),
                warning_color: Argb::rgb(0xFB, 0xBF, 0x24),
                danger_color: Argb::rgb(0xF8, 0x71, 0x71),
                divider: Argb::rgb(0x36, 0x36, 0x36),
            }
        } else {
            Self {
                is_dark: false,
                taskbar_is_dark,
                window_bg: Argb::rgb(0xF3, 0xF3, 0xF3),
                window_border: Argb::rgb(0xD6, 0xD6, 0xD6),
                card_bg: Argb::rgb(0xFB, 0xFB, 0xFB),
                card_border: Argb::rgb(0xE5, 0xE5, 0xE5),
                control_bg: Argb::rgb(0xF0, 0xF0, 0xF0),
                control_hover_bg: Argb::rgb(0xE6, 0xE6, 0xE6),
                text_primary: Argb::rgb(0x18, 0x18, 0x18),
                text_secondary: Argb::rgb(0x5E, 0x5E, 0x5E),
                text_disabled: Argb::rgb(0x9E, 0x9E, 0x9E),
                accent,
                accent_text: Argb::rgb(0xFF, 0xFF, 0xFF),
                transparency_color: Argb::rgb(0x05, 0x96, 0x69),
                success_color: Argb::rgb(0x16, 0xA3, 0x4A),
                warning_color: Argb::rgb(0xD9, 0x77, 0x06),
                danger_color: Argb::rgb(0xDC, 0x26, 0x26),
                divider: Argb::rgb(0xE2, 0xE2, 0xE2),
            }
        }
    }
}

/// Reads a 32-bit DWORD value from `HKEY_CURRENT_USER`.
fn read_dword_registry(subkey: &str, value_name: &str) -> Option<u32> {
    let subkey_w = to_wide_null(subkey);
    let value_w = to_wide_null(value_name);
    let mut hkey: HKEY = std::ptr::null_mut();

    // SAFETY: Valid null-terminated UTF-16 registry query; handle is always closed.
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey_w.as_ptr(), 0, KEY_READ, &mut hkey)
            != ERROR_SUCCESS
        {
            return None;
        }
        let mut value = 0u32;
        let mut value_size = std::mem::size_of::<u32>() as u32;
        let mut data_type = 0u32;
        let status = RegQueryValueExW(
            hkey,
            value_w.as_ptr(),
            std::ptr::null_mut(),
            &mut data_type,
            (&mut value as *mut u32) as *mut u8,
            &mut value_size,
        );
        RegCloseKey(hkey);
        if status == ERROR_SUCCESS {
            Some(value)
        } else {
            None
        }
    }
}

/// Reads the Windows DWM colorization color and adjusts luminance slightly for readability.
fn detect_windows_accent(is_dark: bool) -> Argb {
    let mut color: u32 = 0;
    let mut opaque_blend: i32 = 0;

    // SAFETY: Standard DWM query with stack output pointers.
    let hr = unsafe { DwmGetColorizationColor(&mut color, &mut opaque_blend) };
    if hr == 0 {
        let mut r = ((color >> 16) & 0xFF) as f32;
        let mut g = ((color >> 8) & 0xFF) as f32;
        let mut b = (color & 0xFF) as f32;

        // Avoid washed-out or near-invisible accent colors in Dark Mode.
        let luminance = 0.299 * r + 0.587 * g + 0.114 * b;
        if is_dark && luminance < 110.0 {
            let boost = (135.0 - luminance) * 0.7;
            r = (r + boost).min(255.0);
            g = (g + boost).min(255.0);
            b = (b + boost).min(255.0);
        } else if !is_dark && luminance > 180.0 {
            r *= 0.72;
            g *= 0.72;
            b *= 0.72;
        }
        return Argb::rgb(r as u8, g as u8, b as u8);
    }

    // Fallback Fluent Blue accent.
    if is_dark {
        Argb::rgb(0x60, 0xCD, 0xFF)
    } else {
        Argb::rgb(0x00, 0x67, 0xC0)
    }
}
