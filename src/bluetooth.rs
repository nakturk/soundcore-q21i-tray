//! Ultra-lightweight event-driven Bluetooth RFCOMM worker thread for soundcore Q21i NC.
//!
//! Uses Winsock2 `AF_BTH` (`BTHPROTO_RFCOMM`) with `WSAEventSelect` + `WSAWaitForMultipleEvents`
//! so the worker consumes 0.00% CPU when idle while still reacting in <1 ms to headset push
//! packets (physical NC button, battery changes) and outbound UI commands.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use std::thread;

use windows_sys::Win32::Devices::Bluetooth::{
    AF_BTH, BLUETOOTH_DEVICE_INFO, BLUETOOTH_DEVICE_SEARCH_PARAMS, BluetoothFindDeviceClose,
    BluetoothFindFirstDevice, BluetoothFindNextDevice, BTHPROTO_RFCOMM, SOCKADDR_BTH,
};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GETIDLIST_FILTER_PRESENT, CM_Get_DevNode_PropertyW, CM_Get_Device_ID_List_SizeW,
    CM_Get_Device_ID_ListW, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_SUCCESS,
};
use windows_sys::Win32::Devices::Properties::DEVPROPKEY;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Networking::WinSock::{
    FD_CLOSE, FD_READ, INVALID_SOCKET, SOCK_STREAM, SOCKET, SOCKET_ERROR, WSACleanup,
    WSACloseEvent, WSACreateEvent, WSAEnumNetworkEvents, WSAEventSelect, WSANETWORKEVENTS,
    WSAStartup, WSA_WAIT_EVENT_0, WSA_WAIT_TIMEOUT, WSAWaitForMultipleEvents, WSADATA, closesocket,
    connect, recv, send, socket,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows_sys::core::GUID;

use crate::protocol::{
    AmbientSoundMode, DeviceState, DualConnectionDevice, InboundPacket, PacketStreamParser,
    SoundModes, build_dual_connection_connect_packet, build_dual_connection_disconnect_packet,
    build_request_dual_connections_packet, build_request_state_packet,
    build_set_dual_connections_enabled_packet, build_set_equalizer_with_drc_packet,
    build_set_sound_modes_packet,
};

/// Custom Win32 message posted to the main UI thread whenever Bluetooth state changes.
pub const WM_APP_BT_EVENT: u32 = 0x8001;

/// Soundcore Q21i NC RFCOMM service class UUID verified from live SDP query:
/// `0cf12d31-fac3-4553-bd80-d6832e7b300b`.
const SOUNDCORE_RFCOMM_UUID: GUID = GUID {
    data1: 0x0cf1_2d31,
    data2: 0xfac3,
    data3: 0x4553,
    data4: [0xbd, 0x80, 0xd6, 0x83, 0x2e, 0x7b, 0x30, 0x0b],
};

/// Fallback RFCOMM port observed on soundcore Q21i NC if SDP UUID lookup fails.
const SOUNDCORE_FALLBACK_CHANNEL: u32 = 10;

/// Windows PnP property key `DEVPKEY_Bluetooth_Battery` (`{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2`).
const DEVPKEY_BLUETOOTH_BATTERY: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID {
        data1: 0x104E_A319,
        data2: 0x6EE2,
        data3: 0x4701,
        data4: [0xBD, 0x47, 0x8D, 0xDB, 0xF4, 0x25, 0xBB, 0xE5],
    },
    pid: 2,
};

/// Connection lifecycle state exposed to the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionStatus {
    /// Searching for or attempting to open RFCOMM socket to Q21i NC.
    Connecting,
    /// Active persistent RFCOMM session established.
    Connected,
    /// Headset is powered off, out of range, or not paired.
    Disconnected,
    /// User intentionally released RFCOMM so the mobile Soundcore app can connect.
    Paused,
}

