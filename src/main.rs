//! KeyPulse 2.0 入口（纯 Rust + 原始 Win32，windows 子系统无控制台）。

#![windows_subsystem = "windows"]

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

use keypulse_core::{app, gfx};

fn main() {
    // 单实例：普通重复启动直接拉起已运行实例的窗口（含最小化/托盘状态）并静默退出；
    // 提权重启模式（--replace）只等待旧进程释放互斥量，不激活旧实例。
    let replace_mode = std::env::args_os().skip(1).any(|a| a == "--replace");
    let mutex = match app::acquire_single_instance(replace_mode) {
        Ok(h) => h,
        Err(()) => {
            // 提权重启模式不能反过来激活尚未退出的旧实例，否则会双双失效。
            if !replace_mode {
                app::activate_existing_instance();
            }
            return;
        }
    };

    // GDI+ 生命周期与消息循环同寿
    let _gdiplus = gfx::GdiPlusGuard::init();

    let hinstance = unsafe { GetModuleHandleW(std::ptr::null()) };
    app::run(hinstance, 1);

    if mutex != 0 {
        unsafe {
            CloseHandle(mutex as _);
        }
    }
}