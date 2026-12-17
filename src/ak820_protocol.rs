//! Ajazz AK820 Pro binary HID protocol codec.
//!
//! Supports both transport layers exposed by the AK820 Pro ("family B" firmware):
//! - Wired USB-C (`VID 0x0C45`, `PID 0x8009` / `0x800A`, Usage Page `0xFF13`):
//!   64-byte payloads inside 65-byte HID Feature Reports (Report ID `0x00`).
//! - 2.4 GHz wireless dongle (`VID 0x0C45`, `PID 0xFDFD`, Usage Page `0xFF60`, Usage `0x0061`):
//!   32-byte payloads inside 33-byte HID Output/Input Reports (Report ID `0x00`) with 8-bit sum checksum.

use serde::{Deserialize, Serialize};

/// USB Vendor ID shared by Sonix-based Ajazz AK820 Pro wired and dongle interfaces.
pub const AK820_VID: u16 = 0x0C45;

/// USB Product IDs for the Ajazz AK820 Pro in wired USB-C mode.
pub const AK820_WIRED_PIDS: [u16; 2] = [0x8009, 0x800A];

/// USB Product ID for the Ajazz AK820 Pro 2.4 GHz wireless receiver dongle.
pub const AK820_DONGLE_PID: u16 = 0xFDFD;

/// Vendor HID Usage Page used for configuration feature reports over wired USB-C.
pub const AK820_WIRED_CONTROL_PAGE: u16 = 0xFF13;

/// Vendor HID Usage Page used by the 2.4 GHz wireless receiver (`MI_03` / `MI_04`).
pub const AK820_DONGLE_USAGE_PAGE: u16 = 0xFF60;

/// Vendor HID Usage used by the 2.4 GHz wireless receiver configuration interface.
pub const AK820_DONGLE_USAGE: u16 = 0x0061;

/// Logical payload size (excluding the leading `0x00` Report ID byte) for wired feature reports.
pub const WIRED_PACKET_SIZE: usize = 64;

/// Logical payload size (excluding the leading `0x00` Report ID byte) for 2.4 GHz dongle reports.
pub const DONGLE_FRAME_SIZE: usize = 32;

/// Wired T1 command: commit pending write transaction and return byte-sum acknowledgment.
pub const CMD_COMMIT: u8 = 0x02;

/// Wired T1 command: write RGB lighting configuration packet.
pub const CMD_LIGHTING: u8 = 0x13;

/// Wired T1 command: write hardware settings packet (sleep timer, locks, debounce, Fn toggle).
pub const CMD_SETTINGS: u8 = 0x17;

/// Wired T1 command: start a configuration transaction.
pub const CMD_START: u8 = 0x18;

/// Wired T1 command: query battery percentage (`[0x20, 0x01]`).
pub const CMD_BATTERY: u8 = 0x20;

/// Wired T1 command: synchronize host date and time to the keyboard TFT clock.
pub const CMD_CLOCK: u8 = 0x28;

/// Wired T1 command: finish / save transaction.
pub const CMD_SAVE: u8 = 0xF0;

/// Dongle order code: RGB lighting configuration.
pub const ORDER_LIGHTING: u8 = 0x05;

/// Dongle order code: hardware settings (sleep timer, locks, debounce, Fn toggle).
pub const ORDER_SETTINGS: u8 = 0x07;

/// Dongle order code: synchronize host date and time.
pub const ORDER_CLOCK: u8 = 0x0C;

/// Dongle order code: query wireless battery level.
pub const ORDER_BATTERY: u8 = 0x20;

/// Status header echoed by the 2.4 GHz dongle when the keyboard is asleep, switched off, or in wired mode.
pub const DONGLE_OFFLINE_REPLY: [u8; 4] = [0x0F, 0x01, 0x01, 0x11];