/// Commands dispatched asynchronously from the Win32 UI thread to the Bluetooth worker thread.
#[derive(Debug, Clone)]
pub enum BluetoothCommand {
    /// Switch ANC / Transparency / Normal mode.
    SetAmbientMode(AmbientSoundMode),
    /// Apply an official preset or custom 8-band EQ curve (`preset_id = 0xFEFE` for custom).
    SetEqualizer {
        preset_id: u16,
        bands_tenths_db: [i16; 8],
    },
    /// Refresh full headset state + dual connections list + PnP battery.
    RefreshState,
    /// Toggle Dual Connections (Multipoint) on or off.
    SetDualConnectionsEnabled(bool),
    /// Connect a paired host device from the Dual Connections list.
    ConnectDualDevice([u8; 6]),
    /// Disconnect a paired host device from the Dual Connections list.
    DisconnectDualDevice([u8; 6]),
    /// Temporarily drop the RFCOMM socket so the mobile app can talk to the headset.
    PauseConnection,
    /// Resume RFCOMM connection immediately.
    ReconnectNow,
    /// Gracefully stop the worker thread prior to process exit.
    Shutdown,
}

/// Events emitted by the Bluetooth worker thread back to the UI thread.
#[derive(Debug, Clone)]
pub enum BluetoothEvent {
    /// Connection status changed.
    StatusChanged(ConnectionStatus),
    /// Device state snapshot updated (battery, ANC, EQ, firmware, dual connections, etc.).
    StateUpdated {
        state: DeviceState,
        /// True when the update was triggered by an unsolicited physical button ANC change.
        anc_changed_externally: Option<AmbientSoundMode>,
        /// Newly discovered MAC address if changed.
        discovered_mac: Option<u64>,
    },
}

/// Thread-safe handle used by the UI thread to send commands and read incoming events.
pub struct BluetoothBridge {
    command_queue: Arc<Mutex<VecDeque<BluetoothCommand>>>,
    event_queue: Arc<Mutex<VecDeque<BluetoothEvent>>>,
    wake_event: usize,
    worker_handle: Option<thread::JoinHandle<()>>,
}

impl BluetoothBridge {
    /// Spawns the background Bluetooth RFCOMM worker thread bound to `notify_hwnd`.
    pub fn start(notify_hwnd: HWND, last_known_mac: Option<u64>) -> Self {
        // SAFETY: CreateEventW with null attributes creates an auto-reset unnamed event.
        let wake_event_handle =
            unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        let wake_event = wake_event_handle as usize;
        let hwnd_raw = notify_hwnd as usize;

        let command_queue = Arc::new(Mutex::new(VecDeque::new()));
        let event_queue = Arc::new(Mutex::new(VecDeque::new()));

        let worker_cmds = Arc::clone(&command_queue);
        let worker_events = Arc::clone(&event_queue);

        let worker_handle = thread::Builder::new()
            .name("q21i-bt-worker".to_string())
            .spawn(move || {
                run_worker_loop(
                    hwnd_raw as HWND,
                    wake_event as HANDLE,
                    last_known_mac,
                    worker_cmds,
                    worker_events,
                );
            })
            .expect("Failed to spawn Bluetooth worker thread");

        Self {
            command_queue,
            event_queue,
            wake_event,
            worker_handle: Some(worker_handle),
        }
    }

    /// Enqueues a command and wakes the Bluetooth worker thread immediately.
    pub fn send(&self, cmd: BluetoothCommand) {
        if let Ok(mut guard) = self.command_queue.lock() {
            guard.push_back(cmd);
        }
        // SAFETY: `wake_event` is a valid event handle owned until `Drop`.
        unsafe {
            SetEvent(self.wake_event as HANDLE);
        }
    }

    /// Drains all pending events posted by the Bluetooth worker thread.
    pub fn drain_events(&self) -> Vec<BluetoothEvent> {
        if let Ok(mut guard) = self.event_queue.lock() {
            guard.drain(..).collect()
        } else {
            Vec::new()
        }
    }
}

impl Drop for BluetoothBridge {
    fn drop(&mut self) {
        self.send(BluetoothCommand::Shutdown);
        if let Some(handle) = self.worker_handle.take() {
            let _ = handle.join();
        }
        let handle = self.wake_event as HANDLE;
        if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
            // SAFETY: Worker thread has joined; safe to close the OS event handle.
            unsafe {
                CloseHandle(handle);
            }
        }
    }
}

/// Pushes an event to the shared queue and posts `WM_APP_BT_EVENT` to wake the Win32 loop.
fn emit_event(
    notify_hwnd: HWND,
    event_queue: &Arc<Mutex<VecDeque<BluetoothEvent>>>,
    event: BluetoothEvent,
) {
    if let Ok(mut guard) = event_queue.lock() {
        guard.push_back(event);
    }
    // SAFETY: Posting a custom message to a valid window handle is thread-safe in Win32.
    unsafe {
        PostMessageW(notify_hwnd, WM_APP_BT_EVENT, 0, 0);
    }
}

