#![windows_subsystem = "windows"]
use std::{env, fs, path::PathBuf, process::Command, sync::Arc};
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

struct State {
    adb: Option<PathBuf>,
    fastboot: Option<PathBuf>,
    _temp_dir: PathBuf,
}

impl Drop for State {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self._temp_dir);
    }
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
        show_error(&format!("Android Control не удалось запустить.\n\n{error}\n\nДля встроенного окна требуется Microsoft Edge WebView2 Runtime."));
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let token = random_token();
    let temp_dir = env::temp_dir().join(format!("AndroidControl-{}", token));
    fs::create_dir_all(&temp_dir)?;

    fs::write(temp_dir.join("adb.exe"), include_bytes!("../platform-tools/adb.exe"))?;
    fs::write(temp_dir.join("fastboot.exe"), include_bytes!("../platform-tools/fastboot.exe"))?;
    fs::write(temp_dir.join("AdbWinApi.dll"), include_bytes!("../platform-tools/AdbWinApi.dll"))?;
    fs::write(temp_dir.join("AdbWinUsbApi.dll"), include_bytes!("../platform-tools/AdbWinUsbApi.dll"))?;

    let state = Arc::new(State {
        adb: Some(temp_dir.join("adb.exe")),
        fastboot: Some(temp_dir.join("fastboot.exe")),
        _temp_dir: temp_dir,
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
            .with_devtools(false)
            .with_ipc_handler(move |request| {
                let message = request.body();
                let parsed: Result<Value, _> = serde_json::from_str(message);
                let result = match parsed {
                    Ok(value) => dispatch(&state, &value),
                    Err(error) => json!({"ok": false, "error": format!("Некорректный запрос интерфейса: {error}")}),
                };
                let payload = serde_json::to_string(&result).unwrap_or_else(|_| "{}".to_string());
                let script = format!("window.__nativeResult({payload});");
                let _ = proxy.send_event(UserEvent::RunScript(script));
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

fn dispatch(state: &State, message: &Value) -> Value {
    let action = message.get("action").and_then(Value::as_str).unwrap_or("");
    let serial = message.get("serial").and_then(Value::as_str).unwrap_or("");
    if action == "status" {
        return serde_json::from_str(&status_json(state))
            .unwrap_or_else(|_| json!({"ok": false, "error": "Не удалось получить статус устройств"}));
    }
    serde_json::from_str(&run_action(state, action, serial))
        .unwrap_or_else(|_| json!({"ok": false, "error": "Не удалось разобрать результат команды"}))
}

#[cfg(windows)]
fn show_error(message: &str) {
    use std::os::windows::ffi::OsStrExt;
    let title: Vec<u16> = std::ffi::OsStr::new("Android Control").encode_wide().chain(Some(0)).collect();
    let body: Vec<u16> = std::ffi::OsStr::new(message).encode_wide().chain(Some(0)).collect();
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hwnd: isize, text: *const u16, caption: *const u16, flags: u32) -> i32;
    }
    unsafe { MessageBoxW(0, body.as_ptr(), title.as_ptr(), 0x10); }
}

#[cfg(not(windows))]
fn show_error(message: &str) {
    eprintln!("{message}");
}

fn random_token() -> String {
    let mut bytes = [0u8; 32];
    #[link(name = "advapi32")]
    extern "system" {
        fn SystemFunction036(buffer: *mut u8, length: u32) -> u8;
    }
    let ok = unsafe { SystemFunction036(bytes.as_mut_ptr(), bytes.len() as u32) };
    if ok == 0 {
        return format!("{:?}-{}", std::time::SystemTime::now(), std::process::id())
            .bytes().map(|b| format!("{b:02x}")).collect();
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn find_tool(base:&PathBuf,name:&str)->Option<PathBuf>{
    let p=base.join("platform-tools").join(name); if p.exists(){return Some(p)}
    for d in env::split_paths(&env::var_os("PATH")?){let p=d.join(name);if p.exists(){return Some(p)}}
    None
}
fn esc(s:&str)->String{s.chars().map(|c|match c{'"'=>"\\\"".into(),'\\'=>"\\\\".into(),'\n'=>"\\n".into(),'\r'=>"\\r".into(),'\t'=>"\\t".into(),x if x.is_control()=>" ".into(),x=>x.to_string()}).collect()}
fn capture(p:&PathBuf,args:&[&str])->Result<String,String>{let mut cmd=Command::new(p);cmd.args(args);if let Some(dir)=p.parent(){cmd.current_dir(dir);}let x=cmd.output().map_err(|e|e.to_string())?;let a=String::from_utf8_lossy(&x.stdout);let b=String::from_utf8_lossy(&x.stderr);let all=format!("{}{}",a,if b.is_empty(){String::new()}else{format!("\n{b}")});if x.status.success(){Ok(all.trim().into())}else{Err(if all.trim().is_empty(){format!("Process exit: {}",x.status)}else{all.trim().into()})}}
fn devices(out:&str)->String{let mut v=Vec::new();for l in out.lines().skip(1){let p:Vec<&str>=l.split_whitespace().collect();if p.len()>=2{let m=p.iter().find_map(|x|x.strip_prefix("model:")).unwrap_or("Android");v.push(format!(r#"{{"serial":"{}","state":"{}","model":"{}"}}"#,esc(p[0]),esc(p[1]),esc(m)))}}format!("[{}]",v.join(","))}
fn status_json(s:&State)->String{let a=s.adb.as_ref().and_then(|p|capture(p,&["devices","-l"]).ok()).unwrap_or_default();let f=s.fastboot.as_ref().and_then(|p|capture(p,&["devices"]).ok()).unwrap_or_default();format!(r#"{{"adbFound":{},"fastbootFound":{},"devices":{},"fastbootDevices":"{}"}}"#,s.adb.is_some(),s.fastboot.is_some(),devices(&a),esc(&f))}
fn valid_serial(s:&str)->bool{!s.is_empty()&&s.len()<=128&&s.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'.'||b==b'_'||b==b':'||b==b'-')}
fn adb(s:&State,serial:&str,args:&[&str])->Result<String,String>{if !valid_serial(serial){return Err("Выбери ADB-устройство из списка.".into())}let p=s.adb.as_ref().ok_or("adb.exe не найден рядом с программой или в PATH.")?;let mut a=vec!["-s",serial];a.extend_from_slice(args);capture(p,&a)}
fn err(s:&str)->String{format!(r#"{{"ok":false,"error":"{}"}}"#,esc(s))}
fn run_action(s:&State,a:&str,serial:&str)->String{
    let result:Result<String,String>=match a{
        "device_info"|"security_audit"=>{
            let props:&[(&str,&str)]=if a=="device_info"{&[("Производитель","ro.product.manufacturer"),("Модель","ro.product.model"),("Устройство","ro.product.device"),("Android","ro.build.version.release"),("API","ro.build.version.sdk")]}else{&[("Загрузчик locked","ro.boot.flash.locked"),("Verified Boot","ro.boot.verifiedbootstate"),("VBMeta device state","ro.boot.vbmeta.device_state"),("OEM unlock supported","ro.oem_unlock_supported"),("Шифрование","ro.crypto.state")]};
            let mut rows=Vec::new();for(label,key)in props{match adb(s,serial,&["shell","getprop",key]){Ok(v)=>rows.push(format!("{label}: {}",if v.is_empty(){"нет значения"}else{&v})),Err(e)=>return err(&e)}}
            if a=="security_audit"{rows.push("Только чтение: защита не изменялась.".into())}Ok(rows.join("\n"))
        },
        "apps"=>adb(s,serial,&["shell","pm","list","packages","-3"]),
        "wifi_on"=>adb(s,serial,&["shell","svc","wifi","enable"]),
        "wifi_off"=>adb(s,serial,&["shell","svc","wifi","disable"]),
        "data_on"=>adb(s,serial,&["shell","svc","data","enable"]),
        "data_off"=>adb(s,serial,&["shell","svc","data","disable"]),
        "bluetooth_on"=>adb(s,serial,&["shell","cmd","bluetooth_manager","enable"]),
        "bluetooth_off"=>adb(s,serial,&["shell","cmd","bluetooth_manager","disable"]),
        "nfc_on"=>adb(s,serial,&["shell","svc","nfc","enable"]),
        "nfc_off"=>adb(s,serial,&["shell","svc","nfc","disable"]),
        "rotation_on"=>adb(s,serial,&["shell","settings","put","system","accelerometer_rotation","1"]),
        "rotation_off"=>adb(s,serial,&["shell","settings","put","system","accelerometer_rotation","0"]),
        "screen_stay_on"=>adb(s,serial,&["shell","settings","put","global","stay_on_while_plugged_in","7"]),
        "screen_normal"=>adb(s,serial,&["shell","settings","put","global","stay_on_while_plugged_in","0"]),
        "open_wifi"=>adb(s,serial,&["shell","am","start","-a","android.settings.WIFI_SETTINGS"]),
        "open_bluetooth"=>adb(s,serial,&["shell","am","start","-a","android.settings.BLUETOOTH_SETTINGS"]),
        "open_nfc"=>adb(s,serial,&["shell","am","start","-a","android.settings.NFC_SETTINGS"]),
        "open_developer"=>adb(s,serial,&["shell","am","start","-a","android.settings.APPLICATION_DEVELOPMENT_SETTINGS"]),
        "open_security"=>adb(s,serial,&["shell","am","start","-a","android.settings.SECURITY_SETTINGS"]),
        "open_apps"=>adb(s,serial,&["shell","am","start","-a","android.settings.APPLICATION_SETTINGS"]),
        "recovery"=>adb(s,serial,&["reboot","recovery"]).map(|_|"Перезагрузка в Recovery запрошена. Сброс данных не выполнялся.".into()),
        "bootloader"=>adb(s,serial,&["reboot","bootloader"]).map(|_|"Перезагрузка в Bootloader запрошена. Unlock/flash/erase не выполнялись.".into()),
        "fastboot_audit"=>{
            match s.fastboot.as_ref() {
                None => Err("fastboot.exe не найден.".into()),
                Some(p) => {
                    let ds=capture(p,&["devices"]).unwrap_or_default();
                    if ds.trim().is_empty() { Err("Fastboot-устройство не обнаружено. Перейдите в bootloader и повторите.".into()) }
                    else {
                        let prod=capture(p,&["getvar","product"]).unwrap_or_default();
                        let unlocked=capture(p,&["getvar","unlocked"]).unwrap_or_default();
                        Ok(format!("Fastboot devices:\n{ds}\n\nProduct:\n{prod}\n\nUnlocked:\n{unlocked}\n\nТолько чтение."))
                    }
                }
            }
        },
        _=>Err("Доступны только встроенные диагностические команды.".into())
    };
    match result{Ok(m)=>format!(r#"{{"ok":true,"message":"{}"}}"#,esc(&m)),Err(e)=>err(&e)}
}
