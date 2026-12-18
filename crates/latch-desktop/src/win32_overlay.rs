#[cfg(target_os = "windows")]
mod imp {
    use std::collections::HashMap;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};

    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT, RECT,
        WAIT_OBJECT_0, WPARAM,
    };
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMNCRP_DISABLED, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR,
        DWMWA_COLOR_NONE, DWMWA_NCRENDERING_POLICY, DWMWA_TRANSITIONS_FORCEDISABLED,
        DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    };
    use windows_sys::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, GetDeviceCaps, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        DIB_RGB_COLORS, HDC, LOGPIXELSX, SRCCOPY,
    };
    use windows_sys::Win32::System::Memory::SetProcessWorkingSetSizeEx;
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::{
        AttachThreadInput, CreateEventW, CreateMutexW, GetCurrentProcess, GetCurrentProcessId,
        GetCurrentThreadId, OpenEventW, OpenProcess, QueryFullProcessImageNameW, SetEvent,
        WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, BringWindowToTop, CallWindowProcW, EnumWindows,
        GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
        GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, SetForegroundWindow,
        SetWindowLongPtrW, SetWindowPos, ShowWindow, SystemParametersInfoW, ASFW_ANY, GWLP_WNDPROC,
        GWL_EXSTYLE, GWL_STYLE, HWND_TOPMOST, MA_NOACTIVATE, SPI_GETWORKAREA, SWP_FRAMECHANGED,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE,
        SW_SHOW, WM_MOUSEACTIVATE, WM_NCDESTROY, WNDPROC, WS_BORDER, WS_CAPTION, WS_CLIPCHILDREN,
        WS_CLIPSIBLINGS, WS_DLGFRAME, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
    };

    fn toast_orig_procs() -> &'static Mutex<HashMap<isize, isize>> {
        static MAP: OnceLock<Mutex<HashMap<isize, isize>>> = OnceLock::new();
        MAP.get_or_init(|| Mutex::new(HashMap::new()))
    }

    unsafe extern "system" fn toast_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // GPUI's Windows backend unconditionally answers MA_ACTIVATE to WM_MOUSEACTIVATE,
        // which can absorb/redirect the first click on WS_EX_NOACTIVATE popup toasts.
        if msg == WM_MOUSEACTIVATE {
            return MA_NOACTIVATE as LRESULT;
        }
        let orig_ptr = if msg == WM_NCDESTROY {
            toast_orig_procs()
                .lock()
                .ok()
                .and_then(|mut m| m.remove(&(hwnd as isize)))
        } else {
            toast_orig_procs()
                .lock()
                .ok()
                .and_then(|m| m.get(&(hwnd as isize)).copied())
        };
        if let Some(orig) = orig_ptr {
            let proc: WNDPROC = std::mem::transmute(orig);
            return CallWindowProcW(proc, hwnd, msg, wparam, lparam);
        }
        0
    }

    unsafe fn install_toast_subclass(hwnd: HWND) {
        let target = toast_wnd_proc as *const () as isize;
        let current = GetWindowLongPtrW(hwnd, GWLP_WNDPROC);
        if current == 0 || current == target {
            return;
        }
        let prev = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, target);
        if prev != 0 {
            if let Ok(mut m) = toast_orig_procs().lock() {
                m.insert(hwnd as isize, prev);
            }
        }
    }

    #[link(name = "user32")]
    extern "system" {
        fn PrintWindow(hwnd: HWND, hdc_blt: HDC, n_flags: u32) -> i32;
    }

    #[repr(C)]
    struct AccentPolicy {
        accent_state: u32,
        accent_flags: u32,
        gradient_color: u32,
        animation_id: u32,
    }

    #[repr(C)]
    struct WindowCompositionAttribData {
        attrib: u32,
        pv_data: *mut core::ffi::c_void,
        cb_data: usize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleA(lp_module_name: *const u8) -> *mut core::ffi::c_void;
        fn GetProcAddress(
            h_module: *mut core::ffi::c_void,
            lp_proc_name: *const u8,
        ) -> *mut core::ffi::c_void;
    }

    /// Clear `SetWindowCompositionAttribute` back to `ACCENT_DISABLED` (0) so Windows 11 does not
    /// paint a dark translucent `ACCENT_ENABLE_TRANSPARENTGRADIENT` backdrop or 1px white top bar
    /// over GPUI's premultiplied-alpha DirectComposition swapchain.
    unsafe fn disable_window_accent_policy(hwnd: HWND) {
        let user32 = GetModuleHandleA(c"user32.dll".as_ptr().cast());
        if user32.is_null() {
            return;
        }
        let proc = GetProcAddress(user32, c"SetWindowCompositionAttribute".as_ptr().cast());
        if proc.is_null() {
            return;
        }
        type SwcaFn = unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> i32;
        let swca: SwcaFn = std::mem::transmute(proc);
        let mut accent = AccentPolicy {
            accent_state: 0, // ACCENT_DISABLED
            accent_flags: 0,
            gradient_color: 0,
            animation_id: 0,
        };
        let mut data = WindowCompositionAttribData {
            attrib: 19, // WCA_ACCENT_POLICY
            pv_data: (&mut accent as *mut AccentPolicy).cast(),
            cb_data: std::mem::size_of::<AccentPolicy>(),
        };
        let _ = swca(hwnd, &mut data);
    }

    /// Style the Windows 11 frameless main window border in neutral gray (matching muted font color)
    /// and paint the 1px DWM non-client top inset with the titlebar background color so the
    /// Windows system accent color never bleeds onto the top edge.
    pub fn configure_main_window_chrome(hwnd_raw: isize, is_dark: bool) {
        if hwnd_raw == 0 {
            return;
        }
        let hwnd = hwnd_raw as HWND;
        // COLORREF is 0x00BBGGRR:
        // Dark:  border #505050 (disabled font gray), caption #181818 (--titlebar-bg)
        // Light: border #B0B0B0 (disabled font gray), caption #F3F3F3 (--titlebar-bg)
        let border_color: u32 = if is_dark { 0x0050_5050 } else { 0x00B0_B0B0 };
        let caption_color: u32 = if is_dark { 0x0018_1818 } else { 0x00F3_F3F3 };
        let dark_val: i32 = if is_dark { 1 } else { 0 };
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                (&dark_val as *const i32).cast(),
                std::mem::size_of::<i32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_CAPTION_COLOR as u32,
                (&caption_color as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR as u32,
                (&border_color as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }

    /// Configure a Win32 HWND as a truly borderless, non-focus-stealing, taskbar-hidden,
    /// always-on-top DirectComposition transparent toast overlay with zero DWM frame or backdrop.
    pub fn configure_toast_window(hwnd_raw: isize) {
        if hwnd_raw == 0 {
            return;
        }
        let hwnd = hwnd_raw as HWND;
        unsafe {
            if IsWindow(hwnd) == 0 {
                return;
            }
            // Strip overlapped/caption/frame bits and use pure WS_POPUP so Windows 11 never draws
            // a 1px white non-client top border or DWM drop shadow around the overlay HWND.
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            let strip = (WS_CAPTION | WS_THICKFRAME | WS_BORDER | WS_DLGFRAME | WS_SYSMENU) as isize;
            let next_style = (style & !strip)
                | (WS_POPUP as isize)
                | (WS_CLIPSIBLINGS as isize)
                | (WS_CLIPCHILDREN as isize);
            SetWindowLongPtrW(hwnd, GWL_STYLE, next_style);

            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let next_ex = (ex & !(WS_EX_APPWINDOW as isize))
                | (WS_EX_NOACTIVATE as isize)
                | (WS_EX_TOOLWINDOW as isize)
                | (WS_EX_TOPMOST as isize);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next_ex);

            let ncrp: i32 = DWMNCRP_DISABLED;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_NCRENDERING_POLICY as u32,
                (&ncrp as *const i32).cast(),
                std::mem::size_of::<i32>() as u32,
            );
            let border_none: u32 = DWMWA_COLOR_NONE;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR as u32,
                (&border_none as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
            let corner_none: i32 = DWMWCP_DONOTROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                (&corner_none as *const i32).cast(),
                std::mem::size_of::<i32>() as u32,
            );
            let no_transitions: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED as u32,
                (&no_transitions as *const i32).cast(),
                std::mem::size_of::<i32>() as u32,
            );
            // DWMWA_SYSTEMBACKDROP_TYPE (38) = DWMSBT_NONE (1) on Windows 11 22H2+
            let backdrop_none: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                38,
                (&backdrop_none as *const i32).cast(),
                std::mem::size_of::<i32>() as u32,
            );
            disable_window_accent_policy(hwnd);
            install_toast_subclass(hwnd);

            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }

    /// Position the toast overlay in the primary monitor work area's bottom-right corner
    /// and reveal it without activating or stealing focus from the foreground app.
    pub fn position_toast_bottom_right(
        hwnd_raw: isize,
        width_logical: f64,
        height_logical: f64,
        scale_factor: f64,
    ) {
        if hwnd_raw == 0 {
            return;
        }
        let hwnd = hwnd_raw as HWND;
        unsafe {
            if IsWindow(hwnd) == 0 {
                return;
            }
        }
        let clamped_h = height_logical.clamp(0.0, 640.0).ceil();
        if clamped_h <= 0.0 {
            hide_toast_window(hwnd_raw);
            return;
        }
        let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor
        } else {
            1.0
        };
        let width_px = (width_logical * scale).round() as i32;
        let height_px = (clamped_h * scale).round() as i32;
        let margin_px = (10.0 * scale).round() as i32;

        let mut work = RECT {
            left: 0,
            top: 0,
            right: 1280,
            bottom: 720,
        };
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                (&mut work as *mut RECT).cast(),
                0,
            );
            let x = (work.right - width_px - margin_px).max(work.left);
            let y = (work.bottom - height_px - margin_px).max(work.top);
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                width_px,
                height_px,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }

    pub fn hide_toast_window(hwnd_raw: isize) {
        if hwnd_raw == 0 {
            return;
        }
        let hwnd = hwnd_raw as HWND;
        unsafe {
            if IsWindow(hwnd) != 0 {
                ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    /// Query the primary monitor work area in physical pixels for diagnostics / positioning.
    pub fn primary_work_area() -> (i32, i32, i32, i32) {
        let mut work = RECT {
            left: 0,
            top: 0,
            right: 1280,
            bottom: 720,
        };
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                (&mut work as *mut RECT).cast(),
                0,
            );
        }
        (work.left, work.top, work.right, work.bottom)
    }

    /// Query the primary monitor DPI scale factor (e.g. 1.0 at 96 DPI, 1.5 at 144 DPI).
    pub fn primary_scale_factor() -> f64 {
        unsafe {
            let dc = GetDC(std::ptr::null_mut());
            if dc.is_null() {
                return 1.0;
            }
            let dpi = GetDeviceCaps(dc, LOGPIXELSX as i32);
            ReleaseDC(std::ptr::null_mut(), dc);
            if dpi > 0 {
                (dpi as f64) / 96.0
            } else {
                1.0
            }
        }
    }

    struct EnumState {
        target_proc: String,
        hint1: String,
        hint2: String,
        best_hwnd: HWND,
        best_score: i32,
    }

    fn process_stem_for_pid(pid: u32) -> Option<String> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let mut buf = vec![0u16; 512];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
            CloseHandle(h);
            if ok == 0 || len == 0 {
                return None;
            }
            let path = String::from_utf16_lossy(&buf[..len as usize]);
            Path::new(&path)
                .file_stem()
                .map(|s| s.to_string_lossy().to_ascii_lowercase())
        }
    }

    unsafe extern "system" fn enum_browser_proc(hwnd: HWND, lparam: LPARAM) -> i32 {
        let state = &mut *(lparam as *mut EnumState);
        if IsWindowVisible(hwnd) == 0 {
            return 1;
        }
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return 1;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 {
            return 1;
        }
        let Some(stem) = process_stem_for_pid(pid) else {
            return 1;
        };
        let proc_bonus = if stem == state.target_proc {
            20
        } else if matches!(
            stem.as_str(),
            "chrome" | "msedge" | "brave" | "vivaldi" | "opera"
        ) {
            10
        } else {
            return 1;
        };

        let mut buf = vec![0u16; (len as usize) + 1];
        let written = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if written <= 0 {
            return 1;
        }
        let title_lower = String::from_utf16_lossy(&buf[..written as usize]).to_ascii_lowercase();
        let mut score = proc_bonus;
        if state.hint1.len() >= 3 && title_lower.contains(&state.hint1) {
            score += 100;
        }
        if state.hint2.len() >= 3 && title_lower.contains(&state.hint2) {
            score += 40;
        }
        if score > state.best_score {
            state.best_score = score;
            state.best_hwnd = hwnd;
        }
        1
    }

    /// Native Win32 browser foreground handoff.
    pub fn focus_browser_window(browser_process: &str, tab_title: &str, platform: &str) -> bool {
        let mut state = EnumState {
            target_proc: browser_process.trim().to_ascii_lowercase(),
            hint1: tab_title.trim().to_ascii_lowercase(),
            hint2: platform.trim().to_ascii_lowercase(),
            best_hwnd: std::ptr::null_mut(),
            best_score: -1,
        };
        unsafe {
            EnumWindows(Some(enum_browser_proc), (&mut state as *mut EnumState) as LPARAM);
            if state.best_hwnd.is_null() {
                return false;
            }
            let target = state.best_hwnd;
            AllowSetForegroundWindow(ASFW_ANY);
            if IsIconic(target) != 0 {
                ShowWindow(target, SW_RESTORE);
            }
            let cur_tid = GetCurrentThreadId();
            let fg = GetForegroundWindow();
            let mut fg_pid = 0u32;
            let fg_tid = if !fg.is_null() {
                GetWindowThreadProcessId(fg, &mut fg_pid)
            } else {
                0
            };
            let mut target_pid = 0u32;
            let target_tid = GetWindowThreadProcessId(target, &mut target_pid);

            if fg_tid != 0 && fg_tid != cur_tid {
                AttachThreadInput(cur_tid, fg_tid, 1);
            }
            if target_tid != 0 && target_tid != cur_tid {
                AttachThreadInput(cur_tid, target_tid, 1);
            }
            BringWindowToTop(target);
            SetForegroundWindow(target);
            if target_tid != 0 && target_tid != cur_tid {
                AttachThreadInput(cur_tid, target_tid, 0);
            }
            if fg_tid != 0 && fg_tid != cur_tid {
                AttachThreadInput(cur_tid, fg_tid, 0);
            }
        }
        true
    }

    pub struct SingleInstanceGuard {
        handle: HANDLE,
        show_event: HANDLE,
        shutdown: Arc<AtomicBool>,
        listener: Option<std::thread::JoinHandle<()>>,
    }

    impl SingleInstanceGuard {
        /// Starts a lightweight background thread that listens for second-instance launch signals
        /// and invokes `on_show` so a minimized-to-tray instance can recreate/focus its dashboard.
        pub fn start_show_listener<F>(&mut self, on_show: F)
        where
            F: Fn() + Send + 'static,
        {
            if self.show_event.is_null() || self.listener.is_some() {
                return;
            }
            let ev_raw = self.show_event as usize;
            let shutdown = Arc::clone(&self.shutdown);
            let handle = std::thread::spawn(move || {
                let ev = ev_raw as HANDLE;
                loop {
                    let rc = unsafe { WaitForSingleObject(ev, INFINITE) };
                    if shutdown.load(Ordering::Acquire) || rc != WAIT_OBJECT_0 {
                        break;
                    }
                    on_show();
                }
            });
            self.listener = Some(handle);
        }
    }

    impl Drop for SingleInstanceGuard {
        fn drop(&mut self) {
            self.shutdown.store(true, Ordering::Release);
            if !self.show_event.is_null() {
                unsafe {
                    SetEvent(self.show_event);
                }
            }
            if let Some(t) = self.listener.take() {
                let _ = t.join();
            }
            if !self.show_event.is_null() {
                unsafe {
                    CloseHandle(self.show_event);
                }
            }
            if !self.handle.is_null() {
                unsafe {
                    CloseHandle(self.handle);
                }
            }
        }
    }

    fn signal_existing_instance(event_name: &str) -> bool {
        let mut wide: Vec<u16> = event_name.encode_utf16().collect();
        wide.push(0);
        unsafe {
            let ev = OpenEventW(EVENT_MODIFY_STATE, 0, wide.as_ptr());
            if ev.is_null() {
                return false;
            }
            AllowSetForegroundWindow(ASFW_ANY);
            let ok = SetEvent(ev) != 0;
            CloseHandle(ev);
            ok
        }
    }

    /// Acquires a per-user Windows named mutex. Returns `None` if another `latch-desktop` instance
    /// already holds it, after signaling that instance to restore/focus its main window (even if
    /// its dashboard was unloaded to tray).
    pub fn acquire_single_instance(mutex_name: &str) -> Option<SingleInstanceGuard> {
        let mut wide: Vec<u16> = mutex_name.encode_utf16().collect();
        wide.push(0);
        let event_name = format!("{mutex_name}_ShowEvent");
        unsafe {
            let handle = CreateMutexW(std::ptr::null(), 0, wide.as_ptr());
            if handle.is_null() {
                return Some(SingleInstanceGuard {
                    handle: std::ptr::null_mut(),
                    show_event: std::ptr::null_mut(),
                    shutdown: Arc::new(AtomicBool::new(false)),
                    listener: None,
                });
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(handle);
                if !signal_existing_instance(&event_name) {
                    focus_existing_app_window();
                }
                return None;
            }
            let mut ev_wide: Vec<u16> = event_name.encode_utf16().collect();
            ev_wide.push(0);
            let show_event = CreateEventW(std::ptr::null(), 0, 0, ev_wide.as_ptr());
            Some(SingleInstanceGuard {
                handle,
                show_event,
                shutdown: Arc::new(AtomicBool::new(false)),
                listener: None,
            })
        }
    }

    struct AppWindowSearch {
        self_pid: u32,
        found: HWND,
    }

    unsafe extern "system" fn enum_app_window_proc(hwnd: HWND, lparam: LPARAM) -> i32 {
        let state = &mut *(lparam as *mut AppWindowSearch);
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 || pid == state.self_pid {
            return 1;
        }
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return 1;
        }
        let mut buf = vec![0u16; (len as usize) + 1];
        let written = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if written <= 0 {
            return 1;
        }
        let title = String::from_utf16_lossy(&buf[..written as usize]);
        if title.contains("Workspace Manager") {
            state.found = hwnd;
            return 0;
        }
        1
    }

    fn focus_existing_app_window() {
        unsafe {
            let mut search = AppWindowSearch {
                self_pid: GetCurrentProcessId(),
                found: std::ptr::null_mut(),
            };
            EnumWindows(
                Some(enum_app_window_proc),
                (&mut search as *mut AppWindowSearch) as LPARAM,
            );
            if !search.found.is_null() {
                bring_window_to_front(search.found as isize);
            }
        }
    }
    pub fn bring_window_to_front(hwnd_raw: isize) {
        if hwnd_raw == 0 {
            return;
        }
        let target = hwnd_raw as HWND;
        unsafe {
            AllowSetForegroundWindow(ASFW_ANY);
            if IsIconic(target) != 0 {
                ShowWindow(target, SW_RESTORE);
            } else if IsWindowVisible(target) == 0 {
                ShowWindow(target, SW_SHOW);
            }
            let cur_tid = GetCurrentThreadId();
            let fg = GetForegroundWindow();
            let mut fg_pid = 0u32;
            let fg_tid = if !fg.is_null() {
                GetWindowThreadProcessId(fg, &mut fg_pid)
            } else {
                0
            };
            let mut target_pid = 0u32;
            let target_tid = GetWindowThreadProcessId(target, &mut target_pid);

            if fg_tid != 0 && fg_tid != cur_tid {
                AttachThreadInput(cur_tid, fg_tid, 1);
            }
            if target_tid != 0 && target_tid != cur_tid {
                AttachThreadInput(cur_tid, target_tid, 1);
            }
            BringWindowToTop(target);
            SetForegroundWindow(target);
            if target_tid != 0 && target_tid != cur_tid {
                AttachThreadInput(cur_tid, target_tid, 0);
            }
            if fg_tid != 0 && fg_tid != cur_tid {
                AttachThreadInput(cur_tid, fg_tid, 0);
            }
        }
    }

    pub fn trim_process_working_set() {
        unsafe {
            let _ = SetProcessWorkingSetSizeEx(GetCurrentProcess(), usize::MAX, usize::MAX, 0);
        }
    }

    pub fn process_working_set_mb() -> f64 {
        let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
        counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let ok = unsafe {
            GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb)
        };
        if ok != 0 {
            ((counters.WorkingSetSize as f64) / (1024.0 * 1024.0) * 100.0).round() / 100.0
        } else {
            0.0
        }
    }

    /// Capture a window's full DirectComposition surface into a PNG file (for automated visual QA).
    pub fn capture_window_png(hwnd_raw: isize, out_path: &Path) -> Result<(), String> {
        if hwnd_raw == 0 {
            return Err("null hwnd".to_string());
        }
        let hwnd = hwnd_raw as HWND;
        unsafe {
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            if GetWindowRect(hwnd, &mut rect) == 0 {
                return Err("GetWindowRect failed".to_string());
            }
            let width = (rect.right - rect.left).max(1);
            let height = (rect.bottom - rect.top).max(1);

            let screen_dc = GetDC(std::ptr::null_mut());
            if screen_dc.is_null() {
                return Err("GetDC failed".to_string());
            }
            let mem_dc = CreateCompatibleDC(screen_dc);
            let bmp = CreateCompatibleBitmap(screen_dc, width, height);
            if mem_dc.is_null() || bmp.is_null() {
                if !bmp.is_null() {
                    DeleteObject(bmp);
                }
                if !mem_dc.is_null() {
                    DeleteDC(mem_dc);
                }
                ReleaseDC(std::ptr::null_mut(), screen_dc);
                return Err("CreateCompatibleBitmap failed".to_string());
            }
            let old = SelectObject(mem_dc, bmp);

            // PW_RENDERFULLCONTENT (2) captures D3D11/DirectComposition surfaces cleanly.
            let pw_ok = PrintWindow(hwnd, mem_dc, 2) != 0;
            if !pw_ok {
                let _ = BitBlt(mem_dc, 0, 0, width, height, screen_dc, rect.left, rect.top, SRCCOPY);
            }

            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height, // top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                },
                bmiColors: [std::mem::zeroed()],
            };

            let mut pixels = vec![0u8; (width as usize) * (height as usize) * 4];
            let lines = GetDIBits(
                mem_dc,
                bmp,
                0,
                height as u32,
                pixels.as_mut_ptr().cast(),
                &mut bmi,
                DIB_RGB_COLORS,
            );

            SelectObject(mem_dc, old);
            DeleteObject(bmp);
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);

            if lines == 0 {
                return Err("GetDIBits failed".to_string());
            }

            // Convert BGRA -> RGBA with full opacity
            for chunk in pixels.as_chunks_mut::<4>().0 {
                chunk.swap(0, 2);
                chunk[3] = 255;
            }

            if let Some(parent) = out_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let img_buf = image::RgbaImage::from_raw(width as u32, height as u32, pixels)
                .ok_or_else(|| "RgbaImage buffer mismatch".to_string())?;
            img_buf.save(out_path).map_err(|e| e.to_string())
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    pub struct SingleInstanceGuard {
        lock_path: PathBuf,
    }

    impl SingleInstanceGuard {
        pub fn start_show_listener<F>(&mut self, _on_show: F)
        where
            F: Fn() + Send + 'static,
        {
        }
    }

    impl Drop for SingleInstanceGuard {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.lock_path);
        }
    }

    fn is_pid_running(pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        Command::new("kill")
            .args(["-0", &pid.to_string()])
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    pub fn acquire_single_instance(mutex_name: &str) -> Option<SingleInstanceGuard> {
        let safe_name: String = mutex_name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let home = std::env::var("LATCH_HOME_DIR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var("HOME").ok().map(|h| PathBuf::from(h).join(".latch")))
            .unwrap_or_else(std::env::temp_dir);
        let _ = fs::create_dir_all(&home);
        let lock_path = home.join(format!("{safe_name}.lock"));

        if let Ok(existing) = fs::read_to_string(&lock_path) {
            if let Ok(pid) = existing.trim().parse::<u32>() {
                if pid != std::process::id() && is_pid_running(pid) {
                    return None;
                }
            }
            let _ = fs::remove_file(&lock_path);
        }
        let _ = fs::write(&lock_path, std::process::id().to_string());
        Some(SingleInstanceGuard { lock_path })
    }

    pub fn configure_main_window_chrome(_hwnd_raw: isize, _is_dark: bool) {}
    pub fn configure_toast_window(_hwnd_raw: isize) {}
    pub fn position_toast_bottom_right(
        _hwnd_raw: isize,
        _width_logical: f64,
        _height_logical: f64,
        _scale_factor: f64,
    ) {
    }
    pub fn hide_toast_window(_hwnd_raw: isize) {}
    pub fn primary_work_area() -> (i32, i32, i32, i32) {
        (0, 0, 1280, 720)
    }
    pub fn primary_scale_factor() -> f64 {
        1.0
    }

    pub fn focus_browser_window(browser_process: &str, tab_title: &str, _platform: &str) -> bool {
        #[cfg(target_os = "macos")]
        {
            let app = if browser_process.to_ascii_lowercase().contains("edge") {
                "Microsoft Edge"
            } else if browser_process.to_ascii_lowercase().contains("brave") {
                "Brave Browser"
            } else {
                "Google Chrome"
            };
            let script = format!("tell application \"{app}\" to activate");
            let _ = tab_title;
            return Command::new("osascript")
                .args(["-e", &script])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
        }
        #[cfg(not(target_os = "macos"))]
        {
            let needle = if !tab_title.trim().is_empty() {
                tab_title.trim()
            } else if !browser_process.trim().is_empty() {
                browser_process.trim()
            } else {
                "Chrome"
            };
            if Command::new("wmctrl")
                .args(["-a", needle])
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
            {
                return true;
            }
            Command::new("xdotool")
                .args(["search", "--name", needle, "windowactivate"])
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        }
    }
    pub fn bring_window_to_front(_hwnd_raw: isize) {}
    pub fn trim_process_working_set() {}
    pub fn process_working_set_mb() -> f64 {
        #[cfg(target_os = "linux")]
        {
            if let Ok(statm) = std::fs::read_to_string("/proc/self/statm") {
                if let Some(rss_pages) = statm.split_whitespace().nth(1).and_then(|v| v.parse::<u64>().ok()) {
                    let mb = (rss_pages as f64 * 4096.0) / (1024.0 * 1024.0);
                    return (mb * 100.0).round() / 100.0;
                }
            }
        }
        0.0
    }
    pub fn capture_window_png(_hwnd_raw: isize, _out_path: &std::path::Path) -> Result<(), String> {
        Err("capture_window_png is only implemented on Windows".to_string())
    }
}

pub use imp::{
    acquire_single_instance, bring_window_to_front, capture_window_png,
    configure_main_window_chrome, configure_toast_window, focus_browser_window, hide_toast_window,
    position_toast_bottom_right, primary_scale_factor, primary_work_area, process_working_set_mb,
    trim_process_working_set, SingleInstanceGuard,
};

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[test]
    fn single_instance_signals_show_event_on_second_acquire() {
        let name = format!("Local\\LatchTestSingleton_{}", std::process::id());
        let mut first = acquire_single_instance(&name).expect("first acquire should succeed");
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_c = Arc::clone(&hits);
        first.start_show_listener(move || {
            hits_c.fetch_add(1, Ordering::SeqCst);
        });

        let second = acquire_single_instance(&name);
        assert!(second.is_none(), "second acquire should return None");

        let deadline = Instant::now() + Duration::from_secs(2);
        while hits.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        drop(first);
    }
}
