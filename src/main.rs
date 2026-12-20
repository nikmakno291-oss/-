#![windows_subsystem = "windows"]
use std::{
    env, fs,
    fs::OpenOptions,
    io::{Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use serde_json::{json, Value};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy},
    window::{Window, WindowId},
};
use wry::WebViewBuilder;

const PAGE: &str = include_str!("../web/index.html");
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_OUTPUT_PER_STREAM: usize = 1024 * 1024;
const MAX_IPC_MESSAGE: usize = 4096;

struct TempDirectory(PathBuf);

impl Drop for TempDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct State {
    adb: Option<PathBuf>,
    fastboot: Option<PathBuf>,
    _temp_dir: TempDirectory,
    busy: AtomicBool,
}

#[derive(Debug)]
enum UserEvent {
    RunScript(String),
}

struct App {
    window: Option<Window>,
    webview: Option<wry::WebView>,
    state: Arc<State>,
    proxy: EventLoopProxy<UserEvent>,
}

fn main() {
    if let Err(error) = run() {
        show_error(&format!(
            "Android Control не удалось запустить.\n\n{error}\n\nДля встроенного окна требуется Microsoft Edge WebView2 Runtime."
        ));
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let token = random_token()?;
    let temp_dir = env::temp_dir().join(format!("AndroidControl-{token}"));

    // create_dir is intentional: never reuse an existing directory.
    fs::create_dir(&temp_dir)?;
    let temp_cleanup = TempDirectory(temp_dir.clone());
    write_embedded(&temp_dir.join("adb.exe"), include_bytes!("../platform-tools/adb.exe"))?;
    write_embedded(
        &temp_dir.join("fastboot.exe"),
        include_bytes!("../platform-tools/fastboot.exe"),
    )?;
    write_embedded(
        &temp_dir.join("AdbWinApi.dll"),
        include_bytes!("../platform-tools/AdbWinApi.dll"),
    )?;
    write_embedded(
        &temp_dir.join("AdbWinUsbApi.dll"),
        include_bytes!("../platform-tools/AdbWinUsbApi.dll"),
    )?;

    let state = Arc::new(State {
        adb: Some(temp_dir.join("adb.exe")),
        fastboot: Some(temp_dir.join("fastboot.exe")),
        _temp_dir: temp_cleanup,
        busy: AtomicBool::new(false),
    });

    let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    let mut app = App {
        window: None,
        webview: None,
        state,
        proxy,
    };
    event_loop.run_app(&mut app)?;
    Ok(())
}

fn write_embedded(path: &PathBuf, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let attributes = Window::default_attributes()
            .with_title("Android Control // Recovery Lab")
            .with_inner_size(LogicalSize::new(1080, 760))
            .with_min_inner_size(LogicalSize::new(780, 600));

        let window = match event_loop.create_window(attributes) {
            Ok(window) => window,
            Err(error) => {
                show_error(&format!("Не удалось создать окно: {error}"));
                event_loop.exit();
                return;
            }
        };

        let state = Arc::clone(&self.state);
        let proxy = self.proxy.clone();

        let builder = WebViewBuilder::new()
            .with_html(PAGE)
            // The embedded document is loaded with NavigateToString (about:blank).
            // Do not allow this privileged WebView to navigate to remote content.
            .with_navigation_handler(|url| url == "about:blank")
            .with_devtools(false)
            .with_ipc_handler(move |request| {
                if request.uri().to_string() != "about:blank" {
                    send_result(&proxy, json!({
                        "ok": false,
                        "error": "IPC-запрос отклонён: недоверенный источник."
                    }));
                    return;
                }
                let raw = request.body().to_owned();
                let state = Arc::clone(&state);
                let proxy = proxy.clone();

                if raw.len() > MAX_IPC_MESSAGE {
                    send_result(&proxy, json!({
                        "ok": false,
                        "error": "Слишком большой запрос интерфейса."
                    }));
                    return;
                }

                if state
                    .busy
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
                {
                    send_result(&proxy, json!({
                        "ok": false,
                        "error": "Предыдущая операция ещё выполняется. Дождись её завершения."
                    }));
                    return;
                }

                // Keep ADB/Fastboot work off the WebView message thread.
                thread::spawn(move || {
                    let result = match serde_json::from_str::<Value>(&raw) {
                        Ok(value) => dispatch(&state, &value),
                        Err(error) => json!({
                            "ok": false,
                            "error": format!("Некорректный запрос интерфейса: {error}")
                        }),
                    };
                    state.busy.store(false, Ordering::Release);
                    send_result(&proxy, result);
                });
            });

        let webview = match builder.build(&window) {
            Ok(webview) => webview,
            Err(error) => {
                show_error(&format!("Не удалось создать встроенное окно WebView2: {error}"));
                event_loop.exit();
                return;
            }
        };

        self.window = Some(window);
        self.webview = Some(webview);
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(_) => {}
            _ => {}
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: UserEvent) {
        if let (Some(webview), UserEvent::RunScript(script)) = (&self.webview, event) {
            let _ = webview.evaluate_script(&script);
        }
    }
}

