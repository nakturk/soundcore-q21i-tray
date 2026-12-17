//! Windows system tray (`Shell_NotifyIconW`) manager:
//! - Renders a crisp, high-DPI dynamic `HICON` displaying battery % + active ANC/Transparency color badge.
//! - Displays native Windows balloon/toast notifications (`NIF_INFO`) for low battery & physical NC changes.
//! - Builds the native Win32 right-click context menu.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, CreateBitmap,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_WARNING, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NIM_SETVERSION, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    GetSystemMetrics, HICON, ICONINFO, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING,
    SM_CXSMICON, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON,
    TrackPopupMenuEx,
};

use crate::ak820_hid::{KeyboardConnectionStatus, KeyboardState};
use crate::ak820_protocol::Ak820LightingMode;
use crate::bluetooth::ConnectionStatus;
use crate::config::{AppConfig, to_wide_null};
use crate::gdiplus::{Canvas, TextAlign, TextVAlign};
use crate::protocol::{AmbientSoundMode, DeviceState, OFFICIAL_EQ_PRESETS};
use crate::theme::{Argb, ThemePalette};

/// Custom Win32 callback message delivered to the main window for tray icon interactions.
pub const WM_APP_TRAY: u32 = 0x8002;

/// Tray icon identifier.
const TRAY_ICON_ID: u32 = 1;

/// Context menu command IDs for soundcore Q21i NC and general actions.
pub const CMD_OPEN_FLYOUT: u32 = 1001;
pub const CMD_ANC_ON: u32 = 1002;
pub const CMD_TRANSPARENCY: u32 = 1003;
pub const CMD_NORMAL: u32 = 1004;
pub const CMD_TOGGLE_PAUSE_RFCOMM: u32 = 1005;
pub const CMD_REFRESH: u32 = 1006;
pub const CMD_TOGGLE_AUTOSTART: u32 = 1007;
pub const CMD_EXIT: u32 = 1008;

/// Context menu command IDs for Ajazz AK820 Pro quick controls.
pub const CMD_KB_SYNC_CLOCK: u32 = 1101;
pub const CMD_KB_REFRESH: u32 = 1102;
pub const CMD_KB_LIGHT_OFF: u32 = 1110;
pub const CMD_KB_LIGHT_STATIC: u32 = 1111;
pub const CMD_KB_LIGHT_ROLLING: u32 = 1112;
pub const CMD_KB_LIGHT_BREATH: u32 = 1113;
pub const CMD_KB_LIGHT_SPECTRUM: u32 = 1114;
pub const CMD_KB_LIGHT_FLOWING: u32 = 1115;

/// Base command ID for AK820 Pro brightness quick menu (`CMD_KB_BRIGHT_BASE + 0..=5`).
pub const CMD_KB_BRIGHT_BASE: u32 = 1120;

/// Base command ID for the 22 official Soundcore EQ presets (`CMD_EQ_PRESET_BASE + preset.id`).
pub const CMD_EQ_PRESET_BASE: u32 = 2000;

/// Base command ID for saved custom EQ profiles (`CMD_CUSTOM_EQ_BASE + index`).
pub const CMD_CUSTOM_EQ_BASE: u32 = 2500;

/// Manages the Windows notification area icon, dynamic `HICON` lifecycle, and toasts.
pub struct TrayIcon {
    hwnd: HWND,
    current_icon: HICON,
    added: bool,
}

impl TrayIcon {
    /// Creates and registers the tray icon with the Windows shell.
    pub fn new(
        hwnd: HWND,
        status: ConnectionStatus,
        state: &DeviceState,
        kb_state: &KeyboardState,
        palette: &ThemePalette,
    ) -> Self {
        let icon = render_dynamic_tray_icon(status, state, kb_state, palette);
        let mut tray = Self {
            hwnd,
            current_icon: icon,
            added: false,
        };
        tray.add_to_shell(status, state, kb_state);
        tray
    }

