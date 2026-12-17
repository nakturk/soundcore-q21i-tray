# soundcore Q21i NC & Ajazz AK820 Pro Tray (Windows)

An ultra-lightweight, native Windows system tray utility for **Anker soundcore Q21i NC** (`A3004`) headphones and **Ajazz AK820 Pro** (`0x0C45:0x8009`/`0x800A` USB-C and `0x0C45:0xFDFD` 2.4 GHz dongle) keyboards.

Written in pure **Rust + Win32 API** (Winsock2 Bluetooth RFCOMM, SetupAPI/HID, GDI+, DWM) with zero Electron, WebView2, or heavy GUI framework overhead.

| Metric | Measured Value |
| --- | --- |
| Standalone executable size (`release`) | **~356 KB** (`364,032` bytes) |
| Idle memory (Private Bytes) | **~2.5 MB** |
| Flyout open memory (Private Bytes) | **~5.8 MB** |
| Idle CPU usage | **0.00%** (event-driven `WSAEventSelect` + on-demand HID worker + `GetMessageW`) |

---

## Features

- **Dynamic System Tray Icon**
  - Smart-priority DPI-aware live battery percentage readout directly on the tray icon:
    - Displays **Q21i NC** battery + mode bar when connected (**Blue** = ANC, **Green** = Transparency, **Gray** = Normal, **Amber pause** = RFCOMM paused).
    - Falls back to **AK820 Pro** battery (from USB-C, 2.4 GHz if reported, or Bluetooth LE `DEVPKEY_Bluetooth_Battery`) + **Violet** keyboard bar (or a subtle violet status dot when battery telemetry isn't exposed over 2.4 GHz) when Q21i NC is disconnected.
    - **Red battery text** — Low battery (`≤ 20%`) / **Green battery text** — Charging.
  - Unified hover tooltip displaying both devices and the latest AK820 Pro clock sync timestamp.
- **Native Windows 11 Dual-Device Flyout** *(Left-click tray icon)*
  - Top **Device Switcher** (`Q21i NC` | `AK820 Pro`) with live connection status dots.
  - Automatically matches Windows **Dark / Light mode**, system accent color, Per-Monitor DPI scaling, and Windows 11 DWM rounded corners.
  - **Q21i NC — Kontrol / EQ / Ayarlar**: Exact battery readout, ANC/Transparency/Normal cards, all 22 official Soundcore EQ presets + interactive 8-band EQ with custom saved profiles, Multipoint manager, and RFCOMM pause/resume.
  - **AK820 Pro — Aydınlatma & Saat**:
    - **Windows Clock & Date Sync**: Automatic silent synchronization on startup, USB/dongle reconnect, Windows sleep/resume (`WM_POWERBROADCAST`), Windows time/timezone changes (`WM_TIMECHANGE`), and hourly background timer — plus manual 1-click **"Şimdi Eşitle"**.
    - **RGB Control**: All 20 built-in lighting effects, 10 quick color swatches, Rainbow mode toggle, native Windows color picker (`Özel Renk...`), brightness (`0–5`), speed (`0–5`), and direction (`← ↓ ↑ →`).
  - **AK820 Pro — Ayarlar**: Sleep timer (`Kapalı`, `1 dk`, `5 dk`, `30 dk`), debounce response level (`1–5`), hardware key locks (`Win`, `Alt+F4`, `Alt+Tab`), `Fn` toggle mode, auto clock sync toggle, and low-battery alerts (when reported via USB-C, 2.4 GHz, or Bluetooth LE).
  - **AK820 Pro — Bluetooth LE Read-Only Mode**: Automatically detects when the keyboard is actively switched to Bluetooth (`PID 0xFEFE`) even if the 2.4 GHz dongle remains plugged in, displaying **"Bluetooth • Salt okunur"** with live BLE battery percentage while locking write-only RGB/clock controls.
- **Classic Right-Click Context Menu** *(Right-click tray icon)*
  - **soundcore Q21i NC**: Quick ANC / Transparency / Normal switching, full EQ preset & saved custom profile submenu, temporary RFCOMM disconnect/resume, and refresh.
  - **Ajazz AK820 Pro**: Quick **"Saati Windows ile Eşitle"**, **"Klavye Durumunu Yenile"**, and **"Klavye Aydınlatması"** submenu (quick modes + brightness `0–5`).
  - General: Autostart toggle and exit.
- **Real-Time Sync & Native Windows Notifications**
  - Instant push updates when switching ANC mode with the physical earcup button (with optional Windows toast notification).
  - Automatic silent Windows clock synchronization to the AK820 Pro on startup, USB/dongle reconnect (`WM_DEVICECHANGE`), sleep/resume (`WM_POWERBROADCAST`), Windows time/timezone changes (`WM_TIMECHANGE`), and hourly background timer.
  - One-shot low-battery warning notifications at **20%** and **10%** (for Q21i NC, and for AK820 Pro when hardware reports battery percentage).
  - Automatic Bluetooth reconnection on reconnect/sleep/resume, Explorer restart recovery (`TaskbarCreated`), and single-instance guard.

---

## Requirements

- **OS**: Windows 10 or Windows 11 (x64)
- **Supported Devices** *(can be used independently or together)*:
  - **Anker soundcore Q21i NC** (`A3004`) paired with Windows over Bluetooth
  - **Ajazz AK820 Pro** connected via **USB-C** (`0x0C45:0x8009` / `0x800A`), **2.4 GHz wireless dongle** (`0x0C45:0xFDFD`), or **Bluetooth LE** (`PID 0xFEFE` for live battery readout; RGB lighting, hardware settings, and clock sync require USB-C or 2.4 GHz mode).
- **Build toolchain** *(only if building from source)*: Rust (edition 2024 / `rustc 1.85+`) with MSVC target (`x86_64-pc-windows-msvc`)

---

## Download

Download the latest standalone Windows executable (~356 KB, no installer or runtime required) from the **[Releases page](https://github.com/nakturk/soundcore-q21i-tray/releases/latest)**.

---

## Building from Source

```powershell
git clone https://github.com/nakturk/soundcore-q21i-tray.git
cd soundcore-q21i-tray
cargo build --release
```

The standalone binary is produced at:

```text
target\release\soundcore-q21i-tray.exe
```

You can move `soundcore-q21i-tray.exe` to any folder (e.g. `C:\Tools\soundcore-q21i-tray.exe`) and run it directly — no installer or runtime DLLs are required.

### Running Tests

```powershell
cargo test
```

To run the optional live hardware clock-sync or connection-detection smoke tests against a connected Ajazz AK820 Pro:

```powershell
cargo test test_live_ak820_clock_sync -- --ignored --nocapture
cargo test test_live_ak820_detect_status -- --ignored --nocapture
```

---

## Usage

1. Connect your **soundcore Q21i NC** over Bluetooth and/or your **Ajazz AK820 Pro** via USB-C or its 2.4 GHz dongle.
2. Launch `soundcore-q21i-tray.exe`. The app starts silently in the system tray (check the hidden tray overflow chevron `^` and drag it onto the taskbar to keep battery/status always visible).
3. **Left-click** the tray icon to toggle the Windows 11 flyout and use the top **Q21i NC | AK820 Pro** switcher:
   - **Q21i NC → Kontrol**: Switch between **ANC**, **Şeffaflık**, and **Normal**, or pick a quick EQ preset.
   - **Q21i NC → EQ**: Choose any of the 22 official Soundcore presets, drag or scroll over the 8 frequency sliders (`100 Hz` – `12.8 kHz`), and click **Profil Kaydet** to store custom profiles locally.
   - **Q21i NC → Ayarlar**: Manage **Çift Cihaz (Multipoint)** connections, toggle **Windows ile otomatik başlat**, or configure notifications.
   - **AK820 Pro → Aydınlatma**: Trigger **"Şimdi Eşitle"** to sync Windows time immediately, pick from 20 RGB lighting effects, choose quick swatches or **"Özel Renk..."**, toggle **Gökkuşağı Modu**, and adjust brightness/speed/direction.
   - **AK820 Pro → Ayarlar & Saat**: Set idle sleep timer (`Kapalı`, `1 dk`, `5 dk`, `30 dk`), debounce response level (`1–5`), hardware key locks (`Win`, `Alt+F4`, `Alt+Tab`), `Fn` toggle mode, auto Windows clock sync, and low-battery notifications.
4. **Right-click** the tray icon for quick controls for both devices or to exit.

### Using the Mobile Soundcore App Simultaneously

Soundcore headsets allow only one active RFCOMM management session at a time. If you want to open the official Soundcore app on your phone while connected to your PC:

- Click **"Telefon Uygulaması İçin Duraklat"** in the Kontrol tab (or **"Geçici Bağlantıyı Kes"** in the right-click menu).
- The tray icon turns into an amber pause symbol and releases the RFCOMM socket immediately.
- Click **"RFCOMM Bağlantısını Sürdür"** when finished to resume PC control.

---

## Configuration & Autostart

- **Config, Custom EQ Profiles & Keyboard Settings**: Persisted as human-readable JSON (including AK820 Pro lighting, hardware settings, auto clock sync preference, and custom color swatches) at:
  ```text
  %APPDATA%\SoundcoreQ21iTray\config.json
  ```
- **Start with Windows**: Controlled via `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` under the value name `SoundcoreQ21iTray`. Toggle it anytime from the **Ayarlar** tab or the right-click tray menu.

---

## Project Structure

| File | Responsibility |
| --- | --- |
| `src/main.rs` | Win32 message loop, single-instance guard, lifecycle, clock sync timers & notification coordinator |
| `src/protocol.rs` | Soundcore `A3004` / Q21i NC binary packet codec, 22 EQ presets, and DRC matrix |
| `src/bluetooth.rs` | Event-driven Winsock2 `AF_BTH` RFCOMM worker thread & `cfgmgr32` PnP battery reader |
| `src/ak820_protocol.rs` | Ajazz AK820 Pro wired (`0xFF13`) and 2.4 GHz dongle (`0xFF60`) binary HID packet codec |
| `src/ak820_hid.rs` | Native Win32 SetupAPI + `hid.dll` + overlapped HID worker thread, Windows clock sync & `cfgmgr32` BLE read-only/battery detection |
| `src/tray.rs` | Dynamic GDI+ smart-priority tray `HICON` renderer, dual-device context menu, and `NIF_INFO` toasts |
| `src/flyout.rs` | DPI-aware native Windows 11 dual-device flyout UI rendered via transient double-buffered GDI+ |
| `src/gdiplus.rs` | Minimal RAII wrapper around `gdiplus.dll` flat C API |
| `src/theme.rs` | Windows Light/Dark theme & DWM accent color detector |
| `src/input_dialog.rs` | Tiny native Win32 modal input dialog for naming custom EQ profiles |
| `src/config.rs` | Atomic JSON configuration persistence and `HKCU\...\Run` autostart helper |

## Acknowledgements

- Soundcore `A3004` protocol framing, equalizer presets, and DRC compensation coefficients are informed by [OpenSCQ30](https://github.com/Oppzippy/OpenSCQ30).
- Ajazz AK820 Pro wired (`0xFF13`) and 2.4 GHz dongle (`0xFF60`) HID protocol specifications are informed by [Twyx22/ak820-center](https://github.com/Twyx22/ak820-center), [usharik/ak820-studio](https://github.com/usharik/ak820-studio), and [deddroid/ak820-rs](https://github.com/deddroid/ak820-rs).
