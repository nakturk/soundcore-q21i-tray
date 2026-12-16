//! Native Win32 HID transport and background worker thread for the Ajazz AK820 Pro.
//!
//! Uses SetupAPI + `hid.dll` + overlapped `ReadFile`/`WriteFile` with zero external crates.
//! Handles are opened on-demand per transaction so USB/dongle unplugs and Windows sleep/resume
//! cycles never leave stale kernel handles open.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, HDEVINFO, SP_DEVICE_INTERFACE_DATA,
    SP_DEVICE_INTERFACE_DETAIL_DATA_W, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces,
    SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
};
use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HIDD_ATTRIBUTES, HIDP_CAPS, HidD_FlushQueue, HidD_FreePreparsedData, HidD_GetAttributes,
    HidD_GetFeature, HidD_GetHidGuid, HidD_GetPreparsedData, HidD_SetFeature, HidP_GetCaps,
    PHIDP_PREPARSED_DATA,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE, HWND,
    INVALID_HANDLE_VALUE, SYSTEMTIME, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile,
    WriteFile,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows_sys::core::GUID;

use crate::ak820_protocol::{
    AK820_DONGLE_PID, AK820_DONGLE_USAGE, AK820_DONGLE_USAGE_PAGE, AK820_VID,
    AK820_WIRED_CONTROL_PAGE, AK820_WIRED_PIDS, Ak820ConnectionMode, Ak820LightingConfig,
    Ak820Settings, CMD_CLOCK, CMD_COMMIT, CMD_LIGHTING, CMD_SAVE, CMD_SETTINGS, CMD_START,
    DONGLE_FRAME_SIZE, LocalDateTime, ORDER_BATTERY, ORDER_CLOCK, ORDER_LIGHTING, ORDER_SETTINGS,
    WIRED_PACKET_SIZE, encode_dongle_clock_payload, encode_dongle_frame, encode_dongle_short,
    encode_wired_battery_request, encode_wired_clock, encode_wired_control, encode_wired_lighting,
    encode_wired_settings, is_dongle_offline_reply, parse_dongle_battery_reply,
    parse_wired_battery_reply, wired_data_checksum,
};

/// Custom Win32 message posted to the controller window whenever AK820 Pro state updates.
pub const WM_APP_KB_EVENT: u32 = 0x8005;

/// Delay required by the wired AK820 Pro firmware around feature report writes (35 ms).
const WIRED_CMD_DELAY: Duration = Duration::from_millis(35);

/// Delay before reading wired battery feature report reply (50 ms).
const WIRED_BATTERY_DELAY: Duration = Duration::from_millis(50);

/// Active connection status of the Ajazz AK820 Pro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyboardConnectionStatus {
    /// Neither the wired USB-C interface nor the 2.4 GHz receiver is present.
    Disconnected,
    /// Keyboard interface is present via USB-C cable or 2.4 GHz dongle.
    Connected(Ak820ConnectionMode),
}

/// Snapshot of the Ajazz AK820 Pro status exposed to the tray and flyout UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyboardState {
    pub status: KeyboardConnectionStatus,
    pub firmware: String,
    pub battery_percent: Option<u8>,
    /// Wall-clock timestamp (`HH:MM:SS`) of the most recent successful Windows clock sync.
    pub last_clock_sync: Option<String>,
    /// Most recent transient transport error (cleared on the next successful operation).
    pub last_error: Option<String>,
}

impl Default for KeyboardState {
    fn default() -> Self {
        Self {
            status: KeyboardConnectionStatus::Disconnected,
            firmware: String::new(),
            battery_percent: None,
            last_clock_sync: None,
            last_error: None,
        }
    }
}

/// Commands dispatched asynchronously from the UI thread to the keyboard HID worker thread.
#[derive(Debug, Clone)]
pub enum KeyboardCommand {
    /// Re-detect wired/dongle presence, poll battery, and optionally synchronize Windows time.
    DetectAndSync { sync_clock: bool },
    /// Immediately synchronize Windows local date & time to the keyboard clock.
    SyncClockNow,
    /// Apply RGB lighting mode, color, brightness, speed, and direction.
    ApplyLighting(Ak820LightingConfig),
    /// Apply hardware settings (sleep timer, key locks, debounce, Fn toggle).
    ApplySettings(Ak820Settings),
    /// Query battery level if supported by the current transport.
    QueryBattery,
    /// Gracefully stop the worker thread prior to exit.
    Shutdown,
}

