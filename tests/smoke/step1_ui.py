# -*- coding: utf-8 -*-
"""阶段 1：主题切换、滑块、悬停提示框。"""
import sys, os, time
sys.path.insert(0, os.path.dirname(__file__))
from kp import *

hwnd = find_main()
assert hwnd, "main window not found"
print("main hwnd", hwnd)

# ---- 初始状态 ----
shot(hwnd, "s1_initial.png")

# ---- 主题切换：跟随系统 -> 深色 -> 浅色 -> 跟随系统 ----
# 主题按钮逻辑中心约 (280, 29)
click(hwnd, 280, 29, wait=0.5)
print("cfg after theme click 1:", read_cfg())
shot(hwnd, "s1_dark.png")
click(hwnd, 280, 29, wait=0.5)
print("cfg after theme click 2:", read_cfg())
shot(hwnd, "s1_light.png")
click(hwnd, 280, 29, wait=0.5)
print("cfg after theme click 3:", read_cfg())
shot(hwnd, "s1_system_again.png")

# ---- 悬停主按钮 + 提示框 ----
move(hwnd, 72, 108)
time.sleep(1.0)
tip = find_cls("KeyPulseTooltip")
print("tooltip visible:", bool(u.IsWindowVisible(tip)), "hwnd", tip)
shot(hwnd, "s1_hover_hero_main.png")
shot(tip, "s1_tooltip_hero.png")
# 移动鼠标 -> 提示框应立即隐藏
move(hwnd, 72, 130)
time.sleep(0.15)
print("tooltip visible after move:", bool(u.IsWindowVisible(tip)))
# 移出窗口区域
move(hwnd, 500, 500)
time.sleep(0.1)

# ---- 浅色主题下悬停滑块提示框 ----
click(hwnd, 280, 29, wait=0.4)  # system -> dark
click(hwnd, 280, 29, wait=0.4)  # dark -> light
move(hwnd, 150, 392)
time.sleep(1.0)
shot(tip, "s1_tooltip_slider_light.png")
shot(hwnd, "s1_hover_slider_light.png")
move(hwnd, 500, 500)
time.sleep(0.1)

# ---- 滑块：把频率拖到 50 ----
drag(hwnd, 138, 344, 360, 344)
time.sleep(0.9)
print("cfg after cps max:", read_cfg())
shot(hwnd, "s1_cps50.png")
# 时长拖到 10ms 附近（50cps 上限 18ms，比例 (10-1)/17=0.529 -> x=47+168=215）
click(hwnd, 215, 392, wait=0.3)
time.sleep(0.6)
print("cfg after hold click:", read_cfg())
# 抖动设 0（点最左端）
click(hwnd, 47, 441, wait=0.3)
time.sleep(0.6)
print("cfg after jitter 0:", read_cfg())
# 延迟设 0（点最左端）
click(hwnd, 47, 490, wait=0.3)
time.sleep(0.6)
print("cfg after delay 0:", read_cfg())
shot(hwnd, "s1_cps50_clamped.png")

# 恢复默认：cps=15, hold=20, jitter=10, delay=1.0
click(hwnd, 138, 344, wait=0.25)   # cps 15
click(hwnd, 150, 392, wait=0.25)   # hold 20 (范围 1..60)
click(hwnd, 111, 441, wait=0.25)   # jitter 10
click(hwnd, 79, 490, wait=0.25)    # delay 1.0
time.sleep(0.9)
print("cfg after restore:", read_cfg())
shot(hwnd, "s1_restored.png")