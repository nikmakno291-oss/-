#![windows_subsystem = "windows"]
use std::{
    env, fs,
    fs::OpenOptions,
    io::{Read, Write},
    net::TcpListener,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

use eframe::egui;
use serde_json::{json, Value};

const APP_VERSION: &str = include_str!("../VERSION.txt");
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_OUTPUT_PER_STREAM: usize = 1024 * 1024;

struct TempDirectory {
    path: PathBuf,
    adb: PathBuf,
    adb_server_port: u16,
}

impl Drop for TempDirectory {
    fn drop(&mut self) {
        // Stop only this application's private ADB server, never the user's
        // shared ADB server on the default port.
        if self.adb.exists() {
            if let Ok(mut child) = Command::new(&self.adb)
                .args(["kill-server"])
                .env_remove("ADB_SERVER_SOCKET")
                .env("ADB_SERVER_PORT", self.adb_server_port.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                let started = Instant::now();
                loop {
                    match child.try_wait() {
                        Ok(Some(_)) => break,
                        Ok(None) if started.elapsed() < Duration::from_secs(3) => {
                            thread::sleep(Duration::from_millis(50));
                        }
                        _ => {
                            let _ = child.kill();
                            let _ = child.wait();
                            break;
                        }
                    }
                }
            }
        }

        // Windows may release adb.exe shortly after kill-server.
        for _ in 0..10 {
            match fs::remove_dir_all(&self.path) {
                Ok(()) => break,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                Err(_) => thread::sleep(Duration::from_millis(100)),
            }
        }
    }
}

struct State {
    adb: Option<PathBuf>,
    fastboot: Option<PathBuf>,
    adb_server_port: u16,
    _temp_dir: TempDirectory,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Overview,
    PhoneSettings,
    Diagnostics,
    Recovery,
    Logs,
}

struct DeviceInfo {
    serial: String,
    state: String,
    model: String,
}

enum WorkerMessage {
    Status(Value),
    Action(Value),
}

struct NativeApp {
    state: Arc<State>,
    sender: Sender<WorkerMessage>,
    receiver: Receiver<WorkerMessage>,
    page: Page,
    busy: bool,
    scanned_once: bool,
    devices: Vec<DeviceInfo>,
    selected_serial: String,
    connection_text: String,
    adb_found: bool,
    fastboot_found: bool,
    fastboot_devices: String,
    status_text: String,
    last_output: String,
    logs: Vec<String>,
    settings_search: String,
    catalog_search: String,
    catalog_text: String,
    confirmation: Option<(String, String, String)>,
}

const SETTING_GROUPS: &[(&str, &[(&str, &str, &str)])] = &[
    (
        "Сеть и подключения",
        &[
            ("Сеть и интернет", "Общие сетевые настройки устройства.", "open_network"),
            ("Режим полёта", "Системные настройки авиарежима.", "open_airplane"),
            ("Точки доступа APN", "Точки доступа мобильного оператора.", "open_apn"),
            ("Wi-Fi", "Сети Wi-Fi и сохранённые подключения.", "open_wifi"),
            ("Bluetooth", "Сопряжённые устройства и подключение.", "open_bluetooth"),
            ("NFC", "Настройки NFC, если модуль присутствует.", "open_nfc"),
            ("Передача данных", "Использование мобильного трафика.", "open_data"),
            ("Точка доступа и модем", "Раздача интернет-подключения.", "open_hotspot"),
            ("VPN", "Системные VPN-подключения.", "open_vpn"),
            ("Трансляция экрана", "Поиск доступных экранов и устройств.", "open_cast"),
        ],
    ),
    (
        "Экран, звук и питание",
        &[
            ("Экран", "Яркость, тайм-аут и размер текста.", "open_display"),
            ("Звук", "Громкость, сигналы и вибрация.", "open_sound"),
            ("Батарея", "Состояние и энергосбережение.", "open_battery"),
            ("Оптимизация батареи", "Системные исключения энергосбережения.", "open_battery_optimization"),
            ("Хранилище", "Внутренняя память и накопители.", "open_storage"),
        ],
    ),
    (
        "Приложения и специальные доступы",
        &[
            ("Приложения", "Список установленных приложений.", "open_apps"),
            ("Все приложения", "Полный системный список приложений.", "open_all_apps"),
            ("Приложения по умолчанию", "Браузер и другие приложения по умолчанию.", "open_default_apps"),
            ("Уведомления", "Системные настройки уведомлений.", "open_notifications"),
            ("Уведомления приложений", "Настройки уведомлений всех приложений.", "open_all_app_notifications"),
            ("История уведомлений", "История, если она поддерживается прошивкой.", "open_notification_history"),
            ("Доступ к уведомлениям", "Приложения с доступом к уведомлениям.", "open_notification_access"),
            ("Доступ «Не беспокоить»", "Разрешения для режима «Не беспокоить».", "open_do_not_disturb_access"),
            ("Доступ к использованию", "Доступ к статистике использования приложений.", "open_usage_access"),
            ("Поверх других окон", "Специальное разрешение отображать окна поверх других.", "open_overlay_access"),
            ("Неизвестные приложения", "Системная страница разрешения установки APK.", "open_unknown_sources"),
            ("Специальные возможности", "Accessibility и средства доступности.", "open_accessibility"),
            ("Клавиатура и ввод", "Системные методы ввода.", "open_keyboard"),
            ("Синтез речи", "Настройки Text-to-Speech.", "open_text_to_speech"),
        ],
    ),
    (
        "Конфиденциальность и система",
        &[
            ("Местоположение", "Системные настройки геолокации.", "open_location"),
            ("Конфиденциальность", "Панель системной конфиденциальности.", "open_privacy"),
            ("Безопасность", "Защита устройства и системные параметры.", "open_security"),
            ("Дата и время", "Дата, время и часовой пояс.", "open_date_time"),
            ("Язык и регион", "Язык интерфейса и региональные параметры.", "open_language"),
            ("Аккаунты и синхронизация", "Учётные записи и синхронизация.", "open_accounts"),
            ("О телефоне", "Сведения об устройстве и версиях ПО.", "open_device_info"),
            ("Для разработчиков", "Developer options, если они уже включены.", "open_developer"),
            ("Системное обновление", "Страница обновления Android, если есть.", "open_system_update"),
            ("Поиск настроек", "Встроенный поиск системных настроек.", "open_app_search"),
            ("Пользовательский словарь", "Системный словарь ввода.", "open_user_dictionary"),
            ("Региональные настройки", "Региональные предпочтения Android.", "open_regional"),
            ("Печать", "Системные службы печати.", "open_print"),
        ],
    ),
];

impl NativeApp {
    fn new(cc: &eframe::CreationContext<'_>, state: Arc<State>) -> Self {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = egui::Color32::from_rgb(9, 16, 19);
        visuals.window_fill = egui::Color32::from_rgb(13, 23, 26);
        visuals.faint_bg_color = egui::Color32::from_rgb(12, 22, 25);
        visuals.extreme_bg_color = egui::Color32::from_rgb(5, 9, 11);
        visuals.selection.bg_fill = egui::Color32::from_rgb(25, 77, 65);
        visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(15, 34, 32);
        visuals.widgets.inactive.fg_stroke.color = egui::Color32::from_rgb(91, 231, 173);
        visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(22, 54, 49);
        visuals.widgets.hovered.fg_stroke.color = egui::Color32::from_rgb(125, 245, 196);
        visuals.widgets.active.bg_fill = egui::Color32::from_rgb(24, 76, 63);
        cc.egui_ctx.set_visuals(visuals);

        let (sender, receiver) = mpsc::channel();

        Self {
            state,
            sender,
            receiver,
            page: Page::Overview,
            busy: false,
            scanned_once: false,
            devices: Vec::new(),
            selected_serial: String::new(),
            connection_text: "НЕ ПРОВЕРЕНО".into(),
            adb_found: false,
            fastboot_found: false,
            fastboot_devices: String::new(),
            status_text: "Подключи телефон по USB и запусти сканирование.".into(),
            last_output: "Android Control запущен. Интерфейс работает как нативное приложение Windows.".into(),
            logs: vec!["[SYSTEM] Нативное окно Android Control запущено.".into()],
            settings_search: String::new(),
            catalog_search: String::new(),
            catalog_text: String::new(),
            confirmation: None,
        }
    }

    fn log(&mut self, message: impl Into<String>) {
        let timestamp = chrono_time();
        self.logs.push(format!("[{timestamp}] {}", message.into()));
        if self.logs.len() > 500 {
            let excess = self.logs.len() - 500;
            self.logs.drain(0..excess);
        }
    }

    fn start_scan(&mut self, ctx: &egui::Context) {
        if self.busy {
            return;
        }

        self.busy = true;
        self.scanned_once = true;
        self.status_text = "Сканирование ADB и Fastboot…".into();
        self.log("Сканирование USB");
        let state = Arc::clone(&self.state);
        let sender = self.sender.clone();
        let context = ctx.clone();

        thread::spawn(move || {
            let _ = sender.send(WorkerMessage::Status(status_json(&state)));
            context.request_repaint();
        });
    }

    fn start_action(&mut self, ctx: &egui::Context, action: String) {
        if self.busy {
            self.log("Операция пропущена: предыдущая команда ещё выполняется.");
            return;
        }

        let serial = self.selected_serial.clone();
        if action != "fastboot_audit"
            && action != "status"
            && (!valid_serial(&serial)
                || !self.devices.iter().any(|device| {
                    device.serial == serial && device.state == "device"
                }))
        {
            self.status_text = "Сначала выбери авторизованное ADB-устройство со статусом device.".into();
            self.log("Нет выбранного авторизованного ADB-устройства.");
            return;
        }

        self.busy = true;
        self.log(format!("Запуск {action}"));
        let state = Arc::clone(&self.state);
        let sender = self.sender.clone();
        let context = ctx.clone();

        thread::spawn(move || {
            let result = if action == "status" {
                status_json(&state)
            } else {
                run_action(&state, &action, &serial)
            };
            let _ = sender.send(WorkerMessage::Action(result));
            context.request_repaint();
        });
    }

    fn receive_worker_messages(&mut self) {
        while let Ok(message) = self.receiver.try_recv() {
            self.busy = false;
            match message {
                WorkerMessage::Status(value) => self.apply_status(value),
                WorkerMessage::Action(value) => {
                    if value.get("devices").is_some() && value.get("adbFound").is_some() {
                        self.apply_status(value);
                        continue;
                    }

                    if value.get("ok").and_then(Value::as_bool) == Some(true) {
                        let message = value
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("Операция завершена.")
                            .to_string();
                        self.last_output = message.clone();

                        if let Some(catalog) = message.strip_prefix("SETTINGS_CATALOG\n") {
                            self.catalog_text = catalog.to_string();
                            self.catalog_search.clear();
                            self.log("Каталог системных параметров загружен.");
                        } else {
                            self.log(message.clone());
                        }
                    } else {
                        let error = value
                            .get("error")
                            .and_then(Value::as_str)
                            .unwrap_or("Неизвестная ошибка")
                            .to_string();
                        self.last_output = format!("Ошибка: {error}");
                        self.log(format!("ОШИБКА: {error}"));
                    }
                }
            }
        }
    }

    fn apply_status(&mut self, value: Value) {
        self.adb_found = value.get("adbFound").and_then(Value::as_bool).unwrap_or(false);
        self.fastboot_found = value
            .get("fastbootFound")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        self.fastboot_devices = value
            .get("fastbootDevices")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        self.devices.clear();
        if let Some(devices) = value.get("devices").and_then(Value::as_array) {
            for device in devices {
                let serial = device.get("serial").and_then(Value::as_str).unwrap_or("");
                if serial.is_empty() {
                    continue;
                }
                self.devices.push(DeviceInfo {
                    serial: serial.to_string(),
                    state: device
                        .get("state")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown")
                        .to_string(),
                    model: device
                        .get("model")
                        .and_then(Value::as_str)
                        .unwrap_or("Android")
                        .to_string(),
                });
            }
        }

        if !self.devices.iter().any(|device| {
            device.serial == self.selected_serial && device.state == "device"
        }) {
            self.selected_serial.clear();
        }

        let authorized_serials = self.devices
            .iter()
            .filter(|device| device.state == "device")
            .map(|device| device.serial.clone())
            .collect::<Vec<_>>();

        // Auto-select only when exactly one authorized device is connected.
        // Multiple devices always require an explicit user choice.
        if self.selected_serial.is_empty() && authorized_serials.len() == 1 {
            self.selected_serial = authorized_serials[0].clone();
        }

        let authorized = authorized_serials.len();
        let unauthorized = self.devices.iter().filter(|device| device.state == "unauthorized").count();

        self.connection_text = if authorized > 0 {
            "ADB ПОДКЛЮЧЁН".into()
        } else if unauthorized > 0 {
            "НУЖНО ПОДТВЕРЖДЕНИЕ".into()
        } else if !self.fastboot_devices.trim().is_empty() {
            "FASTBOOT".into()
        } else {
            "НЕТ ПОДКЛЮЧЕНИЯ".into()
        };

        let adb_error = value.get("adbError").and_then(Value::as_str).unwrap_or("");
        let fastboot_error = value.get("fastbootError").and_then(Value::as_str).unwrap_or("");

        self.status_text = if authorized > 0 {
            if authorized == 1 {
                format!("Найден один авторизованный телефон: {}. Он выбран автоматически.", self.selected_serial)
            } else {
                format!("Найдено авторизованных ADB-устройств: {authorized}. Выбери нужное устройство вручную.")
            }
        } else if unauthorized > 0 {
            "Телефон обнаружен, но ADB не авторизован. Разблокируй телефон и подтверди RSA-запрос USB debugging.".into()
        } else if !self.fastboot_devices.trim().is_empty() {
            "Устройство обнаружено в Fastboot. Можно выполнить аудит в разделе «Диагностика».".into()
        } else if !adb_error.is_empty() {
            format!("ADB не смог проверить подключение: {adb_error}")
        } else if !fastboot_error.is_empty() {
            format!("Не удалось проверить Fastboot: {fastboot_error}")
        } else {
            "Телефон пока не обнаружен. Проверь USB-кабель и включи USB debugging, если телефон доступен.".into()
        };

        self.last_output = self.status_text.clone();
        self.log(format!(
            "Сканирование завершено: ADB {}, Fastboot {}.",
            self.devices.len(),
            if self.fastboot_devices.trim().is_empty() { "нет устройств" } else { "обнаружено" }
        ));
    }

    fn draw_overview(&mut self, ui: &mut egui::Ui) -> Option<String> {
        ui.heading("Панель устройства");
        ui.label("Подключение, базовая информация и быстрые действия.");
        ui.add_space(12.0);
        let mut action = None;

        ui.horizontal_wrapped(|ui| {
            ui.label(format!("ADB: {}", if self.adb_found { "встроен" } else { "недоступен" }));
            ui.separator();
            ui.label(format!("Fastboot: {}", if self.fastboot_found { "встроен" } else { "недоступен" }));
            ui.separator();
            ui.label(format!("Статус: {}", self.connection_text));
        });

        ui.add_space(8.0);
        ui.group(|ui| {
            ui.label(&self.status_text);
            if let Some(device) = self.devices.iter().find(|device| device.serial == self.selected_serial) {
                ui.label(format!("Выбрано: {} · {} · {}", device.model, device.serial, device.state));
            }
            ui.label("Выбор телефона доступен в верхней панели на всех страницах. Для управления требуется статус ADB: device.");
        });

        ui.add_space(10.0);
        ui.columns(3, |columns| {
            columns[0].group(|ui| {
                ui.strong("Сведения об устройстве");
                ui.label("Модель, производитель, версия Android и API.");
                if ui.add_enabled(!self.busy, egui::Button::new("Собрать сведения")).clicked() {
                    action = Some("device_info".to_string());
                }
            });
            columns[1].group(|ui| {
                ui.strong("Аудит защиты");
                ui.label("Verified Boot, загрузчик и шифрование — только чтение.");
                if ui.add_enabled(!self.busy, egui::Button::new("Проверить защиту")).clicked() {
                    action = Some("security_audit".to_string());
                }
            });
            columns[2].group(|ui| {
                ui.strong("Приложения");
                ui.label("Список сторонних установленных пакетов.");
                if ui.add_enabled(!self.busy, egui::Button::new("Список приложений")).clicked() {
                    action = Some("apps".to_string());
                }
            });
        });

        ui.add_space(12.0);
        ui.heading("Быстрые переключатели");
        ui.label("Команды могут быть ограничены производителем или версией Android.");
        for (label, on, off) in [
            ("Wi-Fi", "wifi_on", "wifi_off"),
            ("Мобильные данные", "data_on", "data_off"),
            ("Bluetooth", "bluetooth_on", "bluetooth_off"),
            ("NFC", "nfc_on", "nfc_off"),
            ("Автоповорот", "rotation_on", "rotation_off"),
            ("Экран при зарядке", "screen_stay_on", "screen_normal"),
        ] {
            ui.horizontal(|ui| {
                ui.label(label);
                if ui.add_enabled(!self.busy, egui::Button::new("ВКЛ")).clicked() {
                    action = Some(on.to_string());
                }
                if ui.add_enabled(!self.busy, egui::Button::new("ВЫКЛ")).clicked() {
                    action = Some(off.to_string());
                }
            });
        }

        ui.add_space(10.0);
        ui.heading("Результат последней операции");
        ui.add(
            egui::TextEdit::multiline(&mut self.last_output)
                .desired_rows(5)
                .desired_width(f32::INFINITY)
                .interactive(false),
        );
        action
    }

    fn draw_phone_settings(&mut self, ui: &mut egui::Ui) -> Option<String> {
        let mut action = None;

        ui.group(|ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.strong("Поиск по настройкам");
                    ui.label(
                        egui::RichText::new("Найди нужный системный раздел по названию или описанию.")
                            .size(10.0)
                            .color(egui::Color32::from_rgb(132, 157, 154)),
                    );
                });
            });
            ui.add_space(6.0);
            let search_width = ui.available_width();
            ui.add_sized(
                [search_width, 34.0],
                egui::TextEdit::singleline(&mut self.settings_search)
                    .hint_text("Например: батарея, уведомления, разрешения, APN…"),
            );
            ui.label(
                egui::RichText::new("Некоторые разделы скрыты производителем или отсутствуют в этой версии Android.")
                    .size(9.5)
                    .color(egui::Color32::from_rgb(132, 157, 154)),
            );
        });

        let query = self.settings_search.to_lowercase();

        for (group_index, (group, items)) in SETTING_GROUPS.iter().enumerate() {
            let matching = items
                .iter()
                .filter(|(title, description, _)| {
                    query.is_empty()
                        || title.to_lowercase().contains(&query)
                        || description.to_lowercase().contains(&query)
                })
                .count();

            if matching == 0 {
                continue;
            }

            egui::CollapsingHeader::new(format!("{group}   ·   {matching}"))
                .id_salt(("settings_category", group_index))
                .default_open(true)
                .show(ui, |ui| {
                    egui::Grid::new(("settings_cards", group_index))
                        .num_columns(2)
                        .spacing(egui::vec2(10.0, 8.0))
                        .show(ui, |ui| {
                            let mut visible_count = 0usize;

                            for (title, description, item_action) in *items {
                                if !query.is_empty()
                                    && !title.to_lowercase().contains(&query)
                                    && !description.to_lowercase().contains(&query)
                                {
                                    continue;
                                }

                                ui.group(|ui| {
                                    ui.set_min_width(230.0);
                                    ui.horizontal(|ui| {
                                        ui.vertical(|ui| {
                                            ui.strong(*title);
                                            ui.label(
                                                egui::RichText::new(*description)
                                                    .size(9.5)
                                                    .color(egui::Color32::from_rgb(132, 157, 154)),
                                            );
                                        });
                                    });
                                    ui.add_space(3.0);
                                    if ui
                                        .add_enabled(!self.busy, egui::Button::new("Открыть раздел  →"))
                                        .clicked()
                                    {
                                        action = Some((*item_action).to_string());
                                    }
                                });

                                visible_count += 1;
                                if visible_count % 2 == 0 {
                                    ui.end_row();
                                }
                            }

                            if visible_count % 2 == 1 {
                                ui.label("");
                                ui.end_row();
                            }
                        });
                });
        }

        ui.add_space(8.0);
        ui.group(|ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.strong("Системный каталог");
                    ui.label(
                        egui::RichText::new("Поиск имён параметров Android в System, Secure и Global.")
                            .size(9.5)
                            .color(egui::Color32::from_rgb(132, 157, 154)),
                    );
                });
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!self.busy, egui::Button::new("⌕  Сканировать параметры"))
                    .clicked()
                {
                    action = Some("settings_catalog".to_string());
                }
                let search_width = (ui.available_width() - 8.0).max(120.0);
                ui.add_sized(
                    [search_width, 30.0],
                    egui::TextEdit::singleline(&mut self.catalog_search)
                        .hint_text("Фильтр найденных ключей…"),
                );
            });
            ui.label(
                egui::RichText::new("Android временно возвращает пары ключ=значение; приложение отбрасывает значения и показывает только имена ключей.")
                    .size(9.0)
                    .color(egui::Color32::from_rgb(132, 157, 154)),
            );

            if self.catalog_text.is_empty() {
                ui.label("Каталог ещё не сканировался.");
            } else {
                let search = self.catalog_search.to_lowercase();
                egui::ScrollArea::vertical()
                    .max_height(190.0)
                    .show(ui, |ui| {
                        for line in self.catalog_text.lines() {
                            if search.is_empty() || line.to_lowercase().contains(&search) {
                                ui.monospace(line);
                            }
                        }
                    });
            }
        });

        action
    }

    fn draw_diagnostics(&mut self, ui: &mut egui::Ui) -> Option<String> {
        ui.heading("Диагностика и аудит");
        ui.label("Техническая информация о собственном устройстве.");
        ui.add_space(10.0);

        let mut action = None;
        for (title, description, key) in [
            ("Состояние Android", "Модель, версия ОС, API и производитель.", "device_info"),
            ("Проверка Verified Boot", "Чтение системных свойств защиты.", "security_audit"),
            ("Список сторонних APK", "Показать package names приложений пользователя.", "apps"),
            ("Fastboot audit", "Прочитать product и unlocked status, если устройство в Fastboot.", "fastboot_audit"),
        ] {
            ui.group(|ui| {
                ui.strong(title);
                ui.label(description);
                if ui.add_enabled(!self.busy, egui::Button::new("Запустить")).clicked() {
                    action = Some(key.to_string());
                }
            });
            ui.add_space(5.0);
        }

        ui.add_space(10.0);
        ui.heading("Результат");
        ui.add(
            egui::TextEdit::multiline(&mut self.last_output)
                .desired_rows(12)
                .desired_width(f32::INFINITY)
                .interactive(false),
        );
        action
    }

    fn draw_recovery(&mut self, ui: &mut egui::Ui) {
        ui.heading("Восстановление доступа");
        ui.label("Официальные пути восстановления устройства и аккаунта.");
        ui.add_space(8.0);
        ui.group(|ui| {
            ui.strong("Важно");
            ui.label("Если USB-отладка не была включена заранее и ПК не был авторизован, ADB не сможет управлять заблокированным телефоном.");
            ui.label("Сброс устройства удаляет локальные данные. После сброса может потребоваться Google-аккаунт, который ранее был добавлен на телефон.");
        });

        ui.add_space(10.0);
        ui.hyperlink_to(
            "Восстановление Google-аккаунта",
            "https://accounts.google.com/signin/recovery",
        );
        ui.hyperlink_to("Google Find Hub", "https://www.google.com/android/find/");
        ui.hyperlink_to("Справка Android", "https://support.google.com/android/");

        ui.add_space(16.0);
        ui.heading("Режимы обслуживания");
        ui.label("Эти действия перезагружают авторизованное устройство. Они не снимают пароль и не стирают данные.");
        if ui.add_enabled(!self.busy, egui::Button::new("Перезагрузить в Recovery")).clicked() {
            self.confirmation = Some((
                "recovery".into(),
                "Подтвердить Recovery".into(),
                "Перезагрузить телефон в Android Recovery? Не выбирай factory reset, если не согласен потерять данные.".into(),
            ));
        }
        if ui.add_enabled(!self.busy, egui::Button::new("Перезагрузить в Bootloader")).clicked() {
            self.confirmation = Some((
                "bootloader".into(),
                "Подтвердить Bootloader".into(),
                "Перезагрузить телефон в Bootloader/Fastboot?".into(),
            ));
        }

        ui.add_space(12.0);
        ui.group(|ui| {
            ui.strong("Ограничения программы");
            ui.label("Программа не показывает забытый экранный PIN, не отключает FRP и не расшифровывает данные. Не вводи PIN или пароль Google в AndroidControl.");
        });
    }

    fn draw_logs(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Журнал операций");
            if ui.button("Очистить").clicked() {
                self.logs.clear();
            }
        });
        egui::ScrollArea::vertical().stick_to_bottom(true).show(ui, |ui| {
            for entry in &self.logs {
                ui.monospace(entry);
            }
        });
    }

    fn draw_confirmation(&mut self, ctx: &egui::Context) -> Option<String> {
        let Some((action, title, body)) = self.confirmation.clone() else {
            return None;
        };

        let mut confirmed = false;
        let mut cancelled = false;
        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.label(body);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Подтвердить").clicked() {
                        confirmed = true;
                    }
                    if ui.button("Отмена").clicked() {
                        cancelled = true;
                    }
                });
            });

        if confirmed {
            self.confirmation = None;
            Some(action)
        } else {
            if cancelled {
                self.confirmation = None;
            }
            None
        }
    }
}

