use super::{RobloxPaths, TargetWindowState, TrayAction};
use crate::i18n::Lang;
use crate::logger::export_log_for_viewing;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, BOOL, ERROR_FILE_NOT_FOUND, HWND, LPARAM, LRESULT, POINT, RECT, TRUE, WPARAM,
};
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::Graphics::Dwm::{
    DwmEnableBlurBehindWindow, DWM_BB_BLURREGION, DWM_BB_ENABLE, DWM_BLURBEHIND,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, CreateBitmap, CreateDIBSection, CreateRectRgn, DeleteObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::Storage::FileSystem::GetVolumeInformationW;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
    TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ,
};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId,
};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SetActiveWindow, SetFocus, VK_CONTROL, VK_LBUTTON, VK_LWIN, VK_MENU,
    VK_OEM_2, VK_OEM_PERIOD, VK_RWIN,
};
use windows::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, BringWindowToTop, CallWindowProcW, CreateIconIndirect, CreatePopupMenu,
    CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW,
    EnumWindows, FindWindowW, GetClientRect, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo,
    GetMessageW, GetSystemMetrics, GetWindowLongW, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, LoadIconW, LoadImageW,
    MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowLongW, SetWindowPos, ShowWindow,
    KillTimer, TrackPopupMenu, TranslateMessage, CW_USEDEFAULT, GUITHREADINFO, GWL_EXSTYLE, GWLP_WNDPROC,
    HICON, HWND_TOPMOST, ICONINFO, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, MB_ICONERROR,
    MB_OK, MF_SEPARATOR, MF_STRING, MNC_CLOSE, MSG, SC_KEYMENU, SM_CXSCREEN, SM_CXSMICON,
    SM_CYSCREEN, SM_CYSMICON, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SW_SHOWNOACTIVATE, SW_SHOWNORMAL, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_DWMCOMPOSITIONCHANGED, WM_LBUTTONDBLCLK, WM_LBUTTONUP,
    WM_MENUCHAR, WM_NULL, WM_RBUTTONUP, WM_SYSCHAR, WM_SYSCOMMAND, WM_SYSDEADCHAR,
    WM_THEMECHANGED, WM_TIMER, WNDCLASSW, WNDPROC, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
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

    pub struct OverlayPlatform {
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

    impl OverlayPlatform {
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

        pub fn attach_creation_context(&mut self, _cc: &eframe::CreationContext<'_>) {}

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
            ACTIVE_TRAY_ONLY_WHEN_ACTIVE.store(only_when_game_active, Ordering::Relaxed);
            if let Ok(mut guard) = self.target_exe_shared.lock() {
                if *guard != target_exe {
                    *guard = target_exe.to_string();
                }
            }
            if let Ok(mut guard) = ACTIVE_TRAY_TARGET_EXE
                .get_or_init(|| Mutex::new(String::new()))
                .lock()
            {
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

        fn desktop_fallback_target_state() -> TargetWindowState {
            let sw = unsafe { GetSystemMetrics(SM_CXSCREEN) };
            let sh = unsafe { GetSystemMetrics(SM_CYSCREEN) };
            TargetWindowState {
                running_and_visible: false,
                foreground: false,
                left: 0,
                top: 0,
                width: if sw >= 200 { sw } else { 2560 },
                height: if sh >= 200 { sh } else { 1440 },
            }
        }

        pub fn query_target_window(&mut self, target_exe: &str) -> TargetWindowState {
            self.ensure_initialized();
            if target_exe.trim().is_empty() {
                let mut st = Self::desktop_fallback_target_state();
                st.running_and_visible = true;
                st.foreground = true;
                return st;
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
                return Self::desktop_fallback_target_state();
            };

            let w = rect.right - rect.left;
            let h = rect.bottom - rect.top;
            if w < 200 || h < 200 || rect.left <= -30000 {
                return Self::desktop_fallback_target_state();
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
                let effective_anchor = anchor_xy.or_else(|| {
                    if self.last_pos == Some((-32000, -32000)) {
                        Some((8, 8))
                    } else {
                        None
                    }
                });
                if let Some((x, y)) = effective_anchor {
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

    fn snapshot_roblox_watch_sig(paths: &RobloxPaths) -> (
        Option<std::path::PathBuf>,
        Option<std::time::SystemTime>,
        u64,
        Option<std::time::SystemTime>,
    ) {
        let mut all_storage = Vec::new();
        if let Some(ref p) = paths.app_storage_path {
            all_storage.push(p.as_path());
        }
        for p in &paths.extra_app_storage_paths {
            if !all_storage.contains(&p.as_path()) {
                all_storage.push(p.as_path());
            }
        }
        let app_mtime = all_storage
            .into_iter()
            .filter_map(|p| std::fs::metadata(p).ok().and_then(|m| m.modified().ok()))
            .max();

        let mut all_dirs = Vec::new();
        if let Some(ref d) = paths.logs_dir {
            all_dirs.push(d.as_path());
        }
        for d in &paths.extra_log_dirs {
            if !all_dirs.contains(&d.as_path()) {
                all_dirs.push(d.as_path());
            }
        }
        let best_log = crate::game_adapter::latest_player_log_across_dirs(all_dirs.into_iter());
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
        let mut roblox_paths = discover_roblox_paths();
        let mut last_paths_refresh = Instant::now();
        let mut last_log_sig = snapshot_roblox_watch_sig(&roblox_paths);
        let mut last_log_watch_check = Instant::now();

        let mut cached_game_hwnd: Option<HWND> = None;
        let mut last_scan = Instant::now() - Duration::from_secs(5);
        let mut last_cursor_inside = false;
        let mut last_cursor_pos: (i32, i32) = (i32::MIN, i32::MIN);
        let mut last_hotkey_down = false;
        let mut last_fg_match: Option<bool> = None;
        let mut last_game_rect: Option<(i32, i32, i32, i32)> = None;
        let mut game_absent_since: Option<Instant> = None;
        let mut last_absent_proc_check = Instant::now() - Duration::from_secs(5);
        let mut last_idle_wake_ping = Instant::now() - Duration::from_secs(10);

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
                if last_paths_refresh.elapsed() >= Duration::from_secs(10) {
                    last_paths_refresh = Instant::now();
                    roblox_paths = discover_roblox_paths();
                }
                let sig = snapshot_roblox_watch_sig(&roblox_paths);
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

            if only_active && !exe.trim().is_empty() {
                if game_match.is_some() {
                    game_absent_since = None;
                } else if last_absent_proc_check.elapsed() >= Duration::from_secs(2) {
                    last_absent_proc_check = Instant::now();
                    if is_game_process_running_standalone(exe.trim()) {
                        game_absent_since = None;
                    } else {
                        let since = game_absent_since.get_or_insert_with(Instant::now);
                        if since.elapsed() >= Duration::from_secs(120)
                            && last_idle_wake_ping.elapsed() >= Duration::from_secs(5)
                        {
                            last_idle_wake_ping = Instant::now();
                            should_wake = true;
                        }
                    }
                }
            } else {
                game_absent_since = None;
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

const WM_TRAY_ICON: u32 = WM_APP + 1;
const WM_EXTERNAL_WAKE: u32 = WM_APP + 2;
const CMD_TOGGLE_CHAT: usize = 1001;
const CMD_SETTINGS: usize = 1002;
const CMD_OPEN_LOG: usize = 1003;
const CMD_QUIT: usize = 1004;
const CMD_ENTER_IDLE: usize = 1005;

const CMD_IDLE_WAKE: usize = 2001;
const CMD_IDLE_SETTINGS: usize = 2002;
const CMD_IDLE_LOG: usize = 2003;
const CMD_IDLE_QUIT: usize = 2004;
const IDLE_POLL_TIMER_ID: usize = 1;

static mut TRAY_TX: Option<mpsc::Sender<TrayAction>> = None;
static mut TRAY_CTX: Option<egui::Context> = None;
static mut OWN_OVERLAY_HWND: Option<Arc<AtomicIsize>> = None;
static mut CURRENT_TRAY_HICON: isize = 0;
static mut WM_TASKBAR_CREATED: u32 = 0;
static ACTIVE_TRAY_ONLY_WHEN_ACTIVE: AtomicBool = AtomicBool::new(true);
static ACTIVE_TRAY_TARGET_EXE: std::sync::OnceLock<Mutex<String>> = std::sync::OnceLock::new();

pub struct TrayHandle {
    rx: mpsc::Receiver<TrayAction>,
    tray_hwnd_raw: Arc<AtomicIsize>,
}

impl TrayHandle {
    pub fn spawn(ctx: egui::Context, own_overlay_hwnd: Arc<AtomicIsize>) -> Self {
        let (tx, rx) = mpsc::channel();
        let tray_hwnd_raw = Arc::new(AtomicIsize::new(0));
        let hwnd_slot = Arc::clone(&tray_hwnd_raw);
        std::thread::Builder::new()
            .name("chatoverlay-tray".to_string())
            .spawn(move || unsafe {
                TRAY_TX = Some(tx);
                TRAY_CTX = Some(ctx);
                OWN_OVERLAY_HWND = Some(own_overlay_hwnd);
                run_tray_loop(hwnd_slot);
            })
            .expect("Failed to spawn tray thread");
        Self { rx, tray_hwnd_raw }
    }

    pub fn try_recv(&self) -> Option<TrayAction> {
        self.rx.try_recv().ok()
    }

    pub fn cleanup_now(&self) {
        let raw = self.tray_hwnd_raw.load(Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(Some(HWND(raw as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            for _ in 0..25 {
                if self.tray_hwnd_raw.load(Ordering::SeqCst) == 0 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    #[cfg(test)]
    pub fn mock() -> Self {
        let (_tx, rx) = mpsc::channel();
        Self {
            rx,
            tray_hwnd_raw: Arc::new(AtomicIsize::new(0)),
        }
    }
}

impl Drop for TrayHandle {
    fn drop(&mut self) {
        let raw = self.tray_hwnd_raw.load(Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(Some(HWND(raw as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

unsafe fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn wake_overlay_window() {
    if let Some(ref slot) = *(&raw const OWN_OVERLAY_HWND) {
        let raw = slot.load(Ordering::Relaxed);
        if raw != 0 {
            let _ = ShowWindow(HWND(raw as *mut _), SW_SHOWNOACTIVATE);
        }
    }
    if let Some(ref ctx) = *(&raw const TRAY_CTX) {
        ctx.request_repaint();
    }
}

unsafe fn emit_action(action: TrayAction) {
    if let Some(ref tx) = *(&raw const TRAY_TX) {
        let _ = tx.send(action);
    }
    wake_overlay_window();
}

unsafe fn show_tray_menu(hwnd: HWND) {
    let Ok(menu) = CreatePopupMenu() else {
        return;
    };
    let t_toggle = to_wide_null(crate::i18n::t("Открыть / скрыть чат", "Open / Hide Chat"));
    let t_settings = to_wide_null(crate::i18n::t("Настройки", "Settings"));
    let t_sleep = to_wide_null(crate::i18n::t(
        "Перевести в спящий режим",
        "Enter sleep mode",
    ));
    let t_log = to_wide_null(crate::i18n::t("Открыть ChatOverlay.log", "Open ChatOverlay.log"));
    let t_quit = to_wide_null(crate::i18n::t("Выход (закрыть ChatOverlay)", "Exit ChatOverlay"));

    let _ = AppendMenuW(menu, MF_STRING, CMD_TOGGLE_CHAT, PCWSTR(t_toggle.as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, CMD_SETTINGS, PCWSTR(t_settings.as_ptr()));
    let allow_manual_sleep = ACTIVE_TRAY_ONLY_WHEN_ACTIVE.load(Ordering::Relaxed) && {
        let exe = ACTIVE_TRAY_TARGET_EXE
            .get()
            .and_then(|m| m.lock().ok().map(|g| g.clone()))
            .unwrap_or_default();
        !exe.trim().is_empty() && !is_game_process_running_standalone(&exe)
    };
    if allow_manual_sleep {
        let _ = AppendMenuW(menu, MF_STRING, CMD_ENTER_IDLE, PCWSTR(t_sleep.as_ptr()));
    }
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_LOG, PCWSTR(t_log.as_ptr()));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, PCWSTR(t_quit.as_ptr()));

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
        pt.x,
        pt.y,
        Some(0),
        hwnd,
        None,
    );
    let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(menu);

    tracing::info!(cmd = cmd.0, "Tray menu command selected");
    match cmd.0 as usize {
        CMD_TOGGLE_CHAT => emit_action(TrayAction::ToggleChat),
        CMD_SETTINGS => emit_action(TrayAction::OpenSettings),
        CMD_ENTER_IDLE => emit_action(TrayAction::EnterIdle),
        CMD_OPEN_LOG => {
            let path = export_log_for_viewing();
            tracing::info!(path = %path.display(), "Opening exported log from tray");
            let _ = std::process::Command::new("notepad.exe").arg(path).spawn();
        }
        CMD_QUIT => {
            tracing::info!("Quit requested from tray");
            remove_tray_icon(hwnd);
            let _ = DestroyWindow(hwnd);
            std::process::exit(0);
        }
        _ => {}
    }
}

unsafe fn remove_tray_icon(hwnd: HWND) {
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    };
    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
}

unsafe fn build_tray_nid(hwnd: HWND, hicon: Option<HICON>) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: if hicon.is_some() {
            NIF_MESSAGE | NIF_ICON | NIF_TIP
        } else {
            NIF_MESSAGE | NIF_TIP
        },
        uCallbackMessage: WM_TRAY_ICON,
        hIcon: hicon.unwrap_or_default(),
        ..Default::default()
    };
    let tip_text = format!(
        "ChatOverlay v{} ({})",
        env!("CARGO_PKG_VERSION"),
        crate::i18n::t("ПКМ — меню / выход", "Right-click — menu / exit")
    );
    let tip: Vec<u16> = tip_text.encode_utf16().collect();
    let copy_len = tip.len().min(nid.szTip.len() - 1);
    nid.szTip[..copy_len].copy_from_slice(&tip[..copy_len]);
    nid
}

unsafe fn refresh_tray_icon(hwnd: HWND, re_add: bool) {
    let new_hicon = create_tray_icon().or_else(|| LoadIconW(None, IDI_APPLICATION).ok());
    let nid = build_tray_nid(hwnd, new_hicon);
    let ok = if re_add {
        Shell_NotifyIconW(NIM_ADD, &nid).as_bool()
    } else {
        Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool()
    };
    if ok {
        let prev = CURRENT_TRAY_HICON;
        CURRENT_TRAY_HICON = new_hicon.map(|h| h.0 as isize).unwrap_or(0);
        if prev != 0 {
            let _ = DestroyIcon(HICON(prev as *mut _));
        }
    } else if let Some(ic) = new_hicon {
        let _ = DestroyIcon(ic);
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let taskbar_msg = WM_TASKBAR_CREATED;
    if taskbar_msg != 0 && msg == taskbar_msg {
        refresh_tray_icon(hwnd, true);
        return LRESULT(0);
    }
    if msg == WM_EXTERNAL_WAKE {
        if wparam.0 == 1 {
            emit_action(TrayAction::OpenSettings);
        } else {
            emit_action(TrayAction::ShowOverlay);
        }
        return LRESULT(0);
    }
    if msg == WM_TRAY_ICON {
        let ev = (lparam.0 as u32) & 0xFFFF;
        if ev == WM_RBUTTONUP || ev == WM_LBUTTONUP || ev == WM_CONTEXTMENU {
            show_tray_menu(hwnd);
            return LRESULT(0);
        } else if ev == WM_LBUTTONDBLCLK {
            emit_action(TrayAction::ToggleChat);
            return LRESULT(0);
        }
    } else if msg == WM_DPICHANGED || msg == WM_DISPLAYCHANGE {
        refresh_tray_icon(hwnd, false);
        return LRESULT(0);
    } else if msg == WM_CLOSE {
        remove_tray_icon(hwnd);
        let _ = DestroyWindow(hwnd);
        return LRESULT(0);
    } else if msg == WM_DESTROY {
        PostQuitMessage(0);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe fn run_tray_loop(hwnd_slot: Arc<AtomicIsize>) {
    let taskbar_created = to_wide_null("TaskbarCreated");
    WM_TASKBAR_CREATED = RegisterWindowMessageW(PCWSTR(taskbar_created.as_ptr()));

    let hinst = GetModuleHandleW(None).unwrap_or_default();
    let class_name = to_wide_null("ChatOverlayTrayClass");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(tray_wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    RegisterClassW(&wc);

    let title = to_wide_null("ChatOverlayTray");
    let Ok(hwnd) = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        PCWSTR(class_name.as_ptr()),
        PCWSTR(title.as_ptr()),
        WINDOW_STYLE(0),
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        0,
        0,
        None,
        None,
        Some(hinst.into()),
        None,
    ) else {
        tracing::error!("Failed to create tray helper window");
        return;
    };
    hwnd_slot.store(hwnd.0 as isize, Ordering::SeqCst);

    let hicon = create_tray_icon().or_else(|| LoadIconW(None, IDI_APPLICATION).ok());
    CURRENT_TRAY_HICON = hicon.map(|h| h.0 as isize).unwrap_or(0);
    let nid = build_tray_nid(hwnd, hicon);

    let mut added = false;
    for attempt in 0..5 {
        if Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
            added = true;
            break;
        }
        let err = std::io::Error::last_os_error();
        tracing::warn!(attempt, error = %err, "Shell_NotifyIconW(NIM_ADD) failed, retrying");
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    if added {
        tracing::info!("System tray icon initialized");
    } else {
        tracing::error!("Failed to register system tray icon after retries");
    }

    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }

    remove_tray_icon(hwnd);
    hwnd_slot.store(0, Ordering::SeqCst);
    let prev = CURRENT_TRAY_HICON;
    CURRENT_TRAY_HICON = 0;
    if prev != 0 {
        let _ = DestroyIcon(HICON(prev as *mut _));
    }
}

unsafe fn taskbar_small_icon_size() -> (i32, i32) {
    let tray_class = to_wide_null("Shell_TrayWnd");
    let tray_hwnd = FindWindowW(PCWSTR(tray_class.as_ptr()), PCWSTR::null()).ok();
    let dpi = tray_hwnd
        .map(|h| GetDpiForWindow(h))
        .filter(|&d| d >= 96)
        .unwrap_or_else(|| {
            let sys = GetDpiForSystem();
            if sys >= 96 {
                sys
            } else {
                96
            }
        });
    let cx = GetSystemMetricsForDpi(SM_CXSMICON, dpi);
    let cy = GetSystemMetricsForDpi(SM_CYSMICON, dpi);
    let fallback_cx = GetSystemMetrics(SM_CXSMICON);
    let fallback_cy = GetSystemMetrics(SM_CYSMICON);
    (
        if cx > 0 { cx } else { fallback_cx.max(16) },
        if cy > 0 { cy } else { fallback_cy.max(16) },
    )
}

/// Converts RGBA bytes into a dimmed monochrome grayscale icon for sleep/idle tray state.
pub fn desaturate_rgba_for_idle(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    for px in rgba.chunks_exact(4) {
        let r = px[0] as f32;
        let g = px[1] as f32;
        let b = px[2] as f32;
        let a = px[3] as f32;
        let luma = 0.299 * r + 0.587 * g + 0.114 * b;
        let gray = (luma * 0.72).clamp(0.0, 255.0).round() as u8;
        let alpha = (a * 0.88).clamp(0.0, 255.0).round() as u8;
        out.push(gray);
        out.push(gray);
        out.push(gray);
        out.push(alpha);
    }
    out
}

unsafe fn create_tray_icon_variant(idle_muted: bool) -> Option<HICON> {
    let (cx, cy) = taskbar_small_icon_size();
    let target = cx.max(cy);

    if !idle_muted {
        if let Ok(hinst) = GetModuleHandleW(None) {
            if let Ok(handle) = LoadImageW(
                Some(hinst.into()),
                PCWSTR(1usize as *const u16),
                IMAGE_ICON,
                cx,
                cy,
                LR_DEFAULTCOLOR,
            ) {
                if !handle.0.is_null() {
                    return Some(HICON(handle.0));
                }
            }
        }
    }

    let png_bytes: &[u8] = if target <= 16 {
        include_bytes!("../../../assets/logo/app-icon-16.png")
    } else if target <= 20 {
        include_bytes!("../../../assets/logo/app-icon-20.png")
    } else if target <= 24 {
        include_bytes!("../../../assets/logo/app-icon-24.png")
    } else if target <= 32 {
        include_bytes!("../../../assets/logo/app-icon-32.png")
    } else if target <= 48 {
        include_bytes!("../../../assets/logo/app-icon-48.png")
    } else {
        include_bytes!("../../../assets/logo/app-icon-64.png")
    };

    let icon_data = eframe::icon_data::from_png_bytes(png_bytes).ok()?;
    let w = icon_data.width as i32;
    let h = icon_data.height as i32;
    if w <= 0 || h <= 0 || icon_data.rgba.len() != (w * h * 4) as usize {
        return None;
    }

    let rgba_buf = if idle_muted {
        desaturate_rgba_for_idle(&icon_data.rgba)
    } else {
        icon_data.rgba
    };

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bits_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
    let Ok(hbm_color) = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) else {
        return None;
    };
    if hbm_color.is_invalid() || bits_ptr.is_null() {
        return None;
    }

    let px_count = (w * h) as usize;
    let dst = std::slice::from_raw_parts_mut(bits_ptr as *mut u8, px_count * 4);
    for i in 0..px_count {
        let s = i * 4;
        dst[s] = rgba_buf[s + 2];
        dst[s + 1] = rgba_buf[s + 1];
        dst[s + 2] = rgba_buf[s];
        dst[s + 3] = rgba_buf[s + 3];
    }

    let hbm_mask: HBITMAP = CreateBitmap(w, h, 1, 1, None);
    if hbm_mask.is_invalid() {
        let _ = DeleteObject(hbm_color.into());
        return None;
    }

    let icon_info = ICONINFO {
        fIcon: TRUE,
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: hbm_mask,
        hbmColor: hbm_color,
    };
    let created = CreateIconIndirect(&icon_info).ok();
    let _ = DeleteObject(hbm_color.into());
    let _ = DeleteObject(hbm_mask.into());
    created
}

unsafe fn create_tray_icon() -> Option<HICON> {
    create_tray_icon_variant(false)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IdleExitReason {
    WakeOverlay,
    OpenSettings,
    Quit,
}

static mut IDLE_TARGET_EXE: String = String::new();
static mut IDLE_EXIT_REASON: IdleExitReason = IdleExitReason::Quit;
static mut IDLE_TRAY_HICON: isize = 0;

unsafe fn build_idle_tray_nid(hwnd: HWND, hicon: Option<HICON>) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: if hicon.is_some() {
            NIF_MESSAGE | NIF_ICON | NIF_TIP
        } else {
            NIF_MESSAGE | NIF_TIP
        },
        uCallbackMessage: WM_TRAY_ICON,
        hIcon: hicon.unwrap_or_default(),
        ..Default::default()
    };
    let tip_text = format!(
        "ChatOverlay v{} — {}",
        env!("CARGO_PKG_VERSION"),
        crate::i18n::t(
            "спящий режим (ожидание игры)",
            "sleep mode (waiting for game)"
        )
    );
    let tip: Vec<u16> = tip_text.encode_utf16().collect();
    let copy_len = tip.len().min(nid.szTip.len() - 1);
    nid.szTip[..copy_len].copy_from_slice(&tip[..copy_len]);
    nid
}

unsafe fn refresh_idle_tray_icon(hwnd: HWND, re_add: bool) {
    let new_hicon = create_tray_icon_variant(true).or_else(|| LoadIconW(None, IDI_APPLICATION).ok());
    let nid = build_idle_tray_nid(hwnd, new_hicon);
    let ok = if re_add {
        Shell_NotifyIconW(NIM_ADD, &nid).as_bool()
    } else {
        Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool()
    };
    if ok {
        let prev = IDLE_TRAY_HICON;
        IDLE_TRAY_HICON = new_hicon.map(|h| h.0 as isize).unwrap_or(0);
        if prev != 0 {
            let _ = DestroyIcon(HICON(prev as *mut _));
        }
    } else if let Some(ic) = new_hicon {
        let _ = DestroyIcon(ic);
    }
}

unsafe fn show_idle_tray_menu(hwnd: HWND) {
    let Ok(menu) = CreatePopupMenu() else {
        return;
    };
    let t_wake = to_wide_null(crate::i18n::t(
        "Вывести из спящего режима",
        "Wake from sleep",
    ));
    let t_settings = to_wide_null(crate::i18n::t("Настройки", "Settings"));
    let t_log = to_wide_null(crate::i18n::t("Открыть ChatOverlay.log", "Open ChatOverlay.log"));
    let t_quit = to_wide_null(crate::i18n::t("Выход (закрыть ChatOverlay)", "Exit ChatOverlay"));

    let _ = AppendMenuW(menu, MF_STRING, CMD_IDLE_WAKE, PCWSTR(t_wake.as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, CMD_IDLE_SETTINGS, PCWSTR(t_settings.as_ptr()));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, CMD_IDLE_LOG, PCWSTR(t_log.as_ptr()));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, CMD_IDLE_QUIT, PCWSTR(t_quit.as_ptr()));

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
        pt.x,
        pt.y,
        Some(0),
        hwnd,
        None,
    );
    let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(menu);

    match cmd.0 as usize {
        CMD_IDLE_WAKE => {
            IDLE_EXIT_REASON = IdleExitReason::WakeOverlay;
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        CMD_IDLE_SETTINGS => {
            IDLE_EXIT_REASON = IdleExitReason::OpenSettings;
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        CMD_IDLE_LOG => {
            let path = export_log_for_viewing();
            let _ = std::process::Command::new("notepad.exe").arg(path).spawn();
        }
        CMD_IDLE_QUIT => {
            IDLE_EXIT_REASON = IdleExitReason::Quit;
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        _ => {}
    }
}

unsafe extern "system" fn idle_tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let taskbar_msg = WM_TASKBAR_CREATED;
    if taskbar_msg != 0 && msg == taskbar_msg {
        refresh_idle_tray_icon(hwnd, true);
        return LRESULT(0);
    }
    if msg == WM_EXTERNAL_WAKE {
        IDLE_EXIT_REASON = if wparam.0 == 1 {
            IdleExitReason::OpenSettings
        } else {
            IdleExitReason::WakeOverlay
        };
        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        return LRESULT(0);
    }
    if msg == WM_TIMER && wparam.0 == IDLE_POLL_TIMER_ID {
        let exe = (&raw const IDLE_TARGET_EXE).as_ref().map(|s| s.as_str()).unwrap_or("");
        if !exe.trim().is_empty() && is_game_process_running_standalone(exe) {
            tracing::info!(target = %exe, "Target game detected in idle mode; waking overlay");
            IDLE_EXIT_REASON = IdleExitReason::WakeOverlay;
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        return LRESULT(0);
    }
    if msg == WM_TRAY_ICON {
        let ev = (lparam.0 as u32) & 0xFFFF;
        if ev == WM_RBUTTONUP || ev == WM_LBUTTONUP || ev == WM_CONTEXTMENU {
            show_idle_tray_menu(hwnd);
            return LRESULT(0);
        } else if ev == WM_LBUTTONDBLCLK {
            IDLE_EXIT_REASON = IdleExitReason::WakeOverlay;
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            return LRESULT(0);
        }
    } else if msg == WM_DPICHANGED || msg == WM_DISPLAYCHANGE {
        refresh_idle_tray_icon(hwnd, false);
        return LRESULT(0);
    } else if msg == WM_CLOSE {
        let _ = KillTimer(Some(hwnd), IDLE_POLL_TIMER_ID);
        remove_tray_icon(hwnd);
        let _ = DestroyWindow(hwnd);
        return LRESULT(0);
    } else if msg == WM_DESTROY {
        PostQuitMessage(0);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn is_game_process_running_standalone(target_exe: &str) -> bool {
    let exe = target_exe.trim();
    if exe.is_empty() {
        return false;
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

pub fn notify_existing_instance_if_running(open_settings: bool, wake_idle: bool) -> bool {
    let wp = WPARAM(usize::from(open_settings));
    unsafe {
        let active_cls = to_wide_null("ChatOverlayTrayClass");
        let active_title = to_wide_null("ChatOverlayTray");
        if let Ok(hwnd) = FindWindowW(PCWSTR(active_cls.as_ptr()), PCWSTR(active_title.as_ptr())) {
            if !hwnd.0.is_null() {
                if wake_idle {
                    let _ = PostMessageW(Some(hwnd), WM_EXTERNAL_WAKE, wp, LPARAM(0));
                }
                return true;
            }
        }
        let idle_cls = to_wide_null("ChatOverlayIdleTrayClass");
        let idle_title = to_wide_null("ChatOverlayIdleTray");
        if let Ok(hwnd) = FindWindowW(PCWSTR(idle_cls.as_ptr()), PCWSTR(idle_title.as_ptr())) {
            if !hwnd.0.is_null() {
                if wake_idle {
                    let _ = PostMessageW(Some(hwnd), WM_EXTERNAL_WAKE, wp, LPARAM(0));
                }
                return true;
            }
        }
    }
    false
}

pub fn spawn_idle_handoff() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe)
            .args(["--idle", "--handoff"])
            .spawn();
    }
}

pub fn run_idle_tray_until_wake(target_exe: &str) {
    unsafe {
        IDLE_TARGET_EXE = target_exe.to_string();
        IDLE_EXIT_REASON = IdleExitReason::Quit;

        let taskbar_created = to_wide_null("TaskbarCreated");
        WM_TASKBAR_CREATED = RegisterWindowMessageW(PCWSTR(taskbar_created.as_ptr()));

        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let class_name = to_wide_null("ChatOverlayIdleTrayClass");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(idle_tray_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let title = to_wide_null("ChatOverlayIdleTray");
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WINDOW_STYLE(0),
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        ) else {
            tracing::error!("Failed to create idle tray helper window");
            return;
        };

        let hicon =
            create_tray_icon_variant(true).or_else(|| LoadIconW(None, IDI_APPLICATION).ok());
        IDLE_TRAY_HICON = hicon.map(|h| h.0 as isize).unwrap_or(0);
        let nid = build_idle_tray_nid(hwnd, hicon);
        for _ in 0..5 {
            if Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }

        SetTimer(Some(hwnd), IDLE_POLL_TIMER_ID, 1500, None);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        remove_tray_icon(hwnd);
        let prev = IDLE_TRAY_HICON;
        IDLE_TRAY_HICON = 0;
        if prev != 0 {
            let _ = DestroyIcon(HICON(prev as *mut _));
        }

        let exit_reason = IDLE_EXIT_REASON;
        match exit_reason {
            IdleExitReason::WakeOverlay => {
                if let Ok(exe) = std::env::current_exe() {
                    let _ = std::process::Command::new(exe)
                        .args(["--overlay", "--handoff"])
                        .spawn();
                }
            }
            IdleExitReason::OpenSettings => {
                if let Ok(exe) = std::env::current_exe() {
                    let _ = std::process::Command::new(exe)
                        .args(["--overlay", "--open-settings", "--handoff"])
                        .spawn();
                }
            }
            IdleExitReason::Quit => {}
        }
    }
}

pub fn read_machine_identifiers() -> (Option<String>, Option<String>) {
    let guid = read_machine_guid();
    let vol = read_system_volume_serial().map(|s| format!("{s:08x}"));
    (guid, vol)
}

fn read_machine_guid() -> Option<String> {
    use windows::core::w;

    let mut buf = [0u16; 128];
    let mut size_bytes = (buf.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Cryptography"),
            w!("MachineGuid"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size_bytes),
        )
    };
    if status.is_ok() && size_bytes >= 2 {
        let len = (size_bytes as usize / 2).saturating_sub(1);
        let s = String::from_utf16_lossy(&buf[..len]);
        if !s.trim().is_empty() {
            return Some(s);
        }
    }
    None
}

fn read_system_volume_serial() -> Option<u32> {
    use windows::core::w;

    let mut serial = 0u32;
    let ok = unsafe {
        GetVolumeInformationW(w!("C:\\"), None, Some(&mut serial), None, None, None).is_ok()
    };
    if ok {
        Some(serial)
    } else {
        None
    }
}

pub fn detect_system_lang() -> Lang {
    let lang_id = unsafe { GetUserDefaultUILanguage() };
    let primary = lang_id & 0x03FF;
    match primary {
        0x19 | 0x22 | 0x23 | 0x3F => Lang::Ru,
        _ => Lang::En,
    }
}

pub fn ensure_autostart_cmd_up_to_date() {
    use windows::core::w;

    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let expected = format!("\"{}\" --autostart", exe.display());
    let mut buf = [0u16; 1024];
    let mut size_bytes = (buf.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            w!("ChatOverlay"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size_bytes),
        )
    };
    let current = if status.is_ok() && size_bytes >= 2 {
        let len = (size_bytes as usize / 2).saturating_sub(1);
        Some(String::from_utf16_lossy(&buf[..len]))
    } else {
        None
    };
    if current.as_deref() != Some(expected.as_str()) {
        tracing::info!(prev = ?current, "Migrating Windows autostart command to --autostart");
        let _ = set_autostart(true);
    }
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Run\0"
        .encode_utf16()
        .collect();
    let val_name: Vec<u16> = "ChatOverlay\0".encode_utf16().collect();

    unsafe {
        let mut hkey = HKEY::default();
        let status = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            KEY_SET_VALUE,
            &mut hkey,
        );
        if status.is_err() {
            return Err(format!("RegOpenKeyExW failed: {:?}", status));
        }

        let res = if enabled {
            let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
            let cmd = format!("\"{}\" --autostart", exe.display());
            let wide: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
            let byte_slice = std::slice::from_raw_parts(
                wide.as_ptr() as *const u8,
                wide.len() * std::mem::size_of::<u16>(),
            );
            let st = RegSetValueExW(
                hkey,
                PCWSTR(val_name.as_ptr()),
                Some(0),
                REG_SZ,
                Some(byte_slice),
            );
            if st.is_err() {
                Err(format!("RegSetValueExW failed: {:?}", st))
            } else {
                Ok(())
            }
        } else {
            let st = RegDeleteValueW(hkey, PCWSTR(val_name.as_ptr()));
            if st.is_err() && st != ERROR_FILE_NOT_FOUND {
                Err(format!("RegDeleteValueW failed: {:?}", st))
            } else {
                Ok(())
            }
        };

        let _ = RegCloseKey(hkey);
        res
    }
}

pub fn open_external_url_native(url: &str) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    let wide_url: Vec<u16> = OsStr::new(url)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        ShellExecuteW(
            None,
            windows::core::w!("open"),
            PCWSTR(wide_url.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn open_log_file_with_system_viewer(path: &Path) {
    let _ = std::process::Command::new("notepad.exe").arg(path).spawn();
}

pub fn show_fatal_startup_dialog(message: &str) {
    let title: Vec<u16> = crate::i18n::t("ChatOverlay — ошибка запуска", "ChatOverlay — Startup Error")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let body: Vec<u16> = message
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(body.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

pub fn default_target_process_name() -> &'static str {
    "RobloxPlayerBeta.exe,Roblox.exe,Windows10Universal.exe"
}

pub fn discover_roblox_paths() -> RobloxPaths {
    let mut log_dirs: Vec<PathBuf> = Vec::new();
    let mut storage_paths: Vec<PathBuf> = Vec::new();

    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        let std_roblox = local.join("Roblox");
        log_dirs.push(std_roblox.join("logs"));
        storage_paths.push(std_roblox.join("LocalStorage").join("appStorage.json"));

        // Microsoft Store (UWP & Xbox App GDK) Roblox package containers
        let packages_dir = local.join("Packages");
        if let Ok(entries) = std::fs::read_dir(&packages_dir) {
            let mut pkg_dirs: Vec<PathBuf> = entries
                .flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                    if name.starts_with("robloxcorporation.") && e.path().is_dir() {
                        Some(e.path())
                    } else {
                        None
                    }
                })
                .collect();
            pkg_dirs.sort();
            for pkg in pkg_dirs {
                let candidates_logs = [
                    pkg.join("LocalCache").join("Local").join("Roblox").join("logs"),
                    pkg.join("LocalState").join("logs"),
                    pkg.join("LocalState").join("Roblox").join("logs"),
                    pkg.join("LocalCache").join("Roblox").join("logs"),
                ];
                for dir in candidates_logs {
                    if !log_dirs.contains(&dir) {
                        log_dirs.push(dir);
                    }
                }
                let candidates_storage = [
                    pkg.join("LocalCache")
                        .join("Local")
                        .join("Roblox")
                        .join("LocalStorage")
                        .join("appStorage.json"),
                    pkg.join("LocalState")
                        .join("LocalStorage")
                        .join("appStorage.json"),
                    pkg.join("LocalState")
                        .join("Roblox")
                        .join("LocalStorage")
                        .join("appStorage.json"),
                    pkg.join("LocalCache")
                        .join("Roblox")
                        .join("LocalStorage")
                        .join("appStorage.json"),
                ];
                for sp in candidates_storage {
                    if !storage_paths.contains(&sp) {
                        storage_paths.push(sp);
                    }
                }
            }
        }
    }

    let primary_logs = log_dirs
        .iter()
        .find(|d| d.is_dir())
        .cloned()
        .or_else(|| log_dirs.first().cloned());
    let primary_storage = storage_paths
        .iter()
        .find(|p| p.is_file())
        .cloned()
        .or_else(|| storage_paths.first().cloned());

    RobloxPaths {
        logs_dir: primary_logs,
        app_storage_path: primary_storage,
        extra_log_dirs: log_dirs,
        extra_app_storage_paths: storage_paths,
    }
}

fn strip_windows_prefix_ci(raw: &str, prefix: &str, replacement: &str) -> Option<String> {
    let pref = prefix.trim_end_matches(['\\', '/']);
    if pref.is_empty() || raw.len() < pref.len() {
        return None;
    }
    let head = raw.get(..pref.len())?;
    if !head.eq_ignore_ascii_case(pref) {
        return None;
    }
    let rest = &raw[pref.len()..];
    if rest.is_empty() {
        Some(replacement.to_string())
    } else if rest.starts_with('\\') || rest.starts_with('/') {
        Some(format!("{replacement}{rest}"))
    } else {
        None
    }
}

pub fn redact_user_path(path: &Path) -> String {
    let raw = path.display().to_string();
    if let Some(local) = std::env::var_os("LOCALAPPDATA").and_then(|v| v.into_string().ok()) {
        if let Some(redacted) = strip_windows_prefix_ci(&raw, &local, "%LOCALAPPDATA%") {
            return redacted;
        }
    }
    if let Some(profile) = std::env::var_os("USERPROFILE").and_then(|v| v.into_string().ok()) {
        if let Some(redacted) = strip_windows_prefix_ci(&raw, &profile, "%USERPROFILE%") {
            return redacted;
        }
    }
    raw
}

pub fn discord_ipc_socket_paths() -> Vec<PathBuf> {
    (0..=9)
        .map(|slot| PathBuf::from(format!(r"\\.\pipe\discord-ipc-{slot}")))
        .collect()
}

pub fn cleanup_old_update_artifacts() {
    crate::updater::cleanup_windows_update_artifacts();
}

pub fn apply_self_update_and_relaunch(new_bytes: &[u8]) -> Result<(), String> {
    crate::updater::apply_windows_self_update_and_relaunch(new_bytes)
}

pub fn uses_manual_browser_update() -> bool {
    false
}

pub fn platform_notice() -> Option<&'static str> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desaturate_rgba_for_idle_produces_dimmed_monochrome_pixels() {
        let src = [
            255, 40, 80, 255, // vibrant red-pink
            0, 180, 255, 128, // semi-transparent cyan
            0, 0, 0, 0,       // fully transparent
        ];
        let dst = desaturate_rgba_for_idle(&src);
        assert_eq!(dst.len(), src.len());
        // RGB channels become monochrome (R == G == B) and dimmed
        assert_eq!(dst[0], dst[1]);
        assert_eq!(dst[1], dst[2]);
        assert!(dst[0] > 0 && dst[0] < 200);
        assert!(dst[3] < 255 && dst[3] > 200);

        assert_eq!(dst[4], dst[5]);
        assert_eq!(dst[5], dst[6]);
        assert!(dst[7] < 128 && dst[7] > 100);

        assert_eq!(&dst[8..12], &[0, 0, 0, 0]);
    }
}