/// Events emitted by the keyboard worker thread back to the UI controller.
#[derive(Debug, Clone)]
pub enum KeyboardEvent {
    StateUpdated(KeyboardState),
}

/// Thread-safe bridge managing the background AK820 Pro HID worker thread.
pub struct KeyboardBridge {
    command_queue: Arc<Mutex<VecDeque<KeyboardCommand>>>,
    event_queue: Arc<Mutex<VecDeque<KeyboardEvent>>>,
    wake_event: usize,
    worker_handle: Option<thread::JoinHandle<()>>,
}

impl KeyboardBridge {
    /// Spawns the background HID worker thread bound to `notify_hwnd`.
    pub fn start(notify_hwnd: HWND) -> Self {
        // SAFETY: Null attributes create a standard auto-reset unnamed Win32 event.
        let wake_event_handle =
            unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        let wake_event = wake_event_handle as usize;
        let hwnd_raw = notify_hwnd as usize;

        let command_queue = Arc::new(Mutex::new(VecDeque::new()));
        let event_queue = Arc::new(Mutex::new(VecDeque::new()));

        let worker_cmds = Arc::clone(&command_queue);
        let worker_events = Arc::clone(&event_queue);

        let worker_handle = thread::Builder::new()
            .name("ak820-hid-worker".to_string())
            .spawn(move || {
                run_worker_loop(
                    hwnd_raw as HWND,
                    wake_event as HANDLE,
                    worker_cmds,
                    worker_events,
                );
            })
            .expect("Failed to spawn AK820 HID worker thread");

        Self {
            command_queue,
            event_queue,
            wake_event,
            worker_handle: Some(worker_handle),
        }
    }

    /// Enqueues a keyboard command and wakes the worker thread immediately.
    pub fn send(&self, cmd: KeyboardCommand) {
        if let Ok(mut guard) = self.command_queue.lock() {
            guard.push_back(cmd);
        }
        // SAFETY: `wake_event` remains valid until `Drop`.
        unsafe {
            SetEvent(self.wake_event as HANDLE);
        }
    }

    /// Drains all pending state update events from the worker thread.
    pub fn drain_events(&self) -> Vec<KeyboardEvent> {
        if let Ok(mut guard) = self.event_queue.lock() {
            guard.drain(..).collect()
        } else {
            Vec::new()
        }
    }
}

impl Drop for KeyboardBridge {
    fn drop(&mut self) {
        self.send(KeyboardCommand::Shutdown);
        if let Some(handle) = self.worker_handle.take() {
            let _ = handle.join();
        }
        let handle = self.wake_event as HANDLE;
        if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
            // SAFETY: Worker thread has already exited; safe to close the event handle.
            unsafe {
                CloseHandle(handle);
            }
        }
    }
}

/// Discovered HID interface endpoint for either wired USB-C or the 2.4 GHz receiver.
#[derive(Debug, Clone)]
pub struct DiscoveredHidDevice {
    pub mode: Ak820ConnectionMode,
    pub firmware: String,
    pub path_wide: Vec<u16>,
}

/// RAII guard for a Win32 `HANDLE` opened via `CreateFileW` or `CreateEventW`.
struct OwnedHandle(HANDLE);

impl OwnedHandle {
    fn new(handle: HANDLE) -> Option<Self> {
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            None
        } else {
            Some(Self(handle))
        }
    }

    fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: Owned valid Win32 handle.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

/// RAII guard for a SetupAPI device info set (`HDEVINFO`).
struct DeviceInfoSet(HDEVINFO);

impl Drop for DeviceInfoSet {
    fn drop(&mut self) {
        // SAFETY: Valid HDEVINFO returned by `SetupDiGetClassDevsW`.
        unsafe {
            SetupDiDestroyDeviceInfoList(self.0);
        }
    }
}

/// RAII guard for HID preparsed data (`PHIDP_PREPARSED_DATA`).
struct PreparsedData(PHIDP_PREPARSED_DATA);

