//! Binary Bluetooth RFCOMM protocol codec specifically targeting the
//! Anker soundcore Q21i NC (A3004 family) headphones.
//!
//! Packet framing:
//! - Outbound (Host -> Headset): `[0x08, 0xEE, 0x00, 0x00, 0x00, cmd0, cmd1, len_lo, len_hi, body..., checksum]`
//! - Inbound  (Headset -> Host): `[0x09, 0xFF, 0x00, 0x00, 0x01, cmd0, cmd1, len_lo, len_hi, body..., checksum]`
//! - `length` is the total packet byte length including header, command, length, body, and checksum.
//! - `checksum` is the wrapping 8-bit sum of all preceding bytes.

/// Outbound packet header prefix (Host -> Headset).
pub const OUTBOUND_HEADER: [u8; 5] = [0x08, 0xEE, 0x00, 0x00, 0x00];

/// Inbound packet header prefix (Headset -> Host).
pub const INBOUND_HEADER: [u8; 5] = [0x09, 0xFF, 0x00, 0x00, 0x01];

/// Minimum possible packet size: 5 header + 2 command + 2 length + 1 checksum = 10 bytes.
pub const MIN_PACKET_LEN: usize = 10;

/// Special Soundcore preset ID used for user-defined custom equalizer curves.
pub const CUSTOM_EQ_PRESET_ID: u16 = 0xFEFE;

/// Command IDs verified against live soundcore Q21i NC (firmware 00.28).
pub const CMD_STATE: [u8; 2] = [0x01, 0x01];
pub const CMD_BATTERY_LEVEL: [u8; 2] = [0x01, 0x03];
pub const CMD_BATTERY_CHARGING: [u8; 2] = [0x01, 0x04];
pub const CMD_SET_EQ_WITH_DRC: [u8; 2] = [0x02, 0x83];
pub const CMD_SOUND_MODES_UPDATE: [u8; 2] = [0x06, 0x01];
pub const CMD_SET_SOUND_MODES: [u8; 2] = [0x06, 0x81];
pub const CMD_DUAL_CONNECTIONS_LIST: [u8; 2] = [0x0B, 0x01];
pub const CMD_DUAL_CONNECTIONS_DISCONNECT: [u8; 2] = [0x0B, 0x81];
pub const CMD_DUAL_CONNECTIONS_CONNECT: [u8; 2] = [0x0B, 0x82];
pub const CMD_DUAL_CONNECTIONS_SET_ENABLED: [u8; 2] = [0x0B, 0x84];

/// Visible equalizer frequency band labels (Hz) matching the Soundcore 8-band EQ.
pub const EQ_BAND_LABELS: [&str; 8] = ["100", "200", "400", "800", "1.6k", "3.2k", "6.4k", "12.8k"];

/// Ambient sound modes supported by the soundcore Q21i NC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum AmbientSoundMode {
    /// Active Noise Cancellation enabled.
    NoiseCanceling = 0,
    /// Transparency (ambient passthrough) enabled.
    Transparency = 1,
    /// Standard passive mode (ANC and Transparency both off).
    #[default]
    Normal = 2,
}

impl AmbientSoundMode {
    /// Decodes a raw protocol byte into an `AmbientSoundMode`.
    pub fn from_byte(byte: u8) -> Self {
        match byte {
            0 => Self::NoiseCanceling,
            1 => Self::Transparency,
            _ => Self::Normal,
        }
    }

    /// Returns the Turkish display label used in the UI and notifications.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::NoiseCanceling => "ANC",
            Self::Transparency => "Şeffaflık",
            Self::Normal => "Normal",
        }
    }
}

/// Complete 4-byte SoundModes wire structure sent and received by Q21i NC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SoundModes {
    /// Primary mode: ANC, Transparency, or Normal.
    pub ambient_mode: AmbientSoundMode,
    /// Sub-mode byte preserved across updates (Q21i NC uses 0).
    pub noise_canceling_submode: u8,
    /// Transparency sub-mode byte preserved across updates.
    pub transparency_submode: u8,
    /// Custom noise canceling level byte preserved across updates (Q21i NC uses 0xFF).
    pub custom_noise_canceling: u8,
}

impl Default for SoundModes {
    fn default() -> Self {
        Self {
            ambient_mode: AmbientSoundMode::Normal,
            noise_canceling_submode: 0,
            transparency_submode: 0,
            custom_noise_canceling: 0xFF,
        }
    }
}