    /// Registers or re-registers the icon with Explorer (also called on `TaskbarCreated`).
    pub fn add_to_shell(
        &mut self,
        status: ConnectionStatus,
        state: &DeviceState,
        kb_state: &KeyboardState,
    ) {
        let mut nid = self.base_nid();
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_APP_TRAY;
        nid.hIcon = self.current_icon;
        write_wide_slice(&mut nid.szTip, &build_tooltip(status, state, kb_state));

        // SAFETY: Valid `NOTIFYICONDATAW` structure initialized with `cbSize`.
        unsafe {
            Shell_NotifyIconW(NIM_ADD, &nid);
            nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            Shell_NotifyIconW(NIM_SETVERSION, &nid);
        }
        self.added = true;
    }

    /// Re-renders the dynamic battery + status tray icon and updates the tooltip text.
    pub fn update(
        &mut self,
        status: ConnectionStatus,
        state: &DeviceState,
        kb_state: &KeyboardState,
        palette: &ThemePalette,
    ) {
        let new_icon = render_dynamic_tray_icon(status, state, kb_state, palette);
        let old_icon = self.current_icon;
        self.current_icon = new_icon;

        let mut nid = self.base_nid();
        nid.uFlags = NIF_ICON | NIF_TIP;
        nid.hIcon = self.current_icon;
        write_wide_slice(&mut nid.szTip, &build_tooltip(status, state, kb_state));

        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &nid);
            if !old_icon.is_null() {
                DestroyIcon(old_icon);
            }
        }
    }

    /// Displays a lightweight native Windows Notification Center balloon/toast message.
    pub fn show_notification(&self, title: &str, message: &str, is_warning: bool) {
        if !self.added {
            return;
        }
        let mut nid = self.base_nid();
        nid.uFlags = NIF_INFO;
        nid.dwInfoFlags = if is_warning { NIIF_WARNING } else { NIIF_INFO };
        write_wide_slice(&mut nid.szInfoTitle, title);
        write_wide_slice(&mut nid.szInfo, message);

        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    /// Shows the classic Win32 right-click context menu anchored at the current cursor position.
    pub fn show_context_menu(
        &self,
        status: ConnectionStatus,
        state: &DeviceState,
        kb_state: &KeyboardState,
        config: &AppConfig,
        autostart_enabled: bool,
    ) {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }

            let connected = status == ConnectionStatus::Connected;
            let status_header = match status {
                ConnectionStatus::Connected => {
                    let charge_tag = if state.is_charging { " ⚡" } else { "" };
                    format!(
                        "{} • %{} {}{}",
                        state.device_name,
                        state.battery_percent(),
                        state.sound_modes.ambient_mode.display_name(),
                        charge_tag
                    )
                }
                ConnectionStatus::Connecting => "soundcore Q21i NC • Bağlanıyor...".to_string(),
                ConnectionStatus::Paused => {
                    "soundcore Q21i NC • Duraklatıldı (Telefon Uygulaması)".to_string()
                }
                ConnectionStatus::Disconnected => "soundcore Q21i NC • Bağlı Değil".to_string(),
            };

            append_menu_item(menu, 0, &status_header, MF_STRING | MF_GRAYED);
            append_menu_item(menu, CMD_OPEN_FLYOUT, "Kontrol Panelini Aç", MF_STRING);
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());

            // Ambient Sound Mode quick controls.
            let mode_flags = |target: AmbientSoundMode| {
                let mut f = MF_STRING;
                if !connected {
                    f |= MF_GRAYED;
                } else if state.sound_modes.ambient_mode == target {
                    f |= MF_CHECKED;
                }
                f
            };
            append_menu_item(menu, CMD_ANC_ON, "ANC (Gürültü Engelleme)", mode_flags(AmbientSoundMode::NoiseCanceling));
            append_menu_item(menu, CMD_TRANSPARENCY, "Şeffaflık Modu", mode_flags(AmbientSoundMode::Transparency));
            append_menu_item(menu, CMD_NORMAL, "Normal Mod", mode_flags(AmbientSoundMode::Normal));

            // Equalizer submenu (custom profiles + popular presets + full list).
            let eq_menu = CreatePopupMenu();
            if !eq_menu.is_null() {
                if !config.custom_eq_profiles.is_empty() {
                    for (idx, profile) in config.custom_eq_profiles.iter().enumerate() {
                        let is_active = connected
                            && state.eq_preset_id == crate::protocol::CUSTOM_EQ_PRESET_ID
                            && config
                                .active_custom_profile
                                .as_deref()
                                .is_some_and(|a| a.eq_ignore_ascii_case(&profile.name));
                        let mut flags = MF_STRING;
                        if !connected {
                            flags |= MF_GRAYED;
                        } else if is_active {
                            flags |= MF_CHECKED;
                        }
                        append_menu_item(
                            eq_menu,
                            CMD_CUSTOM_EQ_BASE + idx as u32,
                            &format!("★ {}", profile.name),
                            flags,
                        );
                    }
                    AppendMenuW(eq_menu, MF_SEPARATOR, 0, std::ptr::null());
                }

                for preset in &OFFICIAL_EQ_PRESETS {
                    let mut flags = MF_STRING;
                    if !connected {
                        flags |= MF_GRAYED;
                    } else if state.eq_preset_id == preset.id {
                        flags |= MF_CHECKED;
                    }
                    append_menu_item(
                        eq_menu,
                        CMD_EQ_PRESET_BASE + preset.id as u32,
                        preset.name,
                        flags,
                    );
                }

                let eq_label = to_wide_null("Ekolayzer (EQ)");
                AppendMenuW(menu, MF_POPUP, eq_menu as usize, eq_label.as_ptr());
            }

            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());

            // RFCOMM pause/resume for phone Soundcore app coexistence.
            let pause_label = if status == ConnectionStatus::Paused {
                "RFCOMM Bağlantısını Sürdür"
            } else {
                "Geçici Bağlantıyı Kes (Telefon Uygulaması)"
            };
            append_menu_item(menu, CMD_TOGGLE_PAUSE_RFCOMM, pause_label, MF_STRING);
            append_menu_item(
                menu,
                CMD_REFRESH,
                "Durumu Yenile",
                if connected { MF_STRING } else { MF_STRING | MF_GRAYED },
            );

            // Ajazz AK820 Pro keyboard section.
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            let kb_connected = matches!(kb_state.status, KeyboardConnectionStatus::Connected(_));
            let kb_header = match kb_state.status {
                KeyboardConnectionStatus::Connected(mode) => {
                    if let Some(pct) = kb_state.battery_percent {
                        format!("Ajazz AK820 Pro • {} • %{pct}", mode.display_name())
                    } else {
                        format!("Ajazz AK820 Pro • {}", mode.display_name())
                    }
                }
                KeyboardConnectionStatus::BluetoothReadOnly => {
                    if let Some(pct) = kb_state.battery_percent {
                        format!("Ajazz AK820 Pro • Bluetooth • %{pct}")
                    } else {
                        "Ajazz AK820 Pro • Bluetooth".to_string()
                    }
                }
                KeyboardConnectionStatus::Disconnected => "Ajazz AK820 Pro • Bağlı Değil".to_string(),
            };
            append_menu_item(menu, 0, &kb_header, MF_STRING | MF_GRAYED);
            append_menu_item(
                menu,
                CMD_KB_SYNC_CLOCK,
                "Saati Windows ile Eşitle",
                if kb_connected { MF_STRING } else { MF_STRING | MF_GRAYED },
            );
            append_menu_item(menu, CMD_KB_REFRESH, "Klavye Durumunu Yenile", MF_STRING);

            let kb_light_menu = CreatePopupMenu();
            if !kb_light_menu.is_null() {
                let quick_modes = [
                    (CMD_KB_LIGHT_OFF, Ak820LightingMode::Off, "Kapalı"),
                    (CMD_KB_LIGHT_STATIC, Ak820LightingMode::Static, "Sabit Renk"),
                    (CMD_KB_LIGHT_ROLLING, Ak820LightingMode::Rolling, "Gökkuşağı Dalgası"),
                    (CMD_KB_LIGHT_BREATH, Ak820LightingMode::Breath, "Nefes Alma"),
                    (CMD_KB_LIGHT_SPECTRUM, Ak820LightingMode::Spectrum, "Spektrum"),
                    (CMD_KB_LIGHT_FLOWING, Ak820LightingMode::Flowing, "Akış"),
                ];
                for (cmd_id, mode, label) in quick_modes {
                    let mut flags = MF_STRING;
                    if !kb_connected {
                        flags |= MF_GRAYED;
                    } else if config.keyboard.lighting.mode == mode {
                        flags |= MF_CHECKED;
                    }
                    append_menu_item(kb_light_menu, cmd_id, label, flags);
                }

                AppendMenuW(kb_light_menu, MF_SEPARATOR, 0, std::ptr::null());
                for level in 0..=5u8 {
                    let mut flags = MF_STRING;
                    if !kb_connected {
                        flags |= MF_GRAYED;
                    } else if config.keyboard.lighting.brightness == level {
                        flags |= MF_CHECKED;
                    }
                    append_menu_item(
                        kb_light_menu,
                        CMD_KB_BRIGHT_BASE + level as u32,
                        &format!("Parlaklık: {level}/5"),
                        flags,
                    );
                }

                let kb_light_label = to_wide_null("Klavye Aydınlatması");
                AppendMenuW(menu, MF_POPUP, kb_light_menu as usize, kb_light_label.as_ptr());
            }

            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());

            let auto_flags = if autostart_enabled {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            };
            append_menu_item(menu, CMD_TOGGLE_AUTOSTART, "Windows ile Başlat", auto_flags);
            append_menu_item(menu, CMD_EXIT, "Çıkış", MF_STRING);

            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            SetForegroundWindow(self.hwnd);
            TrackPopupMenuEx(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                self.hwnd,
                std::ptr::null(),
            );
            DestroyMenu(menu);
        }
    }

    /// Creates a zeroed `NOTIFYICONDATAW` pre-populated with `cbSize`, `hWnd`, and `uID`.
    fn base_nid(&self) -> NOTIFYICONDATAW {
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = TRAY_ICON_ID;
        nid
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        if self.added {
            let nid = self.base_nid();
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &nid);
            }
        }
        if !self.current_icon.is_null() {
            unsafe {
                DestroyIcon(self.current_icon);
            }
        }
    }
}

