//! Lightweight native Windows 11-style tabbed flyout popup window.
//!
//! Rendered with transient double-buffered GDI+ inside `WM_PAINT` (zero persistent GPU/bitmap
//! memory when hidden). Supports Per-Monitor DPI scaling, Dark/Light Windows themes, smooth
//! 8-band EQ dragging with debounced RFCOMM updates, and live Dual Connections management.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, EndPaint, InvalidateRect, PAINTSTRUCT, SRCCOPY,
    SelectObject,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE,
};
use windows_sys::Win32::UI::Controls::Dialogs::{
    CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, ChooseColorW,
};
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CS_HREDRAW, CS_VREDRAW, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyMenu, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW, HWND_TOPMOST, IDC_ARROW,
    IDC_HAND, IsWindowVisible, KillTimer, LoadCursorW, MF_CHECKED, MF_SEPARATOR, MF_STRING,
    RegisterClassW, SPI_GETWORKAREA, SW_HIDE, SW_SHOW, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    SystemParametersInfoW, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN, TrackPopupMenuEx,
    WA_INACTIVE, WM_ACTIVATE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_SETCURSOR, WM_TIMER, WNDCLASSW,
    WS_CLIPSIBLINGS, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::ak820_hid::{KeyboardConnectionStatus, KeyboardState};
use crate::ak820_protocol::{
    ALL_LIGHTING_MODES, ALL_SLEEP_TIMERS, Ak820LightingConfig, Ak820LightingMode, Ak820Rgb,
    Ak820Settings, Ak820SleepTimer,
};
use crate::bluetooth::ConnectionStatus;
use crate::config::{AppConfig, to_wide_null};
use crate::gdiplus::{Canvas, TextAlign, TextVAlign};
use crate::input_dialog::prompt_profile_name;
use crate::protocol::{
    AmbientSoundMode, CUSTOM_EQ_PRESET_ID, DeviceState, EQ_BAND_LABELS, OFFICIAL_EQ_PRESETS,
    find_official_preset,
};
use crate::theme::{Argb, ThemePalette};

/// Win32 class name for the flyout popup window.
const FLYOUT_CLASS_NAME: &str = "SoundcoreQ21iFlyoutWindow";

/// Logical dimensions of the flyout window at 96 DPI (100% scale).
const LOGICAL_WIDTH: f32 = 368.0;
const LOGICAL_HEIGHT: f32 = 508.0;

/// Vertical space reserved at the top for the dual-device switcher pill.
const DEVICE_BAR_OFFSET: f32 = 40.0;

/// Timer ID used to debounce live 8-band EQ slider drag packets (120 ms).
const TIMER_EQ_DEBOUNCE: usize = 1;

/// Quick EQ preset IDs shown as one-click chips on the Control tab.
const QUICK_PRESET_IDS: [u16; 6] = [0x0000, 0x0002, 0x0001, 0x0011, 0x0005, 0x0009];

/// Ten quick color swatches offered on the AK820 Pro Lighting tab.
const QUICK_KB_SWATCHES: [Ak820Rgb; 10] = [
    Ak820Rgb::new(0xFF, 0x3B, 0x30), // Red
    Ak820Rgb::new(0xFF, 0x95, 0x00), // Orange
    Ak820Rgb::new(0xFF, 0xCC, 0x00), // Yellow
    Ak820Rgb::new(0x34, 0xC7, 0x59), // Green
    Ak820Rgb::new(0x00, 0xC7, 0xBE), // Teal
    Ak820Rgb::new(0x00, 0x7A, 0xFF), // Blue
    Ak820Rgb::new(0x58, 0x56, 0xD6), // Indigo
    Ak820Rgb::new(0xAF, 0x52, 0xDE), // Purple
    Ak820Rgb::new(0xFF, 0x2D, 0x55), // Pink
    Ak820Rgb::new(0xFF, 0xFF, 0xFF), // White
];

/// Top-level device selected in the unified flyout switcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveDevice {
    Headphones,
    Keyboard,
}

/// Active tab selected in the soundcore Q21i NC view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlyoutTab {
    Control,
    Equalizer,
    Settings,
}

/// Active sub-tab selected in the Ajazz AK820 Pro view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyboardTab {
    Lighting,
    Settings,
}

/// Interactive region identifier returned by hit-testing in logical coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HitTarget {
    SelectDevice(ActiveDevice),
    Tab(FlyoutTab),
    KbTab(KeyboardTab),
    AmbientMode(AmbientSoundMode),
    QuickPreset(u16),
    QuickCustomProfile,
    TogglePauseRfcomm,
    RefreshDevice,
    EqProfileSelector,
    EqSlider(usize),
    EqSaveProfile,
    EqDeleteProfile,
    EqResetFlat,
    ToggleDualConnections,
    DualDeviceAction(usize),
    ToggleAutostart,
    ToggleLowBatteryNotify,
    ToggleAncNotify,
    KbSyncClock,
    KbRefresh,
    KbModeSelector,
    KbColorSwatch(usize),
    KbCustomColor,
    KbToggleRainbow,
    KbBrightness(u8),
    KbSpeed(u8),
    KbDirection(u8),
    KbSleepTimer(Ak820SleepTimer),
    KbResponseLevel(u8),
    KbToggleLockWin,
    KbToggleLockAltF4,
    KbToggleLockAltTab,
    KbToggleFnToggle,
    KbToggleAutoSyncClock,
    KbToggleLowBatteryNotify,
}

/// Logical-coordinate rectangle used for layout and hit-testing.
#[derive(Debug, Clone, Copy)]
struct LogicalRect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl LogicalRect {
    const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

/// Actions emitted from the flyout UI to the main application controller.
#[derive(Debug, Clone)]
pub enum FlyoutAction {
    SetAmbientMode(AmbientSoundMode),
    ApplyOfficialPreset(u16),
    ApplyCustomEq {
        bands_tenths_db: [i16; 8],
        profile_name: Option<String>,
    },
    SaveCustomProfile {
        name: String,
        bands_tenths_db: [i16; 8],
    },
    DeleteCustomProfile(String),
    TogglePauseRfcomm,
    RefreshDevice,
    SetDualConnectionsEnabled(bool),
    ConnectDualDevice([u8; 6]),
    DisconnectDualDevice([u8; 6]),
    ToggleAutostart,
    ToggleLowBatteryNotify,
    ToggleAncNotify,
    KbSyncClock,
    KbRefresh,
    KbApplyLighting(Ak820LightingConfig),
    KbApplySettings(Ak820Settings),
    KbToggleAutoSyncClock,
    KbToggleLowBatteryNotify,
    KbUpdateCustomColors([u32; 16]),
}

/// Shared callback trait or closure bridge passed into the flyout window.
type ActionCallback = Box<dyn FnMut(FlyoutAction)>;

/// Internal mutable state owned by the flyout window and accessed via `GWLP_USERDATA`.
struct FlyoutInner {
    hwnd: HWND,
    active_device: ActiveDevice,
    active_tab: FlyoutTab,
    kb_tab: KeyboardTab,
    status: ConnectionStatus,
    state: DeviceState,
    kb_state: KeyboardState,
    config: AppConfig,
    autostart_enabled: bool,
    palette: ThemePalette,
    /// Local copy of the 8-band EQ being edited (stays smooth while dragging).
    draft_eq_bands: [i16; 8],
    /// Currently hovered hit target.
    hovered: Option<HitTarget>,
    /// Index of EQ band currently being dragged (0..8), if any.
    dragging_band: Option<usize>,
    /// True while a modal sub-menu or dialog is open (suppresses auto-hide on WM_ACTIVATE).
    suppress_auto_hide: bool,
    /// Monotonic millisecond timestamp when the flyout auto-hid on focus loss,
    /// preventing an immediate re-open when the user clicks the tray icon to dismiss it.
    last_auto_hide_ms: u64,
    /// Scroll offset (device rows) for the Dual Connections list on the Settings tab.
    dual_scroll_offset: usize,
    /// Computed clickable regions from the current layout frame.
    hit_boxes: Vec<(LogicalRect, HitTarget)>,
    /// Tracks whether `TrackMouseEvent(TME_LEAVE)` is currently armed.
    tracking_mouse: bool,
    /// Callback delivering user actions back to the application controller.
    on_action: ActionCallback,
}

/// Owned handle to the Windows 11-style flyout popup window.
pub struct FlyoutWindow {
    inner: Box<FlyoutInner>,
}

impl FlyoutWindow {
    /// Creates the hidden flyout popup window ready to be shown on tray left-click.
    pub fn new(
        status: ConnectionStatus,
        state: DeviceState,
        kb_state: KeyboardState,
        config: AppConfig,
        autostart_enabled: bool,
        palette: ThemePalette,
        on_action: ActionCallback,
    ) -> Self {
        let hinstance = unsafe { GetModuleHandleW(std::ptr::null()) };
        let class_w = to_wide_null(FLYOUT_CLASS_NAME);

        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(flyout_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) },
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_w.as_ptr(),
        };
        unsafe {
            RegisterClassW(&wc);
        }

        let title_w = to_wide_null("soundcore Q21i NC & Ajazz AK820 Pro");
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                class_w.as_ptr(),
                title_w.as_ptr(),
                WS_POPUP | WS_CLIPSIBLINGS,
                0,
                0,
                LOGICAL_WIDTH as i32,
                LOGICAL_HEIGHT as i32,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinstance,
                std::ptr::null(),
            )
        };

        let draft_eq_bands = state.eq_bands_tenths_db;
        let initial_device = if status == ConnectionStatus::Connected {
            ActiveDevice::Headphones
        } else if kb_state.status != KeyboardConnectionStatus::Disconnected {
            ActiveDevice::Keyboard
        } else {
            ActiveDevice::Headphones
        };
        let mut inner = Box::new(FlyoutInner {
            hwnd,
            active_device: initial_device,
            active_tab: FlyoutTab::Control,
            kb_tab: KeyboardTab::Lighting,
            status,
            state,
            kb_state,
            config,
            autostart_enabled,
            palette,
            draft_eq_bands,
            hovered: None,
            dragging_band: None,
            suppress_auto_hide: false,
            last_auto_hide_ms: 0,
            dual_scroll_offset: 0,
            hit_boxes: Vec::with_capacity(48),
            tracking_mouse: false,
            on_action,
        });

        let ptr: *mut FlyoutInner = &mut *inner;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
        }

        inner.apply_dwm_attributes();

        Self { inner }
    }

    /// Toggles visibility of the flyout anchored cleanly above the Windows taskbar.
    pub fn toggle(&mut self) {
        if self.is_visible() {
            self.hide();
        } else {
            // If the flyout just auto-hid because the user clicked the tray icon to close it,
            // do not immediately pop it back open.
            let now = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
            if now.saturating_sub(self.inner.last_auto_hide_ms) < 250 {
                return;
            }
            self.show();
        }
    }

    /// Shows and focuses the flyout positioned near the bottom-right tray area.
    pub fn show(&mut self) {
        self.inner.apply_dwm_attributes();
        let scale = self.inner.dpi_scale();
        let phys_w = (LOGICAL_WIDTH * scale).round() as i32;
        let phys_h = (LOGICAL_HEIGHT * scale).round() as i32;
        let margin = (12.0 * scale).round() as i32;

        let mut work_area = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        unsafe {
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                (&mut work_area as *mut RECT) as *mut c_void,
                0,
            );
        }

        let x = (work_area.right - phys_w - margin).max(work_area.left + margin);
        let y = (work_area.bottom - phys_h - margin).max(work_area.top + margin);

        unsafe {
            SetWindowPos(
                self.inner.hwnd,
                HWND_TOPMOST,
                x,
                y,
                phys_w,
                phys_h,
                SWP_SHOWWINDOW,
            );
            ShowWindow(self.inner.hwnd, SW_SHOW);
            SetForegroundWindow(self.inner.hwnd);
            InvalidateRect(self.inner.hwnd, std::ptr::null(), 0);
        }
    }

    /// Hides the flyout without retaining any offscreen surfaces.
    pub fn hide(&mut self) {
        self.inner.hovered = None;
        self.inner.dragging_band = None;
        unsafe {
            KillTimer(self.inner.hwnd, TIMER_EQ_DEBOUNCE);
            ShowWindow(self.inner.hwnd, SW_HIDE);
        }
    }

    /// Returns true if the flyout popup is currently visible on screen.
    pub fn is_visible(&self) -> bool {
        unsafe { IsWindowVisible(self.inner.hwnd) != 0 }
    }

    /// Synchronizes fresh device states, config, and theme into the flyout.
    pub fn sync_state(
        &mut self,
        status: ConnectionStatus,
        state: &DeviceState,
        kb_state: &KeyboardState,
        config: &AppConfig,
        autostart_enabled: bool,
        palette: ThemePalette,
    ) {
        let theme_changed = self.inner.palette.is_dark != palette.is_dark
            || self.inner.palette.accent != palette.accent;
        self.inner.status = status;
        self.inner.state = state.clone();
        self.inner.kb_state = kb_state.clone();
        self.inner.config = config.clone();
        self.inner.autostart_enabled = autostart_enabled;
        self.inner.palette = palette;

        // Only overwrite the slider draft bands when the user is not actively dragging a fader.
        if self.inner.dragging_band.is_none() {
            self.inner.draft_eq_bands = state.eq_bands_tenths_db;
        }

        if theme_changed {
            self.inner.apply_dwm_attributes();
        }
        if self.is_visible() {
            unsafe {
                InvalidateRect(self.inner.hwnd, std::ptr::null(), 0);
            }
        }
    }
}

