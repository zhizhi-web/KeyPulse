//! 连点引擎：独立线程按设定频率/时长/抖动发送按键，停止响应使用高精度定时器 + 停止事件。

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateWaitableTimerExW, ResetEvent, SetEvent, SetWaitableTimer, WaitForMultipleObjects,
};

use crate::winapi;

pub const STATE_IDLE: u8 = 0;
pub const STATE_DELAYING: u8 = 1;
pub const STATE_RUNNING: u8 = 2;

pub const STOP_REASON_NONE: u8 = 0;
pub const STOP_REASON_CURSOR_HIDDEN: u8 = 1;
pub const STOP_REASON_FOREGROUND_CHANGED: u8 = 2;

pub const MAX_CPS: i32 = 50;
pub const MAX_HOLD_MS: i32 = 200;
pub const MAX_JITTER_PCT: i32 = 50;
pub const MAX_DELAY_S: f64 = 5.0;

const CREATE_WAITABLE_TIMER_HIGH_RESOLUTION: u32 = 0x0000_0002;
const TIMER_ALL_ACCESS: u32 = 0x001F_0003;
const INFINITE: u32 = 0xFFFF_FFFF;

/// 按下时长上限：不能超过周期的 90%，避免按键重叠。
pub fn hold_upper_bound(cps: f32) -> i32 {
    // 用 f64 计算，避免 15 CPS 时 1000/15*0.9 在 f32 下舍入成 59.999996 被 floor 成 59
    let v = 1000.0_f64 / (cps.max(0.1) as f64) * 0.9;
    (v.floor() as i32).clamp(1, MAX_HOLD_MS)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    pub target: u32,
    pub cps: i32,
    pub hold_ms: i32,
    pub jitter_pct: i32,
    pub delay_s: f64,
}

impl Default for Params {
    fn default() -> Self {
        Self { target: 0x20, cps: 20, hold_ms: 10, jitter_pct: 10, delay_s: 0.5 }
    }
}

impl Params {
    pub fn from_config(c: &crate::config::Config) -> Self {
        Self { target: c.target, cps: c.cps, hold_ms: c.hold_ms, jitter_pct: c.jitter_pct, delay_s: c.delay_s }
    }
}

struct Rng(u64);

impl Rng {
    fn new() -> Self {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15);
        let addr = &t as *const u64 as u64;
        let seed = t ^ addr.rotate_left(17) ^ 0xD1B5_4A32_D192_ED03;
        Rng(if seed == 0 { 0x2545_F491_4F6C_DD1D } else { seed })
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// [0, 1)
    fn uniform(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// [-1, 1)
    fn symmetric(&mut self) -> f64 {
        self.uniform() * 2.0 - 1.0
    }
}

/// 剧情模式停止原因：0 正常/继续，1 光标隐藏，2 前台程序变化。
pub fn story_stop_reason_for(story_pid: u32, cursor_visible: bool, foreground_pid: u32) -> u8 {
    if story_pid == 0 || (cursor_visible && foreground_pid == story_pid) {
        STOP_REASON_NONE
    } else if !cursor_visible {
        STOP_REASON_CURSOR_HIDDEN
    } else {
        STOP_REASON_FOREGROUND_CHANGED
    }
}

struct Inner {
    params: Mutex<Params>,
    state: AtomicU8,
    count: AtomicU64,
    delay_deadline_ns: AtomicU64,
    story_pid: AtomicU32,
    auto_stop_reason: AtomicU8,
    stop_event: usize,
    timer: usize,
    thread: Mutex<Option<JoinHandle<()>>>,
    last_error: Mutex<Option<String>>,
    origin: Instant,
}

impl Inner {
    fn stop_requested(&self) -> bool {
        // 停止事件一旦置位，线程应立即退出
        unsafe {
            windows_sys::Win32::System::Threading::WaitForSingleObject(self.stop_event as HANDLE, 0)
                == WAIT_OBJECT_0
        }
    }

    /// 剧情模式：返回当前阻止继续连点的原因（0 表示允许继续；剧情模式未开启时始终为 0）。
    fn story_stop_reason(&self) -> u8 {
        let pid = self.story_pid.load(Ordering::Relaxed);
        if pid == 0 {
            return STOP_REASON_NONE;
        }
        story_stop_reason_for(pid, winapi::cursor_is_visible(), winapi::foreground_pid())
    }

