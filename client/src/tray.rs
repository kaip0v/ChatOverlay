#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ToggleChat,
    OpenSettings,
}

#[cfg(windows)]
mod platform {
    use super::TrayAction;
    use crate::logger::export_log_for_viewing;
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::sync::mpsc;
    use std::sync::Arc;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreateIcon, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
        DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, LoadIconW,
        PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow, ShowWindow,
        TrackPopupMenu, TranslateMessage, CW_USEDEFAULT, IDI_APPLICATION, MF_SEPARATOR, MF_STRING,
        MSG, SW_SHOWNOACTIVATE, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON,
        WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY,
        WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSW,
    };

    const WM_TRAY_ICON: u32 = WM_APP + 1;
    const CMD_TOGGLE_CHAT: usize = 1001;
    const CMD_SETTINGS: usize = 1002;
    const CMD_OPEN_LOG: usize = 1003;
    const CMD_QUIT: usize = 1004;

    static mut TRAY_TX: Option<mpsc::Sender<TrayAction>> = None;
    static mut TRAY_CTX: Option<egui::Context> = None;
    static mut OWN_OVERLAY_HWND: Option<Arc<AtomicIsize>> = None;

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
        let t_log = to_wide_null("Открыть ChatOverlay.log");
        let t_quit = to_wide_null("Выход (закрыть ChatOverlay)");

        let _ = AppendMenuW(menu, MF_STRING, CMD_TOGGLE_CHAT, PCWSTR(t_toggle.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, CMD_SETTINGS, PCWSTR(t_settings.as_ptr()));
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

    unsafe extern "system" fn tray_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_TRAY_ICON {
            let ev = (lparam.0 as u32) & 0xFFFF;
            if ev == WM_RBUTTONUP || ev == WM_LBUTTONUP || ev == WM_CONTEXTMENU {
                show_tray_menu(hwnd);
                return LRESULT(0);
            } else if ev == WM_LBUTTONDBLCLK {
                emit_action(TrayAction::ToggleChat);
                return LRESULT(0);
            }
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
        if let Some(ic) = hicon {
            let _ = DestroyIcon(ic);
        }
    }

    /// Creates a crisp high-DPI 64x64 RGBA tray icon from the embedded `chatoverlay-favicon-64.png`
    /// so Windows 10/11 scales it cleanly at 100%/125%/150%/200% DPI without jagged edges.
    unsafe fn create_tray_icon() -> Option<windows::Win32::UI::WindowsAndMessaging::HICON> {
        let icon_data =
            eframe::icon_data::from_png_bytes(include_bytes!("../../assets/logo/chatoverlay-favicon-64.png"))
                .ok()?;
        let w = icon_data.width as usize;
        let h = icon_data.height as usize;
        if w == 0 || h == 0 || icon_data.rgba.len() != w * h * 4 {
            return None;
        }

        let mut xor_bits = vec![0u8; w * h * 4]; // BGRA
        let row_bytes = ((w + 15) / 16) * 2; // 1bpp row padded to WORD
        let mut and_bits = vec![0u8; h * row_bytes];

        for y in 0..h {
            for x in 0..w {
                let src = (y * w + x) * 4;
                let r = icon_data.rgba[src];
                let g = icon_data.rgba[src + 1];
                let b = icon_data.rgba[src + 2];
                let a = icon_data.rgba[src + 3];

                xor_bits[src] = b;
                xor_bits[src + 1] = g;
                xor_bits[src + 2] = r;
                xor_bits[src + 3] = a;

                if a == 0 {
                    and_bits[y * row_bytes + (x / 8)] |= 1 << (7 - (x % 8));
                }
            }
        }

        CreateIcon(
            None,
            w as i32,
            h as i32,
            1,
            32,
            and_bits.as_ptr(),
            xor_bits.as_ptr(),
        )
        .ok()
    }
}

#[cfg(not(windows))]
mod platform {
    use super::TrayAction;
    use std::sync::atomic::AtomicIsize;
    use std::sync::Arc;

    pub struct TrayHandle;
    impl TrayHandle {
        pub fn spawn(_: egui::Context, _: Arc<AtomicIsize>) -> Self {
            Self
        }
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