fn send_result(proxy: &EventLoopProxy<UserEvent>, result: Value) {
    // Pass JSON through JSON.parse using a serialized JS string literal.
    // This avoids inserting device-provided text directly into executable JS.
    let payload = serde_json::to_string(&result).unwrap_or_else(|_| {
        r#"{"ok":false,"error":"Не удалось сериализовать ответ."}"#.to_string()
    });
    let literal = serde_json::to_string(&payload).unwrap_or_else(|_| "\"{}\"".to_string());
    let literal = literal
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    let script = format!("window.__nativeResult(JSON.parse({literal}));");
    let _ = proxy.send_event(UserEvent::RunScript(script));
}

fn dispatch(state: &State, message: &Value) -> Value {
    let action = message.get("action").and_then(Value::as_str).unwrap_or("");
    let serial = message.get("serial").and_then(Value::as_str).unwrap_or("");

    if action == "status" {
        return status_json(state);
    }
    run_action(state, action, serial)
}

#[cfg(windows)]
fn show_error(message: &str) {
    use std::os::windows::ffi::OsStrExt;
    let title: Vec<u16> = std::ffi::OsStr::new("Android Control")
        .encode_wide()
        .chain(Some(0))
        .collect();
    let body: Vec<u16> = std::ffi::OsStr::new(message)
        .encode_wide()
        .chain(Some(0))
        .collect();
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hwnd: isize, text: *const u16, caption: *const u16, flags: u32) -> i32;
    }
    unsafe {
        MessageBoxW(0, body.as_ptr(), title.as_ptr(), 0x10);
    }
}

#[cfg(not(windows))]
fn show_error(message: &str) {
    eprintln!("{message}");
}

#[cfg(windows)]
fn random_token() -> Result<String, Box<dyn std::error::Error>> {
    let mut bytes = [0u8; 32];
    #[link(name = "advapi32")]
    extern "system" {
        fn SystemFunction036(buffer: *mut u8, length: u32) -> u8;
    }
    let ok = unsafe { SystemFunction036(bytes.as_mut_ptr(), bytes.len() as u32) };
    if ok == 0 {
        return Err(std::io::Error::other(
            "Не удалось получить криптографически стойкий случайный идентификатор временной папки.",
        )
        .into());
    }
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(not(windows))]
fn random_token() -> Result<String, Box<dyn std::error::Error>> {
    Err("Android Control собирается и запускается как Windows-приложение.".into())
}

fn read_limited<R: Read>(mut reader: R) -> std::io::Result<(Vec<u8>, bool)> {
    let mut output = Vec::new();
    let mut buffer = [0u8; 8192];
    let mut truncated = false;

    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }

        let remaining = MAX_OUTPUT_PER_STREAM.saturating_sub(output.len());
        let keep = count.min(remaining);
        if keep > 0 {
            output.extend_from_slice(&buffer[..keep]);
        }
        if keep < count {
            truncated = true;
        }
    }

    Ok((output, truncated))
}