/// Active physical transport used to communicate with the Ajazz AK820 Pro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ak820ConnectionMode {
    /// Connected directly via USB-C cable (`0x0C45:0x8009` / `0x800A`).
    Wired,
    /// Connected wirelessly via the 2.4 GHz USB receiver (`0x0C45:0xFDFD`).
    Dongle,
}

impl Ak820ConnectionMode {
    /// Returns a concise human-readable label for the transport mode.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Wired => "USB-C",
            Self::Dongle => "2.4 GHz",
        }
    }
}

/// Built-in RGB lighting effect modes supported by the AK820 Pro firmware.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ak820LightingMode {
    Off = 0x00,
    Static = 0x01,
    SingleOn = 0x02,
    SingleOff = 0x03,
    Glittering = 0x04,
    Falling = 0x05,
    Colourful = 0x06,
    Breath = 0x07,
    Spectrum = 0x08,
    Outward = 0x09,
    Scrolling = 0x0A,
    Rolling = 0x0B,
    Rotating = 0x0C,
    Explode = 0x0D,
    Launch = 0x0E,
    Ripples = 0x0F,
    Flowing = 0x10,
    Pulsating = 0x11,
    Tilt = 0x12,
    Shuttle = 0x13,
}

/// Ordered list of all 20 built-in AK820 Pro RGB lighting modes for UI menus.
pub const ALL_LIGHTING_MODES: [Ak820LightingMode; 20] = [
    Ak820LightingMode::Off,
    Ak820LightingMode::Static,
    Ak820LightingMode::SingleOn,
    Ak820LightingMode::SingleOff,
    Ak820LightingMode::Glittering,
    Ak820LightingMode::Falling,
    Ak820LightingMode::Colourful,
    Ak820LightingMode::Breath,
    Ak820LightingMode::Spectrum,
    Ak820LightingMode::Outward,
    Ak820LightingMode::Scrolling,
    Ak820LightingMode::Rolling,
    Ak820LightingMode::Rotating,
    Ak820LightingMode::Explode,
    Ak820LightingMode::Launch,
    Ak820LightingMode::Ripples,
    Ak820LightingMode::Flowing,
    Ak820LightingMode::Pulsating,
    Ak820LightingMode::Tilt,
    Ak820LightingMode::Shuttle,
];

impl Ak820LightingMode {
    /// Returns the Turkish display label for this RGB effect mode.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Off => "Kapalı",
            Self::Static => "Sabit Renk",
            Self::SingleOn => "Basılan Tuş Yanar",
            Self::SingleOff => "Basılan Tuş Söner",
            Self::Glittering => "Yıldız Parıltısı",
            Self::Falling => "Yağmur",
            Self::Colourful => "Renkli",
            Self::Breath => "Nefes Alma",
            Self::Spectrum => "Spektrum",
            Self::Outward => "Fıskiye",
            Self::Scrolling => "Kayan Işık",
            Self::Rolling => "Gökkuşağı Dalgası",
            Self::Rotating => "Dönen Işık",
            Self::Explode => "Patlama",
            Self::Launch => "Fırlatma",
            Self::Ripples => "Dalgalanma",
            Self::Flowing => "Akış",
            Self::Pulsating => "Nabız",
            Self::Tilt => "Eğim",
            Self::Shuttle => "Mekik",
        }
    }
}

/// 24-bit RGB color triplet for keyboard backlight effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ak820Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Default for Ak820Rgb {
    fn default() -> Self {
        Self {
            r: 0xFF,
            g: 0xFF,
            b: 0xFF,
        }
    }
}

impl Ak820Rgb {
    /// Creates an RGB color from byte channels.
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Converts this RGB color into a Win32 `COLORREF` (`0x00BBGGRR`).
    pub const fn to_colorref(self) -> u32 {
        ((self.b as u32) << 16) | ((self.g as u32) << 8) | (self.r as u32)
    }

    /// Creates an `Ak820Rgb` from a Win32 `COLORREF` (`0x00BBGGRR`).
    pub const fn from_colorref(colorref: u32) -> Self {
        Self {
            r: (colorref & 0xFF) as u8,
            g: ((colorref >> 8) & 0xFF) as u8,
            b: ((colorref >> 16) & 0xFF) as u8,
        }
    }
}

