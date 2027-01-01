use super::{RobloxPaths, TargetWindowState, TrayAction};
use crate::i18n::Lang;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::collections::HashSet;
use std::ffi::CString;
use std::os::raw::{c_char, c_int, c_long, c_uchar, c_uint, c_ulong, c_void};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use x11_dl::xfixes::{Xlib as XfixesLib, XserverRegion};
use x11_dl::xlib::{
    AnyPropertyType, ClientMessage, ClientMessageData, CurrentTime, Display, PropModeReplace,
    RevertToParent, SubstructureNotifyMask, SubstructureRedirectMask, Window, XClientMessageEvent,
    XErrorEvent, XEvent, XRectangle, XWindowAttributes, Xlib, XA_ATOM, XA_CARDINAL,
};

const SHAPE_INPUT: c_int = 2;
const XK_SLASH: c_ulong = 0x002F;
const XK_CONTROL_L: c_ulong = 0xFFE3;
const XK_CONTROL_R: c_ulong = 0xFFE4;
const XK_ALT_L: c_ulong = 0xFFE9;
const XK_ALT_R: c_ulong = 0xFFEA;
const XK_SUPER_L: c_ulong = 0xFFEB;
const XK_SUPER_R: c_ulong = 0xFFEC;
const BUTTON1_MASK: c_uint = 1 << 8;

static USING_WAYLAND_BACKEND: AtomicBool = AtomicBool::new(false);

unsafe extern "C" fn x11_ignore_error(_dpy: *mut Display, _ev: *mut XErrorEvent) -> c_int {
    0
}

struct X11Conn {
    xlib: Xlib,
    xfixes: Option<XfixesLib>,
    dpy: *mut Display,
    root: Window,
    atom_net_client_list: c_ulong,
    atom_net_active_window: c_ulong,
    atom_net_wm_pid: c_ulong,
    atom_net_wm_name: c_ulong,
    atom_wm_class: c_ulong,
    atom_net_wm_state: c_ulong,
    atom_net_wm_state_above: c_ulong,
    atom_net_wm_state_skip_taskbar: c_ulong,
    atom_net_wm_state_skip_pager: c_ulong,
    atom_net_wm_state_sticky: c_ulong,
}

unsafe impl Send for X11Conn {}

impl X11Conn {
    fn connect() -> Option<Self> {
        let xlib = Xlib::open().ok()?;
        let xfixes = XfixesLib::open().ok();
        let dpy = unsafe { (xlib.XOpenDisplay)(std::ptr::null()) };
        if dpy.is_null() {
            return None;
        }
        unsafe {
            // Prevent asynchronous BadWindow/BadMatch errors from racing external windows
            // (e.g. Roblox/Sober closing mid-frame) from terminating the client process.
            (xlib.XSetErrorHandler)(Some(x11_ignore_error));
        }
        let root = unsafe { (xlib.XDefaultRootWindow)(dpy) };
        let intern = |name: &str| -> c_ulong {
            let c = CString::new(name).unwrap();
            unsafe { (xlib.XInternAtom)(dpy, c.as_ptr(), 0) }
        };
        Some(Self {
            atom_net_client_list: intern("_NET_CLIENT_LIST"),
            atom_net_active_window: intern("_NET_ACTIVE_WINDOW"),
            atom_net_wm_pid: intern("_NET_WM_PID"),
            atom_net_wm_name: intern("_NET_WM_NAME"),
            atom_wm_class: intern("WM_CLASS"),
            atom_net_wm_state: intern("_NET_WM_STATE"),
            atom_net_wm_state_above: intern("_NET_WM_STATE_ABOVE"),
            atom_net_wm_state_skip_taskbar: intern("_NET_WM_STATE_SKIP_TASKBAR"),
            atom_net_wm_state_skip_pager: intern("_NET_WM_STATE_SKIP_PAGER"),
            atom_net_wm_state_sticky: intern("_NET_WM_STATE_STICKY"),
            xlib,
            xfixes,
            dpy,
            root,
        })
    }

    unsafe fn get_prop_windows(&self, win: Window, prop: c_ulong) -> Vec<Window> {
        let mut actual_type = 0;
        let mut actual_format = 0;
        let mut nitems = 0;
        let mut bytes_after = 0;
        let mut prop_ptr: *mut c_uchar = std::ptr::null_mut();
        let status = (self.xlib.XGetWindowProperty)(
            self.dpy,
            win,
            prop,
            0,
            4096,
            0,
            AnyPropertyType as c_ulong,
            &mut actual_type,
            &mut actual_format,
            &mut nitems,
            &mut bytes_after,
            &mut prop_ptr,
        );
        let mut out = Vec::new();
        if status == 0 && !prop_ptr.is_null() && actual_format == 32 && nitems > 0 {
            let slice = std::slice::from_raw_parts(prop_ptr as *const c_ulong, nitems as usize);
            out.extend_from_slice(slice);
        }
        if !prop_ptr.is_null() {
            (self.xlib.XFree)(prop_ptr as *mut c_void);
        }
        out
    }