/// Appends a single UTF-16 item to a Win32 popup menu.
unsafe fn append_menu_item(menu: windows_sys::Win32::UI::WindowsAndMessaging::HMENU, id: u32, text: &str, flags: u32) {
    let wide = to_wide_null(text);
    unsafe {
        AppendMenuW(menu, flags, id as usize, wide.as_ptr());
    }
}

/// Builds the tray icon hover tooltip string (max 127 UTF-16 characters per Win32 spec).
fn build_tooltip(status: ConnectionStatus, state: &DeviceState, kb_state: &KeyboardState) -> String {
    let q21i_line = match status {
        ConnectionStatus::Connected => {
            let charge = if state.is_charging { " ⚡" } else { "" };
            format!(
                "Q21i: %{}{} • {}",
                state.battery_percent(),
                charge,
                state.sound_modes.ambient_mode.display_name()
            )
        }
        ConnectionStatus::Connecting => "Q21i: Bağlanıyor...".to_string(),
        ConnectionStatus::Paused => "Q21i: Duraklatıldı".to_string(),
        ConnectionStatus::Disconnected => "Q21i: Bağlı Değil".to_string(),
    };

    let kb_line = match kb_state.status {
        KeyboardConnectionStatus::Connected(mode) => {
            if let Some(pct) = kb_state.battery_percent {
                format!("AK820: {} • %{pct}", mode.display_name())
            } else {
                format!("AK820: {}", mode.display_name())
            }
        }
        KeyboardConnectionStatus::BluetoothReadOnly => {
            if let Some(pct) = kb_state.battery_percent {
                format!("AK820: BT • %{pct}")
            } else {
                "AK820: Bluetooth".to_string()
            }
        }
        KeyboardConnectionStatus::Disconnected => "AK820: Bağlı Değil".to_string(),
    };

    if let Some(ref synced) = kb_state.last_clock_sync {
        format!("{q21i_line}\n{kb_line}\nSaat: {synced}")
    } else {
        format!("{q21i_line}\n{kb_line}")
    }
}