/// Main execution loop of the Bluetooth worker thread.
fn run_worker_loop(
    notify_hwnd: HWND,
    wake_event: HANDLE,
    mut cached_mac: Option<u64>,
    command_queue: Arc<Mutex<VecDeque<BluetoothCommand>>>,
    event_queue: Arc<Mutex<VecDeque<BluetoothEvent>>>,
) {
    // Initialize Winsock 2.2 once for this worker thread.
    let mut wsa_data: WSADATA = unsafe { std::mem::zeroed() };
    let wsa_ok = unsafe { WSAStartup(0x0202, &mut wsa_data) } == 0;
    if !wsa_ok {
        emit_event(
            notify_hwnd,
            &event_queue,
            BluetoothEvent::StatusChanged(ConnectionStatus::Disconnected),
        );
        return;
    }

    let mut state = DeviceState::default();
    if let Some(mac) = cached_mac {
        state.mac_address = mac;
    }

    let mut paused = false;
    let mut backoff_ms: u32 = 3000;

    'outer: loop {
        // Process any queued commands before attempting connection.
        while let Some(cmd) = pop_command(&command_queue) {
            match cmd {
                BluetoothCommand::Shutdown => break 'outer,
                BluetoothCommand::PauseConnection => {
                    paused = true;
                    emit_event(
                        notify_hwnd,
                        &event_queue,
                        BluetoothEvent::StatusChanged(ConnectionStatus::Paused),
                    );
                }
                BluetoothCommand::ReconnectNow => {
                    paused = false;
                    backoff_ms = 3000;
                }
                _ => {}
            }
        }

        // If user paused RFCOMM (e.g. to use mobile app), park indefinitely at 0% CPU.
        if paused {
            unsafe {
                WaitForSingleObject(wake_event, INFINITE);
            }
            continue;
        }

        emit_event(
            notify_hwnd,
            &event_queue,
            BluetoothEvent::StatusChanged(ConnectionStatus::Connecting),
        );

        // Locate paired Q21i NC device via Win32 Bluetooth API (or reuse cached MAC).
        let discovered = find_paired_q21i_nc();
        let target_mac = match discovered {
            Some((mac, name, is_connected)) => {
                state.device_name = name;
                state.mac_address = mac;
                cached_mac = Some(mac);
                // If Windows reports the headset is not currently connected, skip RFCOMM dial
                // to avoid stalling the Bluetooth stack for several seconds.
                if !is_connected {
                    None
                } else {
                    Some(mac)
                }
            }
            None => cached_mac,
        };

        let Some(mac) = target_mac else {
            emit_event(
                notify_hwnd,
                &event_queue,
                BluetoothEvent::StatusChanged(ConnectionStatus::Disconnected),
            );
            unsafe {
                WaitForSingleObject(wake_event, backoff_ms);
            }
            backoff_ms = (backoff_ms + 2000).min(10_000);
            continue;
        };

        // Attempt RFCOMM connection by Soundcore service UUID, falling back to channel 10.
        let Some(sock) = connect_rfcomm(mac) else {
            emit_event(
                notify_hwnd,
                &event_queue,
                BluetoothEvent::StatusChanged(ConnectionStatus::Disconnected),
            );
            unsafe {
                WaitForSingleObject(wake_event, backoff_ms);
            }
            backoff_ms = (backoff_ms + 2000).min(10_000);
            continue;
        };

        // Connection succeeded! Reset backoff and query initial state + dual connections.
        backoff_ms = 3000;
        state.mac_address = mac;
        state.exact_battery_percent = query_windows_pnp_battery(mac);

        emit_event(
            notify_hwnd,
            &event_queue,
            BluetoothEvent::StatusChanged(ConnectionStatus::Connected),
        );

        let _ = send_all(sock, &build_request_state_packet());
        let _ = send_all(sock, &build_request_dual_connections_packet());

        // Create a Winsock event for FD_READ | FD_CLOSE so we block at 0% CPU.
        let sock_event = unsafe { WSACreateEvent() };
        if sock_event == 0 || sock_event == -1 {
            unsafe { closesocket(sock) };
            continue;
        }
        unsafe {
            WSAEventSelect(sock, sock_event, (FD_READ | FD_CLOSE) as i32);
        }

        let mut parser = PacketStreamParser::new();
        let mut read_buf = [0u8; 1024];
        let mut pending_dual_devices: Vec<DualConnectionDevice> = Vec::new();
        let mut last_sent_ambient: Option<AmbientSoundMode> = None;

        // Connected event loop: waits on socket activity, UI commands, or 60s PnP battery refresh.
        let handles: [HANDLE; 2] = [sock_event as HANDLE, wake_event];
        'connected: loop {
            let wait_res = unsafe {
                WSAWaitForMultipleEvents(
                    2,
                    handles.as_ptr(),
                    0,
                    60_000, // Gentle 60s timeout purely to refresh exact HFP PnP battery %.
                    0,
                )
            };

            if wait_res == WSA_WAIT_EVENT_0 as u32 {
                let mut net_events: WSANETWORKEVENTS = unsafe { std::mem::zeroed() };
                unsafe {
                    WSAEnumNetworkEvents(sock, sock_event, &mut net_events);
                }

                if (net_events.lNetworkEvents & FD_READ as i32) != 0 {
                    loop {
                        let n = unsafe {
                            recv(sock, read_buf.as_mut_ptr(), read_buf.len() as i32, 0)
                        };
                        if n > 0 {
                            let packets = parser.push_and_parse(&read_buf[..n as usize]);
                            for pkt in packets {
                                handle_inbound_packet(
                                    pkt,
                                    &mut state,
                                    &mut pending_dual_devices,
                                    &mut last_sent_ambient,
                                    notify_hwnd,
                                    &event_queue,
                                );
                            }
                        } else if n == 0 {
                            break 'connected;
                        } else {
                            // EWOULDBLOCK means no more bytes available right now.
                            break;
                        }
                    }
                }

                if (net_events.lNetworkEvents & FD_CLOSE as i32) != 0 {
                    break 'connected;
                }
            } else if wait_res == (WSA_WAIT_EVENT_0 as u32) + 1 {
                while let Some(cmd) = pop_command(&command_queue) {
                    match cmd {
                        BluetoothCommand::Shutdown => {
                            unsafe {
                                WSACloseEvent(sock_event);
                                closesocket(sock);
                            }
                            break 'outer;
                        }
                        BluetoothCommand::PauseConnection => {
                            paused = true;
                            emit_event(
                                notify_hwnd,
                                &event_queue,
                                BluetoothEvent::StatusChanged(ConnectionStatus::Paused),
                            );
                            break 'connected;
                        }
                        BluetoothCommand::ReconnectNow => {
                            let _ = send_all(sock, &build_request_state_packet());
                            let _ = send_all(sock, &build_request_dual_connections_packet());
                        }
                        BluetoothCommand::RefreshState => {
                            state.exact_battery_percent = query_windows_pnp_battery(mac);
                            let _ = send_all(sock, &build_request_state_packet());
                            let _ = send_all(sock, &build_request_dual_connections_packet());
                        }
                        BluetoothCommand::SetAmbientMode(mode) => {
                            let updated = SoundModes {
                                ambient_mode: mode,
                                ..state.sound_modes
                            };
                            last_sent_ambient = Some(mode);
                            if send_all(sock, &build_set_sound_modes_packet(updated)) {
                                state.sound_modes = updated;
                                emit_event(
                                    notify_hwnd,
                                    &event_queue,
                                    BluetoothEvent::StateUpdated {
                                        state: state.clone(),
                                        anc_changed_externally: None,
                                        discovered_mac: None,
                                    },
                                );
                            } else {
                                break 'connected;
                            }
                        }
                        BluetoothCommand::SetEqualizer {
                            preset_id,
                            bands_tenths_db,
                        } => {
                            let pkt =
                                build_set_equalizer_with_drc_packet(preset_id, bands_tenths_db);
                            if send_all(sock, &pkt) {
                                state.eq_preset_id = preset_id;
                                state.eq_bands_tenths_db = bands_tenths_db;
                                emit_event(
                                    notify_hwnd,
                                    &event_queue,
                                    BluetoothEvent::StateUpdated {
                                        state: state.clone(),
                                        anc_changed_externally: None,
                                        discovered_mac: None,
                                    },
                                );
                            } else {
                                break 'connected;
                            }
                        }
                        BluetoothCommand::SetDualConnectionsEnabled(enabled) => {
                            if send_all(sock, &build_set_dual_connections_enabled_packet(enabled)) {
                                state.dual_connections_enabled = enabled;
                                emit_event(
                                    notify_hwnd,
                                    &event_queue,
                                    BluetoothEvent::StateUpdated {
                                        state: state.clone(),
                                        anc_changed_externally: None,
                                        discovered_mac: None,
                                    },
                                );
                                let _ = send_all(sock, &build_request_dual_connections_packet());
                            } else {
                                break 'connected;
                            }
                        }
                        BluetoothCommand::ConnectDualDevice(target_mac_bytes) => {
                            if send_all(
                                sock,
                                &build_dual_connection_connect_packet(target_mac_bytes),
                            ) {
                                let _ = send_all(sock, &build_request_dual_connections_packet());
                            } else {
                                break 'connected;
                            }
                        }
                        BluetoothCommand::DisconnectDualDevice(target_mac_bytes) => {
                            if send_all(
                                sock,
                                &build_dual_connection_disconnect_packet(target_mac_bytes),
                            ) {
                                let _ = send_all(sock, &build_request_dual_connections_packet());
                            } else {
                                break 'connected;
                            }
                        }
                    }
                }
            } else if wait_res == WSA_WAIT_TIMEOUT {
                // Gently refresh exact Windows HFP PnP battery percentage once per minute.
                let fresh_pct = query_windows_pnp_battery(mac);
                if fresh_pct != state.exact_battery_percent {
                    state.exact_battery_percent = fresh_pct;
                    emit_event(
                        notify_hwnd,
                        &event_queue,
                        BluetoothEvent::StateUpdated {
                            state: state.clone(),
                            anc_changed_externally: None,
                            discovered_mac: None,
                        },
                    );
                }
            } else {
                break 'connected;
            }
        }

        unsafe {
            WSACloseEvent(sock_event);
            closesocket(sock);
        }

        if !paused {
            emit_event(
                notify_hwnd,
                &event_queue,
                BluetoothEvent::StatusChanged(ConnectionStatus::Disconnected),
            );
            // Short pause before attempting to re-establish after an unexpected drop.
            unsafe {
                WaitForSingleObject(wake_event, 2000);
            }
        }
    }

    unsafe {
        WSACleanup();
    }
}