    unsafe fn get_prop_u32(&self, win: Window, prop: c_ulong) -> Option<u32> {
        let mut actual_type = 0;
        let mut actual_format = 0;
        let mut nitems = 0;
        let mut bytes_after = 0;
        let mut prop_ptr: *mut c_uchar = std::ptr::null_mut();
        let status = (self.xlib.XGetWindowProperty)(
            self.dpy,
            win,
            prop,
            0,
            1,
            0,
            XA_CARDINAL,
            &mut actual_type,
            &mut actual_format,
            &mut nitems,
            &mut bytes_after,
            &mut prop_ptr,
        );
        let val = if status == 0 && !prop_ptr.is_null() && actual_format == 32 && nitems >= 1 {
            Some(*(prop_ptr as *const c_ulong) as u32)
        } else {
            None
        };
        if !prop_ptr.is_null() {
            (self.xlib.XFree)(prop_ptr as *mut c_void);
        }
        val
    }

    unsafe fn get_prop_text(&self, win: Window, prop: c_ulong) -> Option<String> {
        let mut actual_type = 0;
        let mut actual_format = 0;
        let mut nitems = 0;
        let mut bytes_after = 0;
        let mut prop_ptr: *mut c_uchar = std::ptr::null_mut();
        let status = (self.xlib.XGetWindowProperty)(
            self.dpy,
            win,
            prop,
            0,
            1024,
            0,
            AnyPropertyType as c_ulong,
            &mut actual_type,
            &mut actual_format,
            &mut nitems,
            &mut bytes_after,
            &mut prop_ptr,
        );
        let val = if status == 0 && !prop_ptr.is_null() && actual_format == 8 && nitems > 0 {
            let bytes = std::slice::from_raw_parts(prop_ptr as *const u8, nitems as usize);
            Some(
                String::from_utf8_lossy(bytes)
                    .replace('\0', " ")
                    .trim()
                    .to_string(),
            )
        } else {
            None
        };
        if !prop_ptr.is_null() {
            (self.xlib.XFree)(prop_ptr as *mut c_void);
        }
        val
    }

    unsafe fn is_window_viewable(&self, win: Window) -> bool {
        let mut attrs: XWindowAttributes = std::mem::zeroed();
        (self.xlib.XGetWindowAttributes)(self.dpy, win, &mut attrs) != 0 && attrs.map_state == 2
    }

    unsafe fn window_rect(&self, win: Window) -> Option<(i32, i32, i32, i32)> {
        let mut attrs: XWindowAttributes = std::mem::zeroed();
        if (self.xlib.XGetWindowAttributes)(self.dpy, win, &mut attrs) == 0 {
            return None;
        }
        // IsViewable == 2
        if attrs.map_state != 2 || attrs.width < 200 || attrs.height < 200 {
            return None;
        }
        let mut rx = 0;
        let mut ry = 0;
        let mut child: Window = 0;
        if (self.xlib.XTranslateCoordinates)(
            self.dpy,
            win,
            self.root,
            0,
            0,
            &mut rx,
            &mut ry,
            &mut child,
        ) == 0
        {
            return None;
        }
        Some((rx, ry, attrs.width, attrs.height))
    }

    unsafe fn send_wm_state(&self, win: Window, atom1: c_ulong, atom2: c_ulong) {
        let mut ev = XEvent {
            client_message: XClientMessageEvent {
                type_: ClientMessage,
                serial: 0,
                send_event: 1,
                display: self.dpy,
                window: win,
                message_type: self.atom_net_wm_state,
                format: 32,
                data: ClientMessageData::from([
                    1 as c_long,
                    atom1 as c_long,
                    atom2 as c_long,
                    1 as c_long,
                    0 as c_long,
                ]),
            },
        };
        (self.xlib.XSendEvent)(
            self.dpy,
            self.root,
            0,
            SubstructureRedirectMask | SubstructureNotifyMask,
            &mut ev,
        );
    }

    unsafe fn configure_overlay_window(&self, own_win: Window) {
        let states = [
            self.atom_net_wm_state_above,
            self.atom_net_wm_state_skip_taskbar,
            self.atom_net_wm_state_skip_pager,
            self.atom_net_wm_state_sticky,
        ];
        (self.xlib.XChangeProperty)(
            self.dpy,
            own_win,
            self.atom_net_wm_state,
            XA_ATOM,
            32,
            PropModeReplace,
            states.as_ptr() as *const c_uchar,
            states.len() as c_int,
        );
        // Send EWMH ClientMessage so already-mapped windows update WM state immediately.
        self.send_wm_state(
            own_win,
            self.atom_net_wm_state_above,
            self.atom_net_wm_state_sticky,
        );
        self.send_wm_state(
            own_win,
            self.atom_net_wm_state_skip_taskbar,
            self.atom_net_wm_state_skip_pager,
        );
        (self.xlib.XFlush)(self.dpy);
    }

    unsafe fn set_input_shape_rects(&self, own_win: Window, rects: &[(i16, i16, u16, u16)]) {
        let Some(ref xf) = self.xfixes else {
            return;
        };
        let mut xrects: Vec<XRectangle> = rects
            .iter()
            .map(|&(x, y, width, height)| XRectangle {
                x,
                y,
                width,
                height,
            })
            .collect();
        let region: XserverRegion = if xrects.is_empty() {
            (xf.XFixesCreateRegion)(self.dpy, std::ptr::null_mut(), 0)
        } else {
            (xf.XFixesCreateRegion)(self.dpy, xrects.as_mut_ptr(), xrects.len() as c_int)
        };
        if region != 0 {
            (xf.XFixesSetWindowShapeRegion)(self.dpy, own_win, SHAPE_INPUT, 0, 0, region);
            (xf.XFixesDestroyRegion)(self.dpy, region);
            (self.xlib.XFlush)(self.dpy);
        }
    }