/// Persistent RGB lighting configuration for the AK820 Pro.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ak820LightingConfig {
    pub mode: Ak820LightingMode,
    pub color: Ak820Rgb,
    pub rainbow: bool,
    /// Brightness level from `0` (dimmest/off) to `5` (brightest).
    pub brightness: u8,
    /// Effect animation speed from `0` (slowest) to `5` (fastest).
    pub speed: u8,
    /// Animation direction (`0` = Left, `1` = Down, `2` = Up, `3` = Right).
    pub direction: u8,
}

impl Default for Ak820LightingConfig {
    fn default() -> Self {
        Self {
            mode: Ak820LightingMode::Rolling,
            color: Ak820Rgb::default(),
            rainbow: true,
            brightness: 5,
            speed: 3,
            direction: 0,
        }
    }
}

/// Idle sleep timeout options supported by the AK820 Pro firmware.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ak820SleepTimer {
    Never = 0,
    OneMin = 1,
    FiveMin = 2,
    ThirtyMin = 3,
}

/// Ordered sleep timer choices shown in the Settings UI.
pub const ALL_SLEEP_TIMERS: [Ak820SleepTimer; 4] = [
    Ak820SleepTimer::Never,
    Ak820SleepTimer::OneMin,
    Ak820SleepTimer::FiveMin,
    Ak820SleepTimer::ThirtyMin,
];

impl Ak820SleepTimer {
    /// Returns a compact Turkish duration label for UI chips.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Never => "Kapalı",
            Self::OneMin => "1 dk",
            Self::FiveMin => "5 dk",
            Self::ThirtyMin => "30 dk",
        }
    }
}

/// Hardware behavior and power settings for the AK820 Pro.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ak820Settings {
    pub sleep: Ak820SleepTimer,
    /// When true, `Fn` acts as a toggle rather than momentary hold.
    pub fn_toggle: bool,
    /// Key debounce / response level (`1..=5`, where `1` is fastest).
    pub response_level: u8,
    pub lock_win: bool,
    pub lock_alt_f4: bool,
    pub lock_alt_tab: bool,
}

impl Default for Ak820Settings {
    fn default() -> Self {
        Self {
            sleep: Ak820SleepTimer::FiveMin,
            fn_toggle: false,
            response_level: 2,
            lock_win: false,
            lock_alt_f4: false,
            lock_alt_tab: false,
        }
    }
}

/// Local calendar date and wall-clock time transmitted to the AK820 Pro RTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalDateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    /// Day of week with Sunday = 0 .. Saturday = 6 (matches Win32 `SYSTEMTIME.wDayOfWeek`).
    pub weekday_sun0: u8,
}

/// Builds a 64-byte wired T1 control packet (`[0x04, cmd, b2, 0..0, b8, b9, 0..0]`).
pub fn encode_wired_control(cmd: u8, b2: u8, b8: u8, b9: u8) -> [u8; WIRED_PACKET_SIZE] {
    let mut pkt = [0u8; WIRED_PACKET_SIZE];
    pkt[0] = 0x04;
    pkt[1] = cmd;
    pkt[2] = b2;
    pkt[8] = b8;
    pkt[9] = b9;
    pkt
}

/// Maps UI direction (`0` = Left `←`, `1` = Down `↓`, `2` = Up `↑`, `3` = Right `→`)
/// onto the AK820 Pro firmware's 2-state per-axis direction byte (`0` = Right/Down, `1` = Left/Up).
pub fn encode_lighting_direction(mode: Ak820LightingMode, ui_dir: u8) -> u8 {
    match mode {
        Ak820LightingMode::Rolling
        | Ak820LightingMode::Rotating
        | Ak820LightingMode::Flowing
        | Ak820LightingMode::Tilt => u8::from(ui_dir == 0),
        Ak820LightingMode::Scrolling => u8::from(ui_dir == 2),
        _ => 0,
    }
}