/// Applies an inbound Soundcore packet to `DeviceState` and notifies the UI thread.
fn handle_inbound_packet(
    packet: InboundPacket,
    state: &mut DeviceState,
    pending_dual_devices: &mut Vec<DualConnectionDevice>,
    last_sent_ambient: &mut Option<AmbientSoundMode>,
    notify_hwnd: HWND,
    event_queue: &Arc<Mutex<VecDeque<BluetoothEvent>>>,
) {
    match packet {
        InboundPacket::StateUpdate {
            battery_level,
            is_charging,
            firmware_version,
            serial_number,
            eq_preset_id,
            eq_bands_tenths_db,
            sound_modes,
        } => {
            state.rfcomm_battery_level = battery_level;
            state.is_charging = is_charging;
            state.firmware_version = firmware_version;
            state.serial_number = serial_number;
            state.eq_preset_id = eq_preset_id;
            state.eq_bands_tenths_db = eq_bands_tenths_db;
            state.sound_modes = sound_modes;
            state.exact_battery_percent = query_windows_pnp_battery(state.mac_address);

            emit_event(
                notify_hwnd,
                event_queue,
                BluetoothEvent::StateUpdated {
                    state: state.clone(),
                    anc_changed_externally: None,
                    discovered_mac: Some(state.mac_address),
                },
            );
        }
        InboundPacket::SoundModesUpdate(new_modes) => {
            let prev_ambient = state.sound_modes.ambient_mode;
            state.sound_modes = new_modes;

            // Detect whether the change came from the headset's physical NC button
            // rather than an echo of our own `SetAmbientMode` command.
            let external = if *last_sent_ambient == Some(new_modes.ambient_mode) {
                *last_sent_ambient = None;
                None
            } else if prev_ambient != new_modes.ambient_mode {
                Some(new_modes.ambient_mode)
            } else {
                None
            };

            emit_event(
                notify_hwnd,
                event_queue,
                BluetoothEvent::StateUpdated {
                    state: state.clone(),
                    anc_changed_externally: external,
                    discovered_mac: None,
                },
            );
        }
        InboundPacket::BatteryLevel(level) => {
            state.rfcomm_battery_level = level;
            state.exact_battery_percent = query_windows_pnp_battery(state.mac_address);
            emit_event(
                notify_hwnd,
                event_queue,
                BluetoothEvent::StateUpdated {
                    state: state.clone(),
                    anc_changed_externally: None,
                    discovered_mac: None,
                },
            );
        }
        InboundPacket::BatteryCharging(charging) => {
            state.is_charging = charging;
            emit_event(
                notify_hwnd,
                event_queue,
                BluetoothEvent::StateUpdated {
                    state: state.clone(),
                    anc_changed_externally: None,
                    discovered_mac: None,
                },
            );
        }
        InboundPacket::DualConnectionsList {
            total_packets,
            current_packet_index,
            mut devices,
        } => {
            if current_packet_index <= 1 {
                pending_dual_devices.clear();
            }
            pending_dual_devices.append(&mut devices);

            if current_packet_index >= total_packets || total_packets == 0 {
                state.dual_connection_devices = pending_dual_devices.clone();
                // If more than one host is connected, multipoint is definitely enabled.
                let connected_count = state
                    .dual_connection_devices
                    .iter()
                    .filter(|d| d.is_connected)
                    .count();
                if connected_count >= 2 {
                    state.dual_connections_enabled = true;
                }
                emit_event(
                    notify_hwnd,
                    event_queue,
                    BluetoothEvent::StateUpdated {
                        state: state.clone(),
                        anc_changed_externally: None,
                        discovered_mac: None,
                    },
                );
            }
        }
        InboundPacket::Other { .. } => {}
    }
}

