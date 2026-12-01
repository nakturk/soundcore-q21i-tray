//! Entry point and Win32 controller loop for the soundcore Q21i NC system tray application.
//!
//! Architecture summary:
//! - Main UI thread: pure Win32 `GetMessageW` event loop owning the tray icon, context menu,
//!   and tabbed flyout window (0% idle CPU, minimal RAM).
//! - Background worker thread: event-driven Winsock2 `AF_BTH` RFCOMM session (`bluetooth.rs`).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bluetooth;
mod config;
mod flyout;
mod gdiplus;
mod input_dialog;
mod protocol;
mod theme;
mod tray;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Shell::NIN_SELECT;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, GWLP_USERDATA,
    GetMessageW, GetWindowLongPtrW, MSG, PBT_APMRESUMEAUTOMATIC, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SetWindowLongPtrW, TranslateMessage, WM_COMMAND,
    WM_CONTEXTMENU, WM_DESTROY, WM_DEVICECHANGE, WM_LBUTTONUP, WM_POWERBROADCAST, WM_RBUTTONUP,
    WM_SETTINGCHANGE, WNDCLASSW,
};

use crate::bluetooth::{BluetoothBridge, BluetoothCommand, BluetoothEvent, ConnectionStatus, WM_APP_BT_EVENT};
use crate::config::{AppConfig, is_autostart_enabled, set_autostart_enabled, to_wide_null};
use crate::flyout::{FlyoutAction, FlyoutWindow};
use crate::gdiplus::GdiPlusGuard;
use crate::protocol::{AmbientSoundMode, CUSTOM_EQ_PRESET_ID, DeviceState, find_official_preset};
use crate::theme::ThemePalette;
use crate::tray::{
    CMD_ANC_ON, CMD_CUSTOM_EQ_BASE, CMD_EQ_PRESET_BASE, CMD_EXIT, CMD_NORMAL, CMD_OPEN_FLYOUT,
    CMD_REFRESH, CMD_TOGGLE_AUTOSTART, CMD_TOGGLE_PAUSE_RFCOMM, CMD_TRANSPARENCY, TrayIcon,
    WM_APP_TRAY,
};

/// Hidden controller window class name (also used by single-instance activation).
const CONTROLLER_CLASS_NAME: &str = "SoundcoreQ21iControllerWindow";

/// Named Win32 mutex preventing duplicate background tray instances.
const SINGLE_INSTANCE_MUTEX: &str = "Local\\SoundcoreQ21iTray_SingleInstance";

/// Custom message posted when the flyout emits a user action.
const WM_APP_FLYOUT_ACTION: u32 = 0x8003;

/// Custom message sent by a second launch to toggle/open the existing instance's flyout.
const WM_APP_SHOW_FLYOUT: u32 = 0x8004;

/// Central application state owned exclusively by the main Win32 UI thread.
struct AppController {
    taskbar_created_msg: u32,
    status: ConnectionStatus,
    state: DeviceState,
    config: AppConfig,
    autostart_enabled: bool,
    palette: ThemePalette,
    bt_bridge: BluetoothBridge,
    tray_icon: TrayIcon,
    flyout: FlyoutWindow,
    pending_actions: Rc<RefCell<VecDeque<FlyoutAction>>>,
    notified_low_20: bool,
    notified_low_10: bool,
}

impl AppController {
    /// Synchronizes current state into both the dynamic tray icon and the flyout window.
    fn sync_ui(&mut self) {
        self.tray_icon
            .update(self.status, &self.state, &self.palette);
        self.flyout.sync_state(
            self.status,
            &self.state,
            &self.config,
            self.autostart_enabled,
            self.palette,
        );
    }

    /// Drains and processes all incoming events from the Bluetooth RFCOMM worker thread.
    fn process_bt_events(&mut self) {
        let events = self.bt_bridge.drain_events();
        if events.is_empty() {
            return;
        }

        let mut config_dirty = false;

        for event in events {
            match event {
                BluetoothEvent::StatusChanged(new_status) => {
                    self.status = new_status;
                    if new_status == ConnectionStatus::Disconnected {
                        self.notified_low_20 = false;
                        self.notified_low_10 = false;
                    }
                }
                BluetoothEvent::StateUpdated {
                    state,
                    anc_changed_externally,
                    discovered_mac,
                } => {
                    self.state = state;

                    if let Some(mac) = discovered_mac
                        && mac != 0
                        && self.config.last_mac_address != Some(mac)
                    {
                        self.config.last_mac_address = Some(mac);
                        config_dirty = true;
                    }

                    // Show Windows notification if the headset's physical NC button switched mode.
                    if let Some(mode) = anc_changed_externally
                        && self.config.notify_anc_change
                    {
                        let body = format!("Gürültü kontrolü: {}", mode.display_name());
                        self.tray_icon
                            .show_notification("soundcore Q21i NC", &body, false);
                    }

                    // Evaluate low-battery notification thresholds (%20 and %10).
                    self.check_low_battery_notifications();
                }
            }
        }

        if config_dirty {
            let _ = self.config.save();
        }
        self.sync_ui();
    }