/// Built-in Soundcore equalizer preset definition.
#[derive(Debug, Clone, Copy)]
pub struct EqPreset {
    /// Official 16-bit Soundcore preset ID.
    pub id: u16,
    /// User-facing preset name.
    pub name: &'static str,
    /// Eight visible band gains in tenths of a dB (`-60..=60`).
    pub bands_tenths_db: [i16; 8],
}

/// All 22 official Soundcore equalizer presets (A3004 / Q21i NC).
pub const OFFICIAL_EQ_PRESETS: [EqPreset; 22] = [
    EqPreset { id: 0x0000, name: "Soundcore Signature", bands_tenths_db: [0, 0, 0, 0, 0, 0, 0, 0] },
    EqPreset { id: 0x0001, name: "Acoustic", bands_tenths_db: [40, 10, 20, 20, 40, 40, 40, 20] },
    EqPreset { id: 0x0002, name: "Bass Booster", bands_tenths_db: [40, 30, 10, 0, 0, 0, 0, 0] },
    EqPreset { id: 0x0003, name: "Bass Reducer", bands_tenths_db: [-40, -30, -10, 0, 0, 0, 0, 0] },
    EqPreset { id: 0x0004, name: "Classical", bands_tenths_db: [30, 30, -20, -20, 0, 20, 30, 40] },
    EqPreset { id: 0x0005, name: "Podcast", bands_tenths_db: [-30, 20, 40, 40, 30, 20, 0, -20] },
    EqPreset { id: 0x0006, name: "Dance", bands_tenths_db: [20, -30, -10, 10, 20, 20, 10, -30] },
    EqPreset { id: 0x0007, name: "Deep", bands_tenths_db: [20, 10, 30, 30, 20, -20, -40, -50] },
    EqPreset { id: 0x0008, name: "Electronic", bands_tenths_db: [30, 20, -20, 20, 10, 20, 30, 30] },
    EqPreset { id: 0x0009, name: "Flat", bands_tenths_db: [-20, -20, -10, 0, 0, 0, -20, -20] },
    EqPreset { id: 0x000A, name: "Hip-Hop", bands_tenths_db: [20, 30, -10, -10, 20, -10, 20, 30] },
    EqPreset { id: 0x000B, name: "Jazz", bands_tenths_db: [20, 20, -20, -20, 0, 20, 30, 40] },
    EqPreset { id: 0x000C, name: "Latin", bands_tenths_db: [0, 0, -20, -20, -20, 0, 30, 50] },
    EqPreset { id: 0x000D, name: "Lounge", bands_tenths_db: [-10, 20, 40, 30, 0, -20, 20, 10] },
    EqPreset { id: 0x000E, name: "Piano", bands_tenths_db: [0, 30, 30, 20, 40, 50, 30, 40] },
    EqPreset { id: 0x000F, name: "Pop", bands_tenths_db: [-10, 10, 30, 30, 10, -10, -20, -30] },
    EqPreset { id: 0x0010, name: "R&B", bands_tenths_db: [60, 20, -20, -20, 20, 30, 30, 40] },
    EqPreset { id: 0x0011, name: "Rock", bands_tenths_db: [30, 20, -10, -10, 10, 30, 30, 30] },
    EqPreset { id: 0x0012, name: "Small Speakers", bands_tenths_db: [40, 30, 10, 0, -20, -30, -40, -40] },
    EqPreset { id: 0x0013, name: "Spoken Word", bands_tenths_db: [-30, -20, 10, 20, 20, 10, 0, -30] },
    EqPreset { id: 0x0014, name: "Treble Booster", bands_tenths_db: [-20, -20, -20, -10, 10, 20, 20, 40] },
    EqPreset { id: 0x0015, name: "Treble Reducer", bands_tenths_db: [0, 0, 0, -20, -30, -40, -40, -60] },
];

/// Looks up an official preset by its 16-bit Soundcore preset ID.
pub fn find_official_preset(preset_id: u16) -> Option<&'static EqPreset> {
    OFFICIAL_EQ_PRESETS.iter().find(|p| p.id == preset_id)
}

