#![allow(unsafe_code)]
#![allow(dead_code)]

use std::time::{Duration, Instant};

pub fn base64_decode(input: &str) -> Vec<u8> {
    let mut output = Vec::with_capacity(input.len() / 4 * 3);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in input.bytes() {
        if byte == b'=' || byte.is_ascii_whitespace() {
            continue;
        }
        let value = match byte {
            b'A'..=b'Z' => u32::from(byte - b'A'),
            b'a'..=b'z' => u32::from(byte - b'a') + 26,
            b'0'..=b'9' => u32::from(byte - b'0') + 52,
            b'+' => 62,
            b'/' => 63,
            _ => panic!("invalid base64 input"),
        };
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            output.push(((buffer >> bits) & 0xFF) as u8);
        }
    }
    output
}

pub fn png_dimensions(bytes: &[u8]) -> (u32, u32) {
    assert!(bytes.len() > 24, "PNG is too short");
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n", "PNG signature");
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    (width, height)
}

pub fn wait_until(timeout: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if condition() {
            return true;
        }
        if start.elapsed() >= timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(windows)]
pub mod win {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicUsize, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, HDC, PAINTSTRUCT,
        UpdateWindow,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CS_HREDRAW, CS_VREDRAW, CreateMenu, CreatePopupMenu, CreateWindowExW,
        DefWindowProcW, DispatchMessageW, GetClientRect, GetCursorPos, GetForegroundWindow,
        GetMessageW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
        IDC_ARROW, LoadCursorW, MF_POPUP, MF_STRING, MSG, PostMessageW, PostQuitMessage,
        RegisterClassW, SW_SHOW, SetForegroundWindow, SetWindowTextW, ShowWindow, TranslateMessage,
        WM_CHAR, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
        WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_PRINTCLIENT, WNDCLASSW, WS_OVERLAPPEDWINDOW,
        WS_VISIBLE,
    };

    static CLICKS: AtomicUsize = AtomicUsize::new(0);
    static WHEEL: AtomicI32 = AtomicI32::new(0);
    static KEYDOWNS: AtomicUsize = AtomicUsize::new(0);
    static LAST_VK: AtomicU32 = AtomicU32::new(0);
    static MENU_COMMANDS: AtomicUsize = AtomicUsize::new(0);
    static LAST_COMMAND: AtomicU32 = AtomicU32::new(0);
    static DRAG_MOVES: AtomicUsize = AtomicUsize::new(0);
    static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);
    static TYPED: OnceLock<Mutex<Vec<u16>>> = OnceLock::new();

    fn typed_buffer() -> &'static Mutex<Vec<u16>> {
        TYPED.get_or_init(|| Mutex::new(Vec::new()))
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn paint(hwnd: HWND, hdc: HDC) {
        if hdc.is_null() {
            return;
        }
        let mut rect = RECT::default();
        unsafe {
            GetClientRect(hwnd, &mut rect);
            let brush = CreateSolidBrush(0x0020_1810);
            FillRect(hdc, &rect, brush);
            DeleteObject(brush);
        }
    }

    unsafe extern "system" fn wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_PAINT => {
                let mut paint_struct = PAINTSTRUCT::default();
                let hdc = unsafe { BeginPaint(hwnd, &mut paint_struct) };
                paint(hwnd, hdc);
                unsafe {
                    EndPaint(hwnd, &paint_struct);
                }
                0
            }
            WM_PRINTCLIENT => {
                paint(hwnd, wparam as *mut c_void as HDC);
                0
            }
            WM_CHAR => {
                let unit = wparam as u16;
                if let Ok(mut typed) = typed_buffer().lock() {
                    typed.push(unit);
                    let text = String::from_utf16_lossy(&typed);
                    let title = wide(&format!("ComGuTest:{text}"));
                    unsafe {
                        SetWindowTextW(hwnd, title.as_ptr());
                    }
                }
                0
            }
            WM_LBUTTONDOWN => {
                CLICKS.fetch_add(1, Ordering::SeqCst);
                0
            }
            WM_LBUTTONUP => 0,
            WM_MOUSEMOVE => {
                if (wparam & 0x0001) != 0 {
                    DRAG_MOVES.fetch_add(1, Ordering::SeqCst);
                }
                0
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam >> 16) as u16 as i16) as i32;
                WHEEL.fetch_add(delta, Ordering::SeqCst);
                0
            }
            WM_KEYDOWN => {
                KEYDOWNS.fetch_add(1, Ordering::SeqCst);
                LAST_VK.store(wparam as u32, Ordering::SeqCst);
                0
            }
            WM_COMMAND => {
                MENU_COMMANDS.fetch_add(1, Ordering::SeqCst);
                LAST_COMMAND.store((wparam & 0xFFFF) as u32, Ordering::SeqCst);
                0
            }
            WM_DESTROY => {
                unsafe {
                    PostQuitMessage(0);
                }
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    pub struct TestWindow {
        hwnd: u64,
        thread: Option<JoinHandle<()>>,
    }

    impl TestWindow {
        pub fn create(title: &str, x: i32, y: i32, width: i32, height: i32) -> Self {
            CLICKS.store(0, Ordering::SeqCst);
            WHEEL.store(0, Ordering::SeqCst);
            KEYDOWNS.store(0, Ordering::SeqCst);
            LAST_VK.store(0, Ordering::SeqCst);
            MENU_COMMANDS.store(0, Ordering::SeqCst);
            LAST_COMMAND.store(0, Ordering::SeqCst);
            DRAG_MOVES.store(0, Ordering::SeqCst);
            if let Ok(mut typed) = typed_buffer().lock() {
                typed.clear();
            }
            let (tx, rx) = std::sync::mpsc::channel();
            let title = title.to_string();
            let thread = thread::spawn(move || unsafe {
                let instance = GetModuleHandleW(std::ptr::null());
                if !CLASS_REGISTERED.swap(true, Ordering::SeqCst) {
                    let class_name = wide("ComGuCuaDriverTestWindow");
                    let class = WNDCLASSW {
                        style: CS_HREDRAW | CS_VREDRAW,
                        lpfnWndProc: Some(wndproc),
                        cbClsExtra: 0,
                        cbWndExtra: 0,
                        hInstance: instance,
                        hIcon: std::ptr::null_mut(),
                        hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                        hbrBackground: std::ptr::null_mut(),
                        lpszMenuName: std::ptr::null(),
                        lpszClassName: class_name.as_ptr(),
                    };
                    RegisterClassW(&class);
                }
                let popup = CreatePopupMenu();
                let item = wide("Test Item");
                AppendMenuW(popup, MF_STRING, 101, item.as_ptr());
                let menu = CreateMenu();
                let file = wide("File");
                AppendMenuW(menu, MF_POPUP, popup as usize, file.as_ptr());
                let class_name = wide("ComGuCuaDriverTestWindow");
                let title_wide = wide(&title);
                let hwnd = CreateWindowExW(
                    0,
                    class_name.as_ptr(),
                    title_wide.as_ptr(),
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                    x,
                    y,
                    width,
                    height,
                    std::ptr::null_mut(),
                    menu,
                    instance,
                    std::ptr::null(),
                );
                if hwnd.is_null() {
                    let _ = tx.send(0u64);
                    return;
                }
                ShowWindow(hwnd, SW_SHOW);
                UpdateWindow(hwnd);
                SetForegroundWindow(hwnd);
                SetFocus(hwnd);
                let _ = tx.send(hwnd as usize as u64);
                let mut message = MSG::default();
                while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            });
            let hwnd = rx
                .recv_timeout(Duration::from_secs(5))
                .expect("test window creation");
            assert_ne!(hwnd, 0, "test window handle");
            Self {
                hwnd,
                thread: Some(thread),
            }
        }

        pub fn hwnd(&self) -> u64 {
            self.hwnd
        }

        pub fn pid(&self) -> u32 {
            std::process::id()
        }

        pub fn title(&self) -> String {
            unsafe {
                let length = GetWindowTextLengthW(self.hwnd as usize as HWND);
                if length <= 0 {
                    return String::new();
                }
                let mut buffer = vec![0u16; length as usize + 1];
                let copied = GetWindowTextW(
                    self.hwnd as usize as HWND,
                    buffer.as_mut_ptr(),
                    buffer.len() as i32,
                );
                String::from_utf16_lossy(&buffer[..copied.max(0) as usize])
            }
        }

        pub fn typed_text(&self) -> String {
            typed_buffer()
                .lock()
                .map(|typed| String::from_utf16_lossy(&typed))
                .unwrap_or_default()
        }

        pub fn clicks(&self) -> usize {
            CLICKS.load(Ordering::SeqCst)
        }

        pub fn wheel(&self) -> i32 {
            WHEEL.load(Ordering::SeqCst)
        }

        pub fn keydowns(&self) -> usize {
            KEYDOWNS.load(Ordering::SeqCst)
        }

        pub fn last_vk(&self) -> u32 {
            LAST_VK.load(Ordering::SeqCst)
        }

        pub fn menu_commands(&self) -> usize {
            MENU_COMMANDS.load(Ordering::SeqCst)
        }

        pub fn last_command(&self) -> u32 {
            LAST_COMMAND.load(Ordering::SeqCst)
        }

        pub fn drag_moves(&self) -> usize {
            DRAG_MOVES.load(Ordering::SeqCst)
        }

        pub fn rect(&self) -> (i32, i32, i32, i32) {
            unsafe {
                let mut rect = RECT::default();
                GetWindowRect(self.hwnd as usize as HWND, &mut rect);
                (
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                )
            }
        }

        pub fn foreground(&self) -> bool {
            unsafe { GetForegroundWindow() == self.hwnd as usize as HWND }
        }

        fn close_inner(&mut self) {
            if let Some(thread) = self.thread.take() {
                unsafe {
                    PostMessageW(self.hwnd as usize as HWND, WM_CLOSE, 0, 0);
                }
                let _ = thread.join();
            }
        }
    }

    impl Drop for TestWindow {
        fn drop(&mut self) {
            self.close_inner();
        }
    }

    pub fn cursor_position() -> (i32, i32) {
        unsafe {
            let mut point = POINT::default();
            GetCursorPos(&mut point);
            (point.x, point.y)
        }
    }

    pub fn foreground_window() -> u64 {
        unsafe { GetForegroundWindow() as usize as u64 }
    }

    pub fn window_pid(hwnd: u64) -> u32 {
        unsafe {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd as usize as HWND, &mut pid);
            pid
        }
    }
}