impl eframe::App for NativeApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.receive_worker_messages();

        if !self.scanned_once {
            self.start_scan(&ctx);
        }

        let mut action = None;
        ui.spacing_mut().item_spacing = egui::vec2(10.0, 10.0);

        ui.vertical(|ui| {
            // Compact application header.
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.heading(egui::RichText::new("AndroidControl").size(23.0).strong());
                        ui.label(
                            egui::RichText::new("ANDROID DEVICE SERVICE DESK")
                                .size(10.0)
                                .color(egui::Color32::from_rgb(113, 163, 153)),
                        );
                    });

                    ui.with_layout(
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            if ui
                                .add_enabled(!self.busy, egui::Button::new("⟳  Сканировать USB"))
                                .clicked()
                            {
                                self.start_scan(&ctx);
                            }

                            let selected_device = if self.selected_serial.is_empty() {
                                "Не выбрано".to_string()
                            } else {
                                self.devices
                                    .iter()
                                    .find(|device| device.serial == self.selected_serial)
                                    .map(|device| format!("{} · {}", device.model, device.serial))
                                    .unwrap_or_else(|| "Устройство отключено".to_string())
                            };

                            egui::ComboBox::from_id_salt("global_device_picker")
                                .width(230.0)
                                .selected_text(selected_device)
                                .show_ui(ui, |ui| {
                                    for device in &self.devices {
                                        let label = format!(
                                            "{} · {} · {}",
                                            device.model, device.serial, device.state
                                        );
                                        ui.selectable_value(
                                            &mut self.selected_serial,
                                            device.serial.clone(),
                                            label,
                                        );
                                    }
                                });

                            ui.label("Устройство");

                            let status_color = if self.busy {
                                egui::Color32::from_rgb(238, 190, 92)
                            } else if self.connection_text == "ADB ПОДКЛЮЧЁН" {
                                egui::Color32::from_rgb(91, 220, 160)
                            } else {
                                egui::Color32::from_rgb(150, 164, 170)
                            };
                            ui.label(egui::RichText::new(
                                if self.busy { "●  ВЫПОЛНЯЕТСЯ" } else { self.connection_text.as_str() }
                            ).strong().color(status_color));
                        },
                    );
                });
            });

            let content_height = ui.available_height();
            ui.horizontal(|ui| {
                // Sidebar navigation.
                ui.allocate_ui_with_layout(
                    egui::vec2(226.0, content_height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.group(|ui| {
                            ui.set_min_width(204.0);
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new("РАБОЧЕЕ ПРОСТРАНСТВО")
                                    .size(10.0)
                                    .strong()
                                    .color(egui::Color32::from_rgb(113, 163, 153)),
                            );
                            ui.add_space(8.0);

                            let nav_items = [
                                (Page::Overview, "▦", "Обзор", "Состояние и быстрые действия"),
                                (Page::PhoneSettings, "☷", "Настройки телефона", "Разделы Android и поиск"),
                                (Page::Diagnostics, "⌕", "Диагностика", "Сведения и аудит защиты"),
                                (Page::Recovery, "↻", "Восстановление", "Recovery и bootloader"),
                                (Page::Logs, "≡", "Журнал", "История операций"),
                            ];

                            for (page, symbol, label, hint) in nav_items {
                                let selected = self.page == page;
                                let fill = if selected {
                                    egui::Color32::from_rgb(23, 58, 52)
                                } else {
                                    egui::Color32::from_rgb(12, 24, 25)
                                };
                                let stroke = if selected {
                                    egui::Stroke::new(
                                        1.0,
                                        egui::Color32::from_rgb(54, 139, 111),
                                    )
                                } else {
                                    egui::Stroke::new(
                                        1.0,
                                        egui::Color32::from_rgb(25, 45, 45),
                                    )
                                };

                                let nav_width = ui.available_width();
                                let response = ui.add_sized(
                                    [nav_width, 48.0],
                                    egui::Button::new(
                                        egui::RichText::new(format!("{symbol}   {label}"))
                                            .size(13.0)
                                            .strong()
                                            .color(if selected {
                                                egui::Color32::from_rgb(144, 245, 196)
                                            } else {
                                                egui::Color32::from_rgb(218, 229, 227)
                                            }),
                                    )
                                    .fill(fill)
                                    .stroke(stroke),
                                );
                                if response.clicked() {
                                    self.page = page;
                                }
                                ui.label(
                                    egui::RichText::new(hint)
                                        .size(9.5)
                                        .color(egui::Color32::from_rgb(122, 143, 143)),
                                );
                                ui.add_space(4.0);
                            }

                            ui.add_space(8.0);
                            ui.separator();
                            ui.label(
                                egui::RichText::new("ПОДКЛЮЧЕНИЕ")
                                    .size(10.0)
                                    .strong()
                                    .color(egui::Color32::from_rgb(113, 163, 153)),
                            );
                            ui.label(if self.adb_found { "●  ADB готов" } else { "○  ADB недоступен" });
                            ui.label(if self.fastboot_found { "●  Fastboot готов" } else { "○  Fastboot недоступен" });

                            ui.with_layout(
                                egui::Layout::bottom_up(egui::Align::Min),
                                |ui| {
                                    ui.label(
                                        egui::RichText::new("Нативное приложение Windows")
                                            .size(9.0)
                                            .color(egui::Color32::from_rgb(100, 122, 122)),
                                    );
                                    ui.label(
                                        egui::RichText::new(format!("Версия {}", APP_VERSION.trim()))
                                            .size(9.0)
                                            .color(egui::Color32::from_rgb(100, 122, 122)),
                                    );
                                },
                            );
                        });
                    },
                );

                ui.separator();

                let main_size = ui.available_size();
                ui.allocate_ui_with_layout(
                    main_size,
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        let (section_title, section_hint) = match self.page {
                            Page::Overview => ("Обзор устройства", "Подключение, информация и быстрые переключатели"),
                            Page::PhoneSettings => ("Настройки телефона", "Системные разделы Android и каталог параметров"),
                            Page::Diagnostics => ("Диагностика", "Проверка устройства и состояния безопасности"),
                            Page::Recovery => ("Восстановление", "Штатные режимы обслуживания устройства"),
                            Page::Logs => ("Журнал операций", "История действий и результаты команд"),
                        };

                        ui.group(|ui| {
                            ui.heading(egui::RichText::new(section_title).size(19.0).strong());
                            ui.label(
                                egui::RichText::new(section_hint)
                                    .size(10.0)
                                    .color(egui::Color32::from_rgb(132, 157, 154)),
                            );
                        });

                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                action = match self.page {
                                    Page::Overview => self.draw_overview(ui),
                                    Page::PhoneSettings => self.draw_phone_settings(ui),
                                    Page::Diagnostics => self.draw_diagnostics(ui),
                                    Page::Recovery => {
                                        self.draw_recovery(ui);
                                        None
                                    }
                                    Page::Logs => {
                                        self.draw_logs(ui);
                                        None
                                    }
                                };
                            });
                    },
                );
            });
        });

        if let Some(confirmed_action) = self.draw_confirmation(&ctx) {
            action = Some(confirmed_action);
        }

        if let Some(action) = action {
            self.start_action(&ctx, action);
        }

        if self.busy {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}

