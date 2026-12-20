#[cfg(windows)]
mod platform {
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{
        CloseHandle, BOOL, HWND, LPARAM, LRESULT, POINT, RECT, TRUE, WPARAM,
    };
    use windows::Win32::Graphics::Dwm::{
        DwmEnableBlurBehindWindow, DWM_BB_BLURREGION, DWM_BB_ENABLE, DWM_BLURBEHIND,
    };
    use windows::Win32::Graphics::Gdi::{ClientToScreen, CreateRectRgn, DeleteObject};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, SetActiveWindow, SetFocus, VK_CONTROL, VK_LBUTTON, VK_LWIN, VK_MENU,
        VK_OEM_2, VK_OEM_PERIOD, VK_RWIN,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, CallWindowProcW, DefWindowProcW, EnumWindows, GetClientRect,
        GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetSystemMetrics, GetWindowLongW,
        GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow,
        IsWindowVisible, SetForegroundWindow, SetWindowLongPtrW, SetWindowLongW, SetWindowPos,
        ShowWindow, GUITHREADINFO, GWL_EXSTYLE, GWLP_WNDPROC, HWND_TOPMOST, MNC_CLOSE,
        SC_KEYMENU, SM_CXSCREEN, SM_CYSCREEN, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
        SWP_NOSIZE, SWP_NOZORDER, SW_SHOWNOACTIVATE, WM_DISPLAYCHANGE,
        WM_DWMCOMPOSITIONCHANGED, WM_MENUCHAR, WM_SYSCHAR, WM_SYSCOMMAND, WM_SYSDEADCHAR,
        WM_THEMECHANGED, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_EX_TRANSPARENT, WNDPROC,
    };

    static ORIG_WNDPROC: AtomicIsize = AtomicIsize::new(0);

    unsafe fn reset_dwm_blur_region(hwnd: HWND) {
        // Re-pin DWM's blur-behind region to an empty/off-client rect so DWM recomposition
        // (Alt-Tab, GPU driver reset, resolution change, SWP_FRAMECHANGED) preserves per-pixel
        // alpha transparency without applying full-window acrylic blur behind transparent pixels.
        let rgn = CreateRectRgn(0, 0, -1, -1);
        if !rgn.is_invalid() {
            let bb = DWM_BLURBEHIND {
                dwFlags: DWM_BB_ENABLE | DWM_BB_BLURREGION,
                fEnable: TRUE,
                hRgnBlur: rgn,
                fTransitionOnMaximized: BOOL(0),
            };
            let _ = DwmEnableBlurBehindWindow(hwnd, &bb);
            let _ = DeleteObject(rgn.into());
        }
    }

    unsafe extern "system" fn overlay_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            // Suppress DefWindowProcW default system beep on Alt+key combos and phantom menu mnemonics
            WM_SYSCHAR | WM_SYSDEADCHAR => return LRESULT(0),
            WM_MENUCHAR => return LRESULT((MNC_CLOSE as isize) << 16),
            WM_SYSCOMMAND if (wparam.0 & 0xFFF0) == SC_KEYMENU as usize => return LRESULT(0),
            WM_DWMCOMPOSITIONCHANGED | WM_DISPLAYCHANGE | WM_THEMECHANGED => {
                reset_dwm_blur_region(hwnd);
            }
            _ => {}
        }
        let orig = ORIG_WNDPROC.load(Ordering::Acquire);
        if orig != 0 {
            let proc_fn: WNDPROC = Some(std::mem::transmute(orig));
            CallWindowProcW(proc_fn, hwnd, msg, wparam, lparam)
        } else {
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }

    #[derive(Debug, Clone, Copy, Default)]
    pub struct TargetWindowState {
        pub running_and_visible: bool,
        pub foreground: bool,
        pub left: i32,
        pub top: i32,
        pub width: i32,
        pub height: i32,
    }

    pub struct OverlayWin32 {
        hwnd: Option<HWND>,
        pub own_hwnd_shared: Arc<AtomicIsize>,
        overlay_shown_shared: Arc<AtomicBool>,
        only_when_active_shared: Arc<AtomicBool>,
        target_exe_shared: Arc<Mutex<String>>,
        game_hwnd: Option<HWND>,
        last_target_scan: Instant,
        last_transparent: Option<bool>,
        last_no_activate: Option<bool>,
        last_visible: Option<bool>,
        last_pos: Option<(i32, i32)>,
        last_fg_true: Option<Instant>,
        last_topmost_refresh: Instant,
        force_style_sync: bool,
        last_target_found: Option<bool>,
        last_is_fg: Option<bool>,
        prev_game_focus: Option<HWND>,
        slash_was_down: bool,
        lbutton_was_down: bool,
    }

    impl OverlayWin32 {
        pub fn new(ctx: egui::Context, target_exe: String, only_when_game_active: bool) -> Self {
            let own_hwnd_shared = Arc::new(AtomicIsize::new(0));
            let overlay_shown_shared = Arc::new(AtomicBool::new(true));
            let only_when_active_shared = Arc::new(AtomicBool::new(only_when_game_active));
            let target_exe_shared = Arc::new(Mutex::new(target_exe));

            let w_hwnd = Arc::clone(&own_hwnd_shared);
            let w_shown = Arc::clone(&overlay_shown_shared);
            let w_only = Arc::clone(&only_when_active_shared);
            let w_exe = Arc::clone(&target_exe_shared);
            std::thread::Builder::new()
                .name("chatoverlay-win-watcher".to_string())
                .spawn(move || {
                    visibility_watcher_loop(ctx, w_hwnd, w_shown, w_only, w_exe);
                })
                .expect("Failed to spawn window watcher");

            Self {
                hwnd: None,
                own_hwnd_shared,
                overlay_shown_shared,
                only_when_active_shared,
                target_exe_shared,
                game_hwnd: None,
                last_target_scan: Instant::now() - Duration::from_secs(5),
                last_transparent: None,
                last_no_activate: None,
                last_visible: None,
                last_pos: None,
                last_fg_true: None,
                last_topmost_refresh: Instant::now(),
                force_style_sync: true,
                last_target_found: None,
                last_is_fg: None,
                prev_game_focus: None,
                slash_was_down: false,
                lbutton_was_down: false,
            }
        }

        #[cfg(test)]
        pub fn mock() -> Self {
            Self {
                hwnd: None,
                own_hwnd_shared: Arc::new(AtomicIsize::new(0)),
                overlay_shown_shared: Arc::new(AtomicBool::new(true)),
                only_when_active_shared: Arc::new(AtomicBool::new(false)),
                target_exe_shared: Arc::new(Mutex::new(String::new())),
                game_hwnd: None,
                last_target_scan: Instant::now(),
                last_transparent: None,
                last_no_activate: None,
                last_visible: None,
                last_pos: None,
                last_fg_true: None,
                last_topmost_refresh: Instant::now(),
                force_style_sync: false,
                last_target_found: None,
                last_is_fg: None,
                prev_game_focus: None,
                slash_was_down: false,
                lbutton_was_down: false,
            }
        }

        pub fn force_topmost_refresh(&mut self) {
            if let Some(hwnd) = self.hwnd {
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                    );
                    reset_dwm_blur_region(hwnd);
                }
                self.last_topmost_refresh = Instant::now();
            }
        }

        pub fn sync_watch_settings(&self, target_exe: &str, only_when_game_active: bool) {
            self.only_when_active_shared
                .store(only_when_game_active, Ordering::Relaxed);
            if let Ok(mut guard) = self.target_exe_shared.lock() {
                if *guard != target_exe {
                    *guard = target_exe.to_string();
                }
            }
        }

        pub fn ensure_initialized(&mut self) {
            if let Some(hwnd) = self.hwnd {
                if unsafe { IsWindowVisible(hwnd).as_bool() } || self.last_visible == Some(false) {
                    return;
                }
            }
            if let Some(hwnd) = find_own_visible_window() {
                unsafe {
                    let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                    let desired = (style & !WS_EX_APPWINDOW.0)
                        | WS_EX_LAYERED.0
                        | WS_EX_TOPMOST.0
                        | WS_EX_TOOLWINDOW.0
                        | WS_EX_NOACTIVATE.0
                        | WS_EX_TRANSPARENT.0;
                    SetWindowLongW(hwnd, GWL_EXSTYLE, desired as i32);
                    if ORIG_WNDPROC.load(Ordering::Acquire) == 0 {
                        let prev = SetWindowLongPtrW(
                            hwnd,
                            GWLP_WNDPROC,
                            overlay_wndproc as *const () as isize,
                        );
                        if prev != 0 {
                            ORIG_WNDPROC.store(prev, Ordering::Release);
                        }
                    }
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                    );
                    reset_dwm_blur_region(hwnd);
                }
                let mut rect = RECT::default();
                let _ = unsafe { GetWindowRect(hwnd, &mut rect) };
                tracing::info!(
                    own_hwnd = hwnd.0 as usize,
                    w = rect.right - rect.left,
                    h = rect.bottom - rect.top,
                    "Win32 overlay window initialized"
                );
                self.hwnd = Some(hwnd);
                self.own_hwnd_shared
                    .store(hwnd.0 as isize, Ordering::SeqCst);
                self.last_transparent = Some(true);
                self.last_no_activate = Some(true);
                self.last_visible = Some(true);
            }
        }

        pub fn query_target_window(&mut self, target_exe: &str) -> TargetWindowState {
            self.ensure_initialized();
            if target_exe.trim().is_empty() {
                let sw = unsafe { GetSystemMetrics(SM_CXSCREEN) };
                let sh = unsafe { GetSystemMetrics(SM_CYSCREEN) };
                return TargetWindowState {
                    running_and_visible: true,
                    foreground: true,
                    left: 0,
                    top: 0,
                    width: if sw >= 200 { sw } else { 2560 },
                    height: if sh >= 200 { sh } else { 1440 },
                };
            }

            let cached = self.game_hwnd.and_then(|hwnd| {
                let valid = unsafe {
                    IsWindow(Some(hwnd)).as_bool()
                        && IsWindowVisible(hwnd).as_bool()
                        && !IsIconic(hwnd).as_bool()
                };
                if valid {
                    client_screen_rect(hwnd).map(|rect| (hwnd, rect))
                } else {
                    None
                }
            });

            let found = if cached.is_some() {
                cached
            } else if self.last_target_scan.elapsed() >= Duration::from_millis(450) {
                self.last_target_scan = Instant::now();
                find_target_window(target_exe.trim())
            } else {
                None
            };

            let Some((game_hwnd, rect)) = found else {
                if self.last_target_found != Some(false) {
                    tracing::info!(target = %target_exe, "Target game window not visible/found");
                    self.last_target_found = Some(false);
                }
                self.game_hwnd = None;
                return TargetWindowState::default();
            };

            let w = rect.right - rect.left;
            let h = rect.bottom - rect.top;
            if w < 200 || h < 200 || rect.left <= -30000 {
                return TargetWindowState::default();
            }

            if self.last_target_found != Some(true) || self.game_hwnd != Some(game_hwnd) {
                tracing::info!(
                    target = %target_exe,
                    game_hwnd = game_hwnd.0 as usize,
                    left = rect.left,
                    top = rect.top,
                    w,
                    h,
                    "Target game window bound"
                );
                self.last_target_found = Some(true);
            }
            self.game_hwnd = Some(game_hwnd);

            let fg = unsafe { GetForegroundWindow() };
            let mut fg_pid = 0u32;
            let mut game_pid = 0u32;
            unsafe {
                if !fg.0.is_null() {
                    GetWindowThreadProcessId(fg, Some(&mut fg_pid));
                }
                GetWindowThreadProcessId(game_hwnd, Some(&mut game_pid));
            }
            let own_pid = unsafe { GetCurrentProcessId() };

            let raw_fg = fg == game_hwnd
                || (fg_pid != 0 && (fg_pid == game_pid || fg_pid == own_pid))
                || self.hwnd.map(|own| fg == own).unwrap_or(false);

            let is_fg = if raw_fg {
                self.last_fg_true = Some(Instant::now());
                true
            } else if fg.0.is_null() {
                self.last_fg_true
                    .map(|t| t.elapsed() < Duration::from_millis(300))
                    .unwrap_or(false)
            } else {
                false
            };

            if self.last_is_fg != Some(is_fg) {
                tracing::info!(
                    is_fg,
                    fg_hwnd = fg.0 as usize,
                    fg_pid,
                    game_pid,
                    own_pid,
                    "Foreground state changed"
                );
                self.last_is_fg = Some(is_fg);
            }

            TargetWindowState {
                running_and_visible: true,
                foreground: is_fg,
                left: rect.left,
                top: rect.top,
                width: w,
                height: h,
            }
        }

        pub fn is_own_window_foreground(&self) -> bool {
            let fg = unsafe { GetForegroundWindow() };
            if fg.0.is_null() {
                return false;
            }
            let mut fg_pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(fg, Some(&mut fg_pid));
            }
            fg_pid == unsafe { GetCurrentProcessId() }
        }

        pub fn is_target_process_running(&self, target_exe: &str) -> bool {
            let exe = target_exe.trim();
            if exe.is_empty() {
                return true;
            }
            if let Some(hwnd) = self.game_hwnd {
                if unsafe { IsWindow(Some(hwnd)).as_bool() } {
                    return true;
                }
            }
            if !collect_pids_by_name(exe).is_empty() {
                return true;
            }
            if exe.to_ascii_lowercase().contains("roblox") {
                let empty = HashSet::new();
                let mut ctx = TargetSearchCtx {
                    pids: &empty,
                    best_area: 0,
                    found: None,
                };
                let ptr = &mut ctx as *mut TargetSearchCtx<'_> as isize;
                unsafe {
                    let _ = EnumWindows(Some(enum_title_fallback_proc), LPARAM(ptr));
                }
                return ctx.found.is_some();
            }
            false
        }

        /// True strictly when the target game window itself is the OS foreground window.
        /// Used to prevent `/` or `.` from opening the chat while typing in browsers or other apps.
        pub fn is_target_game_foreground(&self, target_exe: &str) -> bool {
            if target_exe.trim().is_empty() {
                // Standalone / testing mode with no bound game process: only when overlay itself is foreground
                return self.is_own_window_foreground();
            }
            let Some(game_hwnd) = self.game_hwnd else {
                return false;
            };
            let fg = unsafe { GetForegroundWindow() };
            if fg.0.is_null() {
                return false;
            }
            if fg == game_hwnd {
                return true;
            }
            let mut fg_pid = 0u32;
            let mut game_pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(fg, Some(&mut fg_pid));
                GetWindowThreadProcessId(game_hwnd, Some(&mut game_pid));
            }
            fg_pid != 0 && fg_pid == game_pid
        }

        pub fn sync_lbutton_state(&mut self) {
            let down = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } < 0;
            self.lbutton_was_down = down;
        }

        pub fn poll_left_click_outside(&mut self, pointer_over_ui: bool) -> bool {
            let down = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } < 0;
            let rising = down && !self.lbutton_was_down;
            self.lbutton_was_down = down;
            rising && !pointer_over_ui
        }

        pub fn return_focus_to_game(&mut self) {
            self.ensure_initialized();
            self.force_style_sync = true;
            if let Some(hwnd) = self.hwnd {
                unsafe {
                    let mut ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                    // Restore both NOACTIVATE and TRANSPARENT immediately with SWP_FRAMECHANGED
                    // so the very first click and key after closing the chat input go straight to the game.
                    ex |= WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0;
                    SetWindowLongW(hwnd, GWL_EXSTYLE, ex as i32);
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                    );
                    reset_dwm_blur_region(hwnd);
                }
                self.last_no_activate = Some(true);
                self.last_transparent = Some(true);
            }
            if let Some(game_hwnd) = self.game_hwnd {
                unsafe {
                    let fg = GetForegroundWindow();
                    let fg_tid = if !fg.0.is_null() {
                        GetWindowThreadProcessId(fg, None)
                    } else {
                        0
                    };
                    let game_tid = GetWindowThreadProcessId(game_hwnd, None);
                    let own_tid = GetCurrentThreadId();

                    let attached_fg = fg_tid != 0
                        && fg_tid != own_tid
                        && AttachThreadInput(own_tid, fg_tid, true).as_bool();
                    let attached_game = game_tid != 0
                        && game_tid != own_tid
                        && game_tid != fg_tid
                        && AttachThreadInput(own_tid, game_tid, true).as_bool();

                    let _ = BringWindowToTop(game_hwnd);
                    let ok = SetForegroundWindow(game_hwnd).as_bool();
                    let _ = SetActiveWindow(game_hwnd);
                    let target_focus = self
                        .prev_game_focus
                        .filter(|&h| !h.0.is_null() && IsWindow(Some(h)).as_bool())
                        .unwrap_or(game_hwnd);
                    let _ = SetFocus(Some(target_focus));

                    if attached_game {
                        let _ = AttachThreadInput(own_tid, game_tid, false);
                    }
                    if attached_fg {
                        let _ = AttachThreadInput(own_tid, fg_tid, false);
                    }
                    tracing::info!(
                        ok,
                        game_hwnd = game_hwnd.0 as usize,
                        target_focus = target_focus.0 as usize,
                        "return_focus_to_game"
                    );
                }
            }
        }

        pub fn set_overlay_visible_and_anchor(
            &mut self,
            visible: bool,
            anchor_xy: Option<(i32, i32)>,
        ) {
            self.ensure_initialized();
            let Some(hwnd) = self.hwnd else {
                return;
            };

            self.overlay_shown_shared.store(visible, Ordering::Relaxed);
            if self.last_visible != Some(visible) {
                tracing::info!(visible, "Overlay visibility changed");
                self.last_visible = Some(visible);
                if visible {
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                        let _ = SetWindowPos(
                            hwnd,
                            Some(HWND_TOPMOST),
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                        );
                        reset_dwm_blur_region(hwnd);
                    }
                    self.last_transparent = None;
                    self.last_no_activate = None;
                    self.force_style_sync = true;
                } else {
                    // Park off-screen instead of SW_HIDE so Windows continues delivering WM_PAINT
                    // when eframe processes a pending redraw and returns cleanly to WaitMessage().
                    let off_pos = (-32000, -32000);
                    if self.last_pos != Some(off_pos) {
                        unsafe {
                            let _ = SetWindowPos(
                                hwnd,
                                None,
                                off_pos.0,
                                off_pos.1,
                                0,
                                0,
                                SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
                            );
                        }
                        self.last_pos = Some(off_pos);
                    }
                }
            }

            if visible {
                if let Some((x, y)) = anchor_xy {
                    if self.last_pos != Some((x, y)) {
                        unsafe {
                            let _ = SetWindowPos(
                                hwnd,
                                Some(HWND_TOPMOST),
                                x,
                                y,
                                0,
                                0,
                                SWP_NOSIZE | SWP_NOACTIVATE,
                            );
                        }
                        self.last_pos = Some((x, y));
                        self.last_topmost_refresh = Instant::now();
                    }
                }
                if self.last_topmost_refresh.elapsed() >= Duration::from_secs(4) {
                    let has_topmost = unsafe {
                        (GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0) != 0
                    };
                    if !has_topmost {
                        unsafe {
                            let _ = SetWindowPos(
                                hwnd,
                                Some(HWND_TOPMOST),
                                0,
                                0,
                                0,
                                0,
                                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                            );
                        }
                    }
                    self.last_topmost_refresh = Instant::now();
                }
            }
        }

        pub fn cursor_logical_pos(&self, pixels_per_point: f32) -> Option<egui::Pos2> {
            let hwnd = self.hwnd?;
            let mut cursor = POINT { x: 0, y: 0 };
            let mut win_rect = RECT::default();
            if unsafe { GetCursorPos(&mut cursor).is_ok() }
                && unsafe { GetWindowRect(hwnd, &mut win_rect).is_ok() }
            {
                let lx = (cursor.x - win_rect.left) as f32 / pixels_per_point.max(0.5);
                let ly = (cursor.y - win_rect.top) as f32 / pixels_per_point.max(0.5);
                Some(egui::pos2(lx, ly))
            } else {
                None
            }
        }

        pub fn update_hit_test(
            &mut self,
            click_rects: &[egui::Rect],
            hover_rects: &[egui::Rect],
            pixels_per_point: f32,
            allow_keyboard_focus: bool,
        ) -> (bool, bool) {
            self.ensure_initialized();
            let Some(hwnd) = self.hwnd else {
                return (false, false);
            };

            let mut cursor = POINT { x: 0, y: 0 };
            let mut win_rect = RECT::default();
            let cursor_ok = unsafe { GetCursorPos(&mut cursor).is_ok() };
            let rect_ok = unsafe { GetWindowRect(hwnd, &mut win_rect).is_ok() };

            let mut pointer_over_click = false;
            let mut pointer_over_hover = false;
            if cursor_ok && rect_ok {
                let lx = (cursor.x - win_rect.left) as f32 / pixels_per_point.max(0.5);
                let ly = (cursor.y - win_rect.top) as f32 / pixels_per_point.max(0.5);
                let pos = egui::pos2(lx, ly);
                pointer_over_click = click_rects.iter().any(|r| r.contains(pos));
                pointer_over_hover = pointer_over_click || hover_rects.iter().any(|r| r.contains(pos));
            }

            let want_transparent = !pointer_over_click;
            let want_no_activate = !allow_keyboard_focus;

            let actual_ex = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 };
            let actual_transparent = (actual_ex & WS_EX_TRANSPARENT.0) != 0;
            let actual_no_activate = (actual_ex & WS_EX_NOACTIVATE.0) != 0;
            let actual_topmost = (actual_ex & WS_EX_TOPMOST.0) != 0;
            let actual_layered = (actual_ex & WS_EX_LAYERED.0) != 0;

            let style_mismatch = actual_transparent != want_transparent
                || actual_no_activate != want_no_activate
                || !actual_topmost
                || !actual_layered;

            if self.force_style_sync
                || style_mismatch
                || self.last_transparent != Some(want_transparent)
                || self.last_no_activate != Some(want_no_activate)
            {
                self.force_style_sync = false;
                tracing::debug!(
                    want_transparent,
                    want_no_activate,
                    actual_transparent,
                    actual_no_activate,
                    actual_topmost,
                    pointer_over_click,
                    pointer_over_hover,
                    rects = click_rects.len(),
                    "Updated Win32 hit-test flags"
                );
                unsafe {
                    let mut ex = (actual_ex & !WS_EX_APPWINDOW.0)
                        | WS_EX_LAYERED.0
                        | WS_EX_TOPMOST.0
                        | WS_EX_TOOLWINDOW.0;
                    if want_transparent {
                        ex |= WS_EX_TRANSPARENT.0;
                    } else {
                        ex &= !WS_EX_TRANSPARENT.0;
                    }
                    if want_no_activate {
                        ex |= WS_EX_NOACTIVATE.0;
                    } else {
                        ex &= !WS_EX_NOACTIVATE.0;
                    }
                    SetWindowLongW(hwnd, GWL_EXSTYLE, ex as i32);

                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                    );
                    reset_dwm_blur_region(hwnd);
                }
                self.last_transparent = Some(want_transparent);
                self.last_no_activate = Some(want_no_activate);
            }

            (pointer_over_click, pointer_over_hover)
        }

        pub fn focus_overlay(&mut self) {
            self.ensure_initialized();
            if let Some(game_hwnd) = self.game_hwnd {
                unsafe {
                    let game_tid = GetWindowThreadProcessId(game_hwnd, None);
                    if game_tid != 0 {
                        let mut gti = GUITHREADINFO {
                            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                            ..Default::default()
                        };
                        if GetGUIThreadInfo(game_tid, &mut gti).is_ok() && !gti.hwndFocus.0.is_null()
                        {
                            self.prev_game_focus = Some(gti.hwndFocus);
                        }
                    }
                }
            }
            if let Some(hwnd) = self.hwnd {
                unsafe {
                    if !IsWindowVisible(hwnd).as_bool() {
                        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    }
                    let mut ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                    ex &= !WS_EX_NOACTIVATE.0;
                    SetWindowLongW(hwnd, GWL_EXSTYLE, ex as i32);
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                    );
                    reset_dwm_blur_region(hwnd);

                    let fg = GetForegroundWindow();
                    let fg_tid = if !fg.0.is_null() {
                        GetWindowThreadProcessId(fg, None)
                    } else {
                        0
                    };
                    let own_tid = GetCurrentThreadId();
                    let attached = fg_tid != 0
                        && fg_tid != own_tid
                        && AttachThreadInput(own_tid, fg_tid, true).as_bool();
                    let _ = BringWindowToTop(hwnd);
                    let ok = SetForegroundWindow(hwnd).as_bool();
                    let _ = SetActiveWindow(hwnd);
                    let _ = SetFocus(Some(hwnd));
                    if attached {
                        let _ = AttachThreadInput(own_tid, fg_tid, false);
                    }
                    tracing::info!(
                        ok,
                        attached,
                        own_hwnd = hwnd.0 as usize,
                        prev_fg = fg.0 as usize,
                        "focus_overlay"
                    );
                }
                self.last_no_activate = Some(false);
                self.force_style_sync = true;
            }
        }

        pub fn poll_open_hotkey(&mut self, allow_bare_slash: bool, game_is_fg: bool) -> bool {
            if !game_is_fg || !allow_bare_slash {
                self.slash_was_down = false;
                return false;
            }
            let alt_down = unsafe { GetAsyncKeyState(VK_MENU.0 as i32) } < 0;
            let ctrl_down = unsafe { GetAsyncKeyState(VK_CONTROL.0 as i32) } < 0;
            let win_down = unsafe { GetAsyncKeyState(VK_LWIN.0 as i32) } < 0
                || unsafe { GetAsyncKeyState(VK_RWIN.0 as i32) } < 0;

            if alt_down || ctrl_down || win_down {
                self.slash_was_down = false;
                return false;
            }

            let slash_down = unsafe { GetAsyncKeyState(VK_OEM_2.0 as i32) } < 0;

            // `VK_OEM_2` is `/` on EN layout and `.` on RU layout.
            // Allow Shift when `allow_bare_slash` is enabled so sprinting with Shift + `/` works in-game.
            let triggered_combo = slash_down;
            let rising = triggered_combo && !self.slash_was_down;
            self.slash_was_down = triggered_combo;
            rising
        }
    }

    fn snapshot_roblox_watch_sig(
        logs_dir: Option<&std::path::Path>,
        app_storage_path: Option<&std::path::Path>,
    ) -> (
        Option<std::path::PathBuf>,
        Option<std::time::SystemTime>,
        u64,
        Option<std::time::SystemTime>,
    ) {
        let app_mtime = app_storage_path
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| m.modified().ok());
        let best_log = logs_dir.and_then(crate::game_adapter::latest_player_log_info);
        (
            best_log.as_ref().map(|(p, _, _)| p.clone()),
            best_log.as_ref().map(|(_, t, _)| *t),
            best_log.map(|(_, _, l)| l).unwrap_or(0),
            app_mtime,
        )
    }

    /// Background watcher so that even when `ShowWindow(SW_HIDE)` pauses `winit`'s `WM_PAINT`
    /// loop, focusing the target game, moving the cursor over the overlay, pressing the chat
    /// hotkey, or receiving new Roblox log entries immediately wakes the overlay window without
    /// running a continuous idle repaint loop.
    fn visibility_watcher_loop(
        ctx: egui::Context,
        own_hwnd_shared: Arc<AtomicIsize>,
        overlay_shown: Arc<AtomicBool>,
        only_when_active: Arc<AtomicBool>,
        target_exe_shared: Arc<Mutex<String>>,
    ) {
        let own_pid = unsafe { GetCurrentProcessId() };
        let roblox_dir = std::env::var_os("LOCALAPPDATA")
            .map(std::path::PathBuf::from)
            .map(|p| p.join("Roblox"));
        let logs_dir = roblox_dir.as_ref().map(|p| p.join("logs"));
        let app_storage_path = roblox_dir
            .as_ref()
            .map(|p| p.join("LocalStorage").join("appStorage.json"));
        let mut last_log_sig =
            snapshot_roblox_watch_sig(logs_dir.as_deref(), app_storage_path.as_deref());
        let mut last_log_watch_check = Instant::now();

        let mut cached_game_hwnd: Option<HWND> = None;
        let mut last_scan = Instant::now() - Duration::from_secs(5);
        let mut last_cursor_inside = false;
        let mut last_cursor_pos: (i32, i32) = (i32::MIN, i32::MIN);
        let mut last_hotkey_down = false;
        let mut last_fg_match: Option<bool> = None;
        let mut last_game_rect: Option<(i32, i32, i32, i32)> = None;

        loop {
            std::thread::sleep(Duration::from_millis(33));
            let raw_hwnd = own_hwnd_shared.load(Ordering::Relaxed);
            if raw_hwnd == 0 {
                continue;
            }
            let own_hwnd = HWND(raw_hwnd as *mut _);
            let is_vis = overlay_shown.load(Ordering::Relaxed);
            let only_active = only_when_active.load(Ordering::Relaxed);

            let mut should_wake = false;
            let exe = target_exe_shared
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();

            if last_log_watch_check.elapsed() >= Duration::from_millis(450) {
                last_log_watch_check = Instant::now();
                let sig =
                    snapshot_roblox_watch_sig(logs_dir.as_deref(), app_storage_path.as_deref());
                if sig != last_log_sig {
                    last_log_sig = sig;
                    should_wake = true;
                }
            }

            let game_match = if exe.trim().is_empty() {
                None
            } else {
                let valid = cached_game_hwnd.and_then(|hwnd| {
                    let ok = unsafe {
                        IsWindow(Some(hwnd)).as_bool()
                            && IsWindowVisible(hwnd).as_bool()
                            && !IsIconic(hwnd).as_bool()
                    };
                    if ok {
                        client_screen_rect(hwnd).map(|rect| (hwnd, rect))
                    } else {
                        None
                    }
                });
                if valid.is_some() {
                    valid
                } else if last_scan.elapsed() >= Duration::from_millis(500) {
                    last_scan = Instant::now();
                    let found = find_target_window(exe.trim());
                    cached_game_hwnd = found.map(|(h, _)| h);
                    found
                } else {
                    None
                }
            };

            if !only_active {
                if !is_vis {
                    should_wake = true;
                }
            } else if exe.trim().is_empty() {
                if !is_vis {
                    should_wake = true;
                }
            } else if let Some((game_hwnd, rect)) = game_match {
                let rect_tuple = (rect.left, rect.top, rect.right, rect.bottom);
                if last_game_rect != Some(rect_tuple) {
                    last_game_rect = Some(rect_tuple);
                    should_wake = true;
                }
                let fg = unsafe { GetForegroundWindow() };
                let mut fg_pid = 0u32;
                let mut game_pid = 0u32;
                unsafe {
                    if !fg.0.is_null() {
                        GetWindowThreadProcessId(fg, Some(&mut fg_pid));
                    }
                    GetWindowThreadProcessId(game_hwnd, Some(&mut game_pid));
                }
                let fg_match = fg == game_hwnd
                    || (fg_pid != 0 && (fg_pid == game_pid || fg_pid == own_pid));
                if last_fg_match != Some(fg_match) {
                    last_fg_match = Some(fg_match);
                    should_wake = true;
                }
                if fg_match && !is_vis {
                    unsafe {
                        let _ = SetWindowPos(
                            own_hwnd,
                            Some(HWND_TOPMOST),
                            rect.left + 8,
                            rect.top + 8,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                        let _ = ShowWindow(own_hwnd, SW_SHOWNOACTIVATE);
                    }
                    tracing::info!(
                        game_hwnd = game_hwnd.0 as usize,
                        "Watcher woke hidden overlay for active game window"
                    );
                    should_wake = true;
                } else if !fg_match && is_vis {
                    should_wake = true;
                }
            } else {
                if last_game_rect.is_some() || last_fg_match == Some(true) {
                    last_game_rect = None;
                    last_fg_match = Some(false);
                    should_wake = true;
                }
                if is_vis {
                    should_wake = true;
                }
            }

            if is_vis {
                let mut cursor = POINT::default();
                let mut win_rect = RECT::default();
                let inside = unsafe {
                    GetCursorPos(&mut cursor).is_ok()
                        && GetWindowRect(own_hwnd, &mut win_rect).is_ok()
                        && cursor.x >= win_rect.left
                        && cursor.x <= win_rect.right
                        && cursor.y >= win_rect.top
                        && cursor.y <= win_rect.bottom
                };
                let moved = cursor.x != last_cursor_pos.0 || cursor.y != last_cursor_pos.1;
                if inside != last_cursor_inside || (inside && moved) {
                    should_wake = true;
                }
                last_cursor_inside = inside;
                last_cursor_pos = (cursor.x, cursor.y);

                let hotkey_down = unsafe {
                    GetAsyncKeyState(VK_OEM_2.0 as i32) < 0
                        || GetAsyncKeyState(VK_OEM_PERIOD.0 as i32) < 0
                };
                if hotkey_down && !last_hotkey_down {
                    should_wake = true;
                }
                last_hotkey_down = hotkey_down;
            } else {
                last_cursor_inside = false;
                last_cursor_pos = (i32::MIN, i32::MIN);
                last_hotkey_down = false;
            }

            if should_wake {
                ctx.request_repaint();
            }
        }
    }

    struct SearchCtx {
        target_pid: u32,
        best_area: i64,
        found: Option<HWND>,
    }

    unsafe extern "system" fn enum_own_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut SearchCtx);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == ctx.target_pid && IsWindowVisible(hwnd).as_bool() {
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_ok() {
                let w = (rect.right - rect.left) as i64;
                let h = (rect.bottom - rect.top) as i64;
                if w >= 100 && h >= 100 {
                    let mut title = [0u16; 64];
                    let tlen = GetWindowTextW(hwnd, &mut title) as usize;
                    let title_str = String::from_utf16_lossy(&title[..tlen]);
                    if title_str.contains("ChatOverlay") {
                        ctx.found = Some(hwnd);
                        return BOOL(0);
                    }
                    let area = w * h;
                    if area > ctx.best_area {
                        ctx.best_area = area;
                        ctx.found = Some(hwnd);
                    }
                }
            }
        }
        BOOL(1)
    }

    fn find_own_visible_window() -> Option<HWND> {
        let mut ctx = SearchCtx {
            target_pid: unsafe { GetCurrentProcessId() },
            best_area: 0,
            found: None,
        };
        let ptr = &mut ctx as *mut SearchCtx as isize;
        unsafe {
            let _ = EnumWindows(Some(enum_own_proc), LPARAM(ptr));
        }
        ctx.found
    }

    struct TargetSearchCtx<'a> {
        pids: &'a HashSet<u32>,
        best_area: i64,
        found: Option<(HWND, RECT)>,
    }

    fn client_screen_rect(hwnd: HWND) -> Option<RECT> {
        let mut cr = RECT::default();
        if unsafe { GetClientRect(hwnd, &mut cr).is_err() } {
            return None;
        }
        let w = cr.right - cr.left;
        let h = cr.bottom - cr.top;
        if w < 200 || h < 200 {
            return None;
        }
        let mut tl = POINT { x: cr.left, y: cr.top };
        if unsafe { !ClientToScreen(hwnd, &mut tl).as_bool() } {
            return None;
        }
        if tl.x <= -30000 || tl.y <= -30000 {
            return None;
        }
        Some(RECT {
            left: tl.x,
            top: tl.y,
            right: tl.x + w,
            bottom: tl.y + h,
        })
    }

    unsafe extern "system" fn enum_target_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut TargetSearchCtx<'_>);
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return BOOL(1);
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid != 0 && ctx.pids.contains(&pid) {
            if let Some(rect) = client_screen_rect(hwnd) {
                let w = (rect.right - rect.left) as i64;
                let h = (rect.bottom - rect.top) as i64;
                let area = w * h;
                if area > ctx.best_area {
                    ctx.best_area = area;
                    ctx.found = Some((hwnd, rect));
                }
            }
        }
        BOOL(1)
    }

    fn collect_pids_by_name(exe_list: &str) -> HashSet<u32> {
        let mut pids = HashSet::new();
        let targets: Vec<&str> = exe_list
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if targets.is_empty() {
            return pids;
        }
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
                return pids;
            };
            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snap, &mut entry).is_ok() {
                loop {
                    let end = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
                    if targets.iter().any(|t| name.eq_ignore_ascii_case(t)) {
                        pids.insert(entry.th32ProcessID);
                    }
                    if Process32NextW(snap, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
        pids
    }

    unsafe extern "system" fn enum_title_fallback_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut TargetSearchCtx<'_>);
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return BOOL(1);
        }
        let mut title = [0u16; 64];
        let tlen = GetWindowTextW(hwnd, &mut title) as usize;
        let title_str = String::from_utf16_lossy(&title[..tlen]);
        if title_str.eq_ignore_ascii_case("Roblox") {
            if let Some(rect) = client_screen_rect(hwnd) {
                let w = (rect.right - rect.left) as i64;
                let h = (rect.bottom - rect.top) as i64;
                let area = w * h;
                if area > ctx.best_area {
                    ctx.best_area = area;
                    ctx.found = Some((hwnd, rect));
                }
            }
        }
        BOOL(1)
    }

    fn find_target_window(exe_name: &str) -> Option<(HWND, RECT)> {
        let pids = collect_pids_by_name(exe_name);
        if !pids.is_empty() {
            let mut ctx = TargetSearchCtx {
                pids: &pids,
                best_area: 0,
                found: None,
            };
            let ptr = &mut ctx as *mut TargetSearchCtx<'_> as isize;
            unsafe {
                let _ = EnumWindows(Some(enum_target_proc), LPARAM(ptr));
            }
            if ctx.found.is_some() {
                return ctx.found;
            }
        }
        // Fallback for Microsoft Store / UWP Roblox window
        if exe_name.to_ascii_lowercase().contains("roblox") {
            let empty = HashSet::new();
            let mut ctx = TargetSearchCtx {
                pids: &empty,
                best_area: 0,
                found: None,
            };
            let ptr = &mut ctx as *mut TargetSearchCtx<'_> as isize;
            unsafe {
                let _ = EnumWindows(Some(enum_title_fallback_proc), LPARAM(ptr));
            }
            return ctx.found;
        }
        None
    }

    pub fn list_roblox_processes() -> Vec<(u32, String)> {
        let mut out = Vec::new();
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
                return out;
            };
            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snap, &mut entry).is_ok() {
                loop {
                    let end = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
                    let low = name.to_ascii_lowercase();
                    if low.contains("roblox")
                        || low.contains("bloxstrap")
                        || low.contains("fishstrap")
                        || low.contains("windows10universal")
                    {
                        out.push((entry.th32ProcessID, name));
                    }
                    if Process32NextW(snap, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
        out
    }
}

#[cfg(not(windows))]
mod platform {
    use std::sync::atomic::AtomicIsize;
    use std::sync::Arc;

    #[derive(Debug, Clone, Copy, Default)]
    pub struct TargetWindowState {
        pub running_and_visible: bool,
        pub foreground: bool,
        pub left: i32,
        pub top: i32,
        pub width: i32,
        pub height: i32,
    }

    pub struct OverlayWin32 {
        pub own_hwnd_shared: Arc<AtomicIsize>,
    }
    impl OverlayWin32 {
        pub fn new(_: egui::Context, _: String, _: bool) -> Self {
            Self {
                own_hwnd_shared: Arc::new(AtomicIsize::new(0)),
            }
        }
        #[cfg(test)]
        pub fn mock() -> Self {
            Self {
                own_hwnd_shared: Arc::new(AtomicIsize::new(0)),
            }
        }
        pub fn sync_watch_settings(&self, _: &str, _: bool) {}
        pub fn query_target_window(&mut self, _: &str) -> TargetWindowState {
            TargetWindowState {
                running_and_visible: true,
                foreground: true,
                left: 0,
                top: 0,
                width: 1920,
                height: 1080,
            }
        }
        pub fn is_own_window_foreground(&self) -> bool {
            false
        }
        pub fn is_target_process_running(&self, _: &str) -> bool {
            true
        }
        pub fn is_target_game_foreground(&self, _: &str) -> bool {
            false
        }
        pub fn sync_lbutton_state(&mut self) {}
        pub fn poll_left_click_outside(&mut self, _: bool) -> bool {
            false
        }
        pub fn return_focus_to_game(&mut self) {}
        pub fn force_topmost_refresh(&mut self) {}
        pub fn set_overlay_visible_and_anchor(&mut self, _: bool, _: Option<(i32, i32)>) {}
        pub fn cursor_logical_pos(&self, _: f32) -> Option<egui::Pos2> {
            None
        }
        pub fn update_hit_test(&mut self, _: &[egui::Rect], _: &[egui::Rect], _: f32, _: bool) -> (bool, bool) {
            (false, false)
        }
        pub fn focus_overlay(&mut self) {}
        pub fn poll_open_hotkey(&mut self, _: bool, _: bool) -> bool {
            false
        }
    }

    pub fn list_roblox_processes() -> Vec<(u32, String)> {
        Vec::new()
    }
}

pub use platform::{list_roblox_processes, OverlayWin32, TargetWindowState};
