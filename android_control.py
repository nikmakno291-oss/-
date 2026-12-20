import os, sys, subprocess, threading, tkinter as tk
from pathlib import Path
from tkinter import ttk, filedialog, messagebox

def adb_path():
    root = Path(getattr(sys, "_MEIPASS", Path(__file__).resolve().parent))
    name = "adb.exe" if os.name == "nt" else "adb"
    for p in (root / "platform-tools" / name, Path(__file__).resolve().parent / "platform-tools" / name):
        if p.exists(): return str(p)
    return "adb"

class App:
    def __init__(self, root):
        self.root, self.adb = root, adb_path()
        root.title("Android Control")
        root.geometry("820x690")
        root.minsize(740, 610)
        self.device = tk.StringVar()
        self.status = tk.StringVar(value="Подключите телефон по USB")
        self.brightness = tk.IntVar(value=140)
        self.timeout = tk.StringVar(value="2 минуты")
        self.busy = False
        self.ui()
        self.refresh()

    def ui(self):
        main = ttk.Frame(self.root, padding=12); main.pack(fill="both", expand=True)
        ttk.Label(main, text="ANDROID CONTROL", font=("Segoe UI", 18, "bold")).pack(anchor="w")
        ttk.Label(main, text="Управление Android через ADB · без трансляции экрана").pack(anchor="w", pady=(0, 9))
        box = ttk.LabelFrame(main, text="Устройство", padding=8); box.pack(fill="x")
        row = ttk.Frame(box); row.pack(fill="x")
        self.combo = ttk.Combobox(row, textvariable=self.device, state="readonly")
        self.combo.pack(side="left", fill="x", expand=True)
        ttk.Button(row, text="Обновить", command=self.refresh).pack(side="left", padx=7)
        ttk.Label(box, textvariable=self.status, wraplength=760).pack(anchor="w", pady=(6, 0))

        warn = ttk.LabelFrame(main, text="PIN, пароль и защита", padding=8); warn.pack(fill="x", pady=8)
        ttk.Label(warn, text="Если Android просит PIN/пароль, разблокируйте телефон на самом телефоне. При статусе unauthorized подтвердите «Разрешить отладку по USB». Программа не узнаёт и не сохраняет пароль и не обходит PIN, FRP или блокировку загрузчика.", wraplength=760).pack(anchor="w")

        box = ttk.LabelFrame(main, text="Переключатели", padding=8); box.pack(fill="x")
        cmds = [
            ("Wi-Fi ВКЛ", ["shell","svc","wifi","enable"]), ("Wi-Fi ВЫКЛ", ["shell","svc","wifi","disable"]),
            ("Данные ВКЛ", ["shell","svc","data","enable"]), ("Данные ВЫКЛ", ["shell","svc","data","disable"]),
            ("Bluetooth ВКЛ", ["shell","cmd","bluetooth_manager","enable"]), ("Bluetooth ВЫКЛ", ["shell","cmd","bluetooth_manager","disable"]),
            ("NFC ВКЛ", ["shell","svc","nfc","enable"]), ("NFC ВЫКЛ", ["shell","svc","nfc","disable"]),
            ("Автоповорот ВКЛ", ["shell","settings","put","system","accelerometer_rotation","1"]),
            ("Автоповорот ВЫКЛ", ["shell","settings","put","system","accelerometer_rotation","0"]),
            ("Не гасить при зарядке", ["shell","settings","put","global","stay_on_while_plugged_in","7"]),
            ("Обычный режим экрана", ["shell","settings","put","global","stay_on_while_plugged_in","0"])]
        for n, (label, args) in enumerate(cmds):
            ttk.Button(box, text=label, command=lambda t=label,a=args:self.action(t,a)).grid(row=n//3,column=n%3,sticky="ew",padx=3,pady=3)
        for c in range(3): box.columnconfigure(c, weight=1)

        screen = ttk.LabelFrame(main, text="Экран", padding=8); screen.pack(fill="x", pady=8)
        r = ttk.Frame(screen); r.pack(fill="x")
        ttk.Label(r,text="Яркость 0–255").pack(side="left")
        ttk.Scale(r,from_=0,to=255,variable=self.brightness,orient="horizontal").pack(side="left",fill="x",expand=True,padx=8)
        ttk.Button(r,text="Применить",command=self.set_brightness).pack(side="left")
        r = ttk.Frame(screen); r.pack(fill="x",pady=(6,0))
        ttk.Label(r,text="Таймер выключения").pack(side="left")
        ttk.Combobox(r,textvariable=self.timeout,state="readonly",values=["15 секунд","30 секунд","1 минута","2 минуты","5 минут","10 минут","30 минут"]).pack(side="left",padx=8)
        ttk.Button(r,text="Применить",command=self.set_timeout).pack(side="left")

        pages = ttk.LabelFrame(main,text="Открыть настройки телефона",padding=8); pages.pack(fill="x")
        intents = [("Wi-Fi","android.settings.WIFI_SETTINGS"),("Bluetooth","android.settings.BLUETOOTH_SETTINGS"),("NFC","android.settings.NFC_SETTINGS"),("Разработчики","android.settings.APPLICATION_DEVELOPMENT_SETTINGS"),("Безопасность","android.settings.SECURITY_SETTINGS"),("Приложения","android.settings.APPLICATION_SETTINGS")]
        for n,(label,intent) in enumerate(intents):
            ttk.Button(pages,text=label,command=lambda t=label,i=intent:self.action("Открыть "+t,["shell","am","start","-a",i])).grid(row=n//3,column=n%3,sticky="ew",padx=3,pady=3)
        for c in range(3): pages.columnconfigure(c,weight=1)

        row = ttk.Frame(main); row.pack(fill="x",pady=8)
        ttk.Button(row,text="Установить APK…",command=self.install).pack(side="left")
        ttk.Button(row,text="Информация об устройстве",command=self.info).pack(side="left",padx=7)
        ttk.Button(row,text="Перезагрузить",command=self.reboot).pack(side="right")
        logbox = ttk.LabelFrame(main,text="Ответ ADB",padding=6); logbox.pack(fill="both",expand=True)
        self.log = tk.Text(logbox,height=9,wrap="word",state="disabled",font=("Consolas",9))
        sb = ttk.Scrollbar(logbox,command=self.log.yview); self.log.configure(yscrollcommand=sb.set)
        self.log.pack(side="left",fill="both",expand=True); sb.pack(side="right",fill="y")

    def logline(self, s):
        def add():
            self.log.configure(state="normal"); self.log.insert("end",s.rstrip()+"\n"); self.log.see("end"); self.log.configure(state="disabled")
        self.root.after(0,add)

    def call(self,args,timeout=18):
        serial=self.device.get().split("  ")[0].strip()
        if not serial: raise RuntimeError("Сначала подключите и выберите устройство.")
        p=subprocess.run([self.adb,"-s",serial]+list(args),capture_output=True,text=True,errors="replace",timeout=timeout,creationflags=getattr(subprocess,"CREATE_NO_WINDOW",0))
        out="\n".join(x.strip() for x in (p.stdout,p.stderr) if x and x.strip())
        if p.returncode: raise RuntimeError(out or "ADB завершился с кодом "+str(p.returncode))
        return out or "Команда выполнена; Android не вернул текстовый вывод."

    def task(self,label,fn):
        if self.busy:return
        self.busy=True; self.status.set("Выполняется: "+label)
        def run():
            status="Готово"
            try:self.logline("[OK] "+label+"\n"+fn())
            except Exception as e:
                msg=str(e); status="Разблокируйте телефон и подтвердите USB-отладку." if "unauthorized" in msg.lower() else msg[:170]
                self.logline("[ОШИБКА] "+label+"\n"+msg)
            def done():self.busy=False;self.status.set(status)
            self.root.after(0,done)
        threading.Thread(target=run,daemon=True).start()

    def action(self,label,args): self.task(label,lambda:self.call(args))

    def refresh(self):
        def run():
            try:
                p=subprocess.run([self.adb,"devices","-l"],capture_output=True,text=True,errors="replace",timeout=12,creationflags=getattr(subprocess,"CREATE_NO_WINDOW",0))
                found=[];unauth=False;offline=False
                for line in p.stdout.splitlines()[1:]:
                    b=line.split()
                    if len(b)>1:
                        if b[1]=="device":
                            model=next((x.split(":",1)[1] for x in b[2:] if x.startswith("model:")),"Android")
                            found.append(b[0]+"  ("+model+")")
                        elif b[1]=="unauthorized":unauth=True
                        elif b[1]=="offline":offline=True
                def update():
                    self.combo["values"]=found;self.device.set(found[0] if found else "")
                    self.status.set("Подключено устройств: "+str(len(found)) if found else "Разблокируйте телефон и подтвердите USB-отладку." if unauth else "Устройство offline." if offline else "Телефон не найден. Проверьте USB и USB-отладку.")
                self.root.after(0,update);self.logline(p.stdout or "ADB: устройства не найдены.")
            except Exception as e:self.logline("[ADB] "+str(e))
        threading.Thread(target=run,daemon=True).start()

    def set_brightness(self):
        v=max(0,min(255,int(self.brightness.get())))
        self.action("Яркость "+str(v),["shell","settings","put","system","screen_brightness",str(v)])

    def set_timeout(self):
        vals={"15 секунд":15000,"30 секунд":30000,"1 минута":60000,"2 минуты":120000,"5 минут":300000,"10 минут":600000,"30 минут":1800000}
        ms=vals[self.timeout.get()]
        self.action("Таймер "+self.timeout.get(),["shell","settings","put","system","screen_off_timeout",str(ms)])

    def install(self):
        path=filedialog.askopenfilename(filetypes=[("Android APK","*.apk")])
        if path and messagebox.askyesno("Установка APK","Установить APK на выбранное устройство?"):
            self.task("Установка APK",lambda:self.call(["install","-r",path],120))

    def info(self):
        def read():
            props=[("Производитель","ro.product.manufacturer"),("Модель","ro.product.model"),("Устройство","ro.product.device"),("Android","ro.build.version.release"),("API","ro.build.version.sdk")]
            return "\n".join(k+": "+self.call(["shell","getprop",v]) for k,v in props)
        self.task("Информация об устройстве",read)

    def reboot(self):
        if messagebox.askyesno("Перезагрузка","Перезагрузить выбранное Android-устройство?"):
            self.action("Перезагрузка",["reboot"])

def main():
    root=tk.Tk()
    try:ttk.Style().theme_use("vista" if os.name=="nt" else "clam")
    except tk.TclError:pass
    App(root);root.mainloop()

if __name__=="__main__":main()
