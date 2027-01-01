# -*- coding: utf-8 -*-
"""阶段 3：F8 启动（延迟倒计时）-> 运行计数 -> F9 急停 -> 热键再次启停 -> 恢复默认连点键 Space。"""
import sys, os, time
sys.path.insert(0, os.path.dirname(__file__))
from kp import *

hwnd = find_main()
assert hwnd
VK_F8, VK_F9, VK_SPACE = 0x77, 0x78, 0x20
TARGET = (293, 230)

print("cfg before:", read_cfg())

# F8 启动：1.0s 延迟
tap_key(VK_F8, wait=0.15)
time.sleep(0.15)
shot(hwnd, "s3_delaying.png")
time.sleep(0.95)
shot(hwnd, "s3_running_1.png")
time.sleep(1.55)
shot(hwnd, "s3_running_2.png")
# F9 急停
tap_key(VK_F9, wait=0.15)
time.sleep(0.2)
shot(hwnd, "s3_emergency_stopped.png")

# F8 启动，再按一次 F8 暂停（toggle）
time.sleep(3.8)  # 等 hint 过期
tap_key(VK_F8, wait=0.15)
time.sleep(1.45)
shot(hwnd, "s3_toggle_running.png")
tap_key(VK_F8, wait=0.15)
time.sleep(0.25)
shot(hwnd, "s3_toggle_paused.png")

# 运行中尝试改键：先启动，再点目标框（应被拒绝）
time.sleep(3.8)
tap_key(VK_F8, wait=0.15)
time.sleep(1.3)
click(hwnd, *TARGET, wait=0.25)
time.sleep(0.6)
shot(hwnd, "s3_capture_while_running.png")
tap_key(VK_F9, wait=0.15)
time.sleep(0.3)

# 恢复连点按键为空格
time.sleep(4.0)
click(hwnd, *TARGET, wait=0.25)
time.sleep(0.2)
tap_key(VK_SPACE, wait=0.2)
time.sleep(0.8)
shot(hwnd, "s3_target_space_restored.png")
print("cfg after:", read_cfg())