fn main() {
    if let Err(error) = run() {
        show_error(&format!("Android Control не удалось запустить.\n\n{error}"));
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let token = random_token()?;
    let temp_dir = env::temp_dir().join(format!("AndroidControl-{token}"));
    fs::create_dir(&temp_dir)?;
    let adb_server_port = allocate_adb_server_port()?;
    let adb_path = temp_dir.join("adb.exe");
    let temp_cleanup = TempDirectory {
        path: temp_dir.clone(),
        adb: adb_path.clone(),
        adb_server_port,
    };

    write_embedded(&adb_path, include_bytes!("../platform-tools/adb.exe"))?;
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
        adb: Some(adb_path),
        fastboot: Some(temp_dir.join("fastboot.exe")),
        adb_server_port,
        _temp_dir: temp_cleanup,
    });

    let native_options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport: egui::ViewportBuilder::default()
            .with_title("Android Control // Recovery Lab")
            .with_inner_size([1120.0, 800.0])
            .with_min_inner_size([820.0, 620.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Android Control",
        native_options,
        Box::new(move |cc| Ok(Box::new(NativeApp::new(cc, Arc::clone(&state))))),
    )?;

    Ok(())
}

fn allocate_adb_server_port() -> std::io::Result<u16> {
    // Let the OS choose an available localhost port so this app does not
    // interfere with ADB servers used by Android Studio or other tools.
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    drop(listener);
    Ok(port)
}

