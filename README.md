# Android Control

**Version:** 1.0.0 (see [VERSION.txt](VERSION.txt)).

Single-file native Windows desktop application built with Rust and egui/eframe.

## Download

Open the latest successful run of **Build Android Control Native EXE** under GitHub Actions and download the artifact **AndroidControl-Standalone-EXE**. It contains one file: AndroidControl.exe.

## Branding

- Vector logo source: [assets/AndroidControl-logo.svg](assets/AndroidControl-logo.svg).
- Version is maintained in VERSION.txt and displayed in the application header.

## Native application

The interface is rendered directly by egui in a native desktop window. The application does not embed a browser, WebView2, HTML page, JavaScript UI, localhost web server, or web-based IPC layer.

The executable embeds the Android Platform Tools binaries (ADB, Fastboot and required Windows DLLs). They are extracted into a unique temporary per-session directory. ADB uses a private localhost port, does not take over another tool's ADB server, and is stopped when AndroidControl exits so the temporary directory can be removed.

## Features

- Native desktop navigation: Overview, Phone Settings, Diagnostics, Recovery and Logs.
- ADB and Fastboot device detection. The only authorized connected phone is selected automatically; multiple phones require manual selection in the persistent top bar.
- Native navigation with searchable Settings cards, visible descriptions, category counts and device selection available on every page.
- Device model, manufacturer, Android version and API level.
- Read-only diagnostics for Verified Boot, bootloader state and encryption properties.
- Searchable shortcuts to standard and advanced Android Settings pages. Availability depends on the Android build and manufacturer firmware.
- Read-only discovery of setting keys in Android System, Secure and Global namespaces. ADB temporarily returns key/value pairs; the app discards values and only shows key names. Values are never logged or saved.
- List third-party installed Android packages.
- Manage selected connectivity/display settings through authorized ADB.
- Reboot an already-authorized device to Recovery or Bootloader (no wipe, unlock, flash or erase command).
- Operation log.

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

Install stable Rust, run `cargo test --release`, then `cargo build --release` after downloading Android SDK Platform Tools and placing the Windows binaries (adb.exe, fastboot.exe, AdbWinApi.dll, AdbWinUsbApi.dll) in platform-tools/. The GitHub Actions workflow downloads these files and embeds them in the standalone executable.

## Security

ADB/Fastboot operations run off the UI thread, have a 30-second timeout, and limit captured output. Only built-in diagnostic actions, fixed Settings shortcuts, selected setting toggles, and service-mode reboot commands are accepted; arbitrary shell commands are not supported.