impl Drop for PreparsedData {
    fn drop(&mut self) {
        // SAFETY: Valid preparsed data pointer returned by `HidD_GetPreparsedData`.
        unsafe {
            HidD_FreePreparsedData(self.0);
        }
    }
}

/// Enumerates present HID interfaces and picks the active AK820 Pro endpoint (wired wins over dongle).
pub fn discover_ak820_device() -> Option<DiscoveredHidDevice> {
    let mut hid_guid: GUID = unsafe { std::mem::zeroed() };
    // SAFETY: Standard Win32 HID GUID query.
    unsafe {
        HidD_GetHidGuid(&mut hid_guid);
    }

    let dev_info = unsafe {
        SetupDiGetClassDevsW(
            &hid_guid,
            std::ptr::null(),
            std::ptr::null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
    };
    if dev_info == INVALID_HANDLE_VALUE as isize || dev_info == 0 {
        return None;
    }
    let _info_guard = DeviceInfoSet(dev_info);

    let mut wired_candidate: Option<DiscoveredHidDevice> = None;
    let mut dongle_candidate: Option<DiscoveredHidDevice> = None;

    let mut index = 0u32;
    let mut if_data: SP_DEVICE_INTERFACE_DATA = unsafe { std::mem::zeroed() };
    if_data.cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;

    loop {
        let ok = unsafe {
            SetupDiEnumDeviceInterfaces(dev_info, std::ptr::null(), &hid_guid, index, &mut if_data)
        };
        if ok == 0 {
            break;
        }
        index += 1;

        let mut required_bytes = 0u32;
        unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                dev_info,
                &if_data,
                std::ptr::null_mut(),
                0,
                &mut required_bytes,
                std::ptr::null_mut(),
            );
        }
        if required_bytes == 0 {
            continue;
        }

        let mut detail_buf = vec![0u8; required_bytes as usize];
        let detail_ptr = detail_buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
        // SAFETY: `detail_buf` is allocated to `required_bytes` (>= size_of SP_DEVICE_INTERFACE_DETAIL_DATA_W).
        unsafe {
            (*detail_ptr).cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
        }

        let detail_ok = unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                dev_info,
                &if_data,
                detail_ptr,
                required_bytes,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if detail_ok == 0 {
            continue;
        }

        let path_offset = std::mem::offset_of!(SP_DEVICE_INTERFACE_DETAIL_DATA_W, DevicePath);
        let path_bytes = &detail_buf[path_offset..];
        let mut path_wide: Vec<u16> = path_bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&ch| ch != 0)
            .collect();
        path_wide.push(0);

        // Quick pre-filter on VID_0C45 before opening a metadata handle.
        let path_lower = String::from_utf16_lossy(&path_wide[..path_wide.len().saturating_sub(1)])
            .to_ascii_lowercase();
        if !path_lower.contains("vid_0c45") {
            continue;
        }

        // Open with zero access to inspect HID attributes and capabilities safely even on kbd/mouse collections.
        let meta_handle = unsafe {
            CreateFileW(
                path_wide.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        let Some(handle) = OwnedHandle::new(meta_handle) else {
            continue;
        };

        let mut attrs: HIDD_ATTRIBUTES = unsafe { std::mem::zeroed() };
        attrs.Size = std::mem::size_of::<HIDD_ATTRIBUTES>() as u32;
        if unsafe { HidD_GetAttributes(handle.raw(), &mut attrs) } == 0
            || attrs.VendorID != AK820_VID
        {
            continue;
        }

        let mut preparsed: PHIDP_PREPARSED_DATA = 0;
        if unsafe { HidD_GetPreparsedData(handle.raw(), &mut preparsed) } == 0 || preparsed == 0 {
            continue;
        }
        let _pp_guard = PreparsedData(preparsed);

        let mut caps: HIDP_CAPS = unsafe { std::mem::zeroed() };
        if unsafe { HidP_GetCaps(preparsed, &mut caps) } < 0 {
            continue;
        }

        let firmware = format!(
            "{:x}.{:02x}",
            attrs.VersionNumber >> 8,
            attrs.VersionNumber & 0xFF
        );

        if AK820_WIRED_PIDS.contains(&attrs.ProductID)
            && caps.UsagePage == AK820_WIRED_CONTROL_PAGE
            && caps.FeatureReportByteLength >= 65
        {
            wired_candidate = Some(DiscoveredHidDevice {
                mode: Ak820ConnectionMode::Wired,
                firmware,
                path_wide,
            });
            // Wired connection takes highest priority; no need to keep scanning.
            break;
        }

        // Filter strictly for MI_03 (33-byte output & input) rather than MI_04 (65-byte).
        if attrs.ProductID == AK820_DONGLE_PID
            && caps.UsagePage == AK820_DONGLE_USAGE_PAGE
            && caps.Usage == AK820_DONGLE_USAGE
            && caps.OutputReportByteLength == 33
            && caps.InputReportByteLength == 33
            && dongle_candidate.is_none()
        {
            dongle_candidate = Some(DiscoveredHidDevice {
                mode: Ak820ConnectionMode::Dongle,
                firmware,
                path_wide,
            });
        }
    }

    wired_candidate.or(dongle_candidate)
}

