#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ToggleChat,
    OpenSettings,
    ToggleDiscordRpc(bool),
}

#[cfg(windows)]
mod platform {
    use super::TrayAction;
    use crate::logger::export_log_for_viewing;
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::mpsc;
    use std::sync::Arc;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, TRUE, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        DIB_RGB_COLORS, HBITMAP,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi};
    use windows::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
        NOTIFYICONDATAW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
        DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, FindWindowW, GetCursorPos,
        GetMessageW, GetSystemMetrics, LoadIconW, LoadImageW, PostMessageW, PostQuitMessage,
        RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, ShowWindow, TrackPopupMenu,
        TranslateMessage, CW_USEDEFAULT, HICON, ICONINFO, IDI_APPLICATION, IMAGE_ICON,
        LR_DEFAULTCOLOR, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, SM_CXSMICON,
        SM_CYSMICON, SW_SHOWNOACTIVATE, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD,
        TPM_RIGHTBUTTON, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_CONTEXTMENU,
        WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL,
        WM_RBUTTONUP, WNDCLASSW,
    };

    const WM_TRAY_ICON: u32 = WM_APP + 1;
    const CMD_TOGGLE_CHAT: usize = 1001;
    const CMD_SETTINGS: usize = 1002;
    const CMD_OPEN_LOG: usize = 1003;
    const CMD_QUIT: usize = 1004;
    const CMD_TOGGLE_RPC: usize = 1005;

    static mut TRAY_TX: Option<mpsc::Sender<TrayAction>> = None;
    static mut TRAY_CTX: Option<egui::Context> = None;
    static mut OWN_OVERLAY_HWND: Option<Arc<AtomicIsize>> = None;
    static DISCORD_RPC_ENABLED: AtomicBool = AtomicBool::new(false);
    static mut CURRENT_TRAY_HICON: isize = 0;
    static mut WM_TASKBAR_CREATED: u32 = 0;

    pub struct TrayHandle {
        rx: mpsc::Receiver<TrayAction>,
        tray_hwnd_raw: Arc<AtomicIsize>,
    }

    impl TrayHandle {
        pub fn spawn(
            ctx: egui::Context,
            own_overlay_hwnd: Arc<AtomicIsize>,
            discord_rpc_enabled: bool,
        ) -> Self {
            DISCORD_RPC_ENABLED.store(discord_rpc_enabled, Ordering::SeqCst);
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

        pub fn set_discord_rpc_enabled(&self, enabled: bool) {
            DISCORD_RPC_ENABLED.store(enabled, Ordering::SeqCst);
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
        let t_toggle = to_wide_null("Открыть / скрыть чат");
        let t_settings = to_wide_null("Настройки");
        let t_rpc = to_wide_null("Discord Rich Presence");
        let t_log = to_wide_null("Открыть ChatOverlay.log");
        let t_quit = to_wide_null("Выход (закрыть ChatOverlay)");

        let rpc_flags = if DISCORD_RPC_ENABLED.load(Ordering::Relaxed) {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING | MF_UNCHECKED
        };

        let _ = AppendMenuW(menu, MF_STRING, CMD_TOGGLE_CHAT, PCWSTR(t_toggle.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, CMD_SETTINGS, PCWSTR(t_settings.as_ptr()));
        let _ = AppendMenuW(menu, rpc_flags, CMD_TOGGLE_RPC, PCWSTR(t_rpc.as_ptr()));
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
            CMD_TOGGLE_RPC => {
                let next = !DISCORD_RPC_ENABLED.load(Ordering::SeqCst);
                DISCORD_RPC_ENABLED.store(next, Ordering::SeqCst);
                emit_action(TrayAction::ToggleDiscordRpc(next));
            }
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
            "ChatOverlay v{} (ПКМ — меню / выход)",
            env!("CARGO_PKG_VERSION")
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

    /// Loads or constructs an exact 1:1 DPI-matched tray icon so Explorer never
    /// downscales a 64x64 bitmap into 16/20/24px with jagged edges.
    unsafe fn create_tray_icon() -> Option<HICON> {
        let (cx, cy) = taskbar_small_icon_size();
        let target = cx.max(cy);

        // 1) Try native multi-resolution .ico resource embedded via app.rc (ID 1).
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

        // 2) Fallback: pick the exact pixel-hinted PNG asset for the current tray DPI
        //    and construct a 32-bpp ARGB HICON via CreateIconIndirect + CreateDIBSection.
        let png_bytes: &[u8] = if target <= 16 {
            include_bytes!("../../assets/logo/app-icon-16.png")
        } else if target <= 20 {
            include_bytes!("../../assets/logo/app-icon-20.png")
        } else if target <= 24 {
            include_bytes!("../../assets/logo/app-icon-24.png")
        } else if target <= 32 {
            include_bytes!("../../assets/logo/app-icon-32.png")
        } else if target <= 48 {
            include_bytes!("../../assets/logo/app-icon-48.png")
        } else {
            include_bytes!("../../assets/logo/app-icon-64.png")
        };

        let icon_data = eframe::icon_data::from_png_bytes(png_bytes).ok()?;
        let w = icon_data.width as i32;
        let h = icon_data.height as i32;
        if w <= 0 || h <= 0 || icon_data.rgba.len() != (w * h * 4) as usize {
            return None;
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
        let Ok(hbm_color) = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0)
        else {
            return None;
        };
        if hbm_color.is_invalid() || bits_ptr.is_null() {
            return None;
        }

        let px_count = (w * h) as usize;
        let dst = std::slice::from_raw_parts_mut(bits_ptr as *mut u8, px_count * 4);
        for i in 0..px_count {
            let s = i * 4;
            dst[s] = icon_data.rgba[s + 2];     // B
            dst[s + 1] = icon_data.rgba[s + 1]; // G
            dst[s + 2] = icon_data.rgba[s];     // R
            dst[s + 3] = icon_data.rgba[s + 3]; // A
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
}

#[cfg(not(windows))]
mod platform {
    use super::TrayAction;
    use std::sync::atomic::AtomicIsize;
    use std::sync::Arc;

    pub struct TrayHandle;
    impl TrayHandle {
        pub fn spawn(_: egui::Context, _: Arc<AtomicIsize>, _: bool) -> Self {
            Self
        }
        pub fn set_discord_rpc_enabled(&self, _: bool) {}
        pub fn try_recv(&self) -> Option<TrayAction> {
            None
        }
        #[cfg(test)]
        pub fn mock() -> Self {
            Self
        }
    }
}

pub use platform::TrayHandle;