    unsafe fn active_window(&self) -> Option<Window> {
        self.get_prop_windows(self.root, self.atom_net_active_window)
            .into_iter()
            .find(|&w| w != 0)
    }

    unsafe fn find_target_window(
        &self,
        target_exe: &str,
        own_win: Option<Window>,
    ) -> Option<(Window, (i32, i32, i32, i32))> {
        let pids = collect_target_pids(target_exe);
        let clients = self.get_prop_windows(self.root, self.atom_net_client_list);
        let want_roblox = target_exe.to_ascii_lowercase().contains("roblox")
            || target_exe.to_ascii_lowercase().contains("sober");
        let own_pid = std::process::id();

        let mut best: Option<(Window, (i32, i32, i32, i32), i64)> = None;
        for win in clients {
            if win == 0 || Some(win) == own_win {
                continue;
            }
            let pid = self.get_prop_u32(win, self.atom_net_wm_pid).unwrap_or(0);
            if pid == own_pid {
                continue;
            }
            let mut matched = pid != 0 && pids.contains(&pid);
            if !matched && want_roblox {
                let wm_class = self
                    .get_prop_text(win, self.atom_wm_class)
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let wm_name = self
                    .get_prop_text(win, self.atom_net_wm_name)
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                matched = wm_class.contains("sober")
                    || wm_class.contains("roblox")
                    || wm_name.contains("roblox")
                    || wm_name == "sober";
            }
            if !matched {
                continue;
            }
            if let Some(rect) = self.window_rect(win) {
                let area = (rect.2 as i64) * (rect.3 as i64);
                if best.map(|b| area > b.2).unwrap_or(true) {
                    best = Some((win, rect, area));
                }
            }
        }
        best.map(|(w, r, _)| (w, r))
    }

    unsafe fn is_keysym_down(&self, keysym: c_ulong, keymap: &[c_char; 32]) -> bool {
        let kc = (self.xlib.XKeysymToKeycode)(self.dpy, keysym) as usize;
        if kc == 0 || kc >= 256 {
            return false;
        }
        let byte = keymap[kc / 8] as u8;
        (byte & (1 << (kc % 8))) != 0
    }
}

impl Drop for X11Conn {
    fn drop(&mut self) {
        if !self.dpy.is_null() {
            unsafe {
                (self.xlib.XCloseDisplay)(self.dpy);
            }
            self.dpy = std::ptr::null_mut();
        }
    }
}

fn is_wayland_session() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var("XDG_SESSION_TYPE")
            .map(|v| v.eq_ignore_ascii_case("wayland"))
            .unwrap_or(false)
}

fn collect_target_pids(target_exe: &str) -> HashSet<u32> {
    let mut out = HashSet::new();
    let targets: Vec<String> = target_exe
        .split(',')
        .map(|s| s.trim().trim_end_matches(".exe").to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return out;
    };
    for entry in entries.flatten() {
        let fname = entry.file_name();
        let Some(pid_str) = fname.to_str() else {
            continue;
        };
        let Ok(pid) = pid_str.parse::<u32>() else {
            continue;
        };
        let comm = std::fs::read_to_string(entry.path().join("comm"))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let cmdline = std::fs::read(entry.path().join("cmdline"))
            .map(|b| String::from_utf8_lossy(&b).replace('\0', " ").to_ascii_lowercase())
            .unwrap_or_default();

        let matched = if targets.is_empty() {
            comm.contains("sober") || comm.contains("roblox") || cmdline.contains("roblox")
        } else {
            targets.iter().any(|t| {
                comm == *t
                    || comm.contains(t)
                    || cmdline.contains(t)
                    || ((t.contains("roblox") || t.contains("sober"))
                        && (comm.contains("sober")
                            || comm.contains("roblox")
                            || cmdline.contains("org.vinegarhq.sober")
                            || cmdline.contains("robloxplayer")))
            })
        };
        if matched {
            out.insert(pid);
        }
    }
    out
}

pub struct OverlayPlatform {
    x11: Option<X11Conn>,
    own_win: Option<Window>,
    wayland_mode: bool,
    pub own_hwnd_shared: Arc<AtomicIsize>,
    own_size_px: Arc<(AtomicI32, AtomicI32)>,
    overlay_shown_shared: Arc<AtomicBool>,
    only_when_active_shared: Arc<AtomicBool>,
    target_exe_shared: Arc<Mutex<String>>,
    game_win: Option<Window>,
    last_target_scan: Instant,
    cached_target: Option<(Window, (i32, i32, i32, i32))>,
    last_shape_rects: Option<Vec<(i16, i16, u16, u16)>>,
    last_visible: Option<bool>,
    last_pos: Option<(i32, i32)>,
    last_fg_true: Option<Instant>,
    slash_was_down: bool,
    lbutton_was_down: bool,
}

