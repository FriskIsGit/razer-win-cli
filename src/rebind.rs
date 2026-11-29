//! Windows global mouse-to-key and mouse-to-mouse rebinding for testing.
//!
//! A `WH_MOUSE_LL` callback runs on the system input path, so it must return
//! almost immediately. Calling `SendInput` from inside it makes the injected
//! event wait on the input thread that is itself waiting for the callback to
//! return: a circular wait that stalls every input event until
//! `LowLevelHooksTimeout` (up to 1 s) and freezes the cursor system-wide.
//!
//! So the hook callback only records the press/release and posts a message to
//! its own thread; the message loop performs the `SendInput` after the callback
//! has returned. This is the pattern the Win32 docs recommend.

#[cfg(target_os = "windows")]
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};

#[cfg(target_os = "windows")]
static FROM_BUTTON: AtomicU8 = AtomicU8::new(0);
#[cfg(target_os = "windows")]
static PRESSED: AtomicBool = AtomicBool::new(false);
#[cfg(target_os = "windows")]
static THREAD_ID: AtomicU32 = AtomicU32::new(0);

pub fn cmd_rebind(args: &[String]) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        windows::run(args)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = args;
        Err("rebind is only supported on Windows for now".into())
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use super::*;
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};
    use std::ptr::null_mut;
    use std::time::Duration;

    const WH_MOUSE_LL: i32 = 14;
    const WM_QUIT: u32 = 0x0012;
    // Posted to our own thread: w_param carries 1 for a synthetic press and 0
    // for a release. The value 0x8001 is WM_APP + 1.
    const WM_APP_REMAP: u32 = 0x8001;
    const WM_LBUTTONDOWN: usize = 0x0201;
    const WM_LBUTTONUP: usize = 0x0202;
    const WM_RBUTTONDOWN: usize = 0x0204;
    const WM_RBUTTONUP: usize = 0x0205;
    const WM_MBUTTONDOWN: usize = 0x0207;
    const WM_MBUTTONUP: usize = 0x0208;
    const WM_XBUTTONDOWN: usize = 0x020B;
    const WM_XBUTTONUP: usize = 0x020C;
    const LLMHF_INJECTED: u32 = 0x00000001;
    const INPUT_MOUSE: u32 = 0;
    const INPUT_KEYBOARD: u32 = 1;
    const KEYEVENTF_EXTENDEDKEY: u32 = 0x0001;
    const KEYEVENTF_KEYUP: u32 = 0x0002;
    const KEYEVENTF_SCANCODE: u32 = 0x0008;
    const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
    const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
    const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
    const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
    const MOUSEEVENTF_MIDDLEDOWN: u32 = 0x0020;
    const MOUSEEVENTF_MIDDLEUP: u32 = 0x0040;
    const MOUSEEVENTF_XDOWN: u32 = 0x0080;
    const MOUSEEVENTF_XUP: u32 = 0x0100;
    const XBUTTON1: u32 = 0x0001;
    const XBUTTON2: u32 = 0x0002;
    const MAPVK_VK_TO_VSC: u32 = 0;
    const CTRL_C_EVENT: u32 = 0;
    const CTRL_BREAK_EVENT: u32 = 1;
    const ERROR_ALREADY_EXISTS: u32 = 183;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct MsllHookStruct {
        pt: Point,
        mouse_data: u32,
        flags: u32,
        time: u32,
        extra_info: usize,
    }

    #[repr(C)]
    struct Msg {
        hwnd: *mut c_void,
        message: u32,
        w_param: usize,
        l_param: isize,
        time: u32,
        pt: Point,
    }

    #[repr(C)]
    #[derive(Copy, Clone)]
    struct KeybdInput {
        w_vk: u16,
        w_scan: u16,
        dw_flags: u32,
        time: u32,
        dw_extra_info: usize,
    }

    #[repr(C)]
    #[derive(Copy, Clone)]
    struct MouseInput {
        dx: i32,
        dy: i32,
        mouse_data: u32,
        dw_flags: u32,
        time: u32,
        dw_extra_info: usize,
    }

    #[repr(C)]
    union InputUnion {
        ki: KeybdInput,
        mi: MouseInput,
        _pad: [u8; 32],
    }

    #[repr(C)]
    struct Input {
        type_: u32,
        u: InputUnion,
    }

    type HookProc = Option<unsafe extern "system" fn(i32, usize, isize) -> isize>;
    type CtrlHandler = Option<unsafe extern "system" fn(u32) -> i32>;

    extern "system" {
        fn SetWindowsHookExW(
            id_hook: i32,
            lpfn: HookProc,
            hmod: *mut c_void,
            thread_id: u32,
        ) -> *mut c_void;
        fn UnhookWindowsHookEx(hhk: *mut c_void) -> i32;
        fn CallNextHookEx(hhk: *mut c_void, code: i32, w_param: usize, l_param: isize) -> isize;
        fn GetMessageW(
            msg: *mut Msg,
            hwnd: *mut c_void,
            filter_min: u32,
            filter_max: u32,
        ) -> i32;
        fn PeekMessageW(
            msg: *mut Msg,
            hwnd: *mut c_void,
            filter_min: u32,
            filter_max: u32,
            remove: u32,
        ) -> i32;
        fn TranslateMessage(msg: *const Msg) -> i32;
        fn DispatchMessageW(msg: *const Msg) -> isize;
        fn PostThreadMessageW(
            thread_id: u32,
            msg: u32,
            w_param: usize,
            l_param: isize,
        ) -> i32;
        fn GetCurrentThreadId() -> u32;
        fn SendInput(count: u32, inputs: *const Input, size: i32) -> u32;
        fn MapVirtualKeyW(code: u32, map_type: u32) -> u32;
        fn SetConsoleCtrlHandler(handler: CtrlHandler, add: i32) -> i32;
        fn CreateMutexW(attrs: *const c_void, owner: i32, name: *const u16) -> *mut c_void;
        fn GetLastError() -> u32;
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe extern "system" fn ctrl_handler(ctrl_type: u32) -> i32 {
        if ctrl_type == CTRL_C_EVENT || ctrl_type == CTRL_BREAK_EVENT {
            let thread_id = THREAD_ID.load(Ordering::SeqCst);
            if thread_id != 0 && PostThreadMessageW(thread_id, WM_QUIT, 0, 0) != 0 {
                return 1;
            }
            // Could not request a graceful stop: let the default handler end us.
            return 0;
        }
        0
    }

    fn is_extended_key(vk: u16) -> bool {
        matches!(
            vk,
            0x21..=0x28 | 0x2D | 0x2E | 0x5B | 0x5C | 0x5D | 0x6F | 0x90 | 0x91
        )
    }

    unsafe fn send_key(vk: u16, scan: u16, up: bool) {
        let mut flags = KEYEVENTF_SCANCODE;
        if is_extended_key(vk) {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if up {
            flags |= KEYEVENTF_KEYUP;
        }
        let mut input: Input = zeroed();
        input.type_ = INPUT_KEYBOARD;
        input.u.ki = KeybdInput {
            w_vk: 0,
            w_scan: scan,
            dw_flags: flags,
            time: 0,
            dw_extra_info: 0,
        };
        SendInput(1, &input, size_of::<Input>() as i32);
    }

    unsafe fn send_mouse(button: u8, down: bool) {
        let (flags, mouse_data) = match button {
            1 => (if down { MOUSEEVENTF_LEFTDOWN } else { MOUSEEVENTF_LEFTUP }, 0),
            2 => (if down { MOUSEEVENTF_RIGHTDOWN } else { MOUSEEVENTF_RIGHTUP }, 0),
            3 => (if down { MOUSEEVENTF_MIDDLEDOWN } else { MOUSEEVENTF_MIDDLEUP }, 0),
            4 => (if down { MOUSEEVENTF_XDOWN } else { MOUSEEVENTF_XUP }, XBUTTON1),
            5 => (if down { MOUSEEVENTF_XDOWN } else { MOUSEEVENTF_XUP }, XBUTTON2),
            _ => return,
        };
        let mut input: Input = zeroed();
        input.type_ = INPUT_MOUSE;
        input.u.mi = MouseInput {
            dx: 0,
            dy: 0,
            mouse_data,
            dw_flags: flags,
            time: 0,
            dw_extra_info: 0,
        };
        SendInput(1, &input, size_of::<Input>() as i32);
    }

    unsafe fn send_target(target: Target, down: bool) {
        match target {
            Target::Key { vk, scan } => send_key(vk, scan, !down),
            Target::Mouse(button) => send_mouse(button, down),
        }
    }

    fn match_event(from: u8, w_param: usize, info: &MsllHookStruct) -> Option<bool> {
        match from {
            1 => match w_param {
                WM_LBUTTONDOWN => Some(true),
                WM_LBUTTONUP => Some(false),
                _ => None,
            },
            2 => match w_param {
                WM_RBUTTONDOWN => Some(true),
                WM_RBUTTONUP => Some(false),
                _ => None,
            },
            3 => match w_param {
                WM_MBUTTONDOWN => Some(true),
                WM_MBUTTONUP => Some(false),
                _ => None,
            },
            4 | 5 => {
                if w_param != WM_XBUTTONDOWN && w_param != WM_XBUTTONUP {
                    return None;
                }
                let xbutton = (info.mouse_data >> 16) as u16;
                let expected = if from == 4 { 1 } else { 2 };
                if xbutton != expected {
                    return None;
                }
                match w_param {
                    WM_XBUTTONDOWN => Some(true),
                    WM_XBUTTONUP => Some(false),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    unsafe extern "system" fn mouse_proc(code: i32, w_param: usize, l_param: isize) -> isize {
        if code < 0 {
            return CallNextHookEx(null_mut(), code, w_param, l_param);
        }
        let info = &*(l_param as *const MsllHookStruct);
        if info.flags & LLMHF_INJECTED != 0 {
            return CallNextHookEx(null_mut(), code, w_param, l_param);
        }
        let Some(is_down) = match_event(FROM_BUTTON.load(Ordering::SeqCst), w_param, info) else {
            return CallNextHookEx(null_mut(), code, w_param, l_param);
        };
        // Forward only real down/up transitions of the source button.
        let was_pressed = PRESSED.swap(is_down, Ordering::SeqCst);
        if is_down != was_pressed {
            // Never inject here: hand the work to the message loop and return.
            let thread_id = THREAD_ID.load(Ordering::SeqCst);
            if thread_id != 0 {
                let press: usize = if is_down { 1 } else { 0 };
                PostThreadMessageW(thread_id, WM_APP_REMAP, press, 0);
            }
        }
        1
    }

    fn parse_from(raw: &str) -> Result<u8, String> {
        match raw.to_ascii_lowercase().as_str() {
            "left" | "lmb" => Ok(1),
            "right" | "rmb" => Ok(2),
            "middle" | "mmb" => Ok(3),
            "back" | "x1" | "mouse4" | "m4" => Ok(4),
            "forward" | "x2" | "mouse5" | "m5" => Ok(5),
            other => Err(format!(
                "unknown mouse button {other:?}; use left, right, middle, back, forward, x1, x2"
            )),
        }
    }

    #[derive(Clone, Copy)]
    enum Target {
        Key { vk: u16, scan: u16 },
        Mouse(u8),
    }

    fn parse_to(raw: &str) -> Result<Target, String> {
        let lower = raw.to_ascii_lowercase();
        let vk = match lower.as_str() {
            "left" | "lmb" | "mouse1" | "m1" => return Ok(Target::Mouse(1)),
            "right" | "rmb" | "mouse2" | "m2" => return Ok(Target::Mouse(2)),
            "middle" | "mmb" | "mouse3" | "m3" => return Ok(Target::Mouse(3)),
            "back" | "x1" | "mouse4" | "m4" => return Ok(Target::Mouse(4)),
            "forward" | "x2" | "mouse5" | "m5" => return Ok(Target::Mouse(5)),
            "up" => 0x26,
            "down" => 0x28,
            "arrow-left" | "arrowleft" => 0x25,
            "arrow-right" | "arrowright" => 0x27,
            "enter" => 0x0D,
            "space" => 0x20,
            "tab" => 0x09,
            "esc" | "escape" => 0x1B,
            "backspace" => 0x08,
            "delete" | "del" => 0x2E,
            _ => {
                let Some(vk) = parse_letter_or_function(&lower) else {
                    return Err(format!(
                        "unknown key {raw:?}; use a-z, 0-9, f1-f24, enter, space, tab, esc, arrows, or a mouse button"
                    ));
                };
                vk
            }
        };
        let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) as u16 };
        if scan == 0 {
            return Err(format!("no scan code for key {raw:?}"));
        }
        Ok(Target::Key { vk, scan })
    }

    fn parse_letter_or_function(lower: &str) -> Option<u16> {
        if lower.len() == 1 {
            let ch = lower.chars().next().unwrap();
            if ch.is_ascii_alphanumeric() {
                return Some(ch.to_ascii_uppercase() as u16);
            }
        }
        let number = lower.strip_prefix('f')?;
        let index = number.parse::<u8>().ok()?;
        if !(1..=24).contains(&index) {
            return None;
        }
        Some(0x70 + u16::from(index - 1))
    }

    fn parse_seconds(args: &[String]) -> Result<Option<u64>, String> {
        if args.is_empty() {
            return Ok(None);
        }
        if args[0] != "--seconds" {
            return Err(format!("unknown rebind flag {:?}", args[0]));
        }
        let Some(value) = args.get(1) else {
            return Err("--seconds requires <n>".into());
        };
        let seconds = value
            .parse::<u64>()
            .map_err(|error| format!("invalid seconds: {error}"))?;
        if seconds == 0 {
            return Err("--seconds must be at least 1".into());
        }
        Ok(Some(seconds))
    }

    fn usage() -> String {
        "usage: rebind <from> <to> [--seconds <n>]\n  from: left, right, middle, back, forward, x1, x2\n  to: a-z, 0-9, f1-f24, enter, space, tab, esc, up, down, arrow-left, arrow-right, or a mouse button (left, right, middle, back, forward, x1, x2)".into()
    }

    pub fn run(args: &[String]) -> Result<(), String> {
        let Some(from_raw) = args.first() else {
            return Err(usage());
        };
        let Some(to_raw) = args.get(1) else {
            return Err(usage());
        };
        let from = parse_from(from_raw)?;
        let target = parse_to(to_raw)?;
        let seconds = parse_seconds(&args[2..])?;

        // One instance at a time: keep a single global hook so behavior stays predictable.
        let mutex_name = wide("Local\\razer-rebind");
        let mutex = unsafe { CreateMutexW(null_mut(), 0, mutex_name.as_ptr()) };
        let last_error = unsafe { GetLastError() };
        if mutex.is_null() {
            return Err("failed to create rebind mutex".into());
        }
        if last_error == ERROR_ALREADY_EXISTS {
            return Err("another rebind is already running; stop it first".into());
        }

        FROM_BUTTON.store(from, Ordering::SeqCst);
        PRESSED.store(false, Ordering::SeqCst);

        // Create this thread's message queue before installing the ctrl handler
        // so PostThreadMessageW from the handler always has a queue to target.
        unsafe {
            let mut msg: Msg = zeroed();
            PeekMessageW(&mut msg, null_mut(), 0, 0, 0);
        }

        THREAD_ID.store(unsafe { GetCurrentThreadId() }, Ordering::SeqCst);
        unsafe {
            SetConsoleCtrlHandler(Some(ctrl_handler), 1);
        }
        let hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), null_mut(), 0) };
        if hook.is_null() {
            let error = std::io::Error::last_os_error();
            unsafe { SetConsoleCtrlHandler(Some(ctrl_handler), 0) };
            THREAD_ID.store(0, Ordering::SeqCst);
            return Err(format!("SetWindowsHookExW failed: {error}"));
        }

        match target {
            Target::Key { scan, .. } => {
                println!("rebinding {from_raw} -> key {to_raw} (scan {scan:#04x})")
            }
            Target::Mouse(_) => println!("rebinding {from_raw} -> mouse button {to_raw}"),
        }
        if let Some(value) = seconds {
            println!("test window: {value} seconds");
        } else {
            println!("press Ctrl+C to stop");
        }
        if from <= 3 {
            println!("warning: remapping a primary mouse button suppresses normal clicking");
        }

        if let Some(value) = seconds {
            let target_thread = unsafe { GetCurrentThreadId() };
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(value));
                unsafe {
                    PostThreadMessageW(target_thread, WM_QUIT, 0, 0);
                }
            });
        }

        let mut injected_down = false;
        let mut msg: Msg = unsafe { zeroed() };
        loop {
            let result = unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) };
            if result == 0 || result == -1 {
                break;
            }
            if msg.message == WM_APP_REMAP {
                let down = msg.w_param != 0;
                unsafe { send_target(target, down) };
                injected_down = down;
                continue;
            }
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        // Remove the hook before the final release so it cannot re-enter us.
        unsafe { UnhookWindowsHookEx(hook) };
        if injected_down {
            unsafe { send_target(target, false) };
        }
        unsafe {
            SetConsoleCtrlHandler(Some(ctrl_handler), 0);
        }
        THREAD_ID.store(0, Ordering::SeqCst);
        println!("rebind stopped");
        Ok(())
    }
}