    /// 等到 deadline；若期间收到停止信号或剧情模式检测到条件失效则提前返回 true。
    fn wait_until(&self, deadline: Instant) -> bool {
        loop {
            if self.stop_requested() {
                return true;
            }
            let reason = self.story_stop_reason();
            if reason != STOP_REASON_NONE {
                self.auto_stop_reason.store(reason, Ordering::Release);
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let remaining = deadline - now;
            let story_active = self.story_pid.load(Ordering::Relaxed) != 0;
            if self.timer != 0 && remaining > Duration::from_micros(300) {
                // SetWaitableTimer 的到期时间单位是 100 纳秒（负数表示相对时间），
                // 这里必须把纳秒换算成 100ns，否则 1 秒会被当成 100 秒。
                // 剧情模式需要及时响应光标隐藏/前台切换，把等待切成 8ms 小片逐次检查。
                let slice = if story_active { remaining.min(Duration::from_millis(8)) } else { remaining };
                let due_units = (slice.as_nanos() / 100) as i64;
                let due: i64 = -due_units.max(1);
                let timer = self.timer as HANDLE;
                let stop = self.stop_event as HANDLE;
                let handles: [HANDLE; 2] = [stop, timer];
                let ok = unsafe { SetWaitableTimer(timer, &due, 0, None, std::ptr::null_mut(), 0) };
                if ok != 0 {
                    let r = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
                    if r == WAIT_OBJECT_0 {
                        return true;
                    }
                    if r == WAIT_OBJECT_0 + 1 {
                        if story_active {
                            // 回到循环顶部重新检查剧情条件与剩余时间
                            continue;
                        }
                        // 定时器先到，剩余的亚毫秒尾巴用自旋补齐
                        while Instant::now() < deadline {
                            if self.stop_requested() {
                                return true;
                            }
                            std::hint::spin_loop();
                        }
                        return false;
                    }
                    // 其它返回值只可能是异常/失败，统一落到下面的兜底等待
                }
            }
            // 兜底：距离 deadline 较远时短睡 1ms，最后阶段自旋
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem > Duration::from_millis(2) {
                thread::sleep(Duration::from_millis(1));
            } else {
                std::hint::spin_loop();
            }
        }
    }

    fn wait_until_ns(&self, deadline_ns: u64) -> bool {
        self.wait_until(self.origin + Duration::from_nanos(deadline_ns))
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        unsafe {
            if self.stop_event != 0 {
                CloseHandle(self.stop_event as HANDLE);
            }
            if self.timer != 0 {
                CloseHandle(self.timer as HANDLE);
            }
        }
    }
}

pub struct Engine {
    inner: Arc<Inner>,
}

impl Engine {
    pub fn new() -> Engine {
        unsafe {
            let stop_event = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
            let timer = CreateWaitableTimerExW(
                std::ptr::null(),
                std::ptr::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS,
            );
            let timer = if timer.is_null() {
                windows_sys::Win32::System::Threading::CreateWaitableTimerW(std::ptr::null(), 0, std::ptr::null())
            } else {
                timer
            };
            Engine {
                inner: Arc::new(Inner {
                    params: Mutex::new(Params::default()),
                    state: AtomicU8::new(STATE_IDLE),
                    count: AtomicU64::new(0),
                    delay_deadline_ns: AtomicU64::new(0),
                    story_pid: AtomicU32::new(0),
                    auto_stop_reason: AtomicU8::new(STOP_REASON_NONE),
                    stop_event: stop_event as usize,
                    timer: timer as usize,
                    thread: Mutex::new(None),
                    last_error: Mutex::new(None),
                    origin: Instant::now(),
                }),
            }
        }
    }

    pub fn set_params(&self, p: Params) {
        *self.inner.params.lock().unwrap_or_else(|e| e.into_inner()) = p;
    }

    /// 设置剧情模式锁定程序进程 ID；0 表示关闭剧情模式校验。
    pub fn set_story_pid(&self, pid: u32) {
        self.inner.story_pid.store(pid, Ordering::Release);
    }

    pub fn auto_stop_reason(&self) -> u8 {
        self.inner.auto_stop_reason.load(Ordering::Acquire)
    }

    pub fn clear_auto_stop_reason(&self) {
        self.inner.auto_stop_reason.store(STOP_REASON_NONE, Ordering::Release);
    }

    pub fn state(&self) -> u8 {
        self.inner.state.load(Ordering::Acquire)
    }

    pub fn is_active(&self) -> bool {
        self.state() != STATE_IDLE
    }

    pub fn count(&self) -> u64 {
        self.inner.count.load(Ordering::Relaxed)
    }