impl Drop for FlyoutWindow {
    fn drop(&mut self) {
        unsafe {
            SetWindowLongPtrW(self.inner.hwnd, GWLP_USERDATA, 0);
            DestroyWindow(self.inner.hwnd);
        }
    }
}

impl FlyoutInner {
    /// Returns the window's current DPI scale factor (`1.0` at 96 DPI, `1.25` at 120 DPI, etc.).
    fn dpi_scale(&self) -> f32 {
        let dpi = unsafe { GetDpiForWindow(self.hwnd) };
        if dpi == 0 {
            1.0
        } else {
            (dpi as f32) / 96.0
        }
    }

    /// Applies Windows 11 rounded corners, dark/light DWM frame, and themed hairline border.
    fn apply_dwm_attributes(&self) {
        let corner_pref: u32 = DWMWCP_ROUND as u32;
        let dark_val: i32 = if self.palette.is_dark { 1 } else { 0 };
        let border_color: u32 = self.palette.window_border.to_colorref();

        unsafe {
            DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                (&corner_pref as *const u32) as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );
            DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                (&dark_val as *const i32) as *const c_void,
                std::mem::size_of::<i32>() as u32,
            );
            DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_BORDER_COLOR as u32,
                (&border_color as *const u32) as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );
        }
    }

    /// Invalidates the flyout client region to trigger a clean repaint.
    fn request_repaint(&self) {
        unsafe {
            InvalidateRect(self.hwnd, std::ptr::null(), 0);
        }
    }

    /// Returns the human-readable name of the currently active EQ preset or custom profile.
    fn active_eq_label(&self) -> String {
        if self.state.eq_preset_id == CUSTOM_EQ_PRESET_ID {
            if let Some(ref name) = self.config.active_custom_profile {
                return format!("★ {name}");
            }
            return "Özel EQ".to_string();
        }
        find_official_preset(self.state.eq_preset_id)
            .map(|p| p.name.to_string())
            .unwrap_or_else(|| "Özel EQ".to_string())
    }

    /// Opens a native Win32 popup menu listing all saved custom profiles and all 22 Soundcore presets.
    fn open_eq_selector_menu(&mut self, anchor_logical: LogicalRect) {
        if self.status != ConnectionStatus::Connected {
            return;
        }
        self.suppress_auto_hide = true;

        let scale = self.dpi_scale();
        let mut pt = POINT {
            x: (anchor_logical.x * scale).round() as i32,
            y: ((anchor_logical.y + anchor_logical.h + 4.0) * scale).round() as i32,
        };
        let mut wrect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(self.hwnd, &mut wrect);
        }
        pt.x += wrect.left;
        pt.y += wrect.top;

        let chosen = unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                self.suppress_auto_hide = false;
                return;
            }

            // Custom saved profiles at the top (IDs 100..).
            if !self.config.custom_eq_profiles.is_empty() {
                for (i, prof) in self.config.custom_eq_profiles.iter().enumerate() {
                    let is_active = self.state.eq_preset_id == CUSTOM_EQ_PRESET_ID
                        && self
                            .config
                            .active_custom_profile
                            .as_deref()
                            .is_some_and(|a| a.eq_ignore_ascii_case(&prof.name));
                    let flags = if is_active {
                        MF_STRING | MF_CHECKED
                    } else {
                        MF_STRING
                    };
                    let txt = to_wide_null(&format!("★ {}", prof.name));
                    AppendMenuW(menu, flags, 100 + i, txt.as_ptr());
                }
                AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            }

            // All 22 official Soundcore presets (IDs 1..=22).
            for preset in &OFFICIAL_EQ_PRESETS {
                let flags = if self.state.eq_preset_id == preset.id {
                    MF_STRING | MF_CHECKED
                } else {
                    MF_STRING
                };
                let txt = to_wide_null(preset.name);
                AppendMenuW(menu, flags, (preset.id as usize) + 1, txt.as_ptr());
            }

            let cmd = TrackPopupMenuEx(
                menu,
                TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                self.hwnd,
                std::ptr::null(),
            );
            DestroyMenu(menu);
            cmd as usize
        };

        self.suppress_auto_hide = false;

        if chosen >= 100 {
            let idx = chosen - 100;
            if let Some(prof) = self.config.custom_eq_profiles.get(idx).cloned() {
                self.draft_eq_bands = prof.bands_tenths_db;
                (self.on_action)(FlyoutAction::ApplyCustomEq {
                    bands_tenths_db: prof.bands_tenths_db,
                    profile_name: Some(prof.name),
                });
            }
        } else if (1..=OFFICIAL_EQ_PRESETS.len()).contains(&chosen) {
            let preset_id = (chosen - 1) as u16;
            if let Some(preset) = find_official_preset(preset_id) {
                self.draft_eq_bands = preset.bands_tenths_db;
                (self.on_action)(FlyoutAction::ApplyOfficialPreset(preset_id));
            }
        }
        self.request_repaint();
    }

    /// Opens a native Win32 popup menu listing all 20 AK820 Pro RGB lighting modes.
    fn open_kb_mode_selector_menu(&mut self, anchor_logical: LogicalRect) {
        if !matches!(self.kb_state.status, KeyboardConnectionStatus::Connected(_)) {
            return;
        }
        self.suppress_auto_hide = true;

        let scale = self.dpi_scale();
        let mut pt = POINT {
            x: (anchor_logical.x * scale).round() as i32,
            y: ((anchor_logical.y + anchor_logical.h + 4.0) * scale).round() as i32,
        };
        let mut wrect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(self.hwnd, &mut wrect);
        }
        pt.x += wrect.left;
        pt.y += wrect.top;

        let chosen = unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                self.suppress_auto_hide = false;
                return;
            }
            for (idx, &mode) in ALL_LIGHTING_MODES.iter().enumerate() {
                let flags = if self.config.keyboard.lighting.mode == mode {
                    MF_STRING | MF_CHECKED
                } else {
                    MF_STRING
                };
                let txt = to_wide_null(mode.display_name());
                AppendMenuW(menu, flags, idx + 1, txt.as_ptr());
            }
            let cmd = TrackPopupMenuEx(
                menu,
                TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                self.hwnd,
                std::ptr::null(),
            );
            DestroyMenu(menu);
            cmd as usize
        };

        self.suppress_auto_hide = false;

        if let Some(&mode) = chosen.checked_sub(1).and_then(|i| ALL_LIGHTING_MODES.get(i)) {
            let mut next = self.config.keyboard.lighting;
            next.mode = mode;
            self.config.keyboard.lighting = next;
            (self.on_action)(FlyoutAction::KbApplyLighting(next));
        }
        self.request_repaint();
    }

    /// Opens the native Win32 `ChooseColorW` dialog to pick a custom RGB backlight color.
    fn open_kb_color_picker(&mut self) {
        self.suppress_auto_hide = true;
        let mut custom_colors = self.config.keyboard.custom_colors;
        let mut cc: CHOOSECOLORW = unsafe { std::mem::zeroed() };
        cc.lStructSize = std::mem::size_of::<CHOOSECOLORW>() as u32;
        cc.hwndOwner = self.hwnd;
        cc.rgbResult = self.config.keyboard.lighting.color.to_colorref();
        cc.lpCustColors = custom_colors.as_mut_ptr();
        cc.Flags = CC_RGBINIT | CC_FULLOPEN;

        let accepted = unsafe { ChooseColorW(&mut cc) } != 0;
        self.suppress_auto_hide = false;

        // Restore topmost flyout visibility after closing the modal color dialog.
        unsafe {
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_SHOWWINDOW | 0x0001 | 0x0002,
            );
            SetForegroundWindow(self.hwnd);
        }

        if accepted {
            self.config.keyboard.custom_colors = custom_colors;
            (self.on_action)(FlyoutAction::KbUpdateCustomColors(custom_colors));

            let mut next = self.config.keyboard.lighting;
            next.color = Ak820Rgb::from_colorref(cc.rgbResult);
            next.rainbow = false;
            if next.mode == Ak820LightingMode::Off {
                next.mode = Ak820LightingMode::Static;
            }
            self.config.keyboard.lighting = next;
            (self.on_action)(FlyoutAction::KbApplyLighting(next));
        }
        self.request_repaint();
    }

    /// Maps a logical Y coordinate inside the 8-band EQ slider track to tenths of a dB (`-60..=60`).
    fn eq_y_to_tenths_db(py: f32) -> i16 {
        let track_top = 186.0f32 + DEVICE_BAR_OFFSET;
        let track_bottom = 330.0f32 + DEVICE_BAR_OFFSET;
        let ratio = ((track_bottom - py) / (track_bottom - track_top)).clamp(0.0, 1.0);
        // Snap cleanly to 0.5 dB steps (-60..=+60 tenths dB).
        let raw = -60.0 + ratio * 120.0;
        let snapped = (raw / 5.0).round() as i16 * 5;
        snapped.clamp(-60, 60)
    }

    /// Maps tenths of a dB (`-60..=60`) to a logical Y coordinate inside the EQ track.
    fn eq_tenths_db_to_y(tenths_db: i16) -> f32 {
        let track_top = 186.0f32 + DEVICE_BAR_OFFSET;
        let track_bottom = 330.0f32 + DEVICE_BAR_OFFSET;
        let ratio = ((tenths_db.clamp(-60, 60) + 60) as f32) / 120.0;
        track_bottom - ratio * (track_bottom - track_top)
    }

    /// Schedules a debounced EQ packet transmission (120 ms) during continuous slider drags.
    fn schedule_eq_send(&self) {
        unsafe {
            SetTimer(self.hwnd, TIMER_EQ_DEBOUNCE, 120, None);
        }
    }

    /// Immediately transmits the current `draft_eq_bands` as Custom EQ (`0xFEFE`).
    fn flush_eq_send(&mut self) {
        unsafe {
            KillTimer(self.hwnd, TIMER_EQ_DEBOUNCE);
        }
        if self.status == ConnectionStatus::Connected {
            let bands = self.draft_eq_bands;
            (self.on_action)(FlyoutAction::ApplyCustomEq {
                bands_tenths_db: bands,
                profile_name: None,
            });
        }
    }

    /// Handles a mouse click in logical coordinates.
    fn handle_click(&mut self, lx: f32, ly: f32) {
        let hit = self
            .hit_boxes
            .iter()
            .rev()
            .find(|(r, _)| r.contains(lx, ly))
            .map(|&(r, t)| (r, t));

        let Some((rect, target)) = hit else {
            return;
        };

        let connected = self.status == ConnectionStatus::Connected;
        let kb_connected = matches!(self.kb_state.status, KeyboardConnectionStatus::Connected(_));

        match target {
            HitTarget::SelectDevice(dev) => {
                if self.active_device != dev {
                    self.active_device = dev;
                    self.hovered = None;
                    self.dragging_band = None;
                    self.request_repaint();
                }
            }
            HitTarget::Tab(tab) => {
                if self.active_tab != tab {
                    self.active_tab = tab;
                    self.request_repaint();
                }
            }
            HitTarget::KbTab(tab) => {
                if self.kb_tab != tab {
                    self.kb_tab = tab;
                    self.request_repaint();
                }
            }
            HitTarget::AmbientMode(mode) if connected => {
                (self.on_action)(FlyoutAction::SetAmbientMode(mode));
            }
            HitTarget::QuickPreset(preset_id) if connected => {
                if let Some(p) = find_official_preset(preset_id) {
                    self.draft_eq_bands = p.bands_tenths_db;
                }
                (self.on_action)(FlyoutAction::ApplyOfficialPreset(preset_id));
            }
            HitTarget::QuickCustomProfile if connected => {
                if let Some(prof) = self.config.custom_eq_profiles.first().cloned() {
                    self.draft_eq_bands = prof.bands_tenths_db;
                    (self.on_action)(FlyoutAction::ApplyCustomEq {
                        bands_tenths_db: prof.bands_tenths_db,
                        profile_name: Some(prof.name),
                    });
                }
            }
            HitTarget::TogglePauseRfcomm => {
                (self.on_action)(FlyoutAction::TogglePauseRfcomm);
            }
            HitTarget::RefreshDevice if connected => {
                (self.on_action)(FlyoutAction::RefreshDevice);
            }
            HitTarget::EqProfileSelector if connected => {
                self.open_eq_selector_menu(rect);
            }
            HitTarget::EqSlider(band_idx) if connected => {
                self.dragging_band = Some(band_idx);
                self.draft_eq_bands[band_idx] = Self::eq_y_to_tenths_db(ly);
                unsafe {
                    SetCapture(self.hwnd);
                }
                self.schedule_eq_send();
                self.request_repaint();
            }
            HitTarget::EqSaveProfile => {
                self.suppress_auto_hide = true;
                let default_name = self
                    .config
                    .active_custom_profile
                    .clone()
                    .unwrap_or_else(|| "Özel Profil".to_string());
                let entered =
                    prompt_profile_name(self.hwnd, &default_name, self.palette.is_dark);
                self.suppress_auto_hide = false;

                // Keep the flyout visible and focused after dismissing the modal dialog.
                unsafe {
                    SetWindowPos(
                        self.hwnd,
                        HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW | 0x0001 | 0x0002,
                    );
                    SetForegroundWindow(self.hwnd);
                }

                if let Some(name) = entered {
                    let bands = self.draft_eq_bands;
                    (self.on_action)(FlyoutAction::SaveCustomProfile {
                        name,
                        bands_tenths_db: bands,
                    });
                }
                self.request_repaint();
            }
            HitTarget::EqDeleteProfile => {
                if let Some(active_name) = self.config.active_custom_profile.clone() {
                    (self.on_action)(FlyoutAction::DeleteCustomProfile(active_name));
                }
            }
            HitTarget::EqResetFlat if connected => {
                self.draft_eq_bands = [0; 8];
                self.flush_eq_send();
                self.request_repaint();
            }
            HitTarget::ToggleDualConnections if connected => {
                let next = !self.state.dual_connections_enabled;
                (self.on_action)(FlyoutAction::SetDualConnectionsEnabled(next));
            }
            HitTarget::DualDeviceAction(dev_idx) if connected => {
                if let Some(dev) = self.state.dual_connection_devices.get(dev_idx) {
                    if dev.is_connected {
                        (self.on_action)(FlyoutAction::DisconnectDualDevice(dev.mac_bytes));
                    } else {
                        (self.on_action)(FlyoutAction::ConnectDualDevice(dev.mac_bytes));
                    }
                }
            }
            HitTarget::ToggleAutostart => {
                (self.on_action)(FlyoutAction::ToggleAutostart);
            }
            HitTarget::ToggleLowBatteryNotify => {
                (self.on_action)(FlyoutAction::ToggleLowBatteryNotify);
            }
            HitTarget::ToggleAncNotify => {
                (self.on_action)(FlyoutAction::ToggleAncNotify);
            }
            HitTarget::KbSyncClock if kb_connected => {
                (self.on_action)(FlyoutAction::KbSyncClock);
            }
            HitTarget::KbRefresh => {
                (self.on_action)(FlyoutAction::KbRefresh);
            }
            HitTarget::KbModeSelector if kb_connected => {
                self.open_kb_mode_selector_menu(rect);
            }
            HitTarget::KbColorSwatch(idx) if kb_connected => {
                if let Some(&swatch) = QUICK_KB_SWATCHES.get(idx) {
                    let mut next = self.config.keyboard.lighting;
                    next.color = swatch;
                    next.rainbow = false;
                    if next.mode == Ak820LightingMode::Off {
                        next.mode = Ak820LightingMode::Static;
                    }
                    self.config.keyboard.lighting = next;
                    (self.on_action)(FlyoutAction::KbApplyLighting(next));
                    self.request_repaint();
                }
            }
            HitTarget::KbCustomColor if kb_connected => {
                self.open_kb_color_picker();
            }
            HitTarget::KbToggleRainbow if kb_connected => {
                let mut next = self.config.keyboard.lighting;
                next.rainbow = !next.rainbow;
                if next.rainbow && (next.mode == Ak820LightingMode::Off || next.mode == Ak820LightingMode::Static) {
                    next.mode = Ak820LightingMode::Rolling;
                }
                self.config.keyboard.lighting = next;
                (self.on_action)(FlyoutAction::KbApplyLighting(next));
                self.request_repaint();
            }
            HitTarget::KbBrightness(level) if kb_connected => {
                let mut next = self.config.keyboard.lighting;
                next.brightness = level.min(5);
                self.config.keyboard.lighting = next;
                (self.on_action)(FlyoutAction::KbApplyLighting(next));
                self.request_repaint();
            }
            HitTarget::KbSpeed(speed) if kb_connected => {
                let mut next = self.config.keyboard.lighting;
                next.speed = speed.min(5);
                self.config.keyboard.lighting = next;
                (self.on_action)(FlyoutAction::KbApplyLighting(next));
                self.request_repaint();
            }
            HitTarget::KbDirection(dir) if kb_connected => {
                let mut next = self.config.keyboard.lighting;
                next.direction = dir.min(3);
                self.config.keyboard.lighting = next;
                (self.on_action)(FlyoutAction::KbApplyLighting(next));
                self.request_repaint();
            }
            HitTarget::KbSleepTimer(sleep) if kb_connected => {
                let mut next = self.config.keyboard.settings;
                next.sleep = sleep;
                self.config.keyboard.settings = next;
                (self.on_action)(FlyoutAction::KbApplySettings(next));
                self.request_repaint();
            }
            HitTarget::KbResponseLevel(level) if kb_connected => {
                let mut next = self.config.keyboard.settings;
                next.response_level = level.clamp(1, 5);
                self.config.keyboard.settings = next;
                (self.on_action)(FlyoutAction::KbApplySettings(next));
                self.request_repaint();
            }
            HitTarget::KbToggleLockWin if kb_connected => {
                let mut next = self.config.keyboard.settings;
                next.lock_win = !next.lock_win;
                self.config.keyboard.settings = next;
                (self.on_action)(FlyoutAction::KbApplySettings(next));
                self.request_repaint();
            }
            HitTarget::KbToggleLockAltF4 if kb_connected => {
                let mut next = self.config.keyboard.settings;
                next.lock_alt_f4 = !next.lock_alt_f4;
                self.config.keyboard.settings = next;
                (self.on_action)(FlyoutAction::KbApplySettings(next));
                self.request_repaint();
            }
            HitTarget::KbToggleLockAltTab if kb_connected => {
                let mut next = self.config.keyboard.settings;
                next.lock_alt_tab = !next.lock_alt_tab;
                self.config.keyboard.settings = next;
                (self.on_action)(FlyoutAction::KbApplySettings(next));
                self.request_repaint();
            }
            HitTarget::KbToggleFnToggle if kb_connected => {
                let mut next = self.config.keyboard.settings;
                next.fn_toggle = !next.fn_toggle;
                self.config.keyboard.settings = next;
                (self.on_action)(FlyoutAction::KbApplySettings(next));
                self.request_repaint();
            }
            HitTarget::KbToggleAutoSyncClock => {
                (self.on_action)(FlyoutAction::KbToggleAutoSyncClock);
            }
            HitTarget::KbToggleLowBatteryNotify => {
                (self.on_action)(FlyoutAction::KbToggleLowBatteryNotify);
            }
            _ => {}
        }
    }

    /// Renders the entire flyout UI into a transient double-buffered 32-bit DIB and blits to `hdc`.
    fn paint(&mut self, paint_hdc: windows_sys::Win32::Graphics::Gdi::HDC) {
        let scale = self.dpi_scale();
        let phys_w = (LOGICAL_WIDTH * scale).round() as i32;
        let phys_h = (LOGICAL_HEIGHT * scale).round() as i32;

        let mut bmi: BITMAPINFO = unsafe { std::mem::zeroed() };
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = phys_w;
        bmi.bmiHeader.biHeight = -phys_h;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;

        let mem_dc = unsafe { CreateCompatibleDC(paint_hdc) };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let dib = unsafe {
            CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0)
        };
        let old_bmp = unsafe { SelectObject(mem_dc, dib as *mut c_void) };

        self.hit_boxes.clear();

        if let Some(canvas) = Canvas::from_hdc(mem_dc) {
            self.draw_ui(&canvas, scale);
        }

        unsafe {
            BitBlt(paint_hdc, 0, 0, phys_w, phys_h, mem_dc, 0, 0, SRCCOPY);
            SelectObject(mem_dc, old_bmp);
            DeleteObject(dib as *mut c_void);
            DeleteDC(mem_dc);
        }
    }

    /// Registers a clickable logical region and draws it at DPI-scaled coordinates.
    fn push_hit(&mut self, rect: LogicalRect, target: HitTarget) {
        self.hit_boxes.push((rect, target));
    }

    /// Draws the complete flyout layout (Top Device Switcher, Header, Tab Bar, and Active Body).
    fn draw_ui(&mut self, c: &Canvas, s: f32) {
        let p = self.palette;

        // Window background fill.
        c.fill_rect(0.0, 0.0, LOGICAL_WIDTH * s, LOGICAL_HEIGHT * s, p.window_bg);

        // 0. Dual-Device Switcher Pill (y: 10..42)
        self.draw_device_switcher(c, s);

        match self.active_device {
            ActiveDevice::Headphones => {
                // 1. Q21i Header Section (y: 52..106)
                self.draw_header(c, s);
                // 2. Q21i Segmented Tab Bar (y: 108..142)
                self.draw_tab_bar(c, s);
                // 3. Active Q21i Tab Content (y: 154..496)
                match self.active_tab {
                    FlyoutTab::Control => self.draw_control_tab(c, s),
                    FlyoutTab::Equalizer => self.draw_equalizer_tab(c, s),
                    FlyoutTab::Settings => self.draw_settings_tab(c, s),
                }
            }
            ActiveDevice::Keyboard => {
                // 1. AK820 Pro Header Section (y: 52..106)
                self.draw_kb_header(c, s);
                // 2. AK820 Pro Sub-Tab Bar (y: 108..142)
                self.draw_kb_tab_bar(c, s);
                // 3. Active AK820 Pro Tab Content (y: 154..496)
                match self.kb_tab {
                    KeyboardTab::Lighting => self.draw_kb_lighting_tab(c, s),
                    KeyboardTab::Settings => self.draw_kb_settings_tab(c, s),
                }
            }
        }
    }

    /// Draws the top segmented device switcher (`Q21i NC` | `AK820 Pro`) with live status dots.
    fn draw_device_switcher(&mut self, c: &Canvas, s: f32) {
        let p = self.palette;
        let bar_x = 16.0;
        let bar_y = 10.0;
        let bar_w = LOGICAL_WIDTH - 32.0;
        let bar_h = 32.0;

        c.fill_rounded_rect(bar_x * s, bar_y * s, bar_w * s, bar_h * s, 8.0 * s, p.card_bg);
        c.stroke_rounded_rect(
            bar_x * s,
            bar_y * s,
            bar_w * s,
            bar_h * s,
            8.0 * s,
            p.card_border,
            1.0 * s,
        );

        let q21i_dot = match self.status {
            ConnectionStatus::Connected => p.success_color,
            ConnectionStatus::Connecting => p.accent,
            ConnectionStatus::Paused => p.warning_color,
            ConnectionStatus::Disconnected => p.text_disabled,
        };
        let kb_dot = match self.kb_state.status {
            KeyboardConnectionStatus::Connected(_) => p.success_color,
            KeyboardConnectionStatus::BluetoothReadOnly => p.warning_color,
            KeyboardConnectionStatus::Disconnected => p.text_disabled,
        };

        let items = [
            (ActiveDevice::Headphones, "Q21i NC", q21i_dot),
            (ActiveDevice::Keyboard, "AK820 Pro", kb_dot),
        ];
        let seg_w = (bar_w - 8.0) / 2.0;

        for (idx, (dev, label, dot_col)) in items.into_iter().enumerate() {
            let rect = LogicalRect::new(
                bar_x + 4.0 + idx as f32 * seg_w,
                bar_y + 3.0,
                seg_w,
                bar_h - 6.0,
            );
            let target = HitTarget::SelectDevice(dev);
            self.push_hit(rect, target);

            let is_active = self.active_device == dev;
            let is_hover = self.hovered == Some(target);
            if is_active {
                c.fill_rounded_rect(
                    rect.x * s,
                    rect.y * s,
                    rect.w * s,
                    rect.h * s,
                    6.0 * s,
                    p.control_hover_bg,
                );
                c.stroke_rounded_rect(
                    rect.x * s,
                    rect.y * s,
                    rect.w * s,
                    rect.h * s,
                    6.0 * s,
                    p.accent.with_alpha(0xA0),
                    1.1 * s,
                );
            } else if is_hover {
                c.fill_rounded_rect(
                    rect.x * s,
                    rect.y * s,
                    rect.w * s,
                    rect.h * s,
                    6.0 * s,
                    p.control_bg,
                );
            }

            c.fill_ellipse(
                (rect.x + 14.0) * s,
                (rect.y + (rect.h - 7.0) * 0.5) * s,
                7.0 * s,
                7.0 * s,
                dot_col,
            );
            c.draw_text(
                label,
                (rect.x + 22.0) * s,
                rect.y * s,
                (rect.w - 26.0) * s,
                rect.h * s,
                12.0 * s,
                is_active,
                if is_active { p.text_primary } else { p.text_secondary },
                TextAlign::Center,
                TextVAlign::Middle,
            );
        }
    }

    /// Draws the top header with device name, connection badge, and live battery capsule.
    fn draw_header(&self, c: &Canvas, s: f32) {
        let p = self.palette;
        let off = DEVICE_BAR_OFFSET;

        // Device title.
        c.draw_text(
            &self.state.device_name,
            16.0 * s,
            (12.0 + off) * s,
            210.0 * s,
            24.0 * s,
            15.5 * s,
            true,
            p.text_primary,
            TextAlign::Left,
            TextVAlign::Middle,
        );

        // Connection status dot + label.
        let (dot_color, status_text) = match self.status {
            ConnectionStatus::Connected => (p.success_color, "Bağlı"),
            ConnectionStatus::Connecting => (p.accent, "Bağlanıyor..."),
            ConnectionStatus::Paused => (p.warning_color, "RFCOMM Duraklatıldı"),
            ConnectionStatus::Disconnected => (p.text_disabled, "Bağlı Değil"),
        };
        c.fill_ellipse(16.0 * s, (43.0 + off) * s, 8.0 * s, 8.0 * s, dot_color);
        c.draw_text(
            status_text,
            28.0 * s,
            (37.0 + off) * s,
            190.0 * s,
            20.0 * s,
            12.0 * s,
            false,
            p.text_secondary,
            TextAlign::Left,
            TextVAlign::Middle,
        );

        // Battery capsule on the right.
        let cap_x = 248.0;
        let cap_y = 16.0 + off;
        let cap_w = 104.0;
        let cap_h = 40.0;
        c.fill_rounded_rect(
            cap_x * s,
            cap_y * s,
            cap_w * s,
            cap_h * s,
            10.0 * s,
            p.card_bg,
        );
        c.stroke_rounded_rect(
            cap_x * s,
            cap_y * s,
            cap_w * s,
            cap_h * s,
            10.0 * s,
            p.card_border,
            1.0 * s,
        );

        if self.status == ConnectionStatus::Connected {
            let pct = self.state.battery_percent();
            let bat_color = if self.state.is_charging {
                p.success_color
            } else if pct <= 20 {
                p.danger_color
            } else if pct <= 40 {
                p.warning_color
            } else {
                p.success_color
            };

            // Battery outline icon.
            let bx = cap_x + 12.0;
            let by = cap_y + 13.0;
            let bw = 24.0;
            let bh = 14.0;
            c.stroke_rounded_rect(bx * s, by * s, bw * s, bh * s, 3.0 * s, bat_color, 1.5 * s);
            c.fill_rounded_rect(
                (bx + bw + 1.5) * s,
                (by + 4.0) * s,
                2.5 * s,
                6.0 * s,
                1.0 * s,
                bat_color,
            );
            let fill_w = ((bw - 5.0) * (pct as f32 / 100.0)).max(2.0);
            c.fill_rounded_rect(
                (bx + 2.5) * s,
                (by + 2.5) * s,
                fill_w * s,
                (bh - 5.0) * s,
                1.5 * s,
                bat_color,
            );

            let pct_str = if self.state.is_charging {
                format!("⚡%{pct}")
            } else {
                format!("%{pct}")
            };
            c.draw_text(
                &pct_str,
                (cap_x + 42.0) * s,
                cap_y * s,
                56.0 * s,
                cap_h * s,
                14.0 * s,
                true,
                p.text_primary,
                TextAlign::Center,
                TextVAlign::Middle,
            );
        } else {
            c.draw_text(
                "—",
                cap_x * s,
                cap_y * s,
                cap_w * s,
                cap_h * s,
                14.0 * s,
                true,
                p.text_disabled,
                TextAlign::Center,
                TextVAlign::Middle,
            );
        }
    }

    /// Draws the 3-way segmented tab bar (`Kontrol` / `EQ` / `Ayarlar`).
    fn draw_tab_bar(&mut self, c: &Canvas, s: f32) {
        let p = self.palette;
        let bar_x = 16.0;
        let bar_y = 68.0 + DEVICE_BAR_OFFSET;
        let bar_w = LOGICAL_WIDTH - 32.0;
        let bar_h = 34.0;

        c.fill_rounded_rect(bar_x * s, bar_y * s, bar_w * s, bar_h * s, 8.0 * s, p.card_bg);
        c.stroke_rounded_rect(
            bar_x * s,
            bar_y * s,
            bar_w * s,
            bar_h * s,
            8.0 * s,
            p.card_border,
            1.0 * s,
        );

        let tabs = [
            (FlyoutTab::Control, "Kontrol"),
            (FlyoutTab::Equalizer, "EQ"),
            (FlyoutTab::Settings, "Ayarlar"),
        ];
        let seg_w = (bar_w - 8.0) / 3.0;

        for (idx, (tab, label)) in tabs.into_iter().enumerate() {
            let rect = LogicalRect::new(bar_x + 4.0 + idx as f32 * seg_w, bar_y + 4.0, seg_w, bar_h - 8.0);
            let target = HitTarget::Tab(tab);
            self.push_hit(rect, target);

            let is_active = self.active_tab == tab;
            let is_hover = self.hovered == Some(target);
            if is_active {
                c.fill_rounded_rect(
                    rect.x * s,
                    rect.y * s,
                    rect.w * s,
                    rect.h * s,
                    6.0 * s,
                    p.accent,
                );
            } else if is_hover {
                c.fill_rounded_rect(
                    rect.x * s,
                    rect.y * s,
                    rect.w * s,
                    rect.h * s,
                    6.0 * s,
                    p.control_hover_bg,
                );
            }

            c.draw_text(
                label,
                rect.x * s,
                rect.y * s,
                rect.w * s,
                rect.h * s,
                12.5 * s,
                is_active,
                if is_active {
                    p.accent_text
                } else {
                    p.text_primary
                },
                TextAlign::Center,
                TextVAlign::Middle,
            );
        }
    }

    /// Renders Tab 1: Ambient Sound Mode (ANC / Transparency / Normal), Quick EQ chips, and RFCOMM pause bar.
    fn draw_control_tab(&mut self, c: &Canvas, s: f32) {
        let p = self.palette;
        let connected = self.status == ConnectionStatus::Connected;

        // --- Card 1: Gürültü Kontrolü ---
        let card1_y = 114.0 + DEVICE_BAR_OFFSET;
        let card1_h = 122.0;
        c.fill_rounded_rect(16.0 * s, card1_y * s, 336.0 * s, card1_h * s, 10.0 * s, p.card_bg);
        c.stroke_rounded_rect(
            16.0 * s,
            card1_y * s,
            336.0 * s,
            card1_h * s,
            10.0 * s,
            p.card_border,
            1.0 * s,
        );
        c.draw_text(
            "Gürültü Kontrolü",
            28.0 * s,
            (card1_y + 10.0) * s,
            200.0 * s,
            20.0 * s,
            12.5 * s,
            true,
            p.text_secondary,
            TextAlign::Left,
            TextVAlign::Middle,
        );

        let modes = [
            (AmbientSoundMode::NoiseCanceling, "ANC", p.accent),
            (
                AmbientSoundMode::Transparency,
                "Şeffaflık",
                p.transparency_color,
            ),
            (AmbientSoundMode::Normal, "Normal", p.text_secondary),
        ];
        let btn_w = 98.0;
        let btn_h = 72.0;
        let btn_gap = 9.0;

        for (i, (mode, label, active_col)) in modes.into_iter().enumerate() {
            let bx = 28.0 + i as f32 * (btn_w + btn_gap);
            let by = card1_y + 38.0;
            let rect = LogicalRect::new(bx, by, btn_w, btn_h);
            let target = HitTarget::AmbientMode(mode);
            if connected {
                self.push_hit(rect, target);
            }

            let is_active = connected && self.state.sound_modes.ambient_mode == mode;
            let is_hover = connected && self.hovered == Some(target);

            let bg = if is_active {
                active_col.with_alpha(if p.is_dark { 0x38 } else { 0x26 })
            } else if is_hover {
                p.control_hover_bg
            } else {
                p.control_bg
            };
            let border = if is_active {
                active_col
            } else {
                p.card_border
            };

            c.fill_rounded_rect(bx * s, by * s, btn_w * s, btn_h * s, 9.0 * s, bg);
            c.stroke_rounded_rect(
                bx * s,
                by * s,
                btn_w * s,
                btn_h * s,
                9.0 * s,
                border,
                if is_active { 1.6 * s } else { 1.0 * s },
            );

            // Minimal crisp mode icon drawn in the upper half of the button.
            let icon_col = if !connected {
                p.text_disabled
            } else if is_active {
                active_col
            } else {
                p.text_primary
            };
            draw_ambient_mode_glyph(c, bx + btn_w * 0.5, by + 26.0, mode, icon_col, s);

            c.draw_text(
                label,
                bx * s,
                (by + 44.0) * s,
                btn_w * s,
                22.0 * s,
                12.5 * s,
                is_active,
                if !connected {
                    p.text_disabled
                } else {
                    p.text_primary
                },
                TextAlign::Center,
                TextVAlign::Middle,
            );
        }

        // --- Card 2: Hızlı Ekolayzer ---
        let card2_y = 248.0 + DEVICE_BAR_OFFSET;
        let card2_h = 142.0;
        c.fill_rounded_rect(16.0 * s, card2_y * s, 336.0 * s, card2_h * s, 10.0 * s, p.card_bg);
        c.stroke_rounded_rect(
            16.0 * s,
            card2_y * s,
            336.0 * s,
            card2_h * s,
            10.0 * s,
            p.card_border,
            1.0 * s,
        );
        c.draw_text(
            "Hızlı Ekolayzer",
            28.0 * s,
            (card2_y + 10.0) * s,
            140.0 * s,
            20.0 * s,
            12.5 * s,
            true,
            p.text_secondary,
            TextAlign::Left,
            TextVAlign::Middle,
        );
        let active_eq = if connected {
            self.active_eq_label()
        } else {
            "—".to_string()
        };
        c.draw_text(
            &active_eq,
            170.0 * s,
            (card2_y + 10.0) * s,
            170.0 * s,
            20.0 * s,
            12.0 * s,
            true,
            p.accent,
            TextAlign::Right,
            TextVAlign::Middle,
        );

        let chip_w = 98.0;
        let chip_h = 38.0;
        let chip_gap_x = 9.0;
        let chip_gap_y = 10.0;

        for (i, &preset_id) in QUICK_PRESET_IDS.iter().enumerate() {
            let col = (i % 3) as f32;
            let row = (i / 3) as f32;
            let cx = 28.0 + col * (chip_w + chip_gap_x);
            let cy = card2_y + 40.0 + row * (chip_h + chip_gap_y);
            let rect = LogicalRect::new(cx, cy, chip_w, chip_h);

            // Replace the 6th chip with the user's first saved custom profile if any exists.
            let (label, target, is_active) =
                if i == 5 && !self.config.custom_eq_profiles.is_empty() {
                    let prof = &self.config.custom_eq_profiles[0];
                    let active = connected
                        && self.state.eq_preset_id == CUSTOM_EQ_PRESET_ID
                        && self
                            .config
                            .active_custom_profile
                            .as_deref()
                            .is_some_and(|a| a.eq_ignore_ascii_case(&prof.name));
                    (
                        format!("★ {}", prof.name),
                        HitTarget::QuickCustomProfile,
                        active,
                    )
                } else {
                    let short = match preset_id {
                        0x0000 => "Signature",
                        0x0002 => "Bass Boost",
                        0x0001 => "Acoustic",
                        0x0011 => "Rock",
                        0x0005 => "Podcast",
                        _ => "Flat",
                    };
                    (
                        short.to_string(),
                        HitTarget::QuickPreset(preset_id),
                        connected && self.state.eq_preset_id == preset_id,
                    )
                };

            if connected {
                self.push_hit(rect, target);
            }
            let is_hover = connected && self.hovered == Some(target);
            let bg = if is_active {
                p.accent
            } else if is_hover {
                p.control_hover_bg
            } else {
                p.control_bg
            };
            c.fill_rounded_rect(cx * s, cy * s, chip_w * s, chip_h * s, 7.0 * s, bg);
            if !is_active {
                c.stroke_rounded_rect(
                    cx * s,
                    cy * s,
                    chip_w * s,
                    chip_h * s,
                    7.0 * s,
                    p.card_border,
                    1.0 * s,
                );
            }
            c.draw_text(
                &label,
                (cx + 4.0) * s,
                cy * s,
                (chip_w - 8.0) * s,
                chip_h * s,
                12.0 * s,
                is_active,
                if !connected {
                    p.text_disabled
                } else if is_active {
                    p.accent_text
                } else {
                    p.text_primary
                },
                TextAlign::Center,
                TextVAlign::Middle,
            );
        }

        // --- Footer Bar: RFCOMM Pause/Resume & Refresh ---
        let foot_y = 404.0 + DEVICE_BAR_OFFSET;
        let pause_rect = LogicalRect::new(16.0, foot_y, 260.0, 44.0);
        self.push_hit(pause_rect, HitTarget::TogglePauseRfcomm);
        let pause_hover = self.hovered == Some(HitTarget::TogglePauseRfcomm);
        let is_paused = self.status == ConnectionStatus::Paused;

        c.fill_rounded_rect(
            pause_rect.x * s,
            pause_rect.y * s,
            pause_rect.w * s,
            pause_rect.h * s,
            9.0 * s,
            if is_paused {
                p.accent
            } else if pause_hover {
                p.control_hover_bg
            } else {
                p.card_bg
            },
        );
        c.stroke_rounded_rect(
            pause_rect.x * s,
            pause_rect.y * s,
            pause_rect.w * s,
            pause_rect.h * s,
            9.0 * s,
            if is_paused { p.accent } else { p.card_border },
            1.0 * s,
        );
        c.draw_text(
            if is_paused {
                "RFCOMM Bağlantısını Sürdür"
            } else {
                "Telefon Uygulaması İçin Duraklat"
            },
            pause_rect.x * s,
            pause_rect.y * s,
            pause_rect.w * s,
            pause_rect.h * s,
            12.0 * s,
            is_paused,
            if is_paused {
                p.accent_text
            } else {
                p.text_primary
            },
            TextAlign::Center,
            TextVAlign::Middle,
        );

        let ref_rect = LogicalRect::new(284.0, foot_y, 68.0, 44.0);
        if connected {
            self.push_hit(ref_rect, HitTarget::RefreshDevice);
        }
        let ref_hover = connected && self.hovered == Some(HitTarget::RefreshDevice);
        c.fill_rounded_rect(
            ref_rect.x * s,
            ref_rect.y * s,
            ref_rect.w * s,
            ref_rect.h * s,
            9.0 * s,
            if ref_hover {
                p.control_hover_bg
            } else {
                p.card_bg
            },
        );
        c.stroke_rounded_rect(
            ref_rect.x * s,
            ref_rect.y * s,
            ref_rect.w * s,
            ref_rect.h * s,
            9.0 * s,
            p.card_border,
            1.0 * s,
        );
        c.draw_text(
            "Yenile",
            ref_rect.x * s,
            ref_rect.y * s,
            ref_rect.w * s,
            ref_rect.h * s,
            12.0 * s,
            false,
            if connected {
                p.text_primary
            } else {
                p.text_disabled
            },
            TextAlign::Center,
            TextVAlign::Middle,
        );
    }

    /// Renders Tab 2: Preset/Custom Profile Selector + Interactive 8-Band Graphic Equalizer + Save/Delete/Reset.
    fn draw_equalizer_tab(&mut self, c: &Canvas, s: f32) {
        let p = self.palette;
        let connected = self.status == ConnectionStatus::Connected;

        // 1. Preset / Custom Profile Dropdown Button (y: 154..192)
        let sel_rect = LogicalRect::new(16.0, 114.0 + DEVICE_BAR_OFFSET, 336.0, 38.0);
        if connected {
            self.push_hit(sel_rect, HitTarget::EqProfileSelector);
        }
        let sel_hover = connected && self.hovered == Some(HitTarget::EqProfileSelector);
        c.fill_rounded_rect(
            sel_rect.x * s,
            sel_rect.y * s,
            sel_rect.w * s,
            sel_rect.h * s,
            8.0 * s,
            if sel_hover {
                p.control_hover_bg
            } else {
                p.card_bg
            },
        );
        c.stroke_rounded_rect(
            sel_rect.x * s,
            sel_rect.y * s,
            sel_rect.w * s,
            sel_rect.h * s,
            8.0 * s,
            p.card_border,
            1.0 * s,
        );
        let sel_label = format!("Profil: {}", self.active_eq_label());
        c.draw_text(
            &sel_label,
            (sel_rect.x + 12.0) * s,
            sel_rect.y * s,
            (sel_rect.w - 40.0) * s,
            sel_rect.h * s,
            12.5 * s,
            true,
            if connected {
                p.text_primary
            } else {
                p.text_disabled
            },
            TextAlign::Left,
            TextVAlign::Middle,
        );
        c.draw_text(
            "▾",
            (sel_rect.x + sel_rect.w - 30.0) * s,
            sel_rect.y * s,
            24.0 * s,
            sel_rect.h * s,
            14.0 * s,
            false,
            p.text_secondary,
            TextAlign::Center,
            TextVAlign::Middle,
        );

        // 2. 8-Band Graphic Equalizer Card (y: 202..432)
        let eq_card = LogicalRect::new(16.0, 162.0 + DEVICE_BAR_OFFSET, 336.0, 230.0);
        c.fill_rounded_rect(
            eq_card.x * s,
            eq_card.y * s,
            eq_card.w * s,
            eq_card.h * s,
            10.0 * s,
            p.card_bg,
        );
        c.stroke_rounded_rect(
            eq_card.x * s,
            eq_card.y * s,
            eq_card.w * s,
            eq_card.h * s,
            10.0 * s,
            p.card_border,
            1.0 * s,
        );

        // Reference dB grid lines (+6, 0, -6 dB).
        let grid_left = 44.0;
        let grid_right = 340.0;
        for (db_tenths, lbl) in [(60, "+6"), (0, "0"), (-60, "-6")] {
            let gy = Self::eq_tenths_db_to_y(db_tenths);
            c.draw_line(
                grid_left * s,
                gy * s,
                grid_right * s,
                gy * s,
                if db_tenths == 0 {
                    p.divider
                } else {
                    p.divider.with_alpha(0x88)
                },
                1.0 * s,
            );
            c.draw_text(
                lbl,
                18.0 * s,
                (gy - 8.0) * s,
                24.0 * s,
                16.0 * s,
                10.0 * s,
                false,
                p.text_disabled,
                TextAlign::Right,
                TextVAlign::Middle,
            );
        }

        // Compute knob coordinates for all 8 bands.
        let band_spacing = (grid_right - grid_left - 16.0) / 7.0;
        let mut curve_points: Vec<(f32, f32)> = Vec::with_capacity(8);

        for i in 0..8 {
            let cx = grid_left + 8.0 + i as f32 * band_spacing;
            let cy = Self::eq_tenths_db_to_y(self.draft_eq_bands[i]);
            curve_points.push((cx * s, cy * s));
        }

        // Draw smooth EQ response curve connecting the 8 bands.
        c.draw_smooth_curve(
            &curve_points,
            if connected {
                p.accent.with_alpha(0xB8)
            } else {
                p.text_disabled
            },
            2.2 * s,
            0.35,
        );

        // Draw each vertical fader track, thumb, value readout, and frequency label.
        let track_top = 186.0 + DEVICE_BAR_OFFSET;
        let track_bottom = 330.0 + DEVICE_BAR_OFFSET;
        let zero_y = Self::eq_tenths_db_to_y(0);

        for i in 0..8 {
            let cx = grid_left + 8.0 + i as f32 * band_spacing;
            let cy = Self::eq_tenths_db_to_y(self.draft_eq_bands[i]);
            let hit_rect = LogicalRect::new(cx - 17.0, track_top - 10.0, 34.0, (track_bottom - track_top) + 24.0);
            let target = HitTarget::EqSlider(i);
            if connected {
                self.push_hit(hit_rect, target);
            }

            let is_active = self.dragging_band == Some(i) || self.hovered == Some(target);

            // Background fader slot.
            c.draw_line(
                cx * s,
                track_top * s,
                cx * s,
                track_bottom * s,
                p.control_bg,
                4.0 * s,
            );
            // Active fill from 0 dB center to knob.
            c.draw_line(
                cx * s,
                zero_y * s,
                cx * s,
                cy * s,
                if connected { p.accent } else { p.text_disabled },
                4.0 * s,
            );

            // Circular slider thumb.
            let r = if is_active { 7.0 } else { 5.5 };
            c.fill_ellipse(
                (cx - r) * s,
                (cy - r) * s,
                (r * 2.0) * s,
                (r * 2.0) * s,
                if connected { p.accent } else { p.text_disabled },
            );
            c.fill_ellipse(
                (cx - r * 0.45) * s,
                (cy - r * 0.45) * s,
                (r * 0.9) * s,
                (r * 0.9) * s,
                p.card_bg,
            );

            // Live dB readout above the track for dragged/hovered band (or non-zero value).
            let db_val = self.draft_eq_bands[i] as f32 / 10.0;
            let db_text = if db_val > 0.05 {
                format!("+{db_val:.1}")
            } else {
                format!("{db_val:.1}")
            };
            c.draw_text(
                &db_text,
                (cx - 18.0) * s,
                (166.0 + DEVICE_BAR_OFFSET) * s,
                36.0 * s,
                16.0 * s,
                9.5 * s,
                is_active,
                if is_active {
                    p.accent
                } else {
                    p.text_secondary
                },
                TextAlign::Center,
                TextVAlign::Middle,
            );

            // Frequency label below the track.
            c.draw_text(
                EQ_BAND_LABELS[i],
                (cx - 19.0) * s,
                (342.0 + DEVICE_BAR_OFFSET) * s,
                38.0 * s,
                18.0 * s,
                10.0 * s,
                false,
                p.text_secondary,
                TextAlign::Center,
                TextVAlign::Middle,
            );
        }

        // Subtle helper hint at bottom of EQ card.
        c.draw_text(
            "Kaydır veya tekerlekle ince ayar yap (±0.5 dB)",
            28.0 * s,
            (366.0 + DEVICE_BAR_OFFSET) * s,
            312.0 * s,
            18.0 * s,
            10.5 * s,
            false,
            p.text_disabled,
            TextAlign::Center,
            TextVAlign::Middle,
        );

        // 3. Action Buttons Row (Kaydet / Sil / Sıfırla) (y: 444..488)
        let can_delete = self.config.active_custom_profile.is_some();
        let act_y = 404.0 + DEVICE_BAR_OFFSET;
        let actions = [
            (LogicalRect::new(16.0, act_y, 124.0, 44.0), "Profil Kaydet", HitTarget::EqSaveProfile, true, true),
            (LogicalRect::new(148.0, act_y, 96.0, 44.0), "Profili Sil", HitTarget::EqDeleteProfile, can_delete, false),
            (LogicalRect::new(252.0, act_y, 100.0, 44.0), "Sıfırla (0 dB)", HitTarget::EqResetFlat, connected, false),
        ];

        for (rect, label, target, enabled, primary) in actions {
            if enabled {
                self.push_hit(rect, target);
            }
            let hover = enabled && self.hovered == Some(target);
            let bg = if primary && enabled {
                p.accent
            } else if hover {
                p.control_hover_bg
            } else {
                p.card_bg
            };
            c.fill_rounded_rect(rect.x * s, rect.y * s, rect.w * s, rect.h * s, 9.0 * s, bg);
            if !(primary && enabled) {
                c.stroke_rounded_rect(
                    rect.x * s,
                    rect.y * s,
                    rect.w * s,
                    rect.h * s,
                    9.0 * s,
                    p.card_border,
                    1.0 * s,
                );
            }
            c.draw_text(
                label,
                rect.x * s,
                rect.y * s,
                rect.w * s,
                rect.h * s,
                12.0 * s,
                primary,
                if !enabled {
                    p.text_disabled
                } else if primary {
                    p.accent_text
                } else if target == HitTarget::EqDeleteProfile {
                    p.danger_color
                } else {
                    p.text_primary
                },
                TextAlign::Center,
                TextVAlign::Middle,
            );
        }
    }

    /// Renders Tab 3: Dual Connections (Multipoint) device manager, App Toggles, and Device Info.
    fn draw_settings_tab(&mut self, c: &Canvas, s: f32) {
        let p = self.palette;
        let connected = self.status == ConnectionStatus::Connected;

        let off = DEVICE_BAR_OFFSET;

        // --- Card 1: Çift Cihaz (Multipoint) (y: 154..326) ---
        let dc_card = LogicalRect::new(16.0, 114.0 + off, 336.0, 172.0);
        c.fill_rounded_rect(
            dc_card.x * s,
            dc_card.y * s,
            dc_card.w * s,
            dc_card.h * s,
            10.0 * s,
            p.card_bg,
        );
        c.stroke_rounded_rect(
            dc_card.x * s,
            dc_card.y * s,
            dc_card.w * s,
            dc_card.h * s,
            10.0 * s,
            p.card_border,
            1.0 * s,
        );

        // Header + Dual Connection switch.
        c.draw_text(
            "Çift Cihaz (Multipoint)",
            28.0 * s,
            (122.0 + off) * s,
            220.0 * s,
            24.0 * s,
            12.5 * s,
            true,
            p.text_primary,
            TextAlign::Left,
            TextVAlign::Middle,
        );
        let dc_toggle = LogicalRect::new(296.0, 123.0 + off, 42.0, 22.0);
        if connected {
            self.push_hit(dc_toggle, HitTarget::ToggleDualConnections);
        }
        draw_toggle_switch(
            c,
            dc_toggle,
            self.state.dual_connections_enabled,
            connected,
            &p,
            s,
        );

        c.draw_line(
            28.0 * s,
            (152.0 + off) * s,
            340.0 * s,
            (152.0 + off) * s,
            p.divider,
            1.0 * s,
        );

        if !connected {
            c.draw_text(
                "Kulaklık bağlı değil",
                28.0 * s,
                (195.0 + off) * s,
                312.0 * s,
                24.0 * s,
                12.0 * s,
                false,
                p.text_disabled,
                TextAlign::Center,
                TextVAlign::Middle,
            );
        } else if self.state.dual_connection_devices.is_empty() {
            c.draw_text(
                "Eşleşmiş cihaz listesi yükleniyor...",
                28.0 * s,
                (195.0 + off) * s,
                312.0 * s,
                24.0 * s,
                12.0 * s,
                false,
                p.text_secondary,
                TextAlign::Center,
                TextVAlign::Middle,
            );
        } else {
            let max_visible = 4usize;
            let total = self.state.dual_connection_devices.len();
            let max_scroll = total.saturating_sub(max_visible);
            self.dual_scroll_offset = self.dual_scroll_offset.min(max_scroll);

            let start = self.dual_scroll_offset;
            let end = (start + max_visible).min(total);

            for (row_idx, dev_idx) in (start..end).enumerate() {
                let dev = self.state.dual_connection_devices[dev_idx].clone();
                let ry = 158.0 + off + row_idx as f32 * 30.0;

                // Connection status dot.
                c.fill_ellipse(
                    30.0 * s,
                    (ry + 10.0) * s,
                    7.0 * s,
                    7.0 * s,
                    if dev.is_connected {
                        p.success_color
                    } else {
                        p.text_disabled
                    },
                );

                // Device friendly name.
                c.draw_text(
                    &dev.name,
                    43.0 * s,
                    ry * s,
                    214.0 * s,
                    26.0 * s,
                    12.0 * s,
                    dev.is_connected,
                    p.text_primary,
                    TextAlign::Left,
                    TextVAlign::Middle,
                );

                // Connect / Disconnect pill button.
                let act_rect = LogicalRect::new(266.0, ry + 2.0, 74.0, 22.0);
                let target = HitTarget::DualDeviceAction(dev_idx);
                self.push_hit(act_rect, target);
                let hover = self.hovered == Some(target);
                c.fill_rounded_rect(
                    act_rect.x * s,
                    act_rect.y * s,
                    act_rect.w * s,
                    act_rect.h * s,
                    6.0 * s,
                    if hover {
                        p.control_hover_bg
                    } else {
                        p.control_bg
                    },
                );
                c.draw_text(
                    if dev.is_connected { "Kes" } else { "Bağlan" },
                    act_rect.x * s,
                    act_rect.y * s,
                    act_rect.w * s,
                    act_rect.h * s,
                    11.0 * s,
                    false,
                    if dev.is_connected {
                        p.warning_color
                    } else {
                        p.accent
                    },
                    TextAlign::Center,
                    TextVAlign::Middle,
                );
            }
        }

        // --- Card 2: Uygulama Tercihleri (y: 336..450) ---
        let pref_card = LogicalRect::new(16.0, 296.0 + off, 336.0, 114.0);
        c.fill_rounded_rect(
            pref_card.x * s,
            pref_card.y * s,
            pref_card.w * s,
            pref_card.h * s,
            10.0 * s,
            p.card_bg,
        );
        c.stroke_rounded_rect(
            pref_card.x * s,
            pref_card.y * s,
            pref_card.w * s,
            pref_card.h * s,
            10.0 * s,
            p.card_border,
            1.0 * s,
        );

        let toggles = [
            (
                "Windows ile otomatik başlat",
                self.autostart_enabled,
                HitTarget::ToggleAutostart,
            ),
            (
                "Düşük pil bildirimi (%20 / %10)",
                self.config.notify_low_battery,
                HitTarget::ToggleLowBatteryNotify,
            ),
            (
                "Fiziksel tuş ANC bildirimi",
                self.config.notify_anc_change,
                HitTarget::ToggleAncNotify,
            ),
        ];

        for (i, (label, is_on, target)) in toggles.into_iter().enumerate() {
            let ry = 304.0 + off + i as f32 * 34.0;
            let row_rect = LogicalRect::new(24.0, ry, 320.0, 30.0);
            self.push_hit(row_rect, target);

            c.draw_text(
                label,
                28.0 * s,
                ry * s,
                258.0 * s,
                30.0 * s,
                12.0 * s,
                false,
                p.text_primary,
                TextAlign::Left,
                TextVAlign::Middle,
            );
            let sw_rect = LogicalRect::new(296.0, ry + 4.0, 42.0, 22.0);
            draw_toggle_switch(c, sw_rect, is_on, true, &p, s);
        }

        // --- Footer: Device Firmware & MAC Info (y: 460..486) ---
        let fw = if self.state.firmware_version.is_empty() {
            "-"
        } else {
            &self.state.firmware_version
        };
        let info_line = format!("A3004  •  FW {fw}  •  {}", self.state.formatted_mac());
        c.draw_text(
            &info_line,
            16.0 * s,
            (422.0 + off) * s,
            336.0 * s,
            24.0 * s,
            11.0 * s,
            false,
            p.text_disabled,
            TextAlign::Center,
            TextVAlign::Middle,
        );
    }

    /// Draws the Ajazz AK820 Pro header with transport status and battery/mode capsule.
    fn draw_kb_header(&self, c: &Canvas, s: f32) {
        let p = self.palette;
        let off = DEVICE_BAR_OFFSET;

        c.draw_text(
            "Ajazz AK820 Pro",
            16.0 * s,
            (12.0 + off) * s,
            220.0 * s,
            24.0 * s,
            15.5 * s,
            true,
            p.text_primary,
            TextAlign::Left,
            TextVAlign::Middle,
        );

        let (dot_color, status_text) = match self.kb_state.status {
            KeyboardConnectionStatus::Connected(mode) => (
                p.success_color,
                format!("Bağlı • {} (v{})", mode.display_name(), self.kb_state.firmware),
            ),
            KeyboardConnectionStatus::BluetoothReadOnly => {
                (p.warning_color, "Bluetooth • Salt okunur".to_string())
            }
            KeyboardConnectionStatus::Disconnected => {
                (p.text_disabled, "Bağlı Değil (USB-C / 2.4 GHz)".to_string())
            }
        };
        c.fill_ellipse(16.0 * s, (43.0 + off) * s, 8.0 * s, 8.0 * s, dot_color);
        c.draw_text(
            &status_text,
            28.0 * s,
            (37.0 + off) * s,
            212.0 * s,
            20.0 * s,
            12.0 * s,
            false,
            p.text_secondary,
            TextAlign::Left,
            TextVAlign::Middle,
        );

        // Right status capsule: battery % when available, otherwise transport mode badge.
        let cap_x = 248.0;
        let cap_y = 16.0 + off;
        let cap_w = 104.0;
        let cap_h = 40.0;
        c.fill_rounded_rect(
            cap_x * s,
            cap_y * s,
            cap_w * s,
            cap_h * s,
            10.0 * s,
            p.card_bg,
        );
        c.stroke_rounded_rect(
            cap_x * s,
            cap_y * s,
            cap_w * s,
            cap_h * s,
            10.0 * s,
            p.card_border,
            1.0 * s,
        );

        match self.kb_state.status {
            KeyboardConnectionStatus::Connected(mode) => {
                if let Some(pct) = self.kb_state.battery_percent {
                    draw_kb_battery_value(c, s, &p, cap_x, cap_y, cap_h, pct);
                } else {
                    c.draw_text(
                        mode.display_name(),
                        cap_x * s,
                        cap_y * s,
                        cap_w * s,
                        cap_h * s,
                        13.0 * s,
                        true,
                        p.accent,
                        TextAlign::Center,
                        TextVAlign::Middle,
                    );
                }
            }
            KeyboardConnectionStatus::BluetoothReadOnly => {
                if let Some(pct) = self.kb_state.battery_percent {
                    draw_kb_battery_value(c, s, &p, cap_x, cap_y, cap_h, pct);
                } else {
                    c.draw_text(
                        "BT 5.1",
                        cap_x * s,
                        cap_y * s,
                        cap_w * s,
                        cap_h * s,
                        13.0 * s,
                        true,
                        p.warning_color,
                        TextAlign::Center,
                        TextVAlign::Middle,
                    );
                }
            }
            KeyboardConnectionStatus::Disconnected => {
                c.draw_text(
                    "—",
                    cap_x * s,
                    cap_y * s,
                    cap_w * s,
                    cap_h * s,
                    14.0 * s,
                    true,
                    p.text_disabled,
                    TextAlign::Center,
                    TextVAlign::Middle,
                );
            }
        }
    }

    /// Draws the 2-way segmented sub-tab bar for AK820 Pro (`Aydınlatma` | `Ayarlar & Saat`).
    fn draw_kb_tab_bar(&mut self, c: &Canvas, s: f32) {
        let p = self.palette;
        let bar_x = 16.0;
        let bar_y = 68.0 + DEVICE_BAR_OFFSET;
        let bar_w = LOGICAL_WIDTH - 32.0;
        let bar_h = 34.0;

        c.fill_rounded_rect(bar_x * s, bar_y * s, bar_w * s, bar_h * s, 8.0 * s, p.card_bg);
        c.stroke_rounded_rect(
            bar_x * s,
            bar_y * s,
            bar_w * s,
            bar_h * s,
            8.0 * s,
            p.card_border,
            1.0 * s,
        );

        let tabs = [
            (KeyboardTab::Lighting, "Aydınlatma"),
            (KeyboardTab::Settings, "Ayarlar & Saat"),
        ];
        let seg_w = (bar_w - 8.0) / 2.0;

        for (idx, (tab, label)) in tabs.into_iter().enumerate() {
            let rect = LogicalRect::new(
                bar_x + 4.0 + idx as f32 * seg_w,
                bar_y + 4.0,
                seg_w,
                bar_h - 8.0,
            );
            let target = HitTarget::KbTab(tab);
            self.push_hit(rect, target);

            let is_active = self.kb_tab == tab;
            let is_hover = self.hovered == Some(target);
            if is_active {
                c.fill_rounded_rect(
                    rect.x * s,
                    rect.y * s,
                    rect.w * s,
                    rect.h * s,
                    6.0 * s,
                    p.accent,
                );
            } else if is_hover {
                c.fill_rounded_rect(
                    rect.x * s,
                    rect.y * s,
                    rect.w * s,
                    rect.h * s,
                    6.0 * s,
                    p.control_hover_bg,
                );
            }

            c.draw_text(
                label,
                rect.x * s,
                rect.y * s,
                rect.w * s,
                rect.h * s,
                12.5 * s,
                is_active,
                if is_active { p.accent_text } else { p.text_primary },
                TextAlign::Center,
                TextVAlign::Middle,
            );
        }
    }

    /// Renders AK820 Pro Tab 1: Quick Windows Clock Sync + RGB Effect & Colors + Brightness/Speed/Direction.
    fn draw_kb_lighting_tab(&mut self, c: &Canvas, s: f32) {
        let p = self.palette;
        let kb_connected = matches!(self.kb_state.status, KeyboardConnectionStatus::Connected(_));
        let light = self.config.keyboard.lighting;

        // --- Card 1: Windows Saat Eşitleme (y: 154..206) ---
        let sync_y = 154.0;
        c.fill_rounded_rect(16.0 * s, sync_y * s, 336.0 * s, 52.0 * s, 10.0 * s, p.card_bg);
        c.stroke_rounded_rect(
            16.0 * s,
            sync_y * s,
            336.0 * s,
            52.0 * s,
            10.0 * s,
            p.card_border,
            1.0 * s,
        );
        c.draw_text(
            "Windows Saat Eşitleme",
            28.0 * s,
            (sync_y + 7.0) * s,
            184.0 * s,
            18.0 * s,
            12.0 * s,
            true,
            p.text_primary,
            TextAlign::Left,
            TextVAlign::Middle,
        );
        let sync_sub = if let Some(ref ts) = self.kb_state.last_clock_sync {
            format!("Son eşitleme: {ts}")
        } else {
            "Henüz eşitlenmedi".to_string()
        };
        c.draw_text(
            &sync_sub,
            28.0 * s,
            (sync_y + 26.0) * s,
            184.0 * s,
            18.0 * s,
            11.0 * s,
            false,
            p.text_secondary,
            TextAlign::Left,
            TextVAlign::Middle,
        );

        let sync_btn = LogicalRect::new(220.0, sync_y + 10.0, 88.0, 32.0);
        if kb_connected {
            self.push_hit(sync_btn, HitTarget::KbSyncClock);
        }
        let sync_hover = kb_connected && self.hovered == Some(HitTarget::KbSyncClock);
        c.fill_rounded_rect(
            sync_btn.x * s,
            sync_btn.y * s,
            sync_btn.w * s,
            sync_btn.h * s,
            7.0 * s,
            if !kb_connected {
                p.control_bg
            } else if sync_hover {
                p.accent.with_alpha(0xDC)
            } else {
                p.accent
            },
        );
        c.draw_text(
            "Şimdi Eşitle",
            sync_btn.x * s,
            sync_btn.y * s,
            sync_btn.w * s,
            sync_btn.h * s,
            11.5 * s,
            true,
            if kb_connected {
                p.accent_text
            } else {
                p.text_disabled
            },
            TextAlign::Center,
            TextVAlign::Middle,
        );

        let ref_btn = LogicalRect::new(314.0, sync_y + 10.0, 28.0, 32.0);
        self.push_hit(ref_btn, HitTarget::KbRefresh);
        let ref_hover = self.hovered == Some(HitTarget::KbRefresh);
        c.fill_rounded_rect(
            ref_btn.x * s,
            ref_btn.y * s,
            ref_btn.w * s,
            ref_btn.h * s,
            7.0 * s,
            if ref_hover { p.control_hover_bg } else { p.control_bg },
        );
        c.stroke_rounded_rect(
            ref_btn.x * s,
            ref_btn.y * s,
            ref_btn.w * s,
            ref_btn.h * s,
            7.0 * s,
            p.card_border,
            1.0 * s,
        );
        c.draw_text(
            "↻",
            ref_btn.x * s,
            ref_btn.y * s,
            ref_btn.w * s,
            ref_btn.h * s,
            13.5 * s,
            true,
            p.text_primary,
            TextAlign::Center,
            TextVAlign::Middle,
        );

        // --- Card 2: RGB Efekt & Renk (y: 216..364) ---
        let rgb_y = 216.0;
        c.fill_rounded_rect(16.0 * s, rgb_y * s, 336.0 * s, 148.0 * s, 10.0 * s, p.card_bg);
        c.stroke_rounded_rect(
            16.0 * s,
            rgb_y * s,
            336.0 * s,
            148.0 * s,
            10.0 * s,
            p.card_border,
            1.0 * s,
        );

        let mode_rect = LogicalRect::new(28.0, rgb_y + 10.0, 312.0, 34.0);
        if kb_connected {
            self.push_hit(mode_rect, HitTarget::KbModeSelector);
        }
        let mode_hover = kb_connected && self.hovered == Some(HitTarget::KbModeSelector);
        c.fill_rounded_rect(
            mode_rect.x * s,
            mode_rect.y * s,
            mode_rect.w * s,
            mode_rect.h * s,
            7.0 * s,
            if mode_hover { p.control_hover_bg } else { p.control_bg },
        );
        c.stroke_rounded_rect(
            mode_rect.x * s,
            mode_rect.y * s,
            mode_rect.w * s,
            mode_rect.h * s,
            7.0 * s,
            p.card_border,
            1.0 * s,
        );
        c.draw_text(
            &format!("Efekt: {}", light.mode.display_name()),
            (mode_rect.x + 12.0) * s,
            mode_rect.y * s,
            (mode_rect.w - 38.0) * s,
            mode_rect.h * s,
            12.0 * s,
            true,
            if kb_connected { p.text_primary } else { p.text_disabled },
            TextAlign::Left,
            TextVAlign::Middle,
        );
        c.draw_text(
            "▾",
            (mode_rect.x + mode_rect.w - 28.0) * s,
            mode_rect.y * s,
            22.0 * s,
            mode_rect.h * s,
            13.0 * s,
            false,
            p.text_secondary,
            TextAlign::Center,
            TextVAlign::Middle,
        );

        // Ten quick RGB color swatches.
        let sw_size = 26.0;
        let sw_gap = 5.75;
        let sw_y = rgb_y + 54.0;
        for (idx, swatch) in QUICK_KB_SWATCHES.iter().enumerate() {
            let sx = 28.0 + idx as f32 * (sw_size + sw_gap);
            let rect = LogicalRect::new(sx, sw_y, sw_size, sw_size);
            let target = HitTarget::KbColorSwatch(idx);
            if kb_connected {
                self.push_hit(rect, target);
            }
            let is_selected = !light.rainbow && light.color == *swatch;
            let is_hover = kb_connected && self.hovered == Some(target);
            let col = if kb_connected {
                Argb::rgb(swatch.r, swatch.g, swatch.b)
            } else {
                Argb::rgba(0x66, swatch.r, swatch.g, swatch.b)
            };
            c.fill_rounded_rect(sx * s, sw_y * s, sw_size * s, sw_size * s, 6.0 * s, col);
            let border = if is_selected {
                p.accent
            } else if is_hover {
                p.text_primary
            } else {
                p.card_border
            };
            c.stroke_rounded_rect(
                sx * s,
                sw_y * s,
                sw_size * s,
                sw_size * s,
                6.0 * s,
                border,
                if is_selected { 2.2 * s } else { 1.0 * s },
            );
        }

        // Rainbow toggle + Native Windows ChooseColorW picker button.
        let row_y = rgb_y + 94.0;
        let rb_rect = LogicalRect::new(28.0, row_y, 148.0, 38.0);
        if kb_connected {
            self.push_hit(rb_rect, HitTarget::KbToggleRainbow);
        }
        let rb_on = light.rainbow;
        let rb_hover = kb_connected && self.hovered == Some(HitTarget::KbToggleRainbow);
        c.fill_rounded_rect(
            rb_rect.x * s,
            rb_rect.y * s,
            rb_rect.w * s,
            rb_rect.h * s,
            7.0 * s,
            if rb_on && kb_connected {
                p.accent
            } else if rb_hover {
                p.control_hover_bg
            } else {
                p.control_bg
            },
        );
        if !(rb_on && kb_connected) {
            c.stroke_rounded_rect(
                rb_rect.x * s,
                rb_rect.y * s,
                rb_rect.w * s,
                rb_rect.h * s,
                7.0 * s,
                p.card_border,
                1.0 * s,
            );
        }
        c.draw_text(
            "Gökkuşağı Modu",
            rb_rect.x * s,
            rb_rect.y * s,
            rb_rect.w * s,
            rb_rect.h * s,
            11.5 * s,
            rb_on,
            if !kb_connected {
                p.text_disabled
            } else if rb_on {
                p.accent_text
            } else {
                p.text_primary
            },
            TextAlign::Center,
            TextVAlign::Middle,
        );

        let cc_rect = LogicalRect::new(188.0, row_y, 152.0, 38.0);
        if kb_connected {
            self.push_hit(cc_rect, HitTarget::KbCustomColor);
        }
        let cc_hover = kb_connected && self.hovered == Some(HitTarget::KbCustomColor);
        c.fill_rounded_rect(
            cc_rect.x * s,
            cc_rect.y * s,
            cc_rect.w * s,
            cc_rect.h * s,
            7.0 * s,
            if cc_hover { p.control_hover_bg } else { p.control_bg },
        );
        c.stroke_rounded_rect(
            cc_rect.x * s,
            cc_rect.y * s,
            cc_rect.w * s,
            cc_rect.h * s,
            7.0 * s,
            p.card_border,
            1.0 * s,
        );
        c.fill_rounded_rect(
            (cc_rect.x + 12.0) * s,
            (cc_rect.y + 10.0) * s,
            18.0 * s,
            18.0 * s,
            4.0 * s,
            Argb::rgb(light.color.r, light.color.g, light.color.b),
        );
        c.stroke_rounded_rect(
            (cc_rect.x + 12.0) * s,
            (cc_rect.y + 10.0) * s,
            18.0 * s,
            18.0 * s,
            4.0 * s,
            p.card_border,
            1.0 * s,
        );
        c.draw_text(
            "Özel Renk...",
            (cc_rect.x + 34.0) * s,
            cc_rect.y * s,
            (cc_rect.w - 40.0) * s,
            cc_rect.h * s,
            11.5 * s,
            false,
            if kb_connected { p.text_primary } else { p.text_disabled },
            TextAlign::Center,
            TextVAlign::Middle,
        );

        // --- Card 3: Parlaklık, Hız & Yön (y: 374..488) ---
        let ctrl_y = 374.0;
        c.fill_rounded_rect(16.0 * s, ctrl_y * s, 336.0 * s, 114.0 * s, 10.0 * s, p.card_bg);
        c.stroke_rounded_rect(
            16.0 * s,
            ctrl_y * s,
            336.0 * s,
            114.0 * s,
            10.0 * s,
            p.card_border,
            1.0 * s,
        );

        // Brightness row (0..=5)
        self.draw_kb_pill_row(
            c,
            s,
            ctrl_y + 10.0,
            "Parlaklık",
            &[
                ("0", HitTarget::KbBrightness(0), light.brightness == 0),
                ("1", HitTarget::KbBrightness(1), light.brightness == 1),
                ("2", HitTarget::KbBrightness(2), light.brightness == 2),
                ("3", HitTarget::KbBrightness(3), light.brightness == 3),
                ("4", HitTarget::KbBrightness(4), light.brightness == 4),
                ("5", HitTarget::KbBrightness(5), light.brightness == 5),
            ],
            kb_connected,
        );
        // Speed row (0..=5)
        self.draw_kb_pill_row(
            c,
            s,
            ctrl_y + 44.0,
            "Hız",
            &[
                ("0", HitTarget::KbSpeed(0), light.speed == 0),
                ("1", HitTarget::KbSpeed(1), light.speed == 1),
                ("2", HitTarget::KbSpeed(2), light.speed == 2),
                ("3", HitTarget::KbSpeed(3), light.speed == 3),
                ("4", HitTarget::KbSpeed(4), light.speed == 4),
                ("5", HitTarget::KbSpeed(5), light.speed == 5),
            ],
            kb_connected,
        );
        // Direction row (0=←, 1=↓, 2=↑, 3=→)
        self.draw_kb_pill_row(
            c,
            s,
            ctrl_y + 78.0,
            "Yön",
            &[
                ("←", HitTarget::KbDirection(0), light.direction == 0),
                ("↓", HitTarget::KbDirection(1), light.direction == 1),
                ("↑", HitTarget::KbDirection(2), light.direction == 2),
                ("→", HitTarget::KbDirection(3), light.direction == 3),
            ],
            kb_connected,
        );

        // Bottom hint / status / error bar (y: 490..506).
        let (foot_txt, foot_col) = if self.kb_state.status == KeyboardConnectionStatus::BluetoothReadOnly
        {
            (
                "Bluetooth modunda — RGB ve saat için 2.4G / USB-C seçin",
                p.warning_color,
            )
        } else if let Some(ref err) = self.kb_state.last_error {
            (err.as_str(), p.danger_color)
        } else {
            ("USB-C ve 2.4 GHz alıcı desteklenir", p.text_disabled)
        };
        c.draw_text(
            foot_txt,
            16.0 * s,
            490.0 * s,
            336.0 * s,
            16.0 * s,
            10.5 * s,
            false,
            foot_col,
            TextAlign::Center,
            TextVAlign::Middle,
        );
    }

    /// Helper rendering a labeled horizontal row of selectable value pills inside the Lighting card.
    fn draw_kb_pill_row(
        &mut self,
        c: &Canvas,
        s: f32,
        y: f32,
        label: &str,
        items: &[(&str, HitTarget, bool)],
        enabled: bool,
    ) {
        let p = self.palette;
        c.draw_text(
            label,
            28.0 * s,
            y * s,
            72.0 * s,
            26.0 * s,
            12.0 * s,
            false,
            if enabled { p.text_primary } else { p.text_disabled },
            TextAlign::Left,
            TextVAlign::Middle,
        );

        let area_x = 104.0;
        let area_w = 236.0;
        let gap = 5.0;
        let count = items.len() as f32;
        let pill_w = (area_w - gap * (count - 1.0)) / count;

        for (i, &(txt, target, active)) in items.iter().enumerate() {
            let px = area_x + i as f32 * (pill_w + gap);
            let rect = LogicalRect::new(px, y, pill_w, 26.0);
            if enabled {
                self.push_hit(rect, target);
            }
            let hover = enabled && self.hovered == Some(target);
            let bg = if active && enabled {
                p.accent
            } else if hover {
                p.control_hover_bg
            } else {
                p.control_bg
            };
            c.fill_rounded_rect(rect.x * s, rect.y * s, rect.w * s, rect.h * s, 6.0 * s, bg);
            if !(active && enabled) {
                c.stroke_rounded_rect(
                    rect.x * s,
                    rect.y * s,
                    rect.w * s,
                    rect.h * s,
                    6.0 * s,
                    p.card_border,
                    1.0 * s,
                );
            }
            c.draw_text(
                txt,
                rect.x * s,
                rect.y * s,
                rect.w * s,
                rect.h * s,
                11.5 * s,
                active,
                if !enabled {
                    p.text_disabled
                } else if active {
                    p.accent_text
                } else {
                    p.text_primary
                },
                TextAlign::Center,
                TextVAlign::Middle,
            );
        }
    }

    /// Renders AK820 Pro Tab 2: Sleep Timer, Debounce Response, Key Locks/Fn, and Auto Clock Sync.
    fn draw_kb_settings_tab(&mut self, c: &Canvas, s: f32) {
        let p = self.palette;
        let kb_connected = matches!(self.kb_state.status, KeyboardConnectionStatus::Connected(_));
        let settings = self.config.keyboard.settings;

        // --- Card 1: Otomatik Uyku Süresi (y: 154..224) ---
        let sleep_y = 154.0;
        c.fill_rounded_rect(16.0 * s, sleep_y * s, 336.0 * s, 70.0 * s, 10.0 * s, p.card_bg);
        c.stroke_rounded_rect(
            16.0 * s,
            sleep_y * s,
            336.0 * s,
            70.0 * s,
            10.0 * s,
            p.card_border,
            1.0 * s,
        );
        c.draw_text(
            "Otomatik Uyku Süresi",
            28.0 * s,
            (sleep_y + 8.0) * s,
            240.0 * s,
            18.0 * s,
            12.0 * s,
            true,
            p.text_secondary,
            TextAlign::Left,
            TextVAlign::Middle,
        );
        let sleep_w = (312.0 - 15.0) / 4.0;
        for (i, &timer) in ALL_SLEEP_TIMERS.iter().enumerate() {
            let rx = 28.0 + i as f32 * (sleep_w + 5.0);
            let rect = LogicalRect::new(rx, sleep_y + 30.0, sleep_w, 30.0);
            let target = HitTarget::KbSleepTimer(timer);
            if kb_connected {
                self.push_hit(rect, target);
            }
            let active = settings.sleep == timer;
            let hover = kb_connected && self.hovered == Some(target);
            c.fill_rounded_rect(
                rect.x * s,
                rect.y * s,
                rect.w * s,
                rect.h * s,
                6.0 * s,
                if active && kb_connected {
                    p.accent
                } else if hover {
                    p.control_hover_bg
                } else {
                    p.control_bg
                },
            );
            if !(active && kb_connected) {
                c.stroke_rounded_rect(
                    rect.x * s,
                    rect.y * s,
                    rect.w * s,
                    rect.h * s,
                    6.0 * s,
                    p.card_border,
                    1.0 * s,
                );
            }
            c.draw_text(
                timer.display_name(),
                rect.x * s,
                rect.y * s,
                rect.w * s,
                rect.h * s,
                11.5 * s,
                active,
                if !kb_connected {
                    p.text_disabled
                } else if active {
                    p.accent_text
                } else {
                    p.text_primary
                },
                TextAlign::Center,
                TextVAlign::Middle,
            );
        }

        // --- Card 2: Tepki Seviyesi / Debounce (y: 232..302) ---
        let deb_y = 232.0;
        c.fill_rounded_rect(16.0 * s, deb_y * s, 336.0 * s, 70.0 * s, 10.0 * s, p.card_bg);
        c.stroke_rounded_rect(
            16.0 * s,
            deb_y * s,
            336.0 * s,
            70.0 * s,
            10.0 * s,
            p.card_border,
            1.0 * s,
        );
        c.draw_text(
            "Tepki Seviyesi (Debounce)",
            28.0 * s,
            (deb_y + 8.0) * s,
            210.0 * s,
            18.0 * s,
            12.0 * s,
            true,
            p.text_secondary,
            TextAlign::Left,
            TextVAlign::Middle,
        );
        c.draw_text(
            "1: En hızlı",
            240.0 * s,
            (deb_y + 8.0) * s,
            100.0 * s,
            18.0 * s,
            10.5 * s,
            false,
            p.text_disabled,
            TextAlign::Right,
            TextVAlign::Middle,
        );
        let deb_w = (312.0 - 20.0) / 5.0;
        for level in 1..=5u8 {
            let rx = 28.0 + (level - 1) as f32 * (deb_w + 5.0);
            let rect = LogicalRect::new(rx, deb_y + 30.0, deb_w, 30.0);
            let target = HitTarget::KbResponseLevel(level);
            if kb_connected {
                self.push_hit(rect, target);
            }
            let active = settings.response_level == level;
            let hover = kb_connected && self.hovered == Some(target);
            c.fill_rounded_rect(
                rect.x * s,
                rect.y * s,
                rect.w * s,
                rect.h * s,
                6.0 * s,
                if active && kb_connected {
                    p.accent
                } else if hover {
                    p.control_hover_bg
                } else {
                    p.control_bg
                },
            );
            if !(active && kb_connected) {
                c.stroke_rounded_rect(
                    rect.x * s,
                    rect.y * s,
                    rect.w * s,
                    rect.h * s,
                    6.0 * s,
                    p.card_border,
                    1.0 * s,
                );
            }
            c.draw_text(
                &level.to_string(),
                rect.x * s,
                rect.y * s,
                rect.w * s,
                rect.h * s,
                12.0 * s,
                active,
                if !kb_connected {
                    p.text_disabled
                } else if active {
                    p.accent_text
                } else {
                    p.text_primary
                },
                TextAlign::Center,
                TextVAlign::Middle,
            );
        }

        // --- Card 3: Tuş Kilitleri & Fn Modu (2x2 grid, y: 310..404) ---
        let lock_y = 310.0;
        c.fill_rounded_rect(16.0 * s, lock_y * s, 336.0 * s, 94.0 * s, 10.0 * s, p.card_bg);
        c.stroke_rounded_rect(
            16.0 * s,
            lock_y * s,
            336.0 * s,
            94.0 * s,
            10.0 * s,
            p.card_border,
            1.0 * s,
        );
        c.draw_text(
            "Tuş Kilitleri & Fn",
            28.0 * s,
            (lock_y + 7.0) * s,
            200.0 * s,
            18.0 * s,
            12.0 * s,
            true,
            p.text_secondary,
            TextAlign::Left,
            TextVAlign::Middle,
        );

        let lock_items = [
            ("Win Kilidi", settings.lock_win, HitTarget::KbToggleLockWin),
            ("Alt+F4 Kilidi", settings.lock_alt_f4, HitTarget::KbToggleLockAltF4),
            ("Alt+Tab Kilidi", settings.lock_alt_tab, HitTarget::KbToggleLockAltTab),
            ("Fn Geçiş Modu", settings.fn_toggle, HitTarget::KbToggleFnToggle),
        ];
        for (idx, (label, is_on, target)) in lock_items.into_iter().enumerate() {
            let col = (idx % 2) as f32;
            let row = (idx / 2) as f32;
            let cx = 28.0 + col * 162.0;
            let cy = lock_y + 28.0 + row * 31.0;
            let cell = LogicalRect::new(cx, cy, 150.0, 28.0);
            if kb_connected {
                self.push_hit(cell, target);
            }
            c.draw_text(
                label,
                cx * s,
                cy * s,
                104.0 * s,
                28.0 * s,
                11.5 * s,
                false,
                if kb_connected { p.text_primary } else { p.text_disabled },
                TextAlign::Left,
                TextVAlign::Middle,
            );
            let sw_rect = LogicalRect::new(cx + 108.0, cy + 3.0, 42.0, 22.0);
            draw_toggle_switch(c, sw_rect, is_on, kb_connected, &p, s);
        }

        // --- Card 4: Saat Eşitleme & Uygulama Tercihleri (y: 412..498) ---
        let pref_y = 412.0;
        c.fill_rounded_rect(16.0 * s, pref_y * s, 336.0 * s, 86.0 * s, 10.0 * s, p.card_bg);
        c.stroke_rounded_rect(
            16.0 * s,
            pref_y * s,
            336.0 * s,
            86.0 * s,
            10.0 * s,
            p.card_border,
            1.0 * s,
        );

        let app_toggles = [
            (
                "Otomatik Windows saat eşitleme",
                self.config.keyboard.auto_sync_clock,
                HitTarget::KbToggleAutoSyncClock,
            ),
            (
                "Düşük klavye pili bildirimi (%20/%10)",
                self.config.keyboard.notify_low_battery,
                HitTarget::KbToggleLowBatteryNotify,
            ),
            (
                "Windows ile otomatik başlat",
                self.autostart_enabled,
                HitTarget::ToggleAutostart,
            ),
        ];
        for (i, (label, is_on, target)) in app_toggles.into_iter().enumerate() {
            let ry = pref_y + 4.0 + i as f32 * 26.0;
            let row_rect = LogicalRect::new(24.0, ry, 320.0, 26.0);
            self.push_hit(row_rect, target);
            c.draw_text(
                label,
                28.0 * s,
                ry * s,
                258.0 * s,
                26.0 * s,
                11.5 * s,
                false,
                p.text_primary,
                TextAlign::Left,
                TextVAlign::Middle,
            );
            let sw_rect = LogicalRect::new(296.0, ry + 2.0, 42.0, 22.0);
            draw_toggle_switch(c, sw_rect, is_on, true, &p, s);
        }
    }
}

