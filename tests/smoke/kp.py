# -*- coding: utf-8 -*-
"""KeyPulse 自动化冒烟测试辅助函数（ctypes + Pillow）。"""
import ctypes, ctypes.wintypes as wt, time, json, os
from pathlib import Path
from PIL import Image

u = ctypes.windll.user32
g = ctypes.windll.gdi32

WM_MOUSEMOVE = 0x0200
WM_LBUTTONDOWN = 0x0201
WM_LBUTTONUP = 0x0202
WM_RBUTTONDOWN = 0x0204
WM_RBUTTONUP = 0x0205
WM_KEYDOWN = 0x0100
WM_KEYUP = 0x0101
WM_TRAY = 0x8000 + 40
WM_MENU_ACTION = 0x8000 + 20

ROOT = Path(__file__).resolve().parents[2]
SMOKE_DIR = str(ROOT / "build" / "smoke")
OUT_DIR = str(ROOT / "build" / "tmp")


def find_main():
    return u.FindWindowW("KeyPulseMain", None)


def find_cls(name):
    return u.FindWindowW(name, None)


def lparam_xy(x, y):
    return ((int(y) & 0xFFFF) << 16) | (int(x) & 0xFFFF)


def post(hwnd, msg, wp=0, lp=0):
    return u.PostMessageW(hwnd, msg, wp, lp)


def click(hwnd, lx, ly, wait=0.08):
    lp = lparam_xy(lx, ly)
    post(hwnd, WM_MOUSEMOVE, 0, lp)
    time.sleep(0.03)
    post(hwnd, WM_LBUTTONDOWN, 1, lp)
    time.sleep(0.04)
    post(hwnd, WM_LBUTTONUP, 0, lp)
    time.sleep(wait)


def move(hwnd, lx, ly, wait=0.05):
    # 悬停提示依赖系统的鼠标离开跟踪（TrackMouseEvent），真实光标必须同步移入/移出窗口，
    # 否则只发合成 WM_MOUSEMOVE 会被系统立刻补发的 WM_MOUSELEAVE 清掉悬停状态。
    rc = wt.RECT()
    u.GetWindowRect(hwnd, ctypes.byref(rc))
    u.SetCursorPos(rc.left + int(lx), rc.top + int(ly))
    time.sleep(0.02)
    post(hwnd, WM_MOUSEMOVE, 0, lparam_xy(lx, ly))
    time.sleep(wait)


def drag(hwnd, x1, y1, x2, y2, steps=4):
    post(hwnd, WM_MOUSEMOVE, 0, lparam_xy(x1, y1))
    time.sleep(0.03)
    post(hwnd, WM_LBUTTONDOWN, 1, lparam_xy(x1, y1))
    time.sleep(0.03)
    for i in range(1, steps + 1):
        x = x1 + (x2 - x1) * i / steps
        y = y1 + (y2 - y1) * i / steps
        post(hwnd, WM_MOUSEMOVE, 1, lparam_xy(round(x), round(y)))
        time.sleep(0.02)
    post(hwnd, WM_LBUTTONUP, 0, lparam_xy(x2, y2))
    time.sleep(0.08)


class BMIH(ctypes.Structure):
    _fields_ = [("biSize", wt.DWORD), ("biWidth", wt.LONG), ("biHeight", wt.LONG), ("biPlanes", wt.WORD),
                ("biBitCount", wt.WORD), ("biCompression", wt.DWORD), ("biSizeImage", wt.DWORD),
                ("biXPelsPerMeter", wt.LONG), ("biYPelsPerMeter", wt.LONG), ("biClrUsed", wt.DWORD),
                ("biClrImportant", wt.DWORD)]


class BMI(ctypes.Structure):
    _fields_ = [("bmiHeader", BMIH), ("bmiColors", wt.DWORD * 3)]


g.GetDIBits.restype = ctypes.c_int
g.GetDIBits.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_uint, ctypes.c_uint, ctypes.c_void_p,
                        ctypes.c_void_p, ctypes.c_uint]