impl OverlayPlatform {
    pub fn new(ctx: egui::Context, target_exe: String, only_when_game_active: bool) -> Self {
        let own_hwnd_shared = Arc::new(AtomicIsize::new(0));
        let own_size_px = Arc::new((AtomicI32::new(500), AtomicI32::new(550)));
        let overlay_shown_shared = Arc::new(AtomicBool::new(true));
        let only_when_active_shared = Arc::new(AtomicBool::new(only_when_game_active));
        let target_exe_shared = Arc::new(Mutex::new(target_exe));

        let w_hwnd = Arc::clone(&own_hwnd_shared);
        let w_size = Arc::clone(&own_size_px);
        let w_shown = Arc::clone(&overlay_shown_shared);
        let w_only = Arc::clone(&only_when_active_shared);
        let w_exe = Arc::clone(&target_exe_shared);
        std::thread::Builder::new()
            .name("chatoverlay-linux-watcher".to_string())
            .spawn(move || {
                visibility_watcher_loop(ctx, w_hwnd, w_size, w_shown, w_only, w_exe);
            })
            .expect("Failed to spawn Linux window watcher");

        let wayland = is_wayland_session();
        USING_WAYLAND_BACKEND.store(wayland, Ordering::Relaxed);

        Self {
            x11: X11Conn::connect(),
            own_win: None,
            wayland_mode: wayland,
            own_hwnd_shared,
            own_size_px,
            overlay_shown_shared,
            only_when_active_shared,
            target_exe_shared,
            game_win: None,
            last_target_scan: Instant::now() - Duration::from_secs(5),
            cached_target: None,
            last_shape_rects: None,
            last_visible: None,
            last_pos: None,
            last_fg_true: None,
            slash_was_down: false,
            lbutton_was_down: false,
        }
    }

    pub fn attach_creation_context(&mut self, cc: &eframe::CreationContext<'_>) {
        let Ok(handle) = cc.window_handle() else {
            tracing::warn!("Linux: eframe CreationContext has no window_handle");
            return;
        };
        let win_id = match handle.as_raw() {
            RawWindowHandle::Xlib(x) => Some(x.window as Window),
            RawWindowHandle::Xcb(x) => Some(x.window.get() as Window),
            RawWindowHandle::Wayland(_) => {
                self.wayland_mode = true;
                USING_WAYLAND_BACKEND.store(true, Ordering::Relaxed);
                tracing::warn!("Linux: running under native Wayland; click-through and window tracking are limited. Use WINIT_UNIX_BACKEND=x11 for full overlay support.");
                None
            }
            _ => None,
        };
        if let Some(w) = win_id {
            self.wayland_mode = false;
            USING_WAYLAND_BACKEND.store(false, Ordering::Relaxed);
            self.own_win = Some(w);
            self.own_hwnd_shared.store(w as isize, Ordering::SeqCst);
            if let Some(ref conn) = self.x11 {
                unsafe {
                    conn.configure_overlay_window(w);
                    conn.set_input_shape_rects(w, &[]);
                }
                tracing::info!(
                    x11_window = w,
                    has_xfixes = conn.xfixes.is_some(),
                    "Linux X11 overlay window initialized"
                );
            }
        }
    }

