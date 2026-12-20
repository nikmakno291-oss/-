#![windows_subsystem = "windows"]
use std::{env, fs, io::{Read,Write}, net::TcpListener, path::PathBuf, process::{Command,Stdio}, time::Duration};
const PAGE: &str = include_str!("../web/index.html");
struct State { adb: Option<PathBuf>, fastboot: Option<PathBuf>, token: String, page: String }

fn main() { let _ = run(); }
fn run() -> std::io::Result<()> {
    let base = env::current_exe()?.parent().unwrap_or_else(|| std::path::Path::new(".")).to_path_buf();
    let token = random_token();
    let bundled = extract_bundled_tools(&token);
    let adb = bundled.as_ref().map(|d| d.0.join("adb.exe")).or_else(|| find_tool(&base,"adb.exe"));
    let fastboot = bundled.as_ref().map(|d| d.0.join("fastboot.exe")).or_else(|| find_tool(&base,"fastboot.exe"));
    let page = PAGE.replace("__TOKEN__", &token);
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let url = format!("http://127.0.0.1:{}/", listener.local_addr()?.port());
    let _ = Command::new("cmd").args(["/C","start","",&url]).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    let state = State { adb, fastboot, token, page };
    let _bundled_lifetime_guard = bundled;
    for incoming in listener.incoming() { if let Ok(stream) = incoming { let _ = handle(stream,&state); } }
    Ok(())
}
struct BundledTools(PathBuf);
impl Drop for BundledTools {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}
fn extract_bundled_tools(token: &str) -> Option<BundledTools> {
    let dir = env::temp_dir().join(format!("AndroidControl-{}", token));
    fs::create_dir(&dir).ok()?;
    let guard = BundledTools(dir.clone());
    fs::write(dir.join("adb.exe"), include_bytes!("../platform-tools/adb.exe")).ok()?;
    fs::write(dir.join("fastboot.exe"), include_bytes!("../platform-tools/fastboot.exe")).ok()?;
    fs::write(dir.join("AdbWinApi.dll"), include_bytes!("../platform-tools/AdbWinApi.dll")).ok()?;
    fs::write(dir.join("AdbWinUsbApi.dll"), include_bytes!("../platform-tools/AdbWinUsbApi.dll")).ok()?;
    Some(guard)
}
fn find_tool(base:&PathBuf,name:&str)->Option<PathBuf>{
    let p=base.join("platform-tools").join(name); if p.exists(){return Some(p)}
    for d in env::split_paths(&env::var_os("PATH")?){let p=d.join(name);if p.exists(){return Some(p)}}
    None
}
fn random_token()->String{
    let mut b=[0u8;32];
    #[link(name="advapi32")] extern "system" { fn SystemFunction036(buffer:*mut u8,length:u32)->u8; }
    let ok=unsafe{SystemFunction036(b.as_mut_ptr(),b.len() as u32)};
    if ok==0 { return format!("{:?}-{}-{:?}",std::time::SystemTime::now(),std::process::id(),env::current_exe().ok()).bytes().map(|x|format!("{x:02x}")).collect(); }
    b.iter().map(|x|format!("{x:02x}")).collect()
}
fn handle(mut s:std::net::TcpStream,state:&State)->std::io::Result<()>{
    let _=s.set_read_timeout(Some(Duration::from_secs(3)));
    let mut data=Vec::new();let mut buf=[0u8;8192];let mut end=None;let mut len=0usize;
    loop{let n=match s.read(&mut buf){Ok(0)=>break,Ok(n)=>n,Err(_)=>break};data.extend_from_slice(&buf[..n]);if data.len()>150000{return respond(&mut s,413,"text/plain","Too large")}
        if end.is_none(){if let Some(p)=data.windows(4).position(|w|w==b"\r\n\r\n"){end=Some(p+4);let h=String::from_utf8_lossy(&data[..p]);for l in h.lines(){if let Some((k,v))=l.split_once(':'){if k.eq_ignore_ascii_case("content-length"){len=v.trim().parse().unwrap_or(0)}}}}}
        if let Some(e)=end{if data.len()>=e+len{break}}
    }
    let e=match end{Some(x)=>x,None=>return respond(&mut s,400,"text/plain","Bad request")};
    let h=String::from_utf8_lossy(&data[..e]);let first=h.lines().next().unwrap_or("");let mut p=first.split_whitespace();let method=p.next().unwrap_or("");let path=p.next().unwrap_or("/");
    let auth=h.lines().any(|l|l.split_once(':').map(|(k,v)|k.eq_ignore_ascii_case("x-android-control-token")&&v.trim()==state.token).unwrap_or(false));
    if method=="GET"&&path=="/"{return respond(&mut s,200,"text/html; charset=utf-8",&state.page)}
    if !auth{return respond(&mut s,403,"application/json",r#"{"ok":false,"error":"Local session token rejected"}"#)}
    if method=="GET"&&path=="/api/status"{return respond(&mut s,200,"application/json",&status_json(state))}
    if method=="POST"&&path=="/api/run"{let body=String::from_utf8_lossy(&data[e..]);let f=parse_form(&body);let action=f.get("action").map(String::as_str).unwrap_or("");let serial=f.get("serial").map(String::as_str).unwrap_or("");let out=run_action(state,action,serial);return respond(&mut s,200,"application/json",&out)}
    respond(&mut s,404,"text/plain","Not found")
}
fn respond(s:&mut std::net::TcpStream,code:u16,ct:&str,body:&str)->std::io::Result<()>{
    let st=match code{200=>"OK",400=>"Bad Request",403=>"Forbidden",413=>"Payload Too Large",_=>"Not Found"};
    write!(s,"HTTP/1.1 {code} {st}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",body.as_bytes().len())?;
    s.write_all(body.as_bytes())?;s.flush()
}
fn parse_form(b:&str)->std::collections::HashMap<String,String>{b.split('&').filter_map(|x|{let(k,v)=x.split_once('=')?;Some((decode(k),decode(v)))}).collect()}
fn decode(s:&str)->String{let b=s.as_bytes();let mut o=Vec::new();let mut i=0;while i<b.len(){if b[i]==b'+'{o.push(b' ');i+=1}else if b[i]==b'%'&&i+2<b.len(){if let Ok(v)=u8::from_str_radix(&s[i+1..i+3],16){o.push(v);i+=3}else{o.push(b[i]);i+=1}}else{o.push(b[i]);i+=1}}String::from_utf8_lossy(&o).to_string()}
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