    /// Emits a one-shot Windows warning notification when battery falls to <=20% or <=10%.
    fn check_low_battery_notifications(&mut self) {
        if self.status != ConnectionStatus::Connected {
            return;
        }
        let pct = self.state.battery_percent();
        if self.state.is_charging || pct > 25 {
            self.notified_low_20 = false;
            self.notified_low_10 = false;
            return;
        }
        if !self.config.notify_low_battery {
            return;
        }
        if pct <= 10 && !self.notified_low_10 {
            self.notified_low_10 = true;
            self.notified_low_20 = true;
            self.tray_icon.show_notification(
                "Kritik Pil — soundcore Q21i NC",
                &format!("Kulaklık pili %{pct} seviyesine düştü. Şarj etmeniz önerilir."),
                true,
            );
        } else if pct <= 20 && !self.notified_low_20 {
            self.notified_low_20 = true;
            self.tray_icon.show_notification(
                "Düşük Pil — soundcore Q21i NC",
                &format!("Kulaklık pili %{pct} kaldı."),
                true,
            );
        }
    }

    /// Drains and executes queued user actions emitted by the flyout popup window.
    fn process_flyout_actions(&mut self) {
        let actions: Vec<FlyoutAction> = self.pending_actions.borrow_mut().drain(..).collect();
        for action in actions {
            match action {
                FlyoutAction::SetAmbientMode(mode) => {
                    self.bt_bridge.send(BluetoothCommand::SetAmbientMode(mode));
                }
                FlyoutAction::ApplyOfficialPreset(preset_id) => {
                    if let Some(preset) = find_official_preset(preset_id) {
                        self.config.active_custom_profile = None;
                        let _ = self.config.save();
                        self.bt_bridge.send(BluetoothCommand::SetEqualizer {
                            preset_id: preset.id,
                            bands_tenths_db: preset.bands_tenths_db,
                        });
                    }
                }
                FlyoutAction::ApplyCustomEq {
                    bands_tenths_db,
                    profile_name,
                } => {
                    self.config.active_custom_profile = profile_name;
                    let _ = self.config.save();
                    self.bt_bridge.send(BluetoothCommand::SetEqualizer {
                        preset_id: CUSTOM_EQ_PRESET_ID,
                        bands_tenths_db,
                    });
                }
                FlyoutAction::SaveCustomProfile {
                    name,
                    bands_tenths_db,
                } => {
                    self.config
                        .upsert_custom_profile(name.clone(), bands_tenths_db);
                    let _ = self.config.save();
                    if self.status == ConnectionStatus::Connected {
                        self.bt_bridge.send(BluetoothCommand::SetEqualizer {
                            preset_id: CUSTOM_EQ_PRESET_ID,
                            bands_tenths_db,
                        });
                    }
                    self.sync_ui();
                }
                FlyoutAction::DeleteCustomProfile(name) => {
                    if self.config.delete_custom_profile(&name) {
                        let _ = self.config.save();
                        self.sync_ui();
                    }
                }
                FlyoutAction::TogglePauseRfcomm => {
                    self.toggle_pause_rfcomm();
                }
                FlyoutAction::RefreshDevice => {
                    self.bt_bridge.send(BluetoothCommand::RefreshState);
                }
                FlyoutAction::SetDualConnectionsEnabled(enabled) => {
                    self.bt_bridge
                        .send(BluetoothCommand::SetDualConnectionsEnabled(enabled));
                }
                FlyoutAction::ConnectDualDevice(mac) => {
                    self.bt_bridge
                        .send(BluetoothCommand::ConnectDualDevice(mac));
                }
                FlyoutAction::DisconnectDualDevice(mac) => {
                    self.bt_bridge
                        .send(BluetoothCommand::DisconnectDualDevice(mac));
                }
                FlyoutAction::ToggleAutostart => {
                    self.toggle_autostart();
                }
                FlyoutAction::ToggleLowBatteryNotify => {
                    self.config.notify_low_battery = !self.config.notify_low_battery;
                    let _ = self.config.save();
                    self.sync_ui();
                }
                FlyoutAction::ToggleAncNotify => {
                    self.config.notify_anc_change = !self.config.notify_anc_change;
                    let _ = self.config.save();
                    self.sync_ui();
                }
            }
        }
    }

