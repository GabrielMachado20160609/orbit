"""Drives a real orbit.exe on a Windows runner: python drive.py <exe> <outdir> <profile>"""
import ctypes, json, os, subprocess, sys, time, uuid
from datetime import datetime, timedelta, timezone
exe, out, profile = sys.argv[1:4]
quick = "quick" in sys.argv
exe = os.path.abspath(exe)
out = os.path.abspath(out)
os.makedirs(out, exist_ok=True)
cfg = os.path.join(out, "cfg")
os.makedirs(cfg)
u = ctypes.windll.user32
log = os.path.join(out, "perf.log")

def block(i, size):
    t = datetime.now(timezone.utc) - timedelta(hours=1) + timedelta(seconds=i)
    line = "src/modulo_%03d.rs: compilado com sucesso em 12 ms\n" % i
    return dict(id=str(uuid.uuid4()), command=f"cargo build --package item{i}", output=(line * (size // len(line) + 1))[:size],
                status="Succeeded", exit_code=0, cwd="C:\\", started_at=t.isoformat(), finished_at=(t + timedelta(milliseconds=300)).isoformat())

tabs, per, size = {"novo": (1, 0, 0), "uso": (3, 50, 4000), "cheio": (6, 50, 32000)}[profile]
ws = str(uuid.uuid4())
state = dict(version=1, active_workspace_id=ws, workspaces=[dict(id=ws, name="Local", root_path="C:\\", active_tab_index=0, tabs=[
    dict(kind="terminal", title=f"Shell {t+1}", active_session_index=0, layout=None, sessions=[
        dict(id=str(uuid.uuid4()), title=f"Shell {t+1}", kind="Shell", cwd="C:\\", blocks=[block(i, size) for i in range(per)])])
    for t in range(tabs)])])
json.dump(state, open(os.path.join(cfg, "state.json"), "w"))
print(profile, "state.json bytes", os.path.getsize(os.path.join(cfg, "state.json")))

def mark(text):
    with open(log, "a") as f:
        f.write(f"== {text}\n")

def key(vk, shift=False):
    if shift: u.keybd_event(0x10, 0, 0, 0)
    u.keybd_event(vk, u.MapVirtualKeyW(vk, 0), 0, 0)
    u.keybd_event(vk, u.MapVirtualKeyW(vk, 0), 2, 0)
    if shift: u.keybd_event(0x10, 0, 2, 0)

def typ(text, gap=0.04):
    for c in text:
        v = u.VkKeyScanW(ord(c))
        key(v & 0xff, bool(v & 0x100))
        time.sleep(gap)

def shot(name):
    ps = ("Add-Type -A System.Windows.Forms,System.Drawing;$b=[Windows.Forms.Screen]::PrimaryScreen.Bounds;"
          "$i=New-Object Drawing.Bitmap $b.Width,$b.Height;$g=[Drawing.Graphics]::FromImage($i);"
          "$g.CopyFromScreen(0,0,0,0,$i.Size);$i.Save('%s')" % os.path.join(out, name))
    subprocess.run(["powershell", "-NoProfile", "-Command", ps])

env = dict(os.environ, ORBIT_CONFIG_DIR=cfg, ORBIT_PERF=log)
p = subprocess.Popen([exe], env=env, stderr=open(os.path.join(out, "stderr.txt"), "w"))
found = []
CB = ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)
def each(h, _):
    pid = ctypes.c_ulong()
    u.GetWindowThreadProcessId(ctypes.c_void_p(h), ctypes.byref(pid))
    if pid.value == p.pid and u.IsWindowVisible(ctypes.c_void_p(h)): found.append(h)
    return True
for _ in range(60):
    time.sleep(1); found.clear(); u.EnumWindows(CB(each), 0)
    if found: break
print("windows", found, "poll", p.poll())
hwnd = ctypes.c_void_p(found[0])
time.sleep(8)
r = (ctypes.c_long * 4)(); u.GetWindowRect(hwnd, r)
u.SetForegroundWindow(hwnd)
def click(x, y):
    u.SetCursorPos(x, y); time.sleep(.1); u.mouse_event(2, 0, 0, 0, 0); u.mouse_event(4, 0, 0, 0, 0)
click((r[0] + r[2]) // 2, (r[1] + r[3]) // 2)
time.sleep(1)
shot("inicio.png")
mark("parado"); time.sleep(4)
mark("comandos curtos")
for i in range(6 if quick else 20):
    typ(f"echo teste{i}"); key(0x0D); time.sleep(.5)
time.sleep(2.5)
shot("comandos.png")
mark("saida pesada")
typ("1..20000 | % { \"linha $_ com algum texto para ocupar a tela\" }"); key(0x0D)
time.sleep(9 if quick else 20)
shot("pesada.png")
mark("digitacao depois")
for i in range(2 if quick else 6):
    typ("dir c:/windows"); [key(8) or time.sleep(.03) for _ in range(14)]
time.sleep(2.5)
mark("fim")
u.PostMessageW(hwnd, 0x10, 0, 0); time.sleep(4)
print("exit", p.poll()); p.poll() is None and p.kill()
print(open(log).read())
print(open(os.path.join(out, "stderr.txt")).read()[:1500])