/// Copies a Rust string into a fixed-length UTF-16 Win32 buffer with guaranteed null termination.
fn write_wide_slice(dest: &mut [u16], text: &str) {
    dest.fill(0);
    let max_chars = dest.len().saturating_sub(1);
    for (slot, code_unit) in dest.iter_mut().take(max_chars).zip(text.encode_utf16()) {
        *slot = code_unit;
    }
}

/// Draws a battery percentage badge with a colored bottom indicator bar onto the tray canvas.
fn draw_battery_badge(
    canvas: &Canvas,
    fsize: f32,
    pct: u8,
    text_color: Argb,
    bar_color: Argb,
    taskbar_is_dark: bool,
) {
    let badge_bg = if taskbar_is_dark {
        Argb::rgba(0x38, 0xFF, 0xFF, 0xFF)
    } else {
        Argb::rgba(0x18, 0x00, 0x00, 0x00)
    };
    canvas.fill_rounded_rect(
        fsize * 0.04,
        fsize * 0.04,
        fsize * 0.92,
        fsize * 0.92,
        fsize * 0.22,
        badge_bg,
    );

    let pct_label = format!("{pct}");
    let font_px = if pct >= 100 {
        fsize * 0.44
    } else {
        fsize * 0.56
    };

    canvas.draw_text(
        &pct_label,
        -fsize * 0.05,
        fsize * 0.04,
        fsize * 1.10,
        fsize * 0.70,
        font_px,
        true,
        text_color,
        TextAlign::Center,
        TextVAlign::Middle,
    );

    let bar_w = fsize * 0.72;
    let bar_h = (fsize * 0.14).max(2.0);
    canvas.fill_rounded_rect(
        (fsize - bar_w) * 0.5,
        fsize - bar_h - fsize * 0.10,
        bar_w,
        bar_h,
        bar_h * 0.5,
        bar_color,
    );
}