fn capture(path: &PathBuf, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new(path);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if let Some(directory) = path.parent() {
        command.current_dir(directory);
    }

    let mut child = command.spawn().map_err(|error| error.to_string())?;
    let stdout = child.stdout.take().ok_or("Не удалось открыть stdout процесса.")?;
    let stderr = child.stderr.take().ok_or("Не удалось открыть stderr процесса.")?;

    // Drain both pipes concurrently so a full pipe cannot deadlock the child.
    let stdout_reader = thread::spawn(move || read_limited(stdout));
    let stderr_reader = thread::spawn(move || read_limited(stderr));

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < COMMAND_TIMEOUT => {
                thread::sleep(Duration::from_millis(40));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err("Команда ADB/Fastboot превысила лимит 30 секунд и была остановлена.".into());
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err(format!("Не удалось проверить состояние процесса: {error}"));
            }
        }
    };

    let (stdout, stdout_truncated) = stdout_reader
        .join()
        .map_err(|_| "Ошибка чтения stdout процесса.".to_string())?
        .map_err(|error| error.to_string())?;
    let (stderr, stderr_truncated) = stderr_reader
        .join()
        .map_err(|_| "Ошибка чтения stderr процесса.".to_string())?
        .map_err(|error| error.to_string())?;

    let stdout = String::from_utf8_lossy(&stdout);
    let stderr = String::from_utf8_lossy(&stderr);
    let mut output = format!(
        "{}{}",
        stdout,
        if stderr.is_empty() {
            String::new()
        } else if stdout.is_empty() {
            stderr.to_string()
        } else {
            format!("\n{stderr}")
        }
    );

    if stdout_truncated || stderr_truncated {
        output.push_str("\n[вывод ограничен: превышен лимит 1 МБ на поток]");
    }

    if status.success() {
        Ok(output.trim().to_string())
    } else if output.trim().is_empty() {
        Err(format!("Процесс завершился с кодом: {status}"))
    } else {
        Err(output.trim().to_string())
    }
}

fn devices(output: &str) -> Value {
    let rows = output
        .lines()
        .skip(1)
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let serial = fields.next()?;
            let state = fields.next()?;
            let model = fields
                .find_map(|field| field.strip_prefix("model:"))
                .unwrap_or("Android");

            Some(json!({
                "serial": serial,
                "state": state,
                "model": model
            }))
        })
        .collect::<Vec<_>>();

    Value::Array(rows)
}

fn status_json(state: &State) -> Value {
    let (adb_output, adb_error) = match state.adb.as_ref() {
        Some(path) => match capture(path, &["devices", "-l"]) {
            Ok(output) => (output, Value::Null),
            Err(error) => (String::new(), json!(error)),
        },
        None => (String::new(), json!("adb.exe не найден.")),
    };

    let (fastboot_output, fastboot_error) = match state.fastboot.as_ref() {
        Some(path) => match capture(path, &["devices"]) {
            Ok(output) => (output, Value::Null),
            Err(error) => (String::new(), json!(error)),
        },
        None => (String::new(), json!("fastboot.exe не найден.")),
    };

    json!({
        "adbFound": state.adb.is_some(),
        "fastbootFound": state.fastboot.is_some(),
        "devices": devices(&adb_output),
        "fastbootDevices": fastboot_output,
        "adbError": adb_error,
        "fastbootError": fastboot_error
    })
}

fn valid_serial(serial: &str) -> bool {
    !serial.is_empty()
        && serial.len() <= 128
        && serial
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
}

fn adb(state: &State, serial: &str, args: &[&str]) -> Result<String, String> {
    if !valid_serial(serial) {
        return Err("Выбери ADB-устройство из списка.".into());
    }

    let path = state
        .adb
        .as_ref()
        .ok_or("adb.exe не найден рядом с программой или в PATH.")?;
    let mut command_args = vec!["-s", serial];
    command_args.extend_from_slice(args);
    capture(path, &command_args)
}

