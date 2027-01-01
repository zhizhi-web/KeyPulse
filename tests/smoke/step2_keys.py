# -*- coding: utf-8 -*-
"""阶段 2：键位捕获、鼠标左/右键拒绝、冲突校验、超时取消。"""
import sys, os, time
sys.path.insert(0, os.path.dirname(__file__))
from kp import *

hwnd = find_main()
assert hwnd
TARGET = (293, 230)
HOTKEY = (293, 586)
STOP = (293, 636)
VK_F8, VK_F9, VK_SPACE, VK_F24 = 0x77, 0x78, 0x20, 0x87

def cfg():
    c = read_cfg()
    return {k: c.get(k) for k in ("target", "hotkey", "stop_key")} if c and "_err" not in c else c

print("initial:", cfg())

# 1) 捕获连点按键 -> F24
click(hwnd, *TARGET, wait=0.25)
time.sleep(0.25)
shot(hwnd, "s2_capture_target.png")
tap_key(VK_F24)
time.sleep(0.25)
shot(hwnd, "s2_target_f24.png")
time.sleep(0.8)
print("after target=F24:", cfg())

# 2) 启停热键拒绝鼠标左键
click(hwnd, *HOTKEY, wait=0.25)
time.sleep(0.2)
mouse_click("left")
time.sleep(0.25)
shot(hwnd, "s2_hotkey_mouseleft_reject.png")
time.sleep(0.7)
print("after hotkey=mouseL:", cfg())

# 3) 急停键拒绝鼠标右键
click(hwnd, *STOP, wait=0.25)
time.sleep(0.2)
mouse_click("right")
time.sleep(0.25)
shot(hwnd, "s2_stop_mouseright_reject.png")
time.sleep(0.7)
print("after stop=mouseR:", cfg())

# 4) 冲突：启停热键按 F9（当前急停键）
click(hwnd, *HOTKEY, wait=0.25)
time.sleep(0.2)
tap_key(VK_F9)
time.sleep(0.25)
shot(hwnd, "s2_hotkey_conflict_stop.png")
time.sleep(0.7)
print("after hotkey=F9 conflict:", cfg())

# 5) 冲突：急停键按 F8（当前启停热键）
click(hwnd, *STOP, wait=0.25)
time.sleep(0.2)
tap_key(VK_F8)
time.sleep(0.25)
shot(hwnd, "s2_stop_conflict_hotkey.png")
time.sleep(0.7)
print("after stop=F8 conflict:", cfg())

# 6) 冲突：连点按键按 F8（当前启停热键）
click(hwnd, *TARGET, wait=0.25)
time.sleep(0.2)
tap_key(VK_F8)
time.sleep(0.25)
shot(hwnd, "s2_target_conflict_hotkey.png")
time.sleep(0.7)
print("after target=F8 conflict:", cfg())

# 7) 超时取消（6 秒）
click(hwnd, *STOP, wait=0.25)
time.sleep(6.4)
shot(hwnd, "s2_capture_timeout.png")
time.sleep(0.5)
print("after timeout:", cfg())