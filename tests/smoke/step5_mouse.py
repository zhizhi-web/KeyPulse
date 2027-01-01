# -*- coding: utf-8 -*-
"""阶段 5：鼠标键作为连点目标/全局热键（中键连点、侧键 X1 启停），再恢复默认键位并退出。"""
import sys, os, time, ctypes, ctypes.wintypes as wt
sys.path.insert(0, os.path.dirname(__file__))
from kp import *

hwnd = find_main()
assert hwnd
TARGET = (293, 230)
HOTKEY = (293, 586)

def xbtn(btn=1):
    u.mouse_event(0x0080, 0, 0, btn, 0)  # XDOWN
    time.sleep(0.05)
    u.mouse_event(0x0100, 0, 0, btn, 0)  # XUP
    time.sleep(0.15)

def mbtn(down_flag, up_flag):
    u.mouse_event(down_flag, 0, 0, 0, 0); time.sleep(0.05)
    u.mouse_event(up_flag, 0, 0, 0, 0); time.sleep(0.15)

def keys():
    c = read_cfg()
    return {k: c.get(k) for k in ("target", "hotkey", "stop_key", "cps", "delay_s")} if c else None

# target = 鼠标中键
click(hwnd, *TARGET, wait=0.25); time.sleep(0.2)
mbtn(0x0020, 0x0040)  # MIDDLEDOWN / MIDDLEUP
time.sleep(0.3)
shot(hwnd, "s5_target_middle.png")
time.sleep(0.6)
print("target=middle:", keys())

# hotkey = 鼠标侧键 X1
click(hwnd, *HOTKEY, wait=0.25); time.sleep(0.2)
xbtn(1)
time.sleep(0.3)
shot(hwnd, "s5_hotkey_x1.png")
time.sleep(0.6)
print("hotkey=x1:", keys())

# 用 X1 启停：启动 -> 延迟 1s -> 中键连点
xbtn(1)
time.sleep(0.3)
shot(hwnd, "s5_x1_delaying.png")
time.sleep(1.0)
shot(hwnd, "s5_x1_running1.png")
time.sleep(0.8)
shot(hwnd, "s5_x1_running2.png")
xbtn(1)
time.sleep(0.3)
shot(hwnd, "s5_x1_paused.png")

# 恢复默认：target=空格，hotkey=F8
time.sleep(1.0)
click(hwnd, *TARGET, wait=0.25); time.sleep(0.2)
tap_key(0x20)
time.sleep(0.6)
click(hwnd, *HOTKEY, wait=0.25); time.sleep(0.2)
tap_key(0x77)
time.sleep(0.8)
print("restored:", keys())
shot(hwnd, "s5_restored.png")