/// Draws the AK820 Pro battery icon and percentage text inside the header status capsule.
fn draw_kb_battery_value(
    c: &Canvas,
    s: f32,
    p: &ThemePalette,
    cap_x: f32,
    cap_y: f32,
    cap_h: f32,
    pct: u8,
) {
    let bat_color = if pct <= 20 {
        p.danger_color
    } else if pct <= 40 {
        p.warning_color
    } else {
        p.success_color
    };
    let bx = cap_x + 12.0;
    let by = cap_y + 13.0;
    let bw = 24.0;
    let bh = 14.0;
    c.stroke_rounded_rect(bx * s, by * s, bw * s, bh * s, 3.0 * s, bat_color, 1.5 * s);
    c.fill_rounded_rect(
        (bx + bw + 1.5) * s,
        (by + 4.0) * s,
        2.5 * s,
        6.0 * s,
        1.0 * s,
        bat_color,
    );
    let fill_w = ((bw - 5.0) * (pct as f32 / 100.0)).max(2.0);
    c.fill_rounded_rect(
        (bx + 2.5) * s,
        (by + 2.5) * s,
        fill_w * s,
        (bh - 5.0) * s,
        1.5 * s,
        bat_color,
    );
    c.draw_text(
        &format!("%{pct}"),
        (cap_x + 42.0) * s,
        cap_y * s,
        56.0 * s,
        cap_h * s,
        14.0 * s,
        true,
        p.text_primary,
        TextAlign::Center,
        TextVAlign::Middle,
    );
}