/// Pops the next queued command from the shared FIFO.
fn pop_command(queue: &Arc<Mutex<VecDeque<BluetoothCommand>>>) -> Option<BluetoothCommand> {
    queue.lock().ok().and_then(|mut g| g.pop_front())
}

/// Sends all bytes on a blocking/non-blocking Winsock RFCOMM socket.
fn send_all(sock: SOCKET, data: &[u8]) -> bool {
    let mut sent = 0usize;
    while sent < data.len() {
        let rc = unsafe {
            send(
                sock,
                data[sent..].as_ptr(),
                (data.len() - sent) as i32,
                0,
            )
        };
        if rc == SOCKET_ERROR || rc <= 0 {
            return false;
        }
        sent += rc as usize;
    }
    true
}

/// Opens a Winsock2 RFCOMM socket to `mac`, trying SDP UUID lookup first and fallback channel second.
fn connect_rfcomm(mac: u64) -> Option<SOCKET> {
    if let Some(sock) = try_connect_sockaddr(mac, SOUNDCORE_RFCOMM_UUID, 0) {
        return Some(sock);
    }
    try_connect_sockaddr(mac, GUID::from_u128(0), SOUNDCORE_FALLBACK_CHANNEL)
}

/// Performs a single `AF_BTH` RFCOMM `connect()` attempt.
fn try_connect_sockaddr(mac: u64, service_uuid: GUID, port: u32) -> Option<SOCKET> {
    let sock = unsafe { socket(AF_BTH as i32, SOCK_STREAM, BTHPROTO_RFCOMM as i32) };
    if sock == INVALID_SOCKET {
        return None;
    }

    let addr = SOCKADDR_BTH {
        addressFamily: AF_BTH,
        btAddr: mac,
        serviceClassId: service_uuid,
        port,
    };

    let rc = unsafe {
        connect(
            sock,
            (&addr as *const SOCKADDR_BTH) as *const _,
            std::mem::size_of::<SOCKADDR_BTH>() as i32,
        )
    };
    if rc == 0 {
        Some(sock)
    } else {
        unsafe { closesocket(sock) };
        None
    }
}