fn write_embedded(path: &PathBuf, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)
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
    Err("Android Control предназначен для Windows.".into())
}

fn chrono_time() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default();
    let day_seconds = seconds % 86_400;
    format!(
        "{:02}:{:02}:{:02}",
        day_seconds / 3_600,
        (day_seconds % 3_600) / 60,
        day_seconds % 60
    )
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
    capture_with_env(path, args, None)
}

fn capture_with_env(
    path: &PathBuf,
    args: &[&str],
    adb_server_port: Option<u16>,
) -> Result<String, String> {
    let mut command = Command::new(path);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if let Some(port) = adb_server_port {
        command.env_remove("ADB_SERVER_SOCKET");
        command.env("ADB_SERVER_PORT", port.to_string());
    }

    if let Some(directory) = path.parent() {
        command.current_dir(directory);
    }

    let mut child = command.spawn().map_err(|error| error.to_string())?;
    let stdout = child.stdout.take().ok_or("Не удалось открыть stdout процесса.")?;
    let stderr = child.stderr.take().ok_or("Не удалось открыть stderr процесса.")?;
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

fn parse_settings_keys(output: &str, namespace: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| {
            let (key, _value) = line.split_once('=')?;
            let key = key.trim();
            if key.is_empty()
                || key.len() > 160
                || !key.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || b"._-".contains(&byte)
                })
            {
                return None;
            }
            Some(format!("[{namespace}] {key}"))
        })
        .collect()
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
        Some(path) => match capture_with_env(path, &["devices", "-l"], Some(state.adb_server_port)) {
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
    capture_with_env(path, &command_args, Some(state.adb_server_port))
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
        "open_developer" => "android.settings.APPLICATION_DEVELOPMENT_SETTINGS",
        "open_vpn" => "android.settings.VPN_SETTINGS",
        "open_cast" => "android.settings.CAST_SETTINGS",
        "open_print" => "android.settings.ACTION_PRINT_SETTINGS",
        "open_keyboard" => "android.settings.INPUT_METHOD_SETTINGS",
        "open_text_to_speech" => "android.settings.TTS_SETTINGS",
        "open_user_dictionary" => "android.settings.USER_DICTIONARY_SETTINGS",
        "open_regional" => "android.settings.REGIONAL_PREFERENCES_SETTINGS",
        "open_system_update" => "android.settings.SYSTEM_UPDATE_SETTINGS",
        "open_app_search" => "android.settings.APP_SEARCH_SETTINGS",
        _ => return None,
    })
}