/// Draws a Windows 11 Fluent pill toggle switch.
fn draw_toggle_switch(
    c: &Canvas,
    rect: LogicalRect,
    is_on: bool,
    enabled: bool,
    p: &ThemePalette,
    s: f32,
) {
    let track_bg = if !enabled {
        p.control_bg
    } else if is_on {
        p.accent
    } else {
        p.control_bg
    };
    let track_border = if !enabled {
        p.card_border
    } else if is_on {
        p.accent
    } else {
        p.text_disabled
    };

    c.fill_rounded_rect(
        rect.x * s,
        rect.y * s,
        rect.w * s,
        rect.h * s,
        (rect.h * 0.5) * s,
        track_bg,
    );
    c.stroke_rounded_rect(
        rect.x * s,
        rect.y * s,
        rect.w * s,
        rect.h * s,
        (rect.h * 0.5) * s,
        track_border,
        1.2 * s,
    );

    let knob_d = rect.h - 6.0;
    let knob_x = if is_on {
        rect.x + rect.w - knob_d - 3.0
    } else {
        rect.x + 3.0
    };
    let knob_y = rect.y + 3.0;
    let knob_col = if !enabled {
        p.text_disabled
    } else if is_on {
        p.accent_text
    } else {
        p.text_secondary
    };
    c.fill_ellipse(
        knob_x * s,
        knob_y * s,
        knob_d * s,
        knob_d * s,
        knob_col,
    );
}