/// Encodes a 64-byte wired RGB lighting configuration payload (`CMD_LIGHTING`).
pub fn encode_wired_lighting(cfg: &Ak820LightingConfig) -> [u8; WIRED_PACKET_SIZE] {
    let mut pkt = [0u8; WIRED_PACKET_SIZE];
    // Official driver sends true `0x01` for Static without remapping to Breath.
    pkt[0] = cfg.mode as u8;
    if cfg.mode != Ak820LightingMode::Off {
        let is_static = cfg.mode == Ak820LightingMode::Static;
        pkt[1] = cfg.color.r;
        pkt[2] = cfg.color.g;
        pkt[3] = cfg.color.b;
        pkt[8] = if cfg.rainbow && !is_static { 1 } else { 0 };
        pkt[9] = cfg.brightness.min(5);
        pkt[10] = if is_static { 0 } else { cfg.speed.min(5) };
        pkt[11] = encode_lighting_direction(cfg.mode, cfg.direction);
    }
    pkt[14] = 0xAA;
    pkt[15] = 0x55;
    pkt
}

/// Encodes a 64-byte wired host clock synchronization payload (`CMD_CLOCK`).
pub fn encode_wired_clock(dt: &LocalDateTime) -> [u8; WIRED_PACKET_SIZE] {
    let mut pkt = [0u8; WIRED_PACKET_SIZE];
    pkt[1] = 0x01;
    pkt[2] = 0x5A;
    pkt[3] = (dt.year % 100) as u8;
    pkt[4] = dt.month;
    pkt[5] = dt.day;
    pkt[6] = dt.hour;
    pkt[7] = dt.minute;
    pkt[8] = dt.second;
    pkt[10] = 0x04;
    pkt[62] = 0xAA;
    pkt[63] = 0x55;
    pkt
}

/// Encodes a 64-byte wired hardware settings payload (`CMD_SETTINGS`).
pub fn encode_wired_settings(s: &Ak820Settings) -> [u8; WIRED_PACKET_SIZE] {
    let mut pkt = [0u8; WIRED_PACKET_SIZE];
    pkt[1] = 0x01;
    pkt[2] = u8::from(s.lock_win);
    pkt[3] = u8::from(s.lock_alt_f4);
    pkt[4] = u8::from(s.lock_alt_tab);
    pkt[5] = u8::from(s.fn_toggle);
    pkt[6] = s.sleep as u8;
    pkt[8] = s.response_level.clamp(1, 5);
    pkt[62] = 0xAA;
    pkt[63] = 0x55;
    pkt
}

/// Builds the 64-byte wired battery query request (`[0x20, 0x01, 0..0]`, no `0x04` prefix).
pub fn encode_wired_battery_request() -> [u8; WIRED_PACKET_SIZE] {
    let mut pkt = [0u8; WIRED_PACKET_SIZE];
    pkt[0] = CMD_BATTERY;
    pkt[1] = 0x01;
    pkt
}

/// Parses a wired battery response `[0x20, 0x01, _, pct]`, mapping `0xFF` (wired full) to `100`.
pub fn parse_wired_battery_reply(reply: &[u8]) -> Option<u8> {
    if reply.len() < 4 || reply[0] != CMD_BATTERY || reply[1] != 0x01 {
        return None;
    }
    match reply[3] {
        0xFF => Some(100),
        1..=100 => Some(reply[3]),
        _ => None,
    }
}

/// Truncates a 64-byte wired payload to the 16-byte short receiver payload (`[0..14] + AA 55`).
pub fn encode_dongle_short(wired_pkt: &[u8; WIRED_PACKET_SIZE]) -> [u8; 16] {
    let mut out = [0u8; 16];
    out[..14].copy_from_slice(&wired_pkt[..14]);
    out[14] = 0xAA;
    out[15] = 0x55;
    out
}