/// Returns the current Windows local wall-clock date/time via `GetLocalTime`.
pub fn current_local_datetime() -> LocalDateTime {
    let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    // SAFETY: Standard Win32 stack-allocated SYSTEMTIME output.
    unsafe {
        GetLocalTime(&mut st);
    }
    LocalDateTime {
        year: st.wYear,
        month: st.wMonth as u8,
        day: st.wDay as u8,
        hour: st.wHour as u8,
        minute: st.wMinute as u8,
        second: st.wSecond as u8,
        weekday_sun0: (st.wDayOfWeek % 7) as u8,
    }
}

/// Formats a `LocalDateTime` as `HH:MM:SS` for UI status display.
fn format_hms(dt: &LocalDateTime) -> String {
    format!("{:02}:{:02}:{:02}", dt.hour, dt.minute, dt.second)
}

/// Opens a read/write Win32 HID handle for either synchronous feature reports or overlapped I/O.
fn open_hid_rw(path_wide: &[u16], overlapped: bool) -> Result<OwnedHandle, String> {
    let flags = if overlapped { FILE_FLAG_OVERLAPPED } else { 0 };
    let raw = unsafe {
        CreateFileW(
            path_wide.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            flags,
            std::ptr::null_mut(),
        )
    };
    OwnedHandle::new(raw).ok_or_else(|| {
        let err = unsafe { GetLastError() };
        format!("HID aygıtı açılamadı (hata {err})")
    })
}

/// Sends a 64-byte wired payload as a 65-byte feature report (`0x00` Report ID) and reads its reply.
fn wired_send_feature(
    handle: HANDLE,
    payload: &[u8; WIRED_PACKET_SIZE],
) -> Result<Option<[u8; WIRED_PACKET_SIZE]>, String> {
    thread::sleep(WIRED_CMD_DELAY);

    let mut out_report = [0u8; WIRED_PACKET_SIZE + 1];
    out_report[0] = 0x00;
    out_report[1..].copy_from_slice(payload);

    let set_ok = unsafe {
        HidD_SetFeature(
            handle,
            out_report.as_ptr() as *const c_void,
            out_report.len() as u32,
        )
    };
    if set_ok == 0 {
        let err = unsafe { GetLastError() };
        return Err(format!("USB özellik yazma hatası ({err})"));
    }

    thread::sleep(WIRED_CMD_DELAY);

    let mut in_report = [0u8; WIRED_PACKET_SIZE + 1];
    in_report[0] = 0x00;
    let get_ok = unsafe {
        HidD_GetFeature(
            handle,
            in_report.as_mut_ptr() as *mut c_void,
            in_report.len() as u32,
        )
    };
    if get_ok == 0 {
        return Ok(None);
    }

    let mut reply = [0u8; WIRED_PACKET_SIZE];
    reply.copy_from_slice(&in_report[1..]);
    Ok(Some(reply))
}