    #[cfg(test)]
    pub fn mock() -> Self {
        Self {
            x11: None,
            own_win: None,
            wayland_mode: false,
            own_hwnd_shared: Arc::new(AtomicIsize::new(0)),
            own_size_px: Arc::new((AtomicI32::new(500), AtomicI32::new(550))),
            overlay_shown_shared: Arc::new(AtomicBool::new(true)),
            only_when_active_shared: Arc::new(AtomicBool::new(false)),
            target_exe_shared: Arc::new(Mutex::new(String::new())),
            game_win: None,
            last_target_scan: Instant::now(),
            cached_target: None,
            last_shape_rects: None,
            last_visible: None,
            last_pos: None,
            last_fg_true: None,
            slash_was_down: false,
            lbutton_was_down: false,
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

    pub fn query_target_window(&mut self, target_exe: &str) -> TargetWindowState {
        if target_exe.trim().is_empty() || self.x11.is_none() || self.wayland_mode {
            return TargetWindowState {
                running_and_visible: true,
                foreground: true,
                left: 0,
                top: 0,
                width: 1920,
                height: 1080,
            };
        }

        let Some(ref conn) = self.x11 else {
            return TargetWindowState::default();
        };

        if self.last_target_scan.elapsed() >= Duration::from_millis(450)
            || self.cached_target.is_none()
        {
            self.last_target_scan = Instant::now();
            self.cached_target =
                unsafe { conn.find_target_window(target_exe.trim(), self.own_win) };
        } else if let Some((w, _)) = self.cached_target {
            if let Some(rect) = unsafe { conn.window_rect(w) } {
                self.cached_target = Some((w, rect));
            } else {
                self.cached_target = None;
            }
        }

        let Some((game_win, (left, top, width, height))) = self.cached_target else {
            self.game_win = None;
            return TargetWindowState::default();
        };
        self.game_win = Some(game_win);

        let active = unsafe { conn.active_window() };
        let raw_fg = active == Some(game_win) || (self.own_win.is_some() && active == self.own_win);
        let is_fg = if raw_fg {
            self.last_fg_true = Some(Instant::now());
            true
        } else if active.is_none() {
            self.last_fg_true
                .map(|t| t.elapsed() < Duration::from_millis(300))
                .unwrap_or(false)
        } else {
            false
        };

        TargetWindowState {
            running_and_visible: true,
            foreground: is_fg,
            left,
            top,
            width,
            height,
        }
    }

    pub fn is_own_window_foreground(&self) -> bool {
        let (Some(ref conn), Some(own)) = (&self.x11, self.own_win) else {
            return false;
        };
        unsafe { conn.active_window() == Some(own) }
    }

    pub fn is_target_process_running(&self, target_exe: &str) -> bool {
        if target_exe.trim().is_empty() {
            return true;
        }
        !collect_target_pids(target_exe).is_empty()
    }

    pub fn is_target_game_foreground(&self, target_exe: &str) -> bool {
        if target_exe.trim().is_empty() || self.wayland_mode {
            return self.is_own_window_foreground();
        }
        let (Some(ref conn), Some(game)) = (&self.x11, self.game_win) else {
            return false;
        };
        unsafe { conn.active_window() == Some(game) }
    }

    pub fn sync_lbutton_state(&mut self) {
        self.lbutton_was_down = self.query_lbutton_down();
    }

    pub fn poll_left_click_outside(&mut self, pointer_over_ui: bool) -> bool {
        let down = self.query_lbutton_down();
        let rising = down && !self.lbutton_was_down;
        self.lbutton_was_down = down;
        rising && !pointer_over_ui
    }

    fn query_lbutton_down(&self) -> bool {
        let Some(ref conn) = self.x11 else {
            return false;
        };
        let target = self.own_win.unwrap_or(conn.root);
        let mut root_ret = 0;
        let mut child_ret = 0;
        let mut rx = 0;
        let mut ry = 0;
        let mut wx = 0;
        let mut wy = 0;
        let mut mask: c_uint = 0;
        unsafe {
            (conn.xlib.XQueryPointer)(
                conn.dpy,
                target,
                &mut root_ret,
                &mut child_ret,
                &mut rx,
                &mut ry,
                &mut wx,
                &mut wy,
                &mut mask,
            );
        }
        (mask & BUTTON1_MASK) != 0
    }

    pub fn return_focus_to_game(&mut self) {
        if let (Some(ref conn), Some(own)) = (&self.x11, self.own_win) {
            unsafe {
                conn.set_input_shape_rects(own, &[]);
                if let Some(game) = self.game_win {
                    if conn.is_window_viewable(game) {
                        (conn.xlib.XSetInputFocus)(conn.dpy, game, RevertToParent, CurrentTime);
                    }
                }
                (conn.xlib.XFlush)(conn.dpy);
            }
            self.last_shape_rects = Some(Vec::new());
        }
    }

    pub fn force_topmost_refresh(&mut self) {
        if let (Some(ref conn), Some(own)) = (&self.x11, self.own_win) {
            unsafe {
                conn.configure_overlay_window(own);
                (conn.xlib.XRaiseWindow)(conn.dpy, own);
                (conn.xlib.XFlush)(conn.dpy);
            }
        }
    }

    pub fn set_overlay_visible_and_anchor(&mut self, visible: bool, anchor_xy: Option<(i32, i32)>) {
        self.overlay_shown_shared.store(visible, Ordering::Relaxed);
        let (Some(ref conn), Some(own)) = (&self.x11, self.own_win) else {
            return;
        };

        unsafe {
            let mut attrs: XWindowAttributes = std::mem::zeroed();
            if (conn.xlib.XGetWindowAttributes)(conn.dpy, own, &mut attrs) != 0
                && attrs.width > 0
                && attrs.height > 0
            {
                self.own_size_px.0.store(attrs.width, Ordering::Relaxed);
                self.own_size_px.1.store(attrs.height, Ordering::Relaxed);
            }
        }

        if self.last_visible != Some(visible) {
            self.last_visible = Some(visible);
            unsafe {
                if visible {
                    (conn.xlib.XMapRaised)(conn.dpy, own);
                    conn.configure_overlay_window(own);
                } else {
                    conn.set_input_shape_rects(own, &[]);
                    (conn.xlib.XMoveWindow)(conn.dpy, own, -32000, -32000);
                    self.last_pos = Some((-32000, -32000));
                }
                (conn.xlib.XFlush)(conn.dpy);
            }
        }

        if visible {
            if let Some((x, y)) = anchor_xy {
                if self.last_pos != Some((x, y)) {
                    unsafe {
                        (conn.xlib.XMoveWindow)(conn.dpy, own, x, y);
                        (conn.xlib.XRaiseWindow)(conn.dpy, own);
                        (conn.xlib.XFlush)(conn.dpy);
                    }
                    self.last_pos = Some((x, y));
                }
            }
        }
    }

    pub fn cursor_logical_pos(&self, pixels_per_point: f32) -> Option<egui::Pos2> {
        let (Some(ref conn), Some(own)) = (&self.x11, self.own_win) else {
            return None;
        };
        let mut root_ret = 0;
        let mut child_ret = 0;
        let mut rx = 0;
        let mut ry = 0;
        let mut wx = 0;
        let mut wy = 0;
        let mut mask = 0;
        let ok = unsafe {
            (conn.xlib.XQueryPointer)(
                conn.dpy,
                own,
                &mut root_ret,
                &mut child_ret,
                &mut rx,
                &mut ry,
                &mut wx,
                &mut wy,
                &mut mask,
            ) != 0
        };
        if ok {
            let ppp = pixels_per_point.max(0.5);
            Some(egui::pos2(wx as f32 / ppp, wy as f32 / ppp))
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
        let pos = self.cursor_logical_pos(pixels_per_point);
        let pointer_over_click = pos
            .map(|p| click_rects.iter().any(|r| r.contains(p)))
            .unwrap_or(false);
        let pointer_over_hover = pointer_over_click
            || pos
                .map(|p| hover_rects.iter().any(|r| r.contains(p)))
                .unwrap_or(false);

        if let (Some(ref conn), Some(own)) = (&self.x11, self.own_win) {
            let ppp = pixels_per_point.max(0.5);
            let mut shape_rects: Vec<(i16, i16, u16, u16)> =
                if click_rects.is_empty() && !allow_keyboard_focus {
                    Vec::new()
                } else {
                    click_rects
                        .iter()
                        .filter_map(|r| {
                            if !r.min.x.is_finite()
                                || !r.min.y.is_finite()
                                || !r.max.x.is_finite()
                                || !r.max.y.is_finite()
                                || r.width() <= 0.0
                                || r.height() <= 0.0
                            {
                                return None;
                            }
                            let w = (r.width() * ppp).ceil().max(1.0);
                            let h = (r.height() * ppp).ceil().max(1.0);
                            let x = (r.min.x * ppp)
                                .floor()
                                .clamp(i16::MIN as f32, i16::MAX as f32)
                                as i16;
                            let y = (r.min.y * ppp)
                                .floor()
                                .clamp(i16::MIN as f32, i16::MAX as f32)
                                as i16;
                            Some((
                                x,
                                y,
                                w.min(u16::MAX as f32) as u16,
                                h.min(u16::MAX as f32) as u16,
                            ))
                        })
                        .collect()
                };
            if allow_keyboard_focus && shape_rects.is_empty() {
                shape_rects.push((0, 0, 1, 1));
            }
            if self.last_shape_rects.as_ref() != Some(&shape_rects) {
                unsafe {
                    conn.set_input_shape_rects(own, &shape_rects);
                }
                self.last_shape_rects = Some(shape_rects);
            }
        }

        (pointer_over_click, pointer_over_hover)
    }

    pub fn focus_overlay(&mut self) {
        if let (Some(ref conn), Some(own)) = (&self.x11, self.own_win) {
            unsafe {
                conn.set_input_shape_rects(own, &[(0, 0, 4096, 4096)]);
                (conn.xlib.XRaiseWindow)(conn.dpy, own);
                if conn.is_window_viewable(own) {
                    (conn.xlib.XSetInputFocus)(conn.dpy, own, RevertToParent, CurrentTime);
                }
                (conn.xlib.XFlush)(conn.dpy);
            }
            self.last_shape_rects = None;
        }
    }

    pub fn poll_open_hotkey(&mut self, allow_bare_slash: bool, game_is_fg: bool) -> bool {
        if !game_is_fg || !allow_bare_slash {
            self.slash_was_down = false;
            return false;
        }
        let Some(ref conn) = self.x11 else {
            return false;
        };
        let mut keymap = [0 as c_char; 32];
        unsafe {
            (conn.xlib.XQueryKeymap)(conn.dpy, keymap.as_mut_ptr());
            let mod_down = conn.is_keysym_down(XK_CONTROL_L, &keymap)
                || conn.is_keysym_down(XK_CONTROL_R, &keymap)
                || conn.is_keysym_down(XK_ALT_L, &keymap)
                || conn.is_keysym_down(XK_ALT_R, &keymap)
                || conn.is_keysym_down(XK_SUPER_L, &keymap)
                || conn.is_keysym_down(XK_SUPER_R, &keymap);
            if mod_down {
                self.slash_was_down = false;
                return false;
            }
            let slash_down = conn.is_keysym_down(XK_SLASH, &keymap);
            let rising = slash_down && !self.slash_was_down;
            self.slash_was_down = slash_down;
            rising
        }
    }
}

fn visibility_watcher_loop(
    ctx: egui::Context,
    own_hwnd_shared: Arc<AtomicIsize>,
    own_size_px: Arc<(AtomicI32, AtomicI32)>,
    overlay_shown: Arc<AtomicBool>,
    only_when_active: Arc<AtomicBool>,
    target_exe_shared: Arc<Mutex<String>>,
) {
    let conn = X11Conn::connect();
    let paths = discover_roblox_paths();
    let mut last_log_sig = snapshot_watch_sig(&paths);
    let mut last_log_check = Instant::now();
    let mut last_fg: Option<bool> = None;
    let mut last_cursor_inside = false;
    let mut last_cursor_pos = (i32::MIN, i32::MIN);
    let mut last_hotkey = false;

    loop {
        std::thread::sleep(Duration::from_millis(50));
        let mut wake = false;

        if last_log_check.elapsed() >= Duration::from_millis(500) {
            last_log_check = Instant::now();
            let sig = snapshot_watch_sig(&paths);
            if sig != last_log_sig {
                last_log_sig = sig;
                wake = true;
            }
        }

        let own_raw = own_hwnd_shared.load(Ordering::Relaxed);
        if own_raw != 0 {
            if let Some(ref c) = conn {
                let own_win = own_raw as Window;
                if only_when_active.load(Ordering::Relaxed) {
                    let exe = target_exe_shared
                        .lock()
                        .map(|g| g.clone())
                        .unwrap_or_default();
                    let is_vis = overlay_shown.load(Ordering::Relaxed);
                    let target = unsafe { c.find_target_window(exe.trim(), Some(own_win)) };
                    if let Some((game_win, _)) = target {
                        let active = unsafe { c.active_window() };
                        let fg_match = active == Some(game_win) || active == Some(own_win);
                        if last_fg != Some(fg_match) || (fg_match && !is_vis) || (!fg_match && is_vis)
                        {
                            last_fg = Some(fg_match);
                            wake = true;
                        }
                    } else if is_vis || last_fg == Some(true) {
                        last_fg = Some(false);
                        wake = true;
                    }
                }

                if overlay_shown.load(Ordering::Relaxed) {
                    let mut root_ret = 0;
                    let mut child_ret = 0;
                    let mut rx = 0;
                    let mut ry = 0;
                    let mut wx = 0;
                    let mut wy = 0;
                    let mut mask = 0;
                    let ok = unsafe {
                        (c.xlib.XQueryPointer)(
                            c.dpy,
                            own_win,
                            &mut root_ret,
                            &mut child_ret,
                            &mut rx,
                            &mut ry,
                            &mut wx,
                            &mut wy,
                            &mut mask,
                        ) != 0
                    };
                    let ow = own_size_px.0.load(Ordering::Relaxed).max(400);
                    let oh = own_size_px.1.load(Ordering::Relaxed).max(400);
                    let inside = ok && wx >= 0 && wy >= 0 && wx < ow && wy < oh;
                    let moved = wx != last_cursor_pos.0 || wy != last_cursor_pos.1;
                    if (inside && moved) || inside != last_cursor_inside {
                        wake = true;
                    }
                    last_cursor_inside = inside;
                    last_cursor_pos = (wx, wy);

                    let mut keymap = [0 as c_char; 32];
                    unsafe {
                        (c.xlib.XQueryKeymap)(c.dpy, keymap.as_mut_ptr());
                        let slash = c.is_keysym_down(XK_SLASH, &keymap);
                        if slash && !last_hotkey {
                            wake = true;
                        }
                        last_hotkey = slash;
                    }
                }
            }
        }

        if wake {
            ctx.request_repaint();
        }
    }
}

fn snapshot_watch_sig(
    paths: &RobloxPaths,
) -> (Option<PathBuf>, Option<std::time::SystemTime>, u64, Option<std::time::SystemTime>) {
    let resolved_storage = paths
        .app_storage_path
        .as_deref()
        .filter(|p| p.is_file())
        .or_else(|| {
            paths
                .extra_app_storage_paths
                .iter()
                .find(|p| p.is_file())
                .map(PathBuf::as_path)
        });
    let app_mtime = resolved_storage
        .and_then(|p| std::fs::metadata(p).ok())
        .and_then(|m| m.modified().ok());
    let resolved_logs = paths
        .logs_dir
        .as_deref()
        .filter(|d| d.is_dir())
        .or_else(|| {
            paths
                .extra_log_dirs
                .iter()
                .find(|d| d.is_dir())
                .map(PathBuf::as_path)
        });
    let best_log = resolved_logs.and_then(crate::game_adapter::latest_player_log_info);
    (
        best_log.as_ref().map(|(p, _, _)| p.clone()),
        best_log.as_ref().map(|(_, t, _)| *t),
        best_log.map(|(_, _, l)| l).unwrap_or(0),
        app_mtime,
    )
}

pub struct TrayHandle;

impl TrayHandle {
    pub fn spawn(_ctx: egui::Context, _own_overlay_hwnd: Arc<AtomicIsize>) -> Self {
        Self
    }

    pub fn try_recv(&self) -> Option<TrayAction> {
        None
    }

    pub fn cleanup_now(&self) {}

    #[cfg(test)]
    pub fn mock() -> Self {
        Self
    }
}

pub fn list_roblox_processes() -> Vec<(u32, String)> {
    collect_target_pids("")
        .into_iter()
        .map(|pid| {
            let comm = std::fs::read_to_string(format!("/proc/{pid}/comm"))
                .unwrap_or_else(|_| "roblox".to_string());
            (pid, comm.trim().to_string())
        })
        .collect()
}

pub fn read_machine_identifiers() -> (Option<String>, Option<String>) {
    for p in ["/etc/machine-id", "/var/lib/dbus/machine-id"] {
        if let Ok(raw) = std::fs::read_to_string(p) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return (Some(trimmed.to_string()), Some("linux-machine-id".to_string()));
            }
        }
    }
    (None, None)
}

pub fn detect_system_lang() -> Lang {
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = std::env::var(var) {
            let lower = val.to_ascii_lowercase();
            if lower.starts_with("ru")
                || lower.starts_with("uk")
                || lower.starts_with("be")
                || lower.starts_with("kk")
            {
                return Lang::Ru;
            }
            if lower.starts_with("en") {
                return Lang::En;
            }
        }
    }
    Lang::En
}

