# Android Control

Single-file Windows desktop application with an embedded HTML interface and a Rust backend. There is no localhost HTTP server, browser tab, or ZIP dependency in the final download.

## Download
Open the latest successful run of **Build Android Control Standalone EXE** under GitHub Actions and download the artifact **AndroidControl-Standalone-EXE**. It contains one file: AndroidControl.exe.

The executable embeds the HTML interface, Rust backend, ADB, Fastboot and required Windows ADB DLLs. ADB/Fastboot binaries are extracted into a temporary per-session directory while the application runs and removed on exit. No platform-tools folder or ZIP is required next to the executable.

The HTML UI runs inside a native WebView2 window and communicates directly with Rust through WebView IPC. It does not use a local HTTP server. Windows needs Microsoft Edge WebView2 Runtime, which is included on most current Windows 10/11 installations; install the official runtime if it is missing.

## Features
- ADB and Fastboot device detection.
- Searchable phone settings catalog with shortcuts to standard and advanced Android Settings pages; unsupported pages report the firmware's availability.
- Read-only discovery of Android system setting keys from the System, Secure and Global namespaces; values are not collected or displayed.
- Device model, manufacturer, Android version and API level.
- Read-only diagnostics for Verified Boot, bootloader state and encryption properties.
- List third-party installed Android packages.
- Reboot an already-authorized device to Recovery or Bootloader (no wipe, unlock, flash or erase command).
- Official recovery links for Google Account and Android Help.
- Operation log.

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
Install stable Rust, then run cargo build --release after downloading Android SDK Platform Tools and placing the Windows binaries (adb.exe, fastboot.exe, AdbWinApi.dll, AdbWinUsbApi.dll) in platform-tools/. The GitHub Actions workflow downloads these files and embeds them in the standalone executable.

## Security
The native window uses WebView2 IPC only. There is no listening HTTP endpoint. Only built-in diagnostic actions and service-mode reboot commands are accepted; arbitrary shell commands are not supported.