/// Executes a single 32-byte 2.4 GHz dongle frame transaction with safe overlapped I/O cancellation.
fn dongle_transact(
    handle: HANDLE,
    frame: &[u8; DONGLE_FRAME_SIZE],
) -> Result<[u8; DONGLE_FRAME_SIZE], String> {
    let ev_write = OwnedHandle::new(unsafe {
        CreateEventW(std::ptr::null(), 1, 0, std::ptr::null())
    })
    .ok_or_else(|| "Yazma olayı oluşturulamadı".to_string())?;
    let ev_read = OwnedHandle::new(unsafe {
        CreateEventW(std::ptr::null(), 1, 0, std::ptr::null())
    })
    .ok_or_else(|| "Okuma olayı oluşturulamadı".to_string())?;

    let mut out_buf = [0u8; DONGLE_FRAME_SIZE + 1];
    out_buf[0] = 0x00;
    out_buf[1..].copy_from_slice(frame);

    for _attempt in 0..3 {
        unsafe {
            HidD_FlushQueue(handle);
        }

        let mut in_buf = [0u8; DONGLE_FRAME_SIZE + 1];
        let mut ov_read: OVERLAPPED = unsafe { std::mem::zeroed() };
        ov_read.hEvent = ev_read.raw();
        let mut bytes_read = 0u32;

        // Post the asynchronous ReadFile BEFORE WriteFile so fast echo replies are never missed.
        let read_started = unsafe {
            ReadFile(
                handle,
                in_buf.as_mut_ptr(),
                in_buf.len() as u32,
                &mut bytes_read,
                &mut ov_read,
            )
        };
        let read_err = unsafe { GetLastError() };
        let read_pending = read_started == 0 && read_err == ERROR_IO_PENDING;

        let mut ov_write: OVERLAPPED = unsafe { std::mem::zeroed() };
        ov_write.hEvent = ev_write.raw();
        let mut bytes_written = 0u32;
        let write_ok = unsafe {
            WriteFile(
                handle,
                out_buf.as_ptr(),
                out_buf.len() as u32,
                &mut bytes_written,
                &mut ov_write,
            )
        };
        if write_ok == 0 {
            let w_err = unsafe { GetLastError() };
            if w_err != ERROR_IO_PENDING {
                if read_pending {
                    unsafe {
                        CancelIoEx(handle, &ov_read);
                        let mut dummy = 0u32;
                        GetOverlappedResult(handle, &ov_read, &mut dummy, 1);
                    }
                }
                return Err(format!("2.4 GHz yazma hatası ({w_err})"));
            }
            let wait_w = unsafe { WaitForSingleObject(ev_write.raw(), 300) };
            if wait_w != WAIT_OBJECT_0 {
                unsafe {
                    CancelIoEx(handle, &ov_write);
                    let mut dummy = 0u32;
                    GetOverlappedResult(handle, &ov_write, &mut dummy, 1);
                }
                if read_pending {
                    unsafe {
                        CancelIoEx(handle, &ov_read);
                        let mut dummy = 0u32;
                        GetOverlappedResult(handle, &ov_read, &mut dummy, 1);
                    }
                }
                continue;
            }
            let mut transferred = 0u32;
            if unsafe { GetOverlappedResult(handle, &ov_write, &mut transferred, 0) } == 0 {
                if read_pending {
                    unsafe {
                        CancelIoEx(handle, &ov_read);
                        let mut dummy = 0u32;
                        GetOverlappedResult(handle, &ov_read, &mut dummy, 1);
                    }
                }
                continue;
            }
        }

        if read_started == 0 && !read_pending {
            return Err(format!("2.4 GHz okuma başlatılamadı ({read_err})"));
        }

        if read_pending {
            let wait_r = unsafe { WaitForSingleObject(ev_read.raw(), 250) };
            if wait_r != WAIT_OBJECT_0 {
                // Cancel and drain overlapped I/O before `in_buf` goes out of scope.
                unsafe {
                    CancelIoEx(handle, &ov_read);
                    let mut dummy = 0u32;
                    GetOverlappedResult(handle, &ov_read, &mut dummy, 1);
                }
                continue;
            }
            if unsafe { GetOverlappedResult(handle, &ov_read, &mut bytes_read, 0) } == 0 {
                continue;
            }
        }

        if bytes_read as usize >= DONGLE_FRAME_SIZE + 1 {
            let payload = &in_buf[1..1 + DONGLE_FRAME_SIZE];
            if is_dongle_offline_reply(payload) {
                return Err("Klavye 2.4 GHz modunda değil veya uyku modunda".to_string());
            }
            if payload[..3] == frame[..3] {
                let mut reply = [0u8; DONGLE_FRAME_SIZE];
                reply.copy_from_slice(payload);
                return Ok(reply);
            }
        }
    }

    Err("2.4 GHz alıcı yanıt vermedi (klavye uyku modunda olabilir)".to_string())
}