fn escape_desktop_exec_arg(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_control() {
            continue;
        }
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '$' => out.push_str("\\$"),
            '`' => out.push_str("\\`"),
            '%' => out.push_str("%%"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .ok_or_else(|| "HOME/XDG_CONFIG_HOME is not set".to_string())?;
    let autostart_dir = base.join("autostart");
    let desktop_path = autostart_dir.join("chatoverlay.desktop");
    if !enabled {
        if desktop_path.exists() {
            std::fs::remove_file(&desktop_path)
                .map_err(|e| format!("Failed to remove autostart file: {e}"))?;
        }
        return Ok(());
    }

    let raw_exec = std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .or_else(|| std::env::current_exe().ok())
        .ok_or_else(|| "Failed to locate executable".to_string())?;
    let exec_path = std::fs::canonicalize(&raw_exec)
        .map_err(|e| format!("Failed to resolve executable path: {e}"))?;
    if !exec_path.is_file() {
        return Err("Resolved executable path is not a file".to_string());
    }
    let clean_exec = escape_desktop_exec_arg(&exec_path.display().to_string());

    std::fs::create_dir_all(&autostart_dir)
        .map_err(|e| format!("Failed to create autostart dir: {e}"))?;
    let desktop = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=ChatOverlay\n\
         Exec=\"{clean_exec}\"\n\
         Terminal=false\n\
         X-GNOME-Autostart-enabled=true\n"
    );
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o644)
        .open(&desktop_path)
        .map_err(|e| format!("Failed to write autostart desktop entry: {e}"))?;
    std::io::Write::write_all(&mut f, desktop.as_bytes())
        .map_err(|e| format!("Failed to write autostart desktop entry: {e}"))?;
    let _ = std::fs::set_permissions(&desktop_path, std::fs::Permissions::from_mode(0o644));
    Ok(())
}