/// Renders a crisp, DPI-aware dynamic `HICON` into an offscreen 32-bit ARGB DIB bitmap.
///
/// Smart priority visual design:
/// - Priority 1 (Q21i Connected): Q21i battery % + ANC/Transparency/Normal indicator bar.
/// - Priority 2 (Q21i Paused): Amber pause icon.
/// - Priority 3 (Q21i Disconnected, AK820 Connected with known battery): AK820 battery % + violet bar.
/// - Fallback (Disconnected/Connecting): Headphone arc glyph (+ violet active dot if AK820 is connected).
fn render_dynamic_tray_icon(
    status: ConnectionStatus,
    state: &DeviceState,
    kb_state: &KeyboardState,
    palette: &ThemePalette,
) -> HICON {
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64);
    let fsize = size as f32;

    let mut bmi: BITMAPINFO = unsafe { std::mem::zeroed() };
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = size;
    bmi.bmiHeader.biHeight = -size; // Top-down DIB.
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;

    let screen_dc = unsafe { GetDC(std::ptr::null_mut()) };
    let mem_dc = unsafe { CreateCompatibleDC(screen_dc) };
    let mut bits: *mut c_void = std::ptr::null_mut();
    let color_bmp = unsafe {
        CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0)
    };
    let old_bmp = unsafe { SelectObject(mem_dc, color_bmp as *mut c_void) };

    if let Some(canvas) = Canvas::from_hdc(mem_dc) {
        // Clear to fully transparent ARGB.
        canvas.clear(Argb(0x0000_0000));

        let fg = if palette.taskbar_is_dark {
            Argb::rgb(0xFF, 0xFF, 0xFF)
        } else {
            Argb::rgb(0x18, 0x18, 0x18)
        };
        let muted = if palette.taskbar_is_dark {
            Argb::rgba(0xAA, 0xCC, 0xCC, 0xCC)
        } else {
            Argb::rgba(0xAA, 0x55, 0x55, 0x55)
        };
        let kb_violet = Argb::rgb(0xA7, 0x8B, 0xFA);

        match status {
            ConnectionStatus::Connected => {
                let pct = state.battery_percent();
                let mode_bar_color = match state.sound_modes.ambient_mode {
                    AmbientSoundMode::NoiseCanceling => Argb::rgb(0x38, 0xBD, 0xF8),
                    AmbientSoundMode::Transparency => Argb::rgb(0x34, 0xD3, 0x99),
                    AmbientSoundMode::Normal => {
                        if palette.taskbar_is_dark {
                            Argb::rgb(0x9C, 0xA3, 0xAF)
                        } else {
                            Argb::rgb(0x6B, 0x72, 0x80)
                        }
                    }
                };
                let text_color = if state.is_charging {
                    Argb::rgb(0x4A, 0xDE, 0x80)
                } else if pct <= 20 {
                    Argb::rgb(0xF8, 0x71, 0x71)
                } else {
                    fg
                };
                draw_battery_badge(
                    &canvas,
                    fsize,
                    pct,
                    text_color,
                    mode_bar_color,
                    palette.taskbar_is_dark,
                );
            }
            ConnectionStatus::Paused => {
                // Amber pause icon inside rounded badge.
                canvas.stroke_rounded_rect(
                    fsize * 0.10,
                    fsize * 0.10,
                    fsize * 0.80,
                    fsize * 0.80,
                    fsize * 0.22,
                    Argb::rgb(0xFB, 0xBF, 0x24),
                    (fsize * 0.09).max(1.5),
                );
                let bw = (fsize * 0.14).max(2.0);
                let bh = fsize * 0.42;
                canvas.fill_rounded_rect(
                    fsize * 0.30,
                    fsize * 0.29,
                    bw,
                    bh,
                    bw * 0.4,
                    Argb::rgb(0xFB, 0xBF, 0x24),
                );
                canvas.fill_rounded_rect(
                    fsize * 0.56,
                    fsize * 0.29,
                    bw,
                    bh,
                    bw * 0.4,
                    Argb::rgb(0xFB, 0xBF, 0x24),
                );
            }
            ConnectionStatus::Connecting | ConnectionStatus::Disconnected => {
                let kb_active = kb_state.status != KeyboardConnectionStatus::Disconnected;
                if kb_active && let Some(pct) = kb_state.battery_percent {
                    let text_color = if pct <= 20 {
                        Argb::rgb(0xF8, 0x71, 0x71)
                    } else {
                        fg
                    };
                    draw_battery_badge(
                        &canvas,
                        fsize,
                        pct,
                        text_color,
                        kb_violet,
                        palette.taskbar_is_dark,
                    );
                } else {
                    // Minimal headphone silhouette (arch + two earcups).
                    let stroke = (fsize * 0.11).max(1.6);
                    let c = if status == ConnectionStatus::Connecting {
                        Argb::rgb(0x38, 0xBD, 0xF8)
                    } else {
                        muted
                    };
                    canvas.stroke_ellipse(
                        fsize * 0.18,
                        fsize * 0.16,
                        fsize * 0.64,
                        fsize * 0.64,
                        c,
                        stroke,
                    );
                    let cup_w = fsize * 0.22;
                    let cup_h = fsize * 0.36;
                    canvas.fill_rounded_rect(
                        fsize * 0.10,
                        fsize * 0.50,
                        cup_w,
                        cup_h,
                        cup_w * 0.45,
                        c,
                    );
                    canvas.fill_rounded_rect(
                        fsize * 0.68,
                        fsize * 0.50,
                        cup_w,
                        cup_h,
                        cup_w * 0.45,
                        c,
                    );
                    // Subtle violet dot at bottom-right indicating AK820 Pro keyboard is active.
                    if kb_active {
                        let dot_d = (fsize * 0.26).max(4.0);
                        canvas.fill_ellipse(
                            fsize - dot_d - fsize * 0.04,
                            fsize - dot_d - fsize * 0.04,
                            dot_d,
                            dot_d,
                            kb_violet,
                        );
                    }
                }
            }
        }
    }

    // Create a 1-bpp empty mask bitmap paired with the 32-bpp ARGB color bitmap.
    let mask_bmp = unsafe { CreateBitmap(size, size, 1, 1, std::ptr::null()) };
    let icon_info = ICONINFO {
        fIcon: 1,
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask_bmp,
        hbmColor: color_bmp,
    };

    let hicon = unsafe { CreateIconIndirect(&icon_info) };

    unsafe {
        SelectObject(mem_dc, old_bmp);
        DeleteObject(color_bmp as *mut c_void);
        DeleteObject(mask_bmp as *mut c_void);
        DeleteDC(mem_dc);
        ReleaseDC(std::ptr::null_mut(), screen_dc);
    }

    hicon
}