/// Draws a minimal vector glyph representing ANC, Transparency, or Normal ambient sound mode.
fn draw_ambient_mode_glyph(
    c: &Canvas,
    cx: f32,
    cy: f32,
    mode: AmbientSoundMode,
    color: Argb,
    s: f32,
) {
    match mode {
        AmbientSoundMode::NoiseCanceling => {
            // Sound-blocking concentric waves with crisp center core.
            c.stroke_ellipse(
                (cx - 11.0) * s,
                (cy - 11.0) * s,
                22.0 * s,
                22.0 * s,
                color,
                1.8 * s,
            );
            c.fill_ellipse(
                (cx - 4.0) * s,
                (cy - 4.0) * s,
                8.0 * s,
                8.0 * s,
                color,
            );
            c.draw_line(
                (cx - 9.0) * s,
                (cy + 9.0) * s,
                (cx + 9.0) * s,
                (cy - 9.0) * s,
                color,
                1.8 * s,
            );
        }
        AmbientSoundMode::Transparency => {
            // Open acoustic waves (three vertical equalizer/sound bars).
            c.draw_line(
                (cx - 8.0) * s,
                (cy - 5.0) * s,
                (cx - 8.0) * s,
                (cy + 5.0) * s,
                color,
                2.2 * s,
            );
            c.draw_line(
                cx * s,
                (cy - 10.0) * s,
                cx * s,
                (cy + 10.0) * s,
                color,
                2.2 * s,
            );
            c.draw_line(
                (cx + 8.0) * s,
                (cy - 5.0) * s,
                (cx + 8.0) * s,
                (cy + 5.0) * s,
                color,
                2.2 * s,
            );
        }
        AmbientSoundMode::Normal => {
            // Clean neutral ring.
            c.stroke_ellipse(
                (cx - 9.0) * s,
                (cy - 9.0) * s,
                18.0 * s,
                18.0 * s,
                color,
                1.8 * s,
            );
        }
    }
}

/// Extracts signed `(x, y)` client coordinates from a Win32 mouse `LPARAM`.
#[inline]
fn lparam_xy(lparam: LPARAM) -> (f32, f32) {
    let x = (lparam & 0xFFFF) as i16 as f32;
    let y = ((lparam >> 16) & 0xFFFF) as i16 as f32;
    (x, y)
}

/// Win32 window procedure for the flyout popup window.
unsafe extern "system" fn flyout_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let inner_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut FlyoutInner };
    if inner_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let inner = unsafe { &mut *inner_ptr };

    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            inner.paint(hdc);
            unsafe { EndPaint(hwnd, &ps) };
            0
        }
        WM_ACTIVATE => {
            let state = (wparam & 0xFFFF) as u32;
            if state == WA_INACTIVE && !inner.suppress_auto_hide {
                inner.hovered = None;
                inner.dragging_band = None;
                inner.last_auto_hide_ms =
                    unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
                unsafe {
                    KillTimer(hwnd, TIMER_EQ_DEBOUNCE);
                    ShowWindow(hwnd, SW_HIDE);
                }
            }
            0
        }
        WM_KEYDOWN => {
            if (wparam as u16) == VK_ESCAPE {
                unsafe {
                    KillTimer(hwnd, TIMER_EQ_DEBOUNCE);
                    ShowWindow(hwnd, SW_HIDE);
                }
            }
            0
        }
        WM_MOUSEMOVE => {
            if !inner.tracking_mouse {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe { TrackMouseEvent(&mut tme) };
                inner.tracking_mouse = true;
            }

            let scale = inner.dpi_scale();
            let (px, py) = lparam_xy(lparam);
            let lx = px / scale;
            let ly = py / scale;

            if let Some(band_idx) = inner.dragging_band {
                let new_val = FlyoutInner::eq_y_to_tenths_db(ly);
                if inner.draft_eq_bands[band_idx] != new_val {
                    inner.draft_eq_bands[band_idx] = new_val;
                    inner.schedule_eq_send();
                    inner.request_repaint();
                }
                return 0;
            }

            let new_hover = inner
                .hit_boxes
                .iter()
                .rev()
                .find(|(r, _)| r.contains(lx, ly))
                .map(|&(_, t)| t);
            if new_hover != inner.hovered {
                inner.hovered = new_hover;
                inner.request_repaint();
            }
            0
        }
        WM_MOUSELEAVE => {
            inner.tracking_mouse = false;
            if inner.hovered.is_some() {
                inner.hovered = None;
                inner.request_repaint();
            }
            0
        }
        WM_SETCURSOR => {
            let cursor_id = if inner.hovered.is_some() || inner.dragging_band.is_some() {
                IDC_HAND
            } else {
                IDC_ARROW
            };
            unsafe {
                SetCursor(LoadCursorW(std::ptr::null_mut(), cursor_id));
            }
            1
        }
        WM_LBUTTONDOWN => {
            let scale = inner.dpi_scale();
            let (px, py) = lparam_xy(lparam);
            inner.handle_click(px / scale, py / scale);
            0
        }
        WM_LBUTTONUP => {
            if inner.dragging_band.is_some() {
                inner.dragging_band = None;
                unsafe { ReleaseCapture() };
                inner.flush_eq_send();
                inner.request_repaint();
            }
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) & 0xFFFF) as i16;
            if inner.active_device == ActiveDevice::Headphones {
                if inner.active_tab == FlyoutTab::Equalizer
                    && inner.status == ConnectionStatus::Connected
                {
                    if let Some(HitTarget::EqSlider(band_idx)) = inner.hovered {
                        let step = if delta > 0 { 5 } else { -5 };
                        let next = (inner.draft_eq_bands[band_idx] + step).clamp(-60, 60);
                        if next != inner.draft_eq_bands[band_idx] {
                            inner.draft_eq_bands[band_idx] = next;
                            inner.schedule_eq_send();
                            inner.request_repaint();
                        }
                        return 0;
                    }
                } else if inner.active_tab == FlyoutTab::Settings {
                    let total = inner.state.dual_connection_devices.len();
                    let max_scroll = total.saturating_sub(4);
                    if delta < 0 && inner.dual_scroll_offset < max_scroll {
                        inner.dual_scroll_offset += 1;
                        inner.request_repaint();
                    } else if delta > 0 && inner.dual_scroll_offset > 0 {
                        inner.dual_scroll_offset -= 1;
                        inner.request_repaint();
                    }
                }
            }
            0
        }
        WM_TIMER => {
            if wparam == TIMER_EQ_DEBOUNCE {
                inner.flush_eq_send();
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