/// A paired host device reported by the Q21i NC Dual Connections (`0B 01`) list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DualConnectionDevice {
    /// Whether this host device is currently connected to the headphones.
    pub is_connected: bool,
    /// Raw 6-byte MAC address in wire order (passed back verbatim in connect/disconnect commands).
    pub mac_bytes: [u8; 6],
    /// UTF-8 friendly name reported by the headset.
    pub name: String,
}

/// Complete live runtime state of the connected soundcore Q21i NC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceState {
    /// Headset Bluetooth friendly name.
    pub device_name: String,
    /// Discovered Bluetooth MAC address packed into the low 48 bits.
    pub mac_address: u64,
    /// Coarse RFCOMM battery level (`0..=5`, where each step is 20%).
    pub rfcomm_battery_level: u8,
    /// Fine-grained Windows PnP HFP battery percentage (`0..=100`), if available.
    pub exact_battery_percent: Option<u8>,
    /// True when the headset is plugged in and charging.
    pub is_charging: bool,
    /// Firmware version string (e.g., `"00.28"`).
    pub firmware_version: String,
    /// Serial number reported by the headset (e.g., `"3004001122334455"`).
    pub serial_number: String,
    /// Active EQ preset ID (`0x0000..=0x0015`, or `0xFEFE` for Custom).
    pub eq_preset_id: u16,
    /// Active 8-band EQ gains in tenths of a dB (`-60..=60`).
    pub eq_bands_tenths_db: [i16; 8],
    /// Active ambient sound mode and preserved sub-mode bytes.
    pub sound_modes: SoundModes,
    /// Whether Dual Connections (Multipoint) is enabled (inferred or toggled).
    pub dual_connections_enabled: bool,
    /// Paired multipoint host devices reported by the headset.
    pub dual_connection_devices: Vec<DualConnectionDevice>,
}

impl Default for DeviceState {
    fn default() -> Self {
        Self {
            device_name: "soundcore Q21i NC".to_string(),
            mac_address: 0,
            rfcomm_battery_level: 0,
            exact_battery_percent: None,
            is_charging: false,
            firmware_version: String::new(),
            serial_number: String::new(),
            eq_preset_id: 0,
            eq_bands_tenths_db: [0; 8],
            sound_modes: SoundModes::default(),
            dual_connections_enabled: true,
            dual_connection_devices: Vec::new(),
        }
    }
}

impl DeviceState {
    /// Returns the most accurate available battery percentage (`0..=100`).
    pub fn battery_percent(&self) -> u8 {
        if let Some(exact) = self.exact_battery_percent {
            exact.min(100)
        } else {
            (self.rfcomm_battery_level.min(5)) * 20
        }
    }

    /// Formats the headset's Bluetooth MAC address as `AA:BB:CC:DD:EE:FF`.
    pub fn formatted_mac(&self) -> String {
        if self.mac_address == 0 {
            return "-".to_string();
        }
        format!(
            "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
            (self.mac_address >> 40) & 0xFF,
            (self.mac_address >> 32) & 0xFF,
            (self.mac_address >> 24) & 0xFF,
            (self.mac_address >> 16) & 0xFF,
            (self.mac_address >> 8) & 0xFF,
            self.mac_address & 0xFF
        )
    }
}

/// Decoded inbound packet sent from the Q21i NC to the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboundPacket {
    /// Full state dump (`01 01`).
    StateUpdate {
        battery_level: u8,
        is_charging: bool,
        firmware_version: String,
        serial_number: String,
        eq_preset_id: u16,
        eq_bands_tenths_db: [i16; 8],
        sound_modes: SoundModes,
    },
    /// Ambient sound mode updated (`06 01`), typically pushed when the earcup NC button is pressed.
    SoundModesUpdate(SoundModes),
    /// Battery level changed (`01 03`).
    BatteryLevel(u8),
    /// Charging status changed (`01 04`).
    BatteryCharging(bool),
    /// Dual connections paired device list (`0B 01`).
    DualConnectionsList {
        total_packets: u8,
        current_packet_index: u8,
        devices: Vec<DualConnectionDevice>,
    },
    /// Any valid ACK or unhandled command packet.
    Other { command: [u8; 2], body: Vec<u8> },
}

/// Computes the Soundcore wrapping 8-bit checksum over the given byte slice.
pub fn calculate_checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |acc, &b| acc.wrapping_add(b))
}

