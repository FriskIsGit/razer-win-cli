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
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};
    use std::ptr::null_mut;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::OnceLock;
    use std::time::Duration;

    const WH_MOUSE_LL: i32 = 14;
    const WM_QUIT: u32 = 0x0012;
    // Posted to our own thread: the low byte carries 1 for a synthetic press and 0 for a release,
    // the next byte carries the source button index. The value 0x8001 is WM_APP + 1.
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

    static THREAD_ID: AtomicU32 = AtomicU32::new(0);
    // Bit set per source button currently held, so duplicate down/up events
    // forward only on real transitions.
    static PRESSED: AtomicU32 = AtomicU32::new(0);
    static MAPPINGS: OnceLock<Vec<Binding>> = OnceLock::new();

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

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Button {
        Left,
        Right,
        Middle,
        Back,
        Forward,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Target {
        Key { vk: u16, scan: u16 },
        Mouse(Button),
    }

    #[derive(Clone, Copy)]
    struct Binding {
        source: Button,
        target: Target,
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn button_index(button: Button) -> u32 {
        match button {
            Button::Left => 0,
            Button::Right => 1,
            Button::Middle => 2,
            Button::Back => 3,
            Button::Forward => 4,
        }
    }

    fn button_from_index(index: u32) -> Option<Button> {
        match index {
            0 => Some(Button::Left),
            1 => Some(Button::Right),
            2 => Some(Button::Middle),
            3 => Some(Button::Back),
            4 => Some(Button::Forward),
            _ => None,
        }
    }

    fn button_bit(button: Button) -> u32 {
        1 << button_index(button)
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

    unsafe fn send_mouse(button: Button, down: bool) {
        let (flags, mouse_data) = match button {
            Button::Left => (if down { MOUSEEVENTF_LEFTDOWN } else { MOUSEEVENTF_LEFTUP }, 0),
            Button::Right => (if down { MOUSEEVENTF_RIGHTDOWN } else { MOUSEEVENTF_RIGHTUP }, 0),
            Button::Middle => (if down { MOUSEEVENTF_MIDDLEDOWN } else { MOUSEEVENTF_MIDDLEUP }, 0),
            Button::Back => (if down { MOUSEEVENTF_XDOWN } else { MOUSEEVENTF_XUP }, XBUTTON1),
            Button::Forward => (if down { MOUSEEVENTF_XDOWN } else { MOUSEEVENTF_XUP }, XBUTTON2),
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

    fn identify_button(w_param: usize, info: &MsllHookStruct) -> Option<(Button, bool)> {
        let is_down = match w_param {
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => true,
            WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => false,
            WM_XBUTTONDOWN => true,
            WM_XBUTTONUP => false,
            _ => return None,
        };
        let button = match w_param {
            WM_LBUTTONDOWN | WM_LBUTTONUP => Button::Left,
            WM_RBUTTONDOWN | WM_RBUTTONUP => Button::Right,
            WM_MBUTTONDOWN | WM_MBUTTONUP => Button::Middle,
            WM_XBUTTONDOWN | WM_XBUTTONUP => {
                let xbutton = (info.mouse_data >> 16) as u32;
                if xbutton == XBUTTON1 {
                    Button::Back
                } else if xbutton == XBUTTON2 {
                    Button::Forward
                } else {
                    return None;
                }
            }
            _ => return None,
        };
        Some((button, is_down))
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

    unsafe extern "system" fn mouse_proc(code: i32, w_param: usize, l_param: isize) -> isize {
        if code < 0 {
            return CallNextHookEx(null_mut(), code, w_param, l_param);
        }
        let info = &*(l_param as *const MsllHookStruct);
        if info.flags & LLMHF_INJECTED != 0 {
            return CallNextHookEx(null_mut(), code, w_param, l_param);
        }
        let Some((button, is_down)) = identify_button(w_param, info) else {
            return CallNextHookEx(null_mut(), code, w_param, l_param);
        };
        let Some(mappings) = MAPPINGS.get() else {
            return CallNextHookEx(null_mut(), code, w_param, l_param);
        };
        if !mappings.iter().any(|binding| binding.source == button) {
            return CallNextHookEx(null_mut(), code, w_param, l_param);
        }
        let bit = button_bit(button);
        let was_pressed = if is_down {
            PRESSED.fetch_or(bit, Ordering::SeqCst) & bit != 0
        } else {
            PRESSED.fetch_and(!bit, Ordering::SeqCst) & bit != 0
        };
        if is_down != was_pressed {
            // Never inject here: hand the work to the message loop and return.
            let thread_id = THREAD_ID.load(Ordering::SeqCst);
            if thread_id != 0 {
                let packed = (button_index(button) << 8) | u32::from(is_down);
                PostThreadMessageW(thread_id, WM_APP_REMAP, packed as usize, 0);
            }
        }
        1
    }

    fn parse_from(raw: &str) -> Result<Button, String> {
        match raw.to_ascii_lowercase().as_str() {
            "left" | "lmb" | "mouse1" | "m1" => Ok(Button::Left),
            "right" | "rmb" | "mouse2" | "m2" => Ok(Button::Right),
            "middle" | "mmb" | "mouse3" | "m3" => Ok(Button::Middle),
            "back" | "x1" | "mouse4" | "m4" => Ok(Button::Back),
            "forward" | "x2" | "mouse5" | "m5" => Ok(Button::Forward),
            other => Err(format!(
                "unknown mouse button {other:?}; use left, right, middle, back, forward, x1, x2"
            )),
        }
    }

    fn parse_to(raw: &str) -> Result<Target, String> {
        let lower = raw.to_ascii_lowercase();
        let vk = match lower.as_str() {
            "left" | "lmb" | "mouse1" | "m1" => return Ok(Target::Mouse(Button::Left)),
            "right" | "rmb" | "mouse2" | "m2" => return Ok(Target::Mouse(Button::Right)),
            "middle" | "mmb" | "mouse3" | "m3" => return Ok(Target::Mouse(Button::Middle)),
            "back" | "x1" | "mouse4" | "m4" => return Ok(Target::Mouse(Button::Back)),
            "forward" | "x2" | "mouse5" | "m5" => return Ok(Target::Mouse(Button::Forward)),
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

    fn take_seconds(args: &[String]) -> Result<(Option<u64>, Vec<String>), String> {
        let mut seconds = None;
        let mut mapping_args = Vec::new();
        let mut index = 0;
        while index < args.len() {
            if args[index] == "--seconds" {
                let Some(value) = args.get(index + 1) else {
                    return Err("--seconds requires <n>".into());
                };
                seconds = Some(parse_seconds_value(value)?);
                index += 2;
                continue;
            }
            mapping_args.push(args[index].clone());
            index += 1;
        }
        Ok((seconds, mapping_args))
    }

    fn parse_seconds_value(value: &str) -> Result<u64, String> {
        let seconds = value
            .parse::<u64>()
            .map_err(|error| format!("invalid seconds: {error}"))?;
        if seconds == 0 {
            return Err("--seconds must be at least 1".into());
        }
        Ok(seconds)
    }

    fn parse_bindings(mapping_args: &[String]) -> Result<Vec<Binding>, String> {
        if mapping_args.is_empty() || mapping_args.len() % 2 != 0 {
            return Err(usage());
        }
        let mut bindings: Vec<Binding> = Vec::with_capacity(mapping_args.len() / 2);
        for pair in mapping_args.chunks(2) {
            let source = parse_from(&pair[0])?;
            if bindings.iter().any(|binding| binding.source == source) {
                return Err(format!("duplicate source button {:?}", pair[0]));
            }
            let target = parse_to(&pair[1])?;
            bindings.push(Binding { source, target });
        }
        Ok(bindings)
    }

    // Tracks how many sources currently hold each target so overlapping holds
    // inject one target down and one target up.
    unsafe fn apply_hold(holds: &mut Vec<(Target, u32)>, target: Target, down: bool) {
        if let Some(position) = holds.iter().position(|(held, _)| *held == target) {
            let count = &mut holds[position].1;
            if down {
                if *count == 0 {
                    send_target(target, true);
                }
                *count += 1;
            } else if *count > 0 {
                *count -= 1;
                if *count == 0 {
                    send_target(target, false);
                }
            }
            return;
        }
        if down {
            send_target(target, true);
            holds.push((target, 1));
        }
    }

    fn usage() -> String {
        "usage: rebind <from> <to> [<from> <to> ...] [--seconds <n>]\n  from: left, right, middle, back, forward, x1, x2\n  to: a-z, 0-9, f1-f24, enter, space, tab, esc, up, down, arrow-left, arrow-right, or a mouse button (left, right, middle, back, forward, x1, x2)\n  Repeat <from> <to> pairs to remap several buttons at once.".into()
    }

    pub fn run(args: &[String]) -> Result<(), String> {
        let (seconds, mapping_args) = take_seconds(args)?;
        let bindings = parse_bindings(&mapping_args)?;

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

        PRESSED.store(0, Ordering::SeqCst);
        if MAPPINGS.set(bindings).is_err() {
            return Err("rebind mappings already initialized".into());
        }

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

        let bindings = MAPPINGS.get().expect("bindings set before hook");
        for (pair, binding) in mapping_args.chunks(2).zip(bindings) {
            match binding.target {
                Target::Key { scan, .. } => {
                    println!("rebinding {} -> {} (scan {scan:#04x})", pair[0], pair[1])
                }
                Target::Mouse(_) => println!("rebinding {} -> mouse {}", pair[0], pair[1]),
            }
        }
        if let Some(value) = seconds {
            println!("test window: {value} seconds");
        } else {
            println!("press Ctrl+C to stop");
        }
        if bindings
            .iter()
            .any(|binding| matches!(binding.source, Button::Left | Button::Right | Button::Middle))
        {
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

        let mut holds: Vec<(Target, u32)> = Vec::new();
        let mut msg: Msg = unsafe { zeroed() };
        loop {
            let result = unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) };
            if result == 0 || result == -1 {
                break;
            }
            if msg.message == WM_APP_REMAP {
                let index = (msg.w_param >> 8) as u32;
                let down = msg.w_param & 1 != 0;
                let Some(button) = button_from_index(index) else {
                    continue;
                };
                let Some(binding) = bindings.iter().find(|binding| binding.source == button) else {
                    continue;
                };
                unsafe { apply_hold(&mut holds, binding.target, down) };
                continue;
            }
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        // Remove the hook before the final releases so it cannot re-enter us.
        unsafe { UnhookWindowsHookEx(hook) };
        for (target, count) in &holds {
            if *count > 0 {
                unsafe { send_target(*target, false) };
            }
        }
        holds.clear();
        unsafe {
            SetConsoleCtrlHandler(Some(ctrl_handler), 0);
        }
        THREAD_ID.store(0, Ordering::SeqCst);
        println!("rebind stopped");
        Ok(())
    }
}