/// Enumerates paired Windows Bluetooth devices and locates `soundcore Q21i NC`.
/// Returns `(mac_u64, friendly_name, is_currently_connected)`.
fn find_paired_q21i_nc() -> Option<(u64, String, bool)> {
    let params = BLUETOOTH_DEVICE_SEARCH_PARAMS {
        dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
        fReturnAuthenticated: 1,
        fReturnRemembered: 1,
        fReturnUnknown: 0,
        fReturnConnected: 1,
        fIssueInquiry: 0,
        cTimeoutMultiplier: 0,
        hRadio: std::ptr::null_mut(),
    };

    let mut info: BLUETOOTH_DEVICE_INFO = unsafe { std::mem::zeroed() };
    info.dwSize = std::mem::size_of::<BLUETOOTH_DEVICE_INFO>() as u32;

    let find_handle = unsafe { BluetoothFindFirstDevice(&params, &mut info) };
    if find_handle.is_null() {
        return None;
    }

    let mut result = None;
    loop {
        let name_end = info
            .szName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info.szName.len());
        let name = String::from_utf16_lossy(&info.szName[..name_end]);
        let lower = name.to_ascii_lowercase();
        if lower.contains("q21i") {
            // SAFETY: Union field `ullLong` holds the 48-bit Bluetooth address.
            let mac = unsafe { info.Address.Anonymous.ullLong };
            let connected = info.fConnected != 0;
            result = Some((mac, name, connected));
            break;
        }
        if unsafe { BluetoothFindNextDevice(find_handle, &mut info) } == 0 {
            break;
        }
    }

    unsafe {
        BluetoothFindDeviceClose(find_handle);
    }
    result
}

