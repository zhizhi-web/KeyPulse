//! KeyPulse 2.0 —— Rust + 原始 Win32 核心库。
//!
//! 模块划分：
//! - `keycodes` 键位编码与显示名
//! - `json` / `config` 便携式配置
//! - `engine` 连点引擎
//! - `winapi` Win32 底层封装
//! - `hook` 全局低级钩子
//! - `theme` 固定浅色配色
//! - `sound` 轻快短提示音（内存 WAV，PlaySound 异步播放）
//! - `gfx` GDI+ 绘制
//! - `popup` 自绘提示框 / 托盘菜单
//! - `ui` 主界面与内嵌设置页绘制与布局
//! - `app` 应用状态与窗口过程

pub mod app;
pub mod config;
pub mod engine;
pub mod gfx;
pub mod hook;
pub mod json;
pub mod keycodes;
pub mod popup;
pub mod sound;
pub mod theme;
pub mod ui;
pub mod winapi;