fn setting_intent(action: &str) -> Option<&'static str> {
    Some(match action {
        "open_home" => "android.settings.SETTINGS",
        "open_network" => "android.settings.WIRELESS_SETTINGS",
        "open_airplane" => "android.settings.AIRPLANE_MODE_SETTINGS",
        "open_apn" => "android.settings.APN_SETTINGS",
        "open_wifi" => "android.settings.WIFI_SETTINGS",
        "open_bluetooth" => "android.settings.BLUETOOTH_SETTINGS",
        "open_nfc" => "android.settings.NFC_SETTINGS",
        "open_data" => "android.settings.DATA_USAGE_SETTINGS",
        "open_hotspot" => "android.settings.TETHER_SETTINGS",
        "open_display" => "android.settings.DISPLAY_SETTINGS",
        "open_sound" => "android.settings.SOUND_SETTINGS",
        "open_storage" => "android.settings.INTERNAL_STORAGE_SETTINGS",
        "open_battery" => "android.settings.BATTERY_SAVER_SETTINGS",
        "open_apps" => "android.settings.APPLICATION_SETTINGS",
        "open_all_apps" => "android.settings.MANAGE_ALL_APPLICATIONS_SETTINGS",
        "open_default_apps" => "android.settings.MANAGE_DEFAULT_APPS_SETTINGS",
        "open_notifications" => "android.settings.NOTIFICATION_SETTINGS",
        "open_all_app_notifications" => "android.settings.ALL_APPS_NOTIFICATION_SETTINGS",
        "open_notification_history" => "android.settings.NOTIFICATION_HISTORY",
        "open_notification_access" => "android.settings.NOTIFICATION_LISTENER_SETTINGS",
        "open_do_not_disturb_access" => "android.settings.NOTIFICATION_POLICY_ACCESS_SETTINGS",
        "open_usage_access" => "android.settings.USAGE_ACCESS_SETTINGS",
        "open_overlay_access" => "android.settings.MANAGE_OVERLAY_PERMISSION",
        "open_unknown_sources" => "android.settings.MANAGE_UNKNOWN_APP_SOURCES",
        "open_battery_optimization" => "android.settings.IGNORE_BATTERY_OPTIMIZATION_SETTINGS",
        "open_accessibility" => "android.settings.ACCESSIBILITY_SETTINGS",
        "open_location" => "android.settings.LOCATION_SOURCE_SETTINGS",
        "open_privacy" => "android.settings.PRIVACY_SETTINGS",
        "open_security" => "android.settings.SECURITY_SETTINGS",
        "open_device_info" => "android.settings.DEVICE_INFO_SETTINGS",
        "open_date_time" => "android.settings.DATE_SETTINGS",
        "open_language" => "android.settings.LOCALE_SETTINGS",
        "open_accounts" => "android.settings.SYNC_SETTINGS",
        "open_user_dictionary" => "android.settings.USER_DICTIONARY_SETTINGS",
        "open_regional" => "android.settings.REGIONAL_PREFERENCES_SETTINGS",
        "open_system_update" => "android.settings.SYSTEM_UPDATE_SETTINGS",
        "open_app_search" => "android.settings.APP_SEARCH_SETTINGS",
        "open_developer" => "android.settings.APPLICATION_DEVELOPMENT_SETTINGS",
        "open_vpn" => "android.settings.VPN_SETTINGS",
        "open_cast" => "android.settings.CAST_SETTINGS",
        "open_print" => "android.settings.ACTION_PRINT_SETTINGS",
        "open_keyboard" => "android.settings.INPUT_METHOD_SETTINGS",
        "open_text_to_speech" => "android.settings.TTS_SETTINGS",
        _ => return None,
    })
}

fn open_settings(state: &State, serial: &str, action: &str) -> Result<String, String> {
    let intent = setting_intent(action)
        .ok_or_else(|| "Неизвестный раздел настроек.".to_string())?;
    adb(state, serial, &["shell", "am", "start", "-a", intent])
        .map(|output| {
            if output.is_empty() {
                format!("Открытие раздела {intent} запрошено.")
            } else {
                output
            }
        })
}

fn err(message: &str) -> Value {
    json!({"ok": false, "error": message})
}