/// Wraps a command ID and body into a framed Soundcore outbound packet with checksum.
pub fn build_outbound_packet(command: [u8; 2], body: &[u8]) -> Vec<u8> {
    let total_len = MIN_PACKET_LEN + body.len();
    let mut packet = Vec::with_capacity(total_len);
    packet.extend_from_slice(&OUTBOUND_HEADER);
    packet.extend_from_slice(&command);
    packet.extend_from_slice(&(total_len as u16).to_le_bytes());
    packet.extend_from_slice(body);
    let checksum = calculate_checksum(&packet);
    packet.push(checksum);
    packet
}

/// Builds a `Request State` (`01 01`) outbound packet.
pub fn build_request_state_packet() -> Vec<u8> {
    build_outbound_packet(CMD_STATE, &[])
}

/// Builds a `Set Sound Modes` (`06 81`) outbound packet.
pub fn build_set_sound_modes_packet(modes: SoundModes) -> Vec<u8> {
    let body = [
        modes.ambient_mode as u8,
        modes.noise_canceling_submode,
        modes.transparency_submode,
        modes.custom_noise_canceling,
    ];
    build_outbound_packet(CMD_SET_SOUND_MODES, &body)
}

/// Builds a `Set Equalizer with DRC` (`02 83`) outbound packet for A3004 / Q21i NC.
///
/// The A3004 expects a 10-band raw adjustment block (8 visible bands + `[0.0 dB, -12.0 dB]`)
/// followed immediately by the 10-band DRC-transformed adjustment block.
pub fn build_set_equalizer_with_drc_packet(preset_id: u16, bands_tenths_db: [i16; 8]) -> Vec<u8> {
    let mut raw_10 = [0i16; 10];
    raw_10[..8].copy_from_slice(&bands_tenths_db);
    raw_10[8] = 0;
    raw_10[9] = -120;

    let drc_10 = apply_drc_10(&raw_10);

    let mut body = Vec::with_capacity(2 + 10 + 10);
    body.extend_from_slice(&preset_id.to_le_bytes());
    for &val in &raw_10 {
        body.push(tenths_db_to_wire_byte(val));
    }
    for &val in &drc_10 {
        body.push(tenths_db_to_wire_byte(val));
    }
    build_outbound_packet(CMD_SET_EQ_WITH_DRC, &body)
}

/// Builds a `Request Dual Connections Devices` (`0B 01`) outbound packet.
pub fn build_request_dual_connections_packet() -> Vec<u8> {
    build_outbound_packet(CMD_DUAL_CONNECTIONS_LIST, &[])
}

/// Builds a `Set Dual Connections Enabled` (`0B 84`) outbound packet.
pub fn build_set_dual_connections_enabled_packet(enabled: bool) -> Vec<u8> {
    build_outbound_packet(CMD_DUAL_CONNECTIONS_SET_ENABLED, &[u8::from(enabled)])
}

/// Builds a `Connect Dual Connection Device` (`0B 82`) outbound packet.
pub fn build_dual_connection_connect_packet(mac_bytes: [u8; 6]) -> Vec<u8> {
    build_outbound_packet(CMD_DUAL_CONNECTIONS_CONNECT, &mac_bytes)
}

/// Builds a `Disconnect Dual Connection Device` (`0B 81`) outbound packet.
pub fn build_dual_connection_disconnect_packet(mac_bytes: [u8; 6]) -> Vec<u8> {
    build_outbound_packet(CMD_DUAL_CONNECTIONS_DISCONNECT, &mac_bytes)
}

/// Converts a gain value in tenths of a dB (`-120..=134`) into a Soundcore EQ wire byte (`0..=254`).
#[inline]
pub fn tenths_db_to_wire_byte(tenths_db: i16) -> u8 {
    let clamped = tenths_db.clamp(-120, 134);
    (clamped + 120) as u8
}

/// Converts a Soundcore EQ wire byte (`0..=254`) back to tenths of a dB (`-120..=134`).
#[inline]
pub fn wire_byte_to_tenths_db(byte: u8) -> i16 {
    (byte as i16) - 120
}

