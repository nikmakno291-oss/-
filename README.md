# Android Control

Single-file Windows program with an embedded HTML interface and Rust backend.

## Download
Open the latest successful run of **Build Android Control Standalone EXE** under GitHub Actions and download the artifact **AndroidControl-Standalone-EXE**. It contains one file: AndroidControl.exe.

The executable embeds the local HTML dashboard, ADB, Fastboot and required Windows ADB DLLs. It extracts the tools into a temporary per-session directory while running; no platform-tools folder or ZIP is required next to the executable.

## Features
- ADB and Fastboot device detection.
- Device model, manufacturer, Android version and API level.
- Read-only diagnostics for Verified Boot, bootloader state and encryption properties.
- List third-party installed Android packages.
- Reboot an already-authorized device to Recovery or Bootloader (no wipe, unlock, flash or erase command).
- Official recovery links for Google Account and Android Help.
- Localhost-only HTML interface and operation log.

Supports Android devices from different manufacturers where the relevant Android Platform Tools and USB drivers work. Diagnostic properties vary by firmware.

## Forgotten screen lock
If USB debugging was not enabled in advance and this computer was not authorized, ADB cannot control a locked device. Use the official recovery process from the device manufacturer or Google.

The program does not reveal, guess, reset or bypass a screen PIN, FRP, OEM account protection or bootloader protection. It does not decrypt user data and contains no unlock, flash, erase or factory-reset command. A factory reset deletes local data and may still require the Google account previously synced to the phone.

Never enter your screen PIN or Google password into this program.

## Connect for diagnostics
1. Unlock the phone and enable Developer options and USB debugging.
2. Connect a data-capable USB cable.
3. Approve the RSA prompt allowing USB debugging.
4. Launch AndroidControl.exe and press Scan USB.

For Fastboot diagnostics, enter the device bootloader using its official key combination, then run Fastboot audit.

## Build
Install stable Rust, then run cargo build --release. The GitHub Actions workflow downloads the Android SDK Platform Tools and embeds the Windows executables and ADB DLLs into one standalone EXE.

## Security
The Rust backend listens only on 127.0.0.1 and uses an unpredictable per-session token. It is not designed to be exposed to a LAN or the Internet. Only built-in diagnostic actions and service-mode reboot commands are accepted; arbitrary shell commands are not supported.