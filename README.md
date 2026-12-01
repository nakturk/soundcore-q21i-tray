# soundcore Q21i NC Tray (Windows)

An ultra-lightweight, native Windows system tray utility built specifically for **Anker soundcore Q21i NC** (`A3004`) headphones.

Written in pure **Rust + Win32 API** (Winsock2 Bluetooth RFCOMM, GDI+, DWM) with zero Electron, WebView2, or heavy GUI framework overhead.

| Metric | Measured Value |
| --- | --- |
| Standalone executable size (`release`) | **~285 KB** |
| Idle memory (Private Bytes) | **~2.5 MB** |
| Flyout open memory (Private Bytes) | **~5.8 MB** |
| Idle CPU usage | **0.00%** (event-driven `WSAEventSelect` + `GetMessageW`) |

---

## Features

- **Dynamic System Tray Icon**
  - DPI-aware live battery percentage readout directly on the tray icon.
  - Color-coded bottom bar showing the active ambient sound mode:
    - **Blue** — ANC (Active Noise Cancellation)
    - **Green** — Transparency (Şeffaflık)
    - **Gray** — Normal
    - **Amber pause symbol** — RFCOMM paused for mobile Soundcore app
    - **Red battery text** — Low battery (`≤ 20%`) / **Green battery text** — Charging
  - Rich hover tooltip displaying device name, battery percentage, charging status, and active mode.
- **Native Windows 11 Tabbed Flyout** *(Left-click tray icon)*
  - Automatically matches Windows **Dark / Light mode**, system accent color, Per-Monitor DPI scaling, and Windows 11 DWM rounded corners.
  - **Kontrol (Control)**: Exact battery indicator (combines Windows `DEVPKEY_Bluetooth_Battery` PnP HFP percentage with RFCOMM charging state), ANC / Şeffaflık / Normal mode cards, 1-click quick EQ chips, and temporary RFCOMM Pause/Resume.
  - **EQ**: All **22 official Soundcore EQ presets** + an interactive **8-band graphic equalizer** (`100 Hz` – `12.8 kHz`, `-6.0 dB` to `+6.0 dB`, drag or mouse-wheel `±0.5 dB` steps with A3004 DRC compensation) + local **Save / Delete / Reset** for custom EQ profiles.
  - **Ayarlar (Settings)**: Live **Dual Connections (Multipoint)** toggle and paired host list (`Connect` / `Disconnect`), **Start with Windows** toggle, notification preferences, and firmware/MAC info.
- **Classic Right-Click Context Menu** *(Right-click tray icon)*
  - Quick ANC / Transparency / Normal switching, full EQ preset & saved custom profile submenu, temporary RFCOMM disconnect/resume, refresh, autostart toggle, and exit.
- **Real-Time Sync & Native Windows Notifications**
  - Instant push updates when switching ANC mode with the physical earcup button (with optional Windows toast notification).
  - One-shot low-battery warning notifications at **20%** and **10%**.
  - Automatic reconnection on Bluetooth reconnect and Windows sleep/resume (`WM_POWERBROADCAST` / `WM_DEVICECHANGE`), Explorer restart recovery (`TaskbarCreated`), and single-instance guard.

---

## Requirements

- **OS**: Windows 10 or Windows 11 (x64)
- **Headphones**: Anker **soundcore Q21i NC** (`A3004`) paired with Windows over Bluetooth
- **Build toolchain** *(only if building from source)*: Rust (edition 2024 / `rustc 1.85+`) with MSVC target (`x86_64-pc-windows-msvc`)

---

## Download

Download the latest standalone Windows executable (~285 KB, no installer or runtime required) from the **[Releases page](https://github.com/nakturk/soundcore-q21i-tray/releases/latest)**.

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

---

## Usage

1. Pair and connect your **soundcore Q21i NC** in Windows Bluetooth Settings.
2. Launch `soundcore-q21i-tray.exe`. The app starts silently in the system tray (check the hidden tray overflow chevron `^` and drag it onto the taskbar to keep battery/ANC always visible).
3. **Left-click** the tray icon to toggle the Windows 11 flyout:
   - Use **Kontrol** to switch between **ANC**, **Şeffaflık**, and **Normal**, or pick a quick EQ preset.
   - Use **EQ** to choose any of the 22 official Soundcore presets, drag or scroll over the 8 frequency sliders (`100 Hz` – `12.8 kHz`), and click **Profil Kaydet** to store custom profiles locally.
   - Use **Ayarlar** to manage **Çift Cihaz (Multipoint)** connections, toggle **Windows ile otomatik başlat**, or configure notifications.
4. **Right-click** the tray icon for quick menu access or to exit.

### Using the Mobile Soundcore App Simultaneously

Soundcore headsets allow only one active RFCOMM management session at a time. If you want to open the official Soundcore app on your phone while connected to your PC:

- Click **"Telefon Uygulaması İçin Duraklat"** in the Kontrol tab (or **"Geçici Bağlantıyı Kes"** in the right-click menu).
- The tray icon turns into an amber pause symbol and releases the RFCOMM socket immediately.
- Click **"RFCOMM Bağlantısını Sürdür"** when finished to resume PC control.

---

## Configuration & Autostart

- **Config & Custom EQ Profiles**: Stored as human-readable JSON at:
  ```text
  %APPDATA%\SoundcoreQ21iTray\config.json
  ```
- **Start with Windows**: Controlled via `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` under the value name `SoundcoreQ21iTray`. Toggle it anytime from the **Ayarlar** tab or the right-click tray menu.

---

## Project Structure

| File | Responsibility |
| --- | --- |
| `src/main.rs` | Win32 message loop, single-instance guard, lifecycle & notification coordinator |
| `src/protocol.rs` | Soundcore `A3004` / Q21i NC binary packet codec, 22 EQ presets, and DRC matrix |
| `src/bluetooth.rs` | Event-driven Winsock2 `AF_BTH` RFCOMM worker thread & `cfgmgr32` PnP battery reader |
| `src/tray.rs` | Dynamic GDI+ battery+ANC tray `HICON` renderer, right-click menu, and `NIF_INFO` toasts |
| `src/flyout.rs` | DPI-aware native Windows 11 tabbed flyout UI rendered via transient double-buffered GDI+ |
| `src/gdiplus.rs` | Minimal RAII wrapper around `gdiplus.dll` flat C API |
| `src/theme.rs` | Windows Light/Dark theme & DWM accent color detector |
| `src/input_dialog.rs` | Tiny native Win32 modal input dialog for naming custom EQ profiles |
| `src/config.rs` | Atomic JSON configuration persistence and `HKCU\...\Run` autostart helper |

## Acknowledgements

Protocol framing, A3004 equalizer presets, and DRC compensation coefficients are informed by the open-source [OpenSCQ30](https://github.com/Oppzippy/OpenSCQ30) project.