/// Computes Soundcore's 8-band DRC compensation matrix matching OpenSCQ30's `apply_drc`.
///
/// Bands 9 and 10 are fixed to `[0, -120]` (`0.0 dB`, `-12.0 dB`) as required by A3004 firmware.
pub fn apply_drc_10(raw_tenths_db: &[i16; 10]) -> [i16; 10] {
    const SMALLER_COEFF: f64 = 0.85;
    const LARGER_COEFF: f64 = 0.95;

    let adj: [f64; 8] = std::array::from_fn(|i| raw_tenths_db[i] as f64 / 10.0);
    let lows_sub = adj[2] * 0.81 * SMALLER_COEFF;
    let highs_sub = adj[5] * 0.81 * SMALLER_COEFF;

    const MATRIX: [[f64; 8]; 8] = [
        [1.26, -0.71 * SMALLER_COEFF, 0.177, -0.0494, 0.0345, -0.0197, 0.0075, -0.00217],
        [-0.71 * SMALLER_COEFF, 1.73 * LARGER_COEFF, 0.0, 0.204, -0.068, 0.045, -0.0235, 0.0075],
        [0.177, -0.81 * SMALLER_COEFF, 1.73 * LARGER_COEFF, -0.81 * SMALLER_COEFF, 0.208, -0.07, 0.045, -0.0197],
        [-0.0494, 0.204, 0.0, 1.73 * LARGER_COEFF, -0.82 * SMALLER_COEFF, 0.208, -0.068, 0.0345],
        [0.0345, -0.068, 0.208, -0.82 * SMALLER_COEFF, 1.73 * LARGER_COEFF, 0.0, 0.204, -0.0494],
        [-0.0197, 0.045, -0.07, 0.208, -0.81 * SMALLER_COEFF, 1.73 * LARGER_COEFF, -0.81 * SMALLER_COEFF, 0.177],
        [0.0075, -0.0235, 0.045, -0.068, 0.204, 0.0, 1.83 * LARGER_COEFF, -0.71 * SMALLER_COEFF],
        [-0.00217, 0.0075, -0.0197, 0.0345, -0.0494, 0.177, -0.71 * SMALLER_COEFF, 1.5],
    ];

    let mut out = [0i16; 10];
    for row in 0..8 {
        let mut sum = 0.0f64;
        for col in 0..8 {
            if (row == 1 || row == 3) && col == 2 {
                sum -= lows_sub;
            } else if (row == 4 || row == 6) && col == 5 {
                sum -= highs_sub;
            } else {
                sum += adj[col] * MATRIX[row][col];
            }
        }
        // Divide by 10.0 to get dB, then convert back to tenths of a dB (which cancels *10 / 10 -> round(sum)).
        out[row] = (sum.round() as i16).clamp(-120, 134);
    }
    out[8] = 0;
    out[9] = -120;
    out
}

/// Incremental stream parser that extracts validated inbound Soundcore packets from a byte buffer.
pub struct PacketStreamParser {
    buffer: Vec<u8>,
}

impl PacketStreamParser {
    /// Creates an empty packet stream parser.
    pub fn new() -> Self {
        Self {
            buffer: Vec::with_capacity(512),
        }
    }

    /// Appends raw bytes read from the RFCOMM socket and drains all complete decoded packets.
    pub fn push_and_parse(&mut self, incoming: &[u8]) -> Vec<InboundPacket> {
        self.buffer.extend_from_slice(incoming);
        let mut packets = Vec::new();

        loop {
            // Locate the inbound 5-byte header prefix; drop any leading garbage bytes.
            let Some(start) = self
                .buffer
                .windows(INBOUND_HEADER.len())
                .position(|w| w == INBOUND_HEADER)
            else {
                // Retain up to 4 trailing bytes in case the header straddles reads.
                if self.buffer.len() > 4 {
                    let drain_end = self.buffer.len() - 4;
                    self.buffer.drain(..drain_end);
                }
                break;
            };

            if start > 0 {
                self.buffer.drain(..start);
            }

            if self.buffer.len() < MIN_PACKET_LEN {
                break;
            }

            let declared_len = u16::from_le_bytes([self.buffer[7], self.buffer[8]]) as usize;
            if declared_len < MIN_PACKET_LEN || declared_len > 2048 {
                // Corrupt length field; skip past the first byte and resync.
                self.buffer.drain(..1);
                continue;
            }

            if self.buffer.len() < declared_len {
                // Wait for remaining bytes from the RFCOMM stream.
                break;
            }

            let raw_packet: Vec<u8> = self.buffer.drain(..declared_len).collect();
            let expected_checksum = calculate_checksum(&raw_packet[..declared_len - 1]);
            if raw_packet[declared_len - 1] != expected_checksum {
                // Checksum mismatch; ignore corrupted frame.
                continue;
            }

            let command = [raw_packet[5], raw_packet[6]];
            let body = &raw_packet[9..declared_len - 1];
            packets.push(decode_inbound_packet(command, body));
        }

        packets
    }
}

