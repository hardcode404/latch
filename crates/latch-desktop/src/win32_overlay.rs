#[cfg(target_os = "windows")]
mod imp {
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, RECT, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
    };
    use windows_sys::Win32::System::Memory::SetProcessWorkingSetSizeEx;
    use windows_sys::Win32::System::Threading::{
        AttachThreadInput, CreateEventW, CreateMutexW, GetCurrentProcess, GetCurrentProcessId,
        GetCurrentThreadId, OpenEventW, OpenProcess, QueryFullProcessImageNameW, SetEvent,
        WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, BringWindowToTop, EnumWindows, GetForegroundWindow,
        GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
        IsIconic, IsWindowVisible, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
        ShowWindow, SystemParametersInfoW, ASFW_ANY, GWL_EXSTYLE, HWND_TOPMOST, SPI_GETWORKAREA,
        SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
        SW_HIDE, SW_RESTORE, SW_SHOW, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST,
    };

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

    /// Configure a Win32 HWND as a non-focus-stealing, taskbar-hidden, always-on-top toast overlay.
    pub fn configure_toast_window(hwnd_raw: isize) {
        if hwnd_raw == 0 {
            return;
        }
        let hwnd = hwnd_raw as HWND;
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let next = (ex & !(WS_EX_APPWINDOW as isize))
                | (WS_EX_NOACTIVATE as isize)
                | (WS_EX_TOOLWINDOW as isize)
                | (WS_EX_TOPMOST as isize);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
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
        let clamped_h = height_logical.clamp(0.0, 580.0).ceil();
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
        unsafe {
            ShowWindow(hwnd_raw as HWND, SW_HIDE);
        }
    }

    /// Query the primary monitor work area for diagnostics / tests.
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
}

pub use imp::{
    acquire_single_instance, bring_window_to_front, configure_main_window_chrome,
    configure_toast_window, focus_browser_window, hide_toast_window, position_toast_bottom_right,
    primary_work_area, trim_process_working_set, SingleInstanceGuard,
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