/// Encodes the 16-byte 2.4 GHz dongle clock sync payload with Sunday=0 weekday in byte 10.
pub fn encode_dongle_clock_payload(dt: &LocalDateTime) -> [u8; 16] {
    let mut out = encode_dongle_short(&encode_wired_clock(dt));
    out[10] = dt.weekday_sun0 % 7;
    out
}

/// Wraps a payload chunk (at most 28 bytes) into a 32-byte 2.4 GHz dongle frame with byte-sum checksum.
pub fn encode_dongle_frame(order: u8, payload: &[u8], index: u8) -> [u8; DONGLE_FRAME_SIZE] {
    let len = payload.len().min(28);
    let mut frame = [0u8; DONGLE_FRAME_SIZE];
    frame[0] = order;
    frame[1] = len as u8;
    frame[2] = index;
    frame[3..3 + len].copy_from_slice(&payload[..len]);
    let checksum: u8 = frame[..31].iter().fold(0u8, |acc, &b| acc.wrapping_add(b));
    frame[31] = checksum;
    frame
}

/// Parses a 32-byte 2.4 GHz dongle battery reply (`[0x20, 0x01, 0x00, pct, ...]`).
pub fn parse_dongle_battery_reply(payload: &[u8]) -> Option<u8> {
    if payload.len() < 4 || payload[0] != ORDER_BATTERY || payload[1] != 0x01 || payload[2] != 0x00
    {
        return None;
    }
    let pct = payload[3];
    if (1..=100).contains(&pct) {
        Some(pct)
    } else {
        None
    }
}

/// Returns true if the dongle responded with the wired/offline status signature `0F 01 01 11`.
pub fn is_dongle_offline_reply(payload: &[u8]) -> bool {
    payload.len() >= 4 && payload[..4] == DONGLE_OFFLINE_REPLY
}