/// Synchronizes Windows local time to the connected AK820 Pro.
pub fn perform_sync_clock(dev: &DiscoveredHidDevice) -> Result<String, String> {
    let dt = current_local_datetime();
    let stamp = format_hms(&dt);

    match dev.mode {
        Ak820ConnectionMode::Wired => {
            let handle = open_hid_rw(&dev.path_wide, false)?;
            wired_send_feature(handle.raw(), &encode_wired_control(CMD_START, 0, 1, 0))?;
            wired_send_feature(handle.raw(), &encode_wired_control(CMD_CLOCK, 0, 1, 0))?;
            wired_send_feature(handle.raw(), &encode_wired_clock(&dt))?;
            wired_send_feature(handle.raw(), &encode_wired_control(CMD_COMMIT, 0, 0, 0))?;
        }
        Ak820ConnectionMode::Dongle => {
            let handle = open_hid_rw(&dev.path_wide, true)?;
            let payload = encode_dongle_clock_payload(&dt);
            let frame = encode_dongle_frame(ORDER_CLOCK, &payload, 0);
            dongle_transact(handle.raw(), &frame)?;
        }
    }

    Ok(stamp)
}

/// Applies RGB lighting configuration to the connected AK820 Pro.
pub fn perform_apply_lighting(
    dev: &DiscoveredHidDevice,
    cfg: &Ak820LightingConfig,
) -> Result<(), String> {
    let wired_pkt = encode_wired_lighting(cfg);
    match dev.mode {
        Ak820ConnectionMode::Wired => {
            let handle = open_hid_rw(&dev.path_wide, false)?;
            wired_send_feature(handle.raw(), &encode_wired_control(CMD_START, 0, 1, 0))?;
            wired_send_feature(handle.raw(), &encode_wired_control(CMD_LIGHTING, 0, 1, 0))?;
            wired_send_feature(handle.raw(), &wired_pkt)?;
            wired_send_feature(handle.raw(), &encode_wired_control(CMD_SAVE, 0, 1, 0))?;
        }
        Ak820ConnectionMode::Dongle => {
            let handle = open_hid_rw(&dev.path_wide, true)?;
            let short = encode_dongle_short(&wired_pkt);
            let frame = encode_dongle_frame(ORDER_LIGHTING, &short, 0);
            dongle_transact(handle.raw(), &frame)?;
        }
    }
    Ok(())
}

/// Applies hardware settings (sleep timer, key locks, debounce, Fn toggle) to the AK820 Pro.
pub fn perform_apply_settings(
    dev: &DiscoveredHidDevice,
    settings: &Ak820Settings,
) -> Result<(), String> {
    let wired_pkt = encode_wired_settings(settings);
    match dev.mode {
        Ak820ConnectionMode::Wired => {
            let handle = open_hid_rw(&dev.path_wide, false)?;
            let want_sum = wired_data_checksum(&wired_pkt);
            for _attempt in 0..3 {
                wired_send_feature(handle.raw(), &encode_wired_control(CMD_START, 0, 0, 0))?;
                wired_send_feature(handle.raw(), &encode_wired_control(CMD_SETTINGS, 1, 1, 0))?;
                thread::sleep(WIRED_CMD_DELAY);

                let mut out_report = [0u8; WIRED_PACKET_SIZE + 1];
                out_report[0] = 0x00;
                out_report[1..].copy_from_slice(&wired_pkt);
                if unsafe {
                    HidD_SetFeature(
                        handle.raw(),
                        out_report.as_ptr() as *const c_void,
                        out_report.len() as u32,
                    )
                } == 0
                {
                    thread::sleep(Duration::from_millis(120));
                    continue;
                }
                thread::sleep(WIRED_CMD_DELAY);

                if let Some(reply) =
                    wired_send_feature(handle.raw(), &encode_wired_control(CMD_COMMIT, 0, 0, 0))?
                {
                    let got_sum = u16::from_le_bytes([reply[4], reply[5]]);
                    if got_sum == want_sum {
                        return Ok(());
                    }
                }
                thread::sleep(Duration::from_millis(150));
            }
            Err("Klavye ayarları onaylamadı".to_string())
        }
        Ak820ConnectionMode::Dongle => {
            let handle = open_hid_rw(&dev.path_wide, true)?;
            let short = encode_dongle_short(&wired_pkt);
            let frame = encode_dongle_frame(ORDER_SETTINGS, &short, 0);
            dongle_transact(handle.raw(), &frame)?;
            Ok(())
        }
    }
}