pub fn open_external_url_native(url: &str) {
    let _ = Command::new("xdg-open").arg(url).spawn();
}

pub fn open_log_file_with_system_viewer(path: &Path) {
    let _ = Command::new("xdg-open").arg(path).spawn();
}

pub fn show_fatal_startup_dialog(message: &str) {
    eprintln!("ChatOverlay fatal startup error:\n{message}");
    let _ = Command::new("zenity")
        .args(["--error", "--title=ChatOverlay", "--text", message])
        .spawn();
}

pub fn default_target_process_name() -> &'static str {
    "sober,robloxplayerbeta.exe,Roblox"
}

pub fn discover_roblox_paths() -> RobloxPaths {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return RobloxPaths::default();
    };
    let xdg_data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local").join("share"));

    let sober_flatpak = home
        .join(".var")
        .join("app")
        .join("org.vinegarhq.Sober")
        .join("data")
        .join("sober")
        .join("roblox");
    let sober_xdg = xdg_data.join("sober").join("roblox");

    let log_candidates = vec![
        sober_flatpak.join("logs"),
        sober_xdg.join("logs"),
        sober_flatpak.join("Logs"),
    ];
    let storage_candidates = vec![
        sober_flatpak.join("LocalStorage").join("appStorage.json"),
        sober_xdg.join("LocalStorage").join("appStorage.json"),
    ];

    let logs_dir = log_candidates
        .iter()
        .find(|p| p.is_dir())
        .cloned()
        .or_else(|| log_candidates.first().cloned());
    let app_storage_path = storage_candidates
        .iter()
        .find(|p| p.is_file())
        .cloned()
        .or_else(|| storage_candidates.first().cloned());

    RobloxPaths {
        logs_dir,
        app_storage_path,
        extra_log_dirs: log_candidates,
        extra_app_storage_paths: storage_candidates,
    }
}