/// Decodes a validated inbound Soundcore command and body into a typed `InboundPacket`.
fn decode_inbound_packet(command: [u8; 2], body: &[u8]) -> InboundPacket {
    match command {
        CMD_STATE if body.len() >= 39 => {
            let battery_level = body[0];
            let is_charging = body[1] == 1;
            let firmware_version = String::from_utf8_lossy(&body[2..7])
                .trim_matches('\0')
                .to_string();
            let serial_number = String::from_utf8_lossy(&body[7..23])
                .trim_matches('\0')
                .to_string();
            let eq_preset_id = u16::from_le_bytes([body[23], body[24]]);
            let eq_bands_tenths_db: [i16; 8] = std::array::from_fn(|i| {
                let raw = body[25 + i];
                if raw == 0xFF {
                    0
                } else {
                    wire_byte_to_tenths_db(raw).clamp(-60, 60)
                }
            });
            let sound_modes = SoundModes {
                ambient_mode: AmbientSoundMode::from_byte(body[35]),
                noise_canceling_submode: body[36],
                transparency_submode: body[37],
                custom_noise_canceling: body[38],
            };
            InboundPacket::StateUpdate {
                battery_level,
                is_charging,
                firmware_version,
                serial_number,
                eq_preset_id,
                eq_bands_tenths_db,
                sound_modes,
            }
        }
        CMD_SOUND_MODES_UPDATE if body.len() >= 4 => InboundPacket::SoundModesUpdate(SoundModes {
            ambient_mode: AmbientSoundMode::from_byte(body[0]),
            noise_canceling_submode: body[1],
            transparency_submode: body[2],
            custom_noise_canceling: body[3],
        }),
        CMD_BATTERY_LEVEL if !body.is_empty() => InboundPacket::BatteryLevel(body[0]),
        CMD_BATTERY_CHARGING if !body.is_empty() => InboundPacket::BatteryCharging(body[0] == 1),
        CMD_DUAL_CONNECTIONS_LIST if body.len() >= 2 => {
            let total_packets = body[0];
            let current_packet_index = body[1];
            let devices = parse_dual_connection_devices(&body[2..]);
            InboundPacket::DualConnectionsList {
                total_packets,
                current_packet_index,
                devices,
            }
        }
        _ => InboundPacket::Other {
            command,
            body: body.to_vec(),
        },
    }
}