def print_window(hwnd):
    """用 PrintWindow(PW_RENDERFULLCONTENT) 抓取窗口自身画面，不受遮挡影响。"""
    rc = wt.RECT()
    u.GetWindowRect(hwnd, ctypes.byref(rc))
    w, h = rc.right - rc.left, rc.bottom - rc.top
    hdc = u.GetWindowDC(hwnd)
    mdc = g.CreateCompatibleDC(hdc)
    bmp = g.CreateCompatibleBitmap(hdc, w, h)
    g.SelectObject(mdc, bmp)
    ok = u.PrintWindow(hwnd, mdc, 2)
    bi = BMI()
    bi.bmiHeader.biSize = ctypes.sizeof(BMIH)
    bi.bmiHeader.biWidth = w
    bi.bmiHeader.biHeight = -h
    bi.bmiHeader.biPlanes = 1
    bi.bmiHeader.biBitCount = 32
    bi.bmiHeader.biCompression = 0
    buf = ctypes.create_string_buffer(w * h * 4)
    g.GetDIBits(mdc, bmp, 0, h, buf, ctypes.byref(bi), 0)
    img = Image.frombuffer("RGBA", (w, h), buf, "raw", "BGRA", 0, 1).convert("RGB")
    g.DeleteObject(bmp)
    g.DeleteDC(mdc)
    u.ReleaseDC(hwnd, hdc)
    return img if ok else None


def shot(hwnd, name):
    img = print_window(hwnd)
    if img is None:
        print("PrintWindow failed for", name)
        return None
    path = os.path.join(OUT_DIR, name)
    img.save(path)
    return path


def screen_shot(hwnd, name, pad=28):
    from PIL import ImageGrab
    rc = wt.RECT()
    u.GetWindowRect(hwnd, ctypes.byref(rc))
    img = ImageGrab.grab(bbox=(max(0, rc.left - pad), max(0, rc.top - pad), rc.right + pad, rc.bottom + pad))
    path = os.path.join(OUT_DIR, name)
    img.save(path)
    return path


def read_cfg():
    p = os.path.join(SMOKE_DIR, "config.json")
    if not os.path.exists(p):
        return None
    try:
        with open(p, "r", encoding="utf-8") as f:
            return json.load(f)
    except Exception as e:
        return {"_err": str(e)}


# ---- SendInput 键盘 / 鼠标 ----
INPUT_MOUSE = 0
INPUT_KEYBOARD = 1
KEYEVENTF_KEYUP = 0x0002
KEYEVENTF_SCANCODE = 0x0008
MOUSEEVENTF_LEFTDOWN = 0x0002
MOUSEEVENTF_LEFTUP = 0x0004
MOUSEEVENTF_RIGHTDOWN = 0x0008
MOUSEEVENTF_RIGHTUP = 0x0010


class KEYBDINPUT(ctypes.Structure):
    _fields_ = [("wVk", wt.WORD), ("wScan", wt.WORD), ("dwFlags", wt.DWORD), ("time", wt.DWORD),
                ("dwExtraInfo", ctypes.c_size_t)]


class MOUSEINPUT(ctypes.Structure):
    _fields_ = [("dx", wt.LONG), ("dy", wt.LONG), ("mouseData", wt.DWORD), ("dwFlags", wt.DWORD),
                ("time", wt.DWORD), ("dwExtraInfo", ctypes.c_size_t)]


class INPUT0(ctypes.Union):
    _fields_ = [("ki", KEYBDINPUT), ("mi", MOUSEINPUT)]


class INPUT(ctypes.Structure):
    _fields_ = [("type", wt.DWORD), ("u", INPUT0)]


def key_event(vk, down):
    inp = INPUT(type=INPUT_KEYBOARD)
    inp.u.ki = KEYBDINPUT(vk, 0, 0 if down else KEYEVENTF_KEYUP, 0, 0)
    u.SendInput(1, ctypes.byref(inp), ctypes.sizeof(INPUT))


def tap_key(vk, hold=0.05, wait=0.15):
    key_event(vk, True)
    time.sleep(hold)
    key_event(vk, False)
    time.sleep(wait)


def mouse_click(button="left"):
    dn, upf = (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP) if button == "left" else (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP)
    for flag, wait in ((dn, 0.06), (upf, 0.15)):
        inp = INPUT(type=INPUT_MOUSE)
        inp.u.mi = MOUSEINPUT(0, 0, 0, flag, 0, 0)
        u.SendInput(1, ctypes.byref(inp), ctypes.sizeof(INPUT))
        time.sleep(wait)