    /// Handles commands invoked from the right-click tray context menu.
    fn handle_menu_command(&mut self, cmd_id: u32) {
        match cmd_id {
            CMD_OPEN_FLYOUT => self.flyout.show(),
            CMD_ANC_ON => self
                .bt_bridge
                .send(BluetoothCommand::SetAmbientMode(AmbientSoundMode::NoiseCanceling)),
            CMD_TRANSPARENCY => self
                .bt_bridge
                .send(BluetoothCommand::SetAmbientMode(AmbientSoundMode::Transparency)),
            CMD_NORMAL => self
                .bt_bridge
                .send(BluetoothCommand::SetAmbientMode(AmbientSoundMode::Normal)),
            CMD_TOGGLE_PAUSE_RFCOMM => self.toggle_pause_rfcomm(),
            CMD_REFRESH => self.bt_bridge.send(BluetoothCommand::RefreshState),
            CMD_TOGGLE_AUTOSTART => self.toggle_autostart(),
            CMD_EXIT => unsafe {
                PostQuitMessage(0);
            },
            id if (CMD_EQ_PRESET_BASE..CMD_CUSTOM_EQ_BASE).contains(&id) => {
                let preset_id = (id - CMD_EQ_PRESET_BASE) as u16;
                if let Some(preset) = find_official_preset(preset_id) {
                    self.config.active_custom_profile = None;
                    let _ = self.config.save();
                    self.bt_bridge.send(BluetoothCommand::SetEqualizer {
                        preset_id: preset.id,
                        bands_tenths_db: preset.bands_tenths_db,
                    });
                }
            }
            id if id >= CMD_CUSTOM_EQ_BASE => {
                let idx = (id - CMD_CUSTOM_EQ_BASE) as usize;
                if let Some(prof) = self.config.custom_eq_profiles.get(idx).cloned() {
                    self.config.active_custom_profile = Some(prof.name);
                    let _ = self.config.save();
                    self.bt_bridge.send(BluetoothCommand::SetEqualizer {
                        preset_id: CUSTOM_EQ_PRESET_ID,
                        bands_tenths_db: prof.bands_tenths_db,
                    });
                }
            }
            _ => {}
        }
    }

    /// Toggles temporary RFCOMM pause so the user's phone Soundcore app can connect cleanly.
    fn toggle_pause_rfcomm(&mut self) {
        if self.status == ConnectionStatus::Paused {
            self.bt_bridge.send(BluetoothCommand::ReconnectNow);
        } else {
            self.bt_bridge.send(BluetoothCommand::PauseConnection);
        }
    }

    /// Toggles Windows sign-in autostart registry entry and updates the UI.
    fn toggle_autostart(&mut self) {
        let next = !self.autostart_enabled;
        if set_autostart_enabled(next).is_ok() {
            self.autostart_enabled = next;
            self.sync_ui();
        }
    }

    /// Reloads Windows Light/Dark theme and accent color when system settings change.
    fn handle_theme_change(&mut self) {
        self.palette = ThemePalette::detect();
        self.sync_ui();
    }
}