    pub fn remaining_delay(&self) -> f32 {
        if self.state() != STATE_DELAYING {
            return 0.0;
        }
        let deadline = self.inner.delay_deadline_ns.load(Ordering::Relaxed);
        let now = self.inner.origin.elapsed().as_nanos() as u64;
        deadline.saturating_sub(now) as f32 / 1e9
    }

    pub fn last_error(&self) -> Option<String> {
        self.inner.last_error.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// 开始连点。返回 false 表示已在运行或线程创建失败。
    pub fn start(&self) -> bool {
        let inner = self.inner.clone();
        // 持有 thread 锁完成「检查旧线程句柄 → 回收 → 启动 → 保存新句柄」，避免并发启动竞态。
        let mut thread_slot = inner.thread.lock().unwrap_or_else(|e| e.into_inner());
        if self.is_active() {
            return false;
        }
        // 引擎可能因注入失败自行退出（状态已回到 IDLE，但 JoinHandle 仍在）；
        // 这里必须回收旧句柄，否则之后每次 start() 都会误判为仍在运行。
        if let Some(old) = thread_slot.take() {
            let _ = old.join();
        }
        *inner.last_error.lock().unwrap_or_else(|e| e.into_inner()) = None;
        inner.auto_stop_reason.store(STOP_REASON_NONE, Ordering::Release);
        inner.count.store(0, Ordering::Release);
        unsafe {
            ResetEvent(inner.stop_event as HANDLE);
        }
        // 只读取一次参数快照并传给线程，避免 start() 与线程读到不同的 delay_s。
        let params = *inner.params.lock().unwrap_or_else(|e| e.into_inner());
        if params.delay_s > 0.0 {
            let ns = inner.origin.elapsed().as_nanos() as u64
                + (params.delay_s * 1_000_000_000.0).min(u64::MAX as f64) as u64;
            inner.delay_deadline_ns.store(ns, Ordering::Release);
            inner.state.store(STATE_DELAYING, Ordering::Release);
        } else {
            inner.delay_deadline_ns.store(0, Ordering::Release);
            inner.state.store(STATE_RUNNING, Ordering::Release);
        }
        let thread_inner = inner.clone();
        let t = thread::Builder::new()
            .name("KeyPulseEngine".to_string())
            .stack_size(128 * 1024)
            .spawn(move || run_loop(thread_inner, params));
        match t {
            Ok(h) => {
                *thread_slot = Some(h);
                true
            }
            Err(_) => {
                self.inner.state.store(STATE_IDLE, Ordering::Release);
                false
            }
        }
    }

    /// 请求停止并等待线程完全退出，返回时状态必为 Idle。
    pub fn stop_and_wait(&self) {
        let inner = &self.inner;
        unsafe {
            SetEvent(inner.stop_event as HANDLE);
        }
        let handle = inner.thread.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(h) = handle {
            let _ = h.join();
        }
        inner.state.store(STATE_IDLE, Ordering::Release);
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // 线程闭包自身也持有 Arc<Inner>，不能靠 strong_count 判断是否是最后一个持有者；
        // Engine 不再实现 Clone，直接停止并等待工作线程退出。
        self.stop_and_wait();
    }
}

fn run_loop(inner: Arc<Inner>, initial: Params) {
    // release profile 使用 panic = "abort"，panic 无法被捕获，因此不保留 catch_unwind 死代码
    run_inner(&inner, initial);
    inner.state.store(STATE_IDLE, Ordering::Release);
}

fn set_inject_error(inner: &Inner) {
    let mut e = inner.last_error.lock().unwrap_or_else(|e| e.into_inner());
    if e.is_none() {
        *e = Some("输入注入被拒：请以管理员身份运行".to_string());
    }
}

fn run_inner(inner: &Inner, initial: Params) {
    if initial.delay_s > 0.0 {
        let deadline = inner.delay_deadline_ns.load(Ordering::Acquire);
        if inner.wait_until_ns(deadline) {
            return;
        }
        inner.state.store(STATE_RUNNING, Ordering::Release);
    }
    let mut rng = Rng::new();
    loop {
        if inner.stop_requested() {
            break;
        }
        let reason = inner.story_stop_reason();
        if reason != STOP_REASON_NONE {
            inner.auto_stop_reason.store(reason, Ordering::Release);
            break;
        }
        let p = *inner.params.lock().unwrap_or_else(|e| e.into_inner());
        let cps = p.cps.clamp(1, MAX_CPS) as f64;
        let period_base = 1.0 / cps;
        let jitter = p.jitter_pct.clamp(0, MAX_JITTER_PCT) as f64 / 100.0;
        let period = if jitter > 0.0 { period_base * (1.0 + rng.symmetric() * jitter) } else { period_base };
        let period = period.max(0.001);
        let hold = (p.hold_ms.max(1) as f64 / 1000.0).min(period * 0.9);

        let use_scan = winapi::supports_scancode(p.target);
        let t0 = Instant::now();
        if !winapi::inject_key(p.target, true, use_scan) {
            set_inject_error(inner);
            break;
        }
        let stopped = inner.wait_until(t0 + Duration::from_secs_f64(hold));
        // 抬起失败时补发一次，尽量不把按键按下状态留在系统里
        let mut up_ok = winapi::inject_key(p.target, false, use_scan);
        if !up_ok {
            up_ok = winapi::inject_key(p.target, false, use_scan);
        }
        if !up_ok {
            set_inject_error(inner);
            break;
        }
        if stopped {
            break;
        }
        inner.count.fetch_add(1, Ordering::Release);
        if inner.wait_until(t0 + Duration::from_secs_f64(period)) {
            break;
        }
    }
    // 正常退出路径上的抬起已在上方发送
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hold_bound_matches_legacy() {
        assert_eq!(hold_upper_bound(1.0), 200);
        assert_eq!(hold_upper_bound(15.0), 60);
        assert_eq!(hold_upper_bound(50.0), 18);
        assert_eq!(hold_upper_bound(4.0), 200);
    }

    #[test]
    fn delay_transitions_to_running_on_time() {
        let e = Engine::new();
        e.set_params(Params { target: 0x87, cps: 10, hold_ms: 5, jitter_pct: 0, delay_s: 0.3 });
        assert!(e.start());
        assert_eq!(e.state(), STATE_DELAYING);
        thread::sleep(Duration::from_millis(120));
        assert_eq!(e.state(), STATE_DELAYING);
        thread::sleep(Duration::from_millis(380));
        assert_eq!(e.state(), STATE_RUNNING, "延迟到点后必须进入运行态");
        e.stop_and_wait();
        assert_eq!(e.state(), STATE_IDLE);
    }

    #[test]
    fn restart_after_worker_exit_without_stop_and_wait() {
        let e = Engine::new();
        e.set_params(Params { target: 0x87, cps: 10, hold_ms: 5, jitter_pct: 0, delay_s: 0.3 });
        assert!(e.start());
        // 模拟工作线程自行退出（例如注入失败）：只置停止事件，不调用 stop_and_wait，JoinHandle 留在 thread 中。
        unsafe {
            SetEvent(e.inner.stop_event as HANDLE);
        }
        for _ in 0..100 {
            if !e.is_active() {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!e.is_active());
        assert!(e.inner.thread.lock().unwrap().is_some());
        // 修复前这里会因旧句柄仍存在而返回 false，且之后永远无法再启动。
        e.set_params(Params { target: 0x87, cps: 10, hold_ms: 5, jitter_pct: 0, delay_s: 0.3 });
        assert!(e.start(), "异常退出后必须能回收旧句柄并重新启动");
        e.stop_and_wait();
        assert_eq!(e.state(), STATE_IDLE);
    }

    #[test]
    fn drop_stops_running_worker() {
        let e = Engine::new();
        e.set_params(Params { target: 0x87, cps: 10, hold_ms: 5, jitter_pct: 0, delay_s: 0.3 });
        assert!(e.start());
        let weak = Arc::downgrade(&e.inner);
        drop(e);
        assert!(weak.upgrade().is_none(), "Engine 被丢弃时工作线程必须已停止并释放 Inner");
    }

    #[test]
    fn story_stop_reason_detects_cursor_and_foreground() {
        assert_eq!(story_stop_reason_for(0, false, 0), STOP_REASON_NONE);
        assert_eq!(story_stop_reason_for(123, true, 123), STOP_REASON_NONE);
        assert_eq!(story_stop_reason_for(123, false, 123), STOP_REASON_CURSOR_HIDDEN);
        assert_eq!(story_stop_reason_for(123, true, 456), STOP_REASON_FOREGROUND_CHANGED);
        assert_eq!(story_stop_reason_for(123, false, 456), STOP_REASON_CURSOR_HIDDEN);
    }

    #[test]
    fn rng_uniform_in_range() {
        let mut r = Rng::new();
        for _ in 0..10000 {
            let u = r.uniform();
            assert!((0.0..1.0).contains(&u));
            let s = r.symmetric();
            assert!((-1.0..1.0).contains(&s));
        }
    }
}