/// Queries the AK820 Pro battery percentage if supported by the current hardware/transport.
pub fn perform_query_battery(dev: &DiscoveredHidDevice) -> Option<u8> {
    match dev.mode {
        Ak820ConnectionMode::Wired => {
            let handle = open_hid_rw(&dev.path_wide, false).ok()?;
            let req = encode_wired_battery_request();
            let mut out_report = [0u8; WIRED_PACKET_SIZE + 1];
            out_report[0] = 0x00;
            out_report[1..].copy_from_slice(&req);

            thread::sleep(WIRED_CMD_DELAY);
            if unsafe {
                HidD_SetFeature(
                    handle.raw(),
                    out_report.as_ptr() as *const c_void,
                    out_report.len() as u32,
                )
            } == 0
            {
                return None;
            }
            thread::sleep(WIRED_BATTERY_DELAY);

            let mut in_report = [0u8; WIRED_PACKET_SIZE + 1];
            in_report[0] = 0x00;
            if unsafe {
                HidD_GetFeature(
                    handle.raw(),
                    in_report.as_mut_ptr() as *mut c_void,
                    in_report.len() as u32,
                )
            } == 0
            {
                return None;
            }
            parse_wired_battery_reply(&in_report[1..])
        }
        Ak820ConnectionMode::Dongle => {
            let handle = open_hid_rw(&dev.path_wide, true).ok()?;
            let frame = encode_dongle_frame(ORDER_BATTERY, &[0], 0);
            for _ in 0..2 {
                if let Ok(reply) = dongle_transact(handle.raw(), &frame)
                    && let Some(pct) = parse_dongle_battery_reply(&reply)
                {
                    return Some(pct);
                }
            }
            None
        }
    }
}

/// Pushes an updated `KeyboardState` to the UI thread via `WM_APP_KB_EVENT`.
fn emit_state(
    notify_hwnd: HWND,
    event_queue: &Arc<Mutex<VecDeque<KeyboardEvent>>>,
    state: &KeyboardState,
) {
    if let Ok(mut guard) = event_queue.lock() {
        guard.push_back(KeyboardEvent::StateUpdated(state.clone()));
    }
    // SAFETY: Posting a custom message to a valid window handle is thread-safe in Win32.
    unsafe {
        PostMessageW(notify_hwnd, WM_APP_KB_EVENT, 0, 0);
    }
}

/// Pops the next queued keyboard command without holding the mutex across I/O.
fn pop_command(command_queue: &Arc<Mutex<VecDeque<KeyboardCommand>>>) -> Option<KeyboardCommand> {
    command_queue.lock().ok().and_then(|mut q| q.pop_front())
}