/// Queries the exact Windows HFP PnP battery percentage (`DEVPKEY_Bluetooth_Battery`)
/// for the paired headset matching `mac` using `cfgmgr32.dll` (zero PowerShell / zero WinRT).
pub fn query_windows_pnp_battery(mac: u64) -> Option<u8> {
    if mac == 0 {
        return None;
    }

    let mac_hex = format!("{mac:012X}");
    let mut list_len: u32 = 0;

    // Query required buffer length for all currently present PnP device instance IDs.
    let rc = unsafe {
        CM_Get_Device_ID_List_SizeW(
            &mut list_len,
            std::ptr::null(),
            CM_GETIDLIST_FILTER_PRESENT,
        )
    };
    if rc != CR_SUCCESS || list_len == 0 {
        return None;
    }

    let mut buffer = vec![0u16; list_len as usize];
    let rc = unsafe {
        CM_Get_Device_ID_ListW(
            std::ptr::null(),
            buffer.as_mut_ptr(),
            list_len,
            CM_GETIDLIST_FILTER_PRESENT,
        )
    };
    if rc != CR_SUCCESS {
        return None;
    }

    // Iterate over the double-null-terminated multi-SZ list of PnP instance IDs.
    let mut offset = 0usize;
    while offset < buffer.len() && buffer[offset] != 0 {
        let end = buffer[offset..]
            .iter()
            .position(|&c| c == 0)
            .map(|p| offset + p)
            .unwrap_or(buffer.len());
        let id_slice = &buffer[offset..end];
        let id_str = String::from_utf16_lossy(id_slice);

        // Match any present Bluetooth PnP node belonging to our Q21i NC MAC address.
        if id_str.to_ascii_uppercase().contains(&mac_hex) {
            let mut dev_inst: u32 = 0;
            let mut id_z = id_slice.to_vec();
            id_z.push(0);
            if unsafe { CM_Locate_DevNodeW(&mut dev_inst, id_z.as_mut_ptr(), CM_LOCATE_DEVNODE_NORMAL) }
                == CR_SUCCESS
            {
                let mut prop_type: u32 = 0;
                let mut value: u8 = 0;
                let mut val_size: u32 = std::mem::size_of::<u8>() as u32;
                let prop_rc = unsafe {
                    CM_Get_DevNode_PropertyW(
                        dev_inst,
                        &DEVPKEY_BLUETOOTH_BATTERY,
                        &mut prop_type,
                        &mut value,
                        &mut val_size,
                        0,
                    )
                };
                if prop_rc == CR_SUCCESS && val_size == 1 && value <= 100 {
                    return Some(value);
                }
            }
        }

        offset = end + 1;
    }

    None
}

/// Ensures `c_void` import stays available for future pointer casts without warnings.
#[allow(dead_code)]
fn _keep_c_void(_: *const c_void) {}