fn run_action(state: &State, action: &str, serial: &str) -> Value {
    let result: Result<String, String> = match action {
        "device_info" | "security_audit" => {
            let properties: &[(&str, &str)] = if action == "device_info" {
                &[
                    ("Производитель", "ro.product.manufacturer"),
                    ("Модель", "ro.product.model"),
                    ("Устройство", "ro.product.device"),
                    ("Android", "ro.build.version.release"),
                    ("API", "ro.build.version.sdk"),
                ]
            } else {
                &[
                    ("Загрузчик locked", "ro.boot.flash.locked"),
                    ("Verified Boot", "ro.boot.verifiedbootstate"),
                    ("VBMeta device state", "ro.boot.vbmeta.device_state"),
                    ("OEM unlock supported", "ro.oem_unlock_supported"),
                    ("Шифрование", "ro.crypto.state"),
                ]
            };

            let mut rows = Vec::new();
            for (label, key) in properties {
                match adb(state, serial, &["shell", "getprop", key]) {
                    Ok(value) => rows.push(format!(
                        "{label}: {}",
                        if value.is_empty() { "нет значения" } else { &value }
                    )),
                    Err(error) => return err(&error),
                }
            }

            if action == "security_audit" {
                rows.push("Только чтение: защита не изменялась.".into());
            }
            Ok(rows.join("\n"))
        }
        "settings_catalog" => (|| -> Result<String, String> {
            let mut keys: Vec<String> = Vec::new();
            for namespace in ["system", "secure", "global"] {
                let output = adb(state, serial, &["shell", "settings", "list", namespace])?;
                for line in output.lines() {
                    if let Some((key, _value)) = line.split_once('=') {
                        let key = key.trim();
                        if !key.is_empty()
                            && key.len() <= 160
                            && key.bytes().all(|byte| {
                                byte.is_ascii_alphanumeric() || b"._-".contains(&byte)
                            })
                        {
                            keys.push(format!("[{namespace}] {key}"));
                        }
                    }
                }
            }
            keys.sort_unstable();
            keys.dedup();
            Ok(format!(
                "SETTINGS_CATALOG\\nНайдено параметров: {}\\n\\n{}",
                keys.len(),
                keys.join("\\n")
            ))
        })(),
        "apps" => adb(state, serial, &["shell", "pm", "list", "packages", "-3"]),
        "wifi_on" => adb(state, serial, &["shell", "svc", "wifi", "enable"]),
        "wifi_off" => adb(state, serial, &["shell", "svc", "wifi", "disable"]),
        "data_on" => adb(state, serial, &["shell", "svc", "data", "enable"]),
        "data_off" => adb(state, serial, &["shell", "svc", "data", "disable"]),
        "bluetooth_on" => adb(
            state,
            serial,
            &["shell", "cmd", "bluetooth_manager", "enable"],
        ),
        "bluetooth_off" => adb(
            state,
            serial,
            &["shell", "cmd", "bluetooth_manager", "disable"],
        ),
        "nfc_on" => adb(state, serial, &["shell", "svc", "nfc", "enable"]),
        "nfc_off" => adb(state, serial, &["shell", "svc", "nfc", "disable"]),
        "rotation_on" => adb(
            state,
            serial,
            &["shell", "settings", "put", "system", "accelerometer_rotation", "1"],
        ),
        "rotation_off" => adb(
            state,
            serial,
            &["shell", "settings", "put", "system", "accelerometer_rotation", "0"],
        ),
        "screen_stay_on" => adb(
            state,
            serial,
            &["shell", "settings", "put", "global", "stay_on_while_plugged_in", "7"],
        ),
        "screen_normal" => adb(
            state,
            serial,
            &["shell", "settings", "put", "global", "stay_on_while_plugged_in", "0"],
        ),
        setting_action if setting_intent(setting_action).is_some() => {
            open_settings(state, serial, setting_action)
        },
        "recovery" => adb(state, serial, &["reboot", "recovery"])
            .map(|_| "Перезагрузка в Recovery запрошена. Сброс данных не выполнялся.".into()),
        "bootloader" => adb(state, serial, &["reboot", "bootloader"])
            .map(|_| "Перезагрузка в Bootloader запрошена. Unlock/flash/erase не выполнялись.".into()),
        "fastboot_audit" => match state.fastboot.as_ref() {
            None => Err("fastboot.exe не найден.".into()),
            Some(path) => match capture(path, &["devices"]) {
                Err(error) => Err(error),
                Ok(listing) => {
                    let serials = listing
                        .lines()
                        .filter_map(|line| {
                            let mut fields = line.split_whitespace();
                            let serial = fields.next()?;
                            fields.next().map(|_| serial)
                        })
                        .collect::<Vec<_>>();

                    match serials.as_slice() {
                        [] => Err("Fastboot-устройство не обнаружено. Перейдите в bootloader и повторите.".into()),
                        [serial] if valid_serial(serial) => {
                            let product = capture(path, &["-s", serial, "getvar", "product"])
                                .unwrap_or_else(|error| error);
                            let unlocked = capture(path, &["-s", serial, "getvar", "unlocked"])
                                .unwrap_or_else(|error| error);
                            Ok(format!(
                                "Fastboot device: {serial}\n\nProduct:\n{product}\n\nUnlocked:\n{unlocked}\n\nТолько чтение."
                            ))
                        }
                        [_] => Err("Fastboot вернул некорректный идентификатор устройства.".into()),
                        _ => Err("Обнаружено несколько Fastboot-устройств. Отключи лишние и повтори проверку.".into()),
                    }
                }
            }
        },
        _ => Err("Доступны только встроенные диагностические команды.".into()),
    };

    match result {
        Ok(message) => json!({"ok": true, "message": message}),
        Err(error) => err(&error),
    }
}