/// Computes the 16-bit wrapping byte sum echoed by the wired firmware in `COMMIT` replies.
pub fn wired_data_checksum(data: &[u8]) -> u16 {
    data.iter().fold(0u16, |acc, &b| acc.wrapping_add(b as u16))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wired_control_packet_layout_matches_spec() {
        let pkt = encode_wired_control(CMD_SETTINGS, 1, 1, 0);
        assert_eq!(pkt[0], 0x04);
        assert_eq!(pkt[1], 0x17);
        assert_eq!(pkt[2], 1);
        assert_eq!(pkt[8], 1);
        assert_eq!(pkt[9], 0);
        assert!(pkt[10..].iter().all(|&b| b == 0));
    }

    #[test]
    fn wired_lighting_static_uses_true_mode_and_forces_zero_speed_and_rainbow() {
        let cfg = Ak820LightingConfig {
            mode: Ak820LightingMode::Static,
            color: Ak820Rgb::new(0x12, 0x34, 0x56),
            rainbow: true,
            brightness: 4,
            speed: 2,
            direction: 0,
        };
        let pkt = encode_wired_lighting(&cfg);
        assert_eq!(pkt[0], 0x01);
        assert_eq!(&pkt[1..4], &[0x12, 0x34, 0x56]);
        assert_eq!(pkt[8], 0);
        assert_eq!(pkt[9], 4);
        assert_eq!(pkt[10], 0);
        assert_eq!(pkt[11], 0);
        assert_eq!(&pkt[14..16], &[0xAA, 0x55]);
    }

    #[test]
    fn wired_lighting_off_leaves_parameters_zero_and_direction_maps_per_axis() {
        let off_cfg = Ak820LightingConfig {
            mode: Ak820LightingMode::Off,
            color: Ak820Rgb::new(0xFF, 0x00, 0x80),
            rainbow: true,
            brightness: 5,
            speed: 4,
            direction: 2,
        };
        let off_pkt = encode_wired_lighting(&off_cfg);
        assert_eq!(off_pkt[0], 0x00);
        assert!(off_pkt[1..14].iter().all(|&b| b == 0));
        assert_eq!(&off_pkt[14..16], &[0xAA, 0x55]);

        assert_eq!(encode_lighting_direction(Ak820LightingMode::Rolling, 0), 1);
        assert_eq!(encode_lighting_direction(Ak820LightingMode::Rolling, 3), 0);
        assert_eq!(encode_lighting_direction(Ak820LightingMode::Scrolling, 2), 1);
        assert_eq!(encode_lighting_direction(Ak820LightingMode::Scrolling, 1), 0);
        assert_eq!(encode_lighting_direction(Ak820LightingMode::Breath, 0), 0);
    }

    #[test]
    fn wired_and_dongle_clock_payloads_encode_date_time_and_weekday() {
        let dt = LocalDateTime {
            year: 2026,
            month: 12,
            day: 16,
            hour: 20,
            minute: 35,
            second: 42,
            weekday_sun0: 3,
        };

        let wired = encode_wired_clock(&dt);
        assert_eq!(wired[1], 0x01);
        assert_eq!(wired[2], 0x5A);
        assert_eq!(wired[3], 26);
        assert_eq!(wired[4], 12);
        assert_eq!(wired[5], 16);
        assert_eq!(wired[6], 20);
        assert_eq!(wired[7], 35);
        assert_eq!(wired[8], 42);
        assert_eq!(wired[10], 0x04);
        assert_eq!(&wired[62..64], &[0xAA, 0x55]);

        let dongle = encode_dongle_clock_payload(&dt);
        assert_eq!(dongle[10], 3);
        assert_eq!(&dongle[14..16], &[0xAA, 0x55]);

        let frame = encode_dongle_frame(ORDER_CLOCK, &dongle, 0);
        assert_eq!(frame[0], ORDER_CLOCK);
        assert_eq!(frame[1], 16);
        assert_eq!(frame[2], 0);
        assert_eq!(&frame[3..19], &dongle);
        let expected_sum = frame[..31].iter().fold(0u8, |acc, &b| acc.wrapping_add(b));
        assert_eq!(frame[31], expected_sum);
    }

    #[test]
    fn wired_settings_clamps_debounce_and_sets_trailer() {
        let settings = Ak820Settings {
            sleep: Ak820SleepTimer::ThirtyMin,
            fn_toggle: true,
            response_level: 99,
            lock_win: true,
            lock_alt_f4: false,
            lock_alt_tab: true,
        };
        let pkt = encode_wired_settings(&settings);
        assert_eq!(pkt[1], 0x01);
        assert_eq!(pkt[2], 1);
        assert_eq!(pkt[3], 0);
        assert_eq!(pkt[4], 1);
        assert_eq!(pkt[5], 1);
        assert_eq!(pkt[6], 3);
        assert_eq!(pkt[8], 5);
        assert_eq!(&pkt[62..64], &[0xAA, 0x55]);
        assert_eq!(wired_data_checksum(&pkt), 0x01 + 1 + 1 + 1 + 3 + 5 + 0xAA + 0x55);
    }

    #[test]
    fn battery_and_offline_parsers_validate_bounds() {
        assert_eq!(parse_wired_battery_reply(&[0x20, 0x01, 0x00, 0xFF]), Some(100));
        assert_eq!(parse_wired_battery_reply(&[0x20, 0x01, 0x00, 74]), Some(74));
        assert_eq!(parse_wired_battery_reply(&[0x20, 0x01, 0x00, 0]), None);
        assert_eq!(parse_wired_battery_reply(&[0x20, 0x01, 0x00, 101]), None);

        assert_eq!(parse_dongle_battery_reply(&[0x20, 0x01, 0x00, 88]), Some(88));
        assert_eq!(parse_dongle_battery_reply(&[0x20, 0x01, 0x00, 0]), None);
        assert!(is_dongle_offline_reply(&[0x0F, 0x01, 0x01, 0x11, 0x00]));
        assert!(!is_dongle_offline_reply(&[0x0C, 0x10, 0x00, 0x00]));
    }
}