pub fn redact_user_path(path: &Path) -> String {
    let raw = path.display().to_string();
    if let Some(home) = std::env::var_os("HOME").and_then(|v| v.into_string().ok()) {
        let home_trim = home.trim_end_matches('/');
        if !home_trim.is_empty() {
            if raw == home_trim {
                return "~".to_string();
            }
            if let Some(rest) = raw.strip_prefix(home_trim) {
                if rest.starts_with('/') {
                    return format!("~{rest}");
                }
            }
        }
    }
    raw
}

pub fn discord_ipc_socket_paths() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut bases = Vec::new();
    if let Some(xdg_rt) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) {
        bases.push(xdg_rt.clone());
        bases.push(xdg_rt.join("app").join("com.discordapp.Discord"));
        bases.push(xdg_rt.join("app").join("dev.vencord.Vesktop"));
        bases.push(xdg_rt.join("snap.discord"));
    }
    bases.push(PathBuf::from("/tmp"));
    for base in bases {
        for slot in 0..=9 {
            out.push(base.join(format!("discord-ipc-{slot}")));
        }
    }
    out
}

pub fn cleanup_old_update_artifacts() {
    crate::updater::cleanup_unix_update_artifacts();
}

pub fn apply_self_update_and_relaunch(new_bytes: &[u8]) -> Result<(), String> {
    if std::env::var_os("APPIMAGE").is_some() {
        return Err(crate::i18n::t(
            "Обновите AppImage вручную с GitHub Releases",
            "Please download the latest AppImage from GitHub Releases",
        )
        .to_string());
    }
    let current_exe = std::env::current_exe()
        .map_err(|e| format!("Failed to locate current executable: {e}"))?;
    let new_path = current_exe.with_extension("new");
    let old_path = current_exe.with_extension("old");
    if old_path.exists() {
        let _ = std::fs::remove_file(&old_path);
    }
    std::fs::write(&new_path, new_bytes)
        .map_err(|e| format!("Failed to write update file: {e}"))?;
    let mut perms = std::fs::metadata(&new_path)
        .map_err(|e| format!("Failed to read permissions: {e}"))?
        .permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&new_path, perms)
        .map_err(|e| format!("Failed to set executable permissions: {e}"))?;

    if let Err(e) = std::fs::rename(&current_exe, &old_path) {
        let _ = std::fs::remove_file(&new_path);
        return Err(format!("Failed to replace executable: {e}"));
    }
    if let Err(e) = std::fs::rename(&new_path, &current_exe) {
        let _ = std::fs::rename(&old_path, &current_exe);
        let _ = std::fs::remove_file(&new_path);
        return Err(format!("Failed to install updated executable: {e}"));
    }
    Command::new(&current_exe)
        .spawn()
        .map_err(|e| format!("Updated, but failed to relaunch: {e}"))?;
    Ok(())
}

pub fn uses_manual_browser_update() -> bool {
    false
}

pub fn platform_notice() -> Option<&'static str> {
    if USING_WAYLAND_BACKEND.load(Ordering::Relaxed) {
        Some(crate::i18n::t(
            "Linux Wayland: автопривязка и click-through ограничены (запустите с WINIT_UNIX_BACKEND=x11)",
            "Linux Wayland: window tracking & click-through are limited (launch with WINIT_UNIX_BACKEND=x11)",
        ))
    } else {
        None
    }
}