fn open_settings(state: &State, serial: &str, action: &str) -> Result<String, String> {
    let intent = setting_intent(action).ok_or_else(|| "Неизвестный раздел настроек.".to_string())?;
    adb(state, serial, &["shell", "am", "start", "-a", intent]).map(|output| {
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
                keys.extend(parse_settings_keys(&output, namespace));
            }
            keys.sort_unstable();
            keys.dedup();
            Ok(format!(
                "SETTINGS_CATALOG\nНайдено параметров: {}\n\n{}",
                keys.len(),
                keys.join("\n")
            ))
        })(),
        "apps" => adb(state, serial, &["shell", "pm", "list", "packages", "-3"]),
        setting_action if setting_intent(setting_action).is_some() => {
            open_settings(state, serial, setting_action)
        }
        "wifi_on" => adb(state, serial, &["shell", "svc", "wifi", "enable"]),
        "wifi_off" => adb(state, serial, &["shell", "svc", "wifi", "disable"]),
        "data_on" => adb(state, serial, &["shell", "svc", "data", "enable"]),
        "data_off" => adb(state, serial, &["shell", "svc", "data", "disable"]),
        "bluetooth_on" => adb(state, serial, &["shell", "cmd", "bluetooth_manager", "enable"]),
        "bluetooth_off" => adb(state, serial, &["shell", "cmd", "bluetooth_manager", "disable"]),
        "nfc_on" => adb(state, serial, &["shell", "svc", "nfc", "enable"]),
        "nfc_off" => adb(state, serial, &["shell", "svc", "nfc", "disable"]),
        "rotation_on" => adb(state, serial, &["shell", "settings", "put", "system", "accelerometer_rotation", "1"]),
        "rotation_off" => adb(state, serial, &["shell", "settings", "put", "system", "accelerometer_rotation", "0"]),
        "screen_stay_on" => adb(state, serial, &["shell", "settings", "put", "global", "stay_on_while_plugged_in", "7"]),
        "screen_normal" => adb(state, serial, &["shell", "settings", "put", "global", "stay_on_while_plugged_in", "0"]),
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
                        [] => Err("Fastboot-устройство не обнаружено. Перейди в bootloader и повтори.".into()),
                        [device_serial] if valid_serial(device_serial) => {
                            let product = capture(path, &["-s", device_serial, "getvar", "product"])
                                .unwrap_or_else(|error| error);
                            let unlocked = capture(path, &["-s", device_serial, "getvar", "unlocked"])
                                .unwrap_or_else(|error| error);
                            Ok(format!(
                                "Fastboot device: {device_serial}\n\nProduct:\n{product}\n\nUnlocked:\n{unlocked}\n\nТолько чтение."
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


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serial_validation_rejects_shell_metacharacters() {
        assert!(valid_serial("ABC123"));
        assert!(valid_serial("192.168.1.20:5555"));
        assert!(!valid_serial(""));
        assert!(!valid_serial("phone;reboot"));
        assert!(!valid_serial("serial with spaces"));
        assert!(!valid_serial("../adb"));
        assert!(!valid_serial(&"A".repeat(129)));
    }

    #[test]
    fn adb_device_parser_reads_authorization_and_model() {
        let output = concat!(
            "List of devices attached\n",
            "ABC123 device product:generic model:TECNO_BG6 device:BG6 transport_id:1\n",
            "DEF456 unauthorized usb:1-1\n",
            "GHI789 offline usb:1-2\n",
        );
        let parsed = devices(output);
        let rows = parsed.as_array().expect("device list should be an array");
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["serial"], "ABC123");
        assert_eq!(rows[0]["state"], "device");
        assert_eq!(rows[0]["model"], "TECNO_BG6");
        assert_eq!(rows[1]["state"], "unauthorized");
        assert_eq!(rows[2]["state"], "offline");
    }

    #[test]
    fn settings_catalog_discards_values_and_rejects_bad_keys() {
        let output = concat!(
            "screen_brightness=120\n",
            "device_name=Private Phone Name\n",
            "invalid key=ignored\n",
            "=empty-key\n",
            "valid.key_2=anything=else\n",
        );
        let keys = parse_settings_keys(output, "system");
        let expected = vec![
            "[system] screen_brightness".to_string(),
            "[system] device_name".to_string(),
            "[system] valid.key_2".to_string(),
        ];
        assert_eq!(keys, expected);
        assert!(!keys.iter().any(|key| key.contains("Private Phone Name")));
    }

    #[test]
    fn every_settings_shortcut_has_a_supported_intent_mapping() {
        for (_group, items) in SETTING_GROUPS {
            for (_title, _description, action) in *items {
                assert!(
                    setting_intent(action).is_some(),
                    "missing Android intent mapping for {action}"
                );
            }
        }
    }

    #[test]
    fn unknown_settings_actions_are_rejected() {
        assert!(setting_intent("open_wifi").is_some());
        assert!(setting_intent("open_not_a_real_page").is_none());
    }
}
