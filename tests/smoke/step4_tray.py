# -*- coding: utf-8 -*-
"""阶段 4：关闭到托盘（首次弹通知）、托盘恢复、托盘右键菜单、退出。"""
import sys, os, time, ctypes, ctypes.wintypes as wt
sys.path.insert(0, os.path.dirname(__file__))
from kp import *

hwnd = find_main()
assert hwnd
CLOSE = (377, 29)

def alive():
    import subprocess
    return "KeyPulse" in subprocess.run(["tasklist", "/FI", "IMAGENAME eq KeyPulse.exe", "/NH"], capture_output=True, text=True).stdout

def vis():
    return bool(u.IsWindowVisible(hwnd))

print("start visible", vis(), "alive", alive())

# 首次关闭 -> 隐藏到托盘 + 气泡通知
click(hwnd, *CLOSE, wait=0.3)
time.sleep(0.4)
print("after close#1 visible:", vis(), "alive:", alive())
from PIL import ImageGrab
ImageGrab.grab().save(os.path.join(OUT_DIR, "s4_close1_screen.png"))
time.sleep(0.6)

# 托盘左键恢复
post(hwnd, WM_TRAY, 0, 0x0202)  # WM_LBUTTONUP
time.sleep(0.5)
print("after tray restore visible:", vis())
shot(hwnd, "s4_restored.png")

# 第二次关闭 -> 隐藏且不再通知
click(hwnd, *CLOSE, wait=0.3)
time.sleep(0.4)
print("after close#2 visible:", vis(), "alive:", alive())
post(hwnd, WM_TRAY, 0, 0x0202)
time.sleep(0.5)
print("after tray restore#2 visible:", vis())

# 托盘右键菜单
menu = find_cls("KeyPulseMenu")
print("menu hwnd", menu, "visible before", bool(u.IsWindowVisible(menu)))
post(hwnd, WM_TRAY, 0, 0x0205)  # WM_RBUTTONUP
time.sleep(0.35)
mr = wt.RECT(); u.GetWindowRect(menu, ctypes.byref(mr))
print("menu visible:", bool(u.IsWindowVisible(menu)), "rect", mr.left, mr.top, mr.right, mr.bottom)
shot(menu, "s4_menu.png")
mw, mh = mr.right - mr.left, mr.bottom - mr.top
# 悬停第 0 项
post(menu, WM_MOUSEMOVE, 0, lparam_xy(mw // 2, 6 + 15))
time.sleep(0.2)
shot(menu, "s4_menu_hover.png")
# 悬停第 1 项
post(menu, WM_MOUSEMOVE, 0, lparam_xy(mw // 2, 6 + 31 + 15))
time.sleep(0.2)
shot(menu, "s4_menu_hover2.png")
# 点击「退出」(第 3 项)
post(menu, WM_MOUSEMOVE, 0, lparam_xy(mw // 2, 95))
time.sleep(0.15)
post(menu, WM_LBUTTONDOWN, 1, lparam_xy(mw // 2, 95))
time.sleep(0.05)
post(menu, WM_LBUTTONUP, 0, lparam_xy(mw // 2, 95))
time.sleep(0.9)
print("after exit alive:", alive(), "menu visible:", bool(u.IsWindowVisible(menu)))
print("final cfg:", read_cfg())