fn main() {
    // Enforce Per-Monitor DPI Awareness v2 before creating any windows or icons.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    // Single-instance guard: if already running, ask the existing instance to show its flyout.
    let mutex_name = to_wide_null(SINGLE_INSTANCE_MUTEX);
    let mutex_handle = unsafe { CreateMutexW(std::ptr::null(), 1, mutex_name.as_ptr()) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        let cls_w = to_wide_null(CONTROLLER_CLASS_NAME);
        let existing = unsafe { FindWindowW(cls_w.as_ptr(), std::ptr::null()) };
        if !existing.is_null() {
            unsafe {
                PostMessageW(existing, WM_APP_SHOW_FLYOUT, 0, 0);
            }
        }
        if !mutex_handle.is_null() {
            unsafe { CloseHandle(mutex_handle) };
        }
        return;
    }

    // Initialize GDI+ once for tray icon and flyout rendering.
    let _gdiplus_guard = match GdiPlusGuard::init() {
        Ok(guard) => guard,
        Err(_) => {
            if !mutex_handle.is_null() {
                unsafe { CloseHandle(mutex_handle) };
            }
            return;
        }
    };

    // Register hidden controller window class.
    let hinstance = unsafe { GetModuleHandleW(std::ptr::null()) };
    let class_w = to_wide_null(CONTROLLER_CLASS_NAME);
    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(controller_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_w.as_ptr(),
    };
    unsafe {
        RegisterClassW(&wc);
    }

    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_w.as_ptr(),
            class_w.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        if !mutex_handle.is_null() {
            unsafe { CloseHandle(mutex_handle) };
        }
        return;
    }

    let taskbar_msg_name = to_wide_null("TaskbarCreated");
    let taskbar_created_msg = unsafe { RegisterWindowMessageW(taskbar_msg_name.as_ptr()) };

    let config = AppConfig::load();
    let autostart_enabled = is_autostart_enabled();
    let palette = ThemePalette::detect();
    let initial_state = DeviceState::default();
    let initial_status = ConnectionStatus::Connecting;

    let bt_bridge = BluetoothBridge::start(hwnd, config.last_mac_address);
    let tray_icon = TrayIcon::new(hwnd, initial_status, &initial_state, &palette);

    let pending_actions: Rc<RefCell<VecDeque<FlyoutAction>>> =
        Rc::new(RefCell::new(VecDeque::new()));
    let queue_for_cb = Rc::clone(&pending_actions);
    let hwnd_raw = hwnd as usize;

    let flyout = FlyoutWindow::new(
        initial_status,
        initial_state.clone(),
        config.clone(),
        autostart_enabled,
        palette,
        Box::new(move |action| {
            queue_for_cb.borrow_mut().push_back(action);
            unsafe {
                PostMessageW(hwnd_raw as HWND, WM_APP_FLYOUT_ACTION, 0, 0);
            }
        }),
    );

    let mut controller = Box::new(AppController {
        taskbar_created_msg,
        status: initial_status,
        state: initial_state,
        config,
        autostart_enabled,
        palette,
        bt_bridge,
        tray_icon,
        flyout,
        pending_actions,
        notified_low_20: false,
        notified_low_10: false,
    });

    let controller_ptr: *mut AppController = &mut *controller;
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, controller_ptr as isize);
    }

    // Standard Win32 blocking message loop (0.00% CPU when idle).
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    // Clean shutdown: detach pointer before dropping controller & destroying window.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    }
    drop(controller);
    unsafe {
        DestroyWindow(hwnd);
        if !mutex_handle.is_null() {
            CloseHandle(mutex_handle);
        }
    }
}

/// Win32 window procedure for the hidden tray controller window.
unsafe extern "system" fn controller_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppController };
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let app = unsafe { &mut *ptr };

    // Handle Explorer restart so the tray icon automatically reappears.
    if app.taskbar_created_msg != 0 && msg == app.taskbar_created_msg {
        app.tray_icon.add_to_shell(app.status, &app.state);
        return 0;
    }

    match msg {
        WM_APP_BT_EVENT => {
            app.process_bt_events();
            0
        }
        WM_APP_FLYOUT_ACTION => {
            app.process_flyout_actions();
            0
        }
        WM_APP_SHOW_FLYOUT => {
            app.flyout.show();
            0
        }
        WM_APP_TRAY => {
            // In NOTIFYICON_VERSION_4, the low word of lparam contains the tray event.
            let tray_event = (lparam & 0xFFFF) as u32;
            match tray_event {
                WM_LBUTTONUP | NIN_SELECT => {
                    app.flyout.toggle();
                }
                WM_RBUTTONUP | WM_CONTEXTMENU => {
                    app.flyout.hide();
                    app.tray_icon.show_context_menu(
                        app.status,
                        &app.state,
                        &app.config,
                        app.autostart_enabled,
                    );
                }
                _ => {}
            }
            0
        }
        WM_COMMAND => {
            let cmd_id = (wparam & 0xFFFF) as u32;
            app.handle_menu_command(cmd_id);
            0
        }
        WM_SETTINGCHANGE => {
            app.handle_theme_change();
            0
        }
        WM_POWERBROADCAST => {
            if wparam as u32 == PBT_APMRESUMEAUTOMATIC && app.status != ConnectionStatus::Paused {
                app.bt_bridge.send(BluetoothCommand::ReconnectNow);
            }
            1
        }
        WM_DEVICECHANGE => {
            // Immediately nudge reconnect when a Bluetooth device arrives/reconnects.
            if app.status == ConnectionStatus::Disconnected {
                app.bt_bridge.send(BluetoothCommand::ReconnectNow);
            }
            1
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