/// Background HID worker loop: sleeps with 0% CPU until woken by `wake_event`.
fn run_worker_loop(
    notify_hwnd: HWND,
    wake_event: HANDLE,
    command_queue: Arc<Mutex<VecDeque<KeyboardCommand>>>,
    event_queue: Arc<Mutex<VecDeque<KeyboardEvent>>>,
) {
    let mut state = KeyboardState::default();

    loop {
        while let Some(cmd) = pop_command(&command_queue) {
            match cmd {
                KeyboardCommand::Shutdown => return,
                KeyboardCommand::DetectAndSync { sync_clock } => {
                    let prev = state.clone();
                    match discover_ak820_device() {
                        Some(dev) => {
                            state.status = KeyboardConnectionStatus::Connected(dev.mode);
                            state.firmware = dev.firmware.clone();
                            state.battery_percent = perform_query_battery(&dev);
                            if sync_clock {
                                match perform_sync_clock(&dev) {
                                    Ok(stamp) => {
                                        state.last_clock_sync = Some(stamp);
                                        state.last_error = None;
                                    }
                                    Err(err) => {
                                        state.last_error = Some(err);
                                    }
                                }
                            } else {
                                state.last_error = None;
                            }
                        }
                        None => {
                            state.status = KeyboardConnectionStatus::Disconnected;
                            state.firmware.clear();
                            state.battery_percent = None;
                            state.last_error = None;
                        }
                    }
                    if state != prev {
                        emit_state(notify_hwnd, &event_queue, &state);
                    }
                }
                KeyboardCommand::SyncClockNow => {
                    if let Some(dev) = discover_ak820_device() {
                        state.status = KeyboardConnectionStatus::Connected(dev.mode);
                        state.firmware = dev.firmware.clone();
                        match perform_sync_clock(&dev) {
                            Ok(stamp) => {
                                state.last_clock_sync = Some(stamp);
                                state.last_error = None;
                            }
                            Err(err) => {
                                state.last_error = Some(err);
                            }
                        }
                    } else {
                        state.status = KeyboardConnectionStatus::Disconnected;
                        state.firmware.clear();
                        state.battery_percent = None;
                        state.last_error = Some("AK820 Pro bağlı değil".to_string());
                    }
                    emit_state(notify_hwnd, &event_queue, &state);
                }
                KeyboardCommand::ApplyLighting(cfg) => {
                    if let Some(dev) = discover_ak820_device() {
                        state.status = KeyboardConnectionStatus::Connected(dev.mode);
                        state.firmware = dev.firmware.clone();
                        match perform_apply_lighting(&dev, &cfg) {
                            Ok(()) => state.last_error = None,
                            Err(err) => state.last_error = Some(err),
                        }
                    } else {
                        state.status = KeyboardConnectionStatus::Disconnected;
                        state.firmware.clear();
                        state.battery_percent = None;
                        state.last_error = Some("AK820 Pro bağlı değil".to_string());
                    }
                    emit_state(notify_hwnd, &event_queue, &state);
                }
                KeyboardCommand::ApplySettings(settings) => {
                    if let Some(dev) = discover_ak820_device() {
                        state.status = KeyboardConnectionStatus::Connected(dev.mode);
                        state.firmware = dev.firmware.clone();
                        match perform_apply_settings(&dev, &settings) {
                            Ok(()) => state.last_error = None,
                            Err(err) => state.last_error = Some(err),
                        }
                    } else {
                        state.status = KeyboardConnectionStatus::Disconnected;
                        state.firmware.clear();
                        state.battery_percent = None;
                        state.last_error = Some("AK820 Pro bağlı değil".to_string());
                    }
                    emit_state(notify_hwnd, &event_queue, &state);
                }
                KeyboardCommand::QueryBattery => {
                    let prev = state.clone();
                    if let Some(dev) = discover_ak820_device() {
                        state.status = KeyboardConnectionStatus::Connected(dev.mode);
                        state.firmware = dev.firmware.clone();
                        state.battery_percent = perform_query_battery(&dev);
                    } else {
                        state.status = KeyboardConnectionStatus::Disconnected;
                        state.firmware.clear();
                        state.battery_percent = None;
                    }
                    if state != prev {
                        emit_state(notify_hwnd, &event_queue, &state);
                    }
                }
            }
        }

        // Wait indefinitely at 0.00% CPU until another command arrives.
        unsafe {
            WaitForSingleObject(wake_event, INFINITE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Live hardware smoke test against the currently connected Ajazz AK820 Pro.
    /// Run manually with: `cargo test test_live_ak820_clock_sync -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn test_live_ak820_clock_sync() {
        let dev = discover_ak820_device().expect("AK820 Pro not detected via USB-C or 2.4 GHz dongle");
        println!("Detected AK820 Pro: mode={:?}, fw={}", dev.mode, dev.firmware);
        let battery = perform_query_battery(&dev);
        println!("Battery reading: {:?}", battery);
        let synced = perform_sync_clock(&dev).expect("Clock sync failed");
        println!("Clock synced successfully at {synced}");
    }
}