/// Parses zero or more variable-length `DualConnectionDevice` records from a `0B 01` body.
fn parse_dual_connection_devices(mut slice: &[u8]) -> Vec<DualConnectionDevice> {
    let mut devices = Vec::new();
    while slice.len() >= 8 {
        let record_len = slice[0] as usize;
        let is_connected = slice[1] != 0;
        let mut mac_bytes = [0u8; 6];
        mac_bytes.copy_from_slice(&slice[2..8]);
        slice = &slice[8..];

        let declared_name_len = record_len.saturating_sub(8);
        let actual_name_len = declared_name_len.min(slice.len());
        let name_bytes = &slice[..actual_name_len];
        slice = &slice[actual_name_len..];

        let trimmed = match name_bytes.iter().position(|&b| b == 0) {
            Some(zero_pos) => &name_bytes[..zero_pos],
            None => name_bytes,
        };
        let name = String::from_utf8_lossy(trimmed).trim().to_string();
        if !name.is_empty() {
            devices.push(DualConnectionDevice {
                is_connected,
                mac_bytes,
                name,
            });
        }
    }
    devices
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies parsing of a 71-byte A3004 / Q21i NC state packet (firmware 00.28).
    #[test]
    fn parses_real_q21i_nc_state_packet() {
        let mut body = Vec::new();
        body.push(5); // Battery level 5/5 (100%)
        body.push(0); // Not charging
        body.extend_from_slice(b"00.28"); // Firmware version
        body.extend_from_slice(b"3004001122334455"); // Anonymized serial number
        body.extend_from_slice(&0x0000u16.to_le_bytes()); // Soundcore Signature preset
        body.extend_from_slice(&[120, 120, 120, 120, 120, 120, 120, 120, 120, 0]); // 10-band EQ
        body.extend_from_slice(&[2, 0, 0, 0xFF]); // SoundModes: Normal
        body.extend_from_slice(&[0x8A, 0x00, 0x01, 0x31]); // Device tail bytes
        body.extend_from_slice(&[0xFF; 18]);

        let raw = build_inbound_test_packet(CMD_STATE, &body);
        assert_eq!(raw.len(), 71);
        let mut parser = PacketStreamParser::new();
        let packets = parser.push_and_parse(&raw);
        assert_eq!(packets.len(), 1);
        match &packets[0] {
            InboundPacket::StateUpdate {
                battery_level,
                is_charging,
                firmware_version,
                serial_number,
                eq_preset_id,
                eq_bands_tenths_db,
                sound_modes,
            } => {
                assert_eq!(*battery_level, 5);
                assert!(!*is_charging);
                assert_eq!(firmware_version, "00.28");
                assert_eq!(serial_number, "3004001122334455");
                assert_eq!(*eq_preset_id, 0x0000);
                assert_eq!(*eq_bands_tenths_db, [0; 8]);
                assert_eq!(sound_modes.ambient_mode, AmbientSoundMode::Normal);
            }
            other => panic!("Unexpected packet: {other:?}"),
        }
    }

    /// Verifies parsing of a Dual Connections (`0B 01`) paired device list packet.
    #[test]
    fn parses_real_q21i_nc_dual_connections_packet() {
        let mut body = vec![1, 1]; // total_packets = 1, current_packet_index = 1
        let sample_devices: &[(bool, [u8; 6], &[u8])] = &[
            (true, [0x01, 0x02, 0x03, 0x04, 0x05, 0x06], b"Desktop PC"),
            (false, [0x11, 0x12, 0x13, 0x14, 0x15, 0x16], b"My Phone"),
            (false, [0x21, 0x22, 0x23, 0x24, 0x25, 0x26], b"Tablet"),
        ];
        for &(connected, mac, name) in sample_devices {
            body.push((8 + name.len()) as u8);
            body.push(u8::from(connected));
            body.extend_from_slice(&mac);
            body.extend_from_slice(name);
        }

        let raw = build_inbound_test_packet(CMD_DUAL_CONNECTIONS_LIST, &body);
        let mut parser = PacketStreamParser::new();
        let packets = parser.push_and_parse(&raw);
        assert_eq!(packets.len(), 1);
        match &packets[0] {
            InboundPacket::DualConnectionsList { devices, .. } => {
                assert_eq!(devices.len(), 3);
                assert_eq!(devices[0].name, "Desktop PC");
                assert!(devices[0].is_connected);
                assert_eq!(devices[1].name, "My Phone");
                assert!(!devices[1].is_connected);
                assert_eq!(devices[2].name, "Tablet");
            }
            other => panic!("Unexpected packet: {other:?}"),
        }
    }

    /// Verifies DRC calculation matches OpenSCQ30 reference vector.
    #[test]
    fn drc_matches_reference_vector() {
        let input = [-60, 60, 23, 120, 22, -120, -4, 16, 0, -120];
        let actual = apply_drc_10(&input);
        assert_eq!(actual, [-11, 14, -8, 16, 3, -18, 6, 1, 0, -120]);
    }

    /// Verifies `build_request_state_packet` checksum and bytes.
    #[test]
    fn builds_valid_request_state_packet() {
        assert_eq!(
            build_request_state_packet(),
            vec![0x08, 0xEE, 0x00, 0x00, 0x00, 0x01, 0x01, 0x0A, 0x00, 0x02]
        );
    }

    /// Helper that frames an inbound Soundcore packet with length and checksum for unit tests.
    fn build_inbound_test_packet(command: [u8; 2], body: &[u8]) -> Vec<u8> {
        let total_len = MIN_PACKET_LEN + body.len();
        let mut packet = Vec::with_capacity(total_len);
        packet.extend_from_slice(&INBOUND_HEADER);
        packet.extend_from_slice(&command);
        packet.extend_from_slice(&(total_len as u16).to_le_bytes());
        packet.extend_from_slice(body);
        packet.push(calculate_checksum(&packet));
        packet
    }
}
