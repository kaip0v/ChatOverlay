#![allow(unexpected_cfgs)]

use super::{RobloxPaths, TargetWindowState, TrayAction};
use crate::i18n::Lang;
use core_foundation::array::CFArray;
use core_foundation::base::{CFRelease, CFType, TCFType};
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_graphics::display::CGDisplay;
use core_graphics::geometry::CGPoint;
use core_graphics::window::{
    copy_window_info, kCGNullWindowID, kCGWindowListExcludeDesktopElements,
    kCGWindowListOptionIncludingWindow, kCGWindowListOptionOnScreenOnly,
};
use objc2::rc::{autoreleasepool, Allocated, Retained};
use objc2::runtime::{AnyObject, Bool, NSObject};
use objc2::{
    class, declare_class, msg_send, msg_send_id, mutability, sel, ClassType, DeclaredClass,
    Encode, Encoding,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::collections::HashSet;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_void};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct MacPoint {
    x: f64,
    y: f64,
}

unsafe impl Encode for MacPoint {
    const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct MacSize {
    width: f64,
    height: f64,
}

unsafe impl Encode for MacSize {
    const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct MacRect {
    origin: MacPoint,
    size: MacSize,
}

unsafe impl Encode for MacRect {
    const ENCODING: Encoding = Encoding::Struct("CGRect", &[MacPoint::ENCODING, MacSize::ENCODING]);
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventCreate(source: *const c_void) -> *const c_void;
    fn CGEventGetLocation(event: *const c_void) -> CGPoint;
    fn CGEventSourceKeyState(state_id: i32, key: u16) -> bool;
    fn CGEventSourceButtonState(state_id: i32, button: u32) -> bool;
    fn CGEventSourceFlagsState(state_id: i32) -> u64;
    fn CGPreflightListenEventAccess() -> bool;
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFUserNotificationDisplayAlert(
        timeout: f64,
        flags: usize,
        icon_url: *const c_void,
        sound_url: *const c_void,
        localization_url: *const c_void,
        alert_header: *const c_void,
        alert_message: *const c_void,
        default_button_title: *const c_void,
        alternate_button_title: *const c_void,
        other_button_title: *const c_void,
        response_flags: *mut usize,
    ) -> i32;
}

const CG_EVENT_SOURCE_COMBINED_SESSION_STATE: i32 = 0;
const CG_VK_ANSI_SLASH: u16 = 0x2C; // `/` on US layout, `.` on Russian layout
const CG_EVENT_FLAG_CONTROL_MASK: u64 = 0x0004_0000;
const CG_EVENT_FLAG_ALTERNATE_MASK: u64 = 0x0008_0000;
const CG_EVENT_FLAG_COMMAND_MASK: u64 = 0x0010_0000;

const NS_POPUP_MENU_WINDOW_LEVEL: isize = 101;
const NS_WINDOW_COLLECTION_BEHAVIOR_CAN_JOIN_ALL_SPACES: usize = 1 << 0;
const NS_WINDOW_COLLECTION_BEHAVIOR_STATIONARY: usize = 1 << 4;
const NS_WINDOW_COLLECTION_BEHAVIOR_IGNORES_CYCLE: usize = 1 << 6;
const NS_WINDOW_COLLECTION_BEHAVIOR_FULLSCREEN_AUXILIARY: usize = 1 << 8;
const NS_APPLICATION_ACTIVATE_IGNORING_OTHER_APPS: usize = 1 << 1;

unsafe fn nsstring(s: &str) -> *mut AnyObject {
    let cstr = CString::new(s).unwrap_or_else(|_| CString::new("").unwrap());
    let cls = class!(NSString);
    msg_send![cls, stringWithUTF8String: cstr.as_ptr()]
}

unsafe fn nsstring_to_rust(ns: *mut AnyObject) -> Option<String> {
    if ns.is_null() {
        return None;
    }
    let ptr: *const c_char = msg_send![ns, UTF8String];
    if ptr.is_null() {
        return None;
    }
    Some(CStr::from_ptr(ptr).to_string_lossy().into_owned())
}

fn current_cg_mouse_location() -> Option<(f64, f64)> {
    unsafe {
        let ev = CGEventCreate(std::ptr::null());
        if ev.is_null() {
            return None;
        }
        let pt = CGEventGetLocation(ev);
        CFRelease(ev);
        Some((pt.x, pt.y))
    }
}

fn primary_screen_height_pt() -> f64 {
    autoreleasepool(|_| unsafe {
        let screens: *mut AnyObject = msg_send![class!(NSScreen), screens];
        if !screens.is_null() {
            let count: usize = msg_send![screens, count];
            if count > 0 {
                let first: *mut AnyObject = msg_send![screens, objectAtIndex: 0usize];
                if !first.is_null() {
                    let frame: MacRect = msg_send![first, frame];
                    if frame.size.height > 100.0 {
                        return frame.size.height;
                    }
                }
            }
        }
        let h = CGDisplay::main().bounds().size.height;
        if h > 100.0 {
            h
        } else {
            1080.0
        }
    })
}

fn frontmost_app_pid() -> Option<i32> {
    autoreleasepool(|_| unsafe {
        let ws: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        if ws.is_null() {
            return None;
        }
        let app: *mut AnyObject = msg_send![ws, frontmostApplication];
        if app.is_null() {
            return None;
        }
        let pid: i32 = msg_send![app, processIdentifier];
        if pid > 0 {
            Some(pid)
        } else {
            None
        }
    })
}

fn running_roblox_pids(target_exe: &str) -> HashSet<i32> {
    let mut pids = HashSet::new();
    let targets: Vec<String> = target_exe
        .split(',')
        .map(|s| s.trim().trim_end_matches(".exe").to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    autoreleasepool(|_| unsafe {
        let ws: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        if ws.is_null() {
            return;
        }
        let apps: *mut AnyObject = msg_send![ws, runningApplications];
        if apps.is_null() {
            return;
        }
        let count: usize = msg_send![apps, count];
        for i in 0..count {
            let app: *mut AnyObject = msg_send![apps, objectAtIndex: i];
            if app.is_null() {
                continue;
            }
            let pid: i32 = msg_send![app, processIdentifier];
            if pid <= 0 {
                continue;
            }
            let name = nsstring_to_rust(msg_send![app, localizedName])
                .unwrap_or_default()
                .to_ascii_lowercase();
            let bundle = nsstring_to_rust(msg_send![app, bundleIdentifier])
                .unwrap_or_default()
                .to_ascii_lowercase();
            let exec_url: *mut AnyObject = msg_send![app, executableURL];
            let exec_name = if !exec_url.is_null() {
                nsstring_to_rust(msg_send![exec_url, lastPathComponent])
                    .unwrap_or_default()
                    .to_ascii_lowercase()
            } else {
                String::new()
            };

            let matched = if targets.is_empty() {
                name.contains("roblox") || bundle.contains("roblox") || exec_name.contains("roblox")
            } else {
                targets.iter().any(|t| {
                    name == *t
                        || exec_name == *t
                        || (t.contains("roblox")
                            && (name.contains("roblox")
                                || bundle.contains("roblox")
                                || exec_name.contains("roblox")))
                })
            };
            if matched {
                pids.insert(pid);
            }
        }
    });
    pids
}

fn cf_dict_get_i64(dict: &CFDictionary<CFString, CFType>, key: &str) -> Option<i64> {
    let k = CFString::new(key);
    let val = dict.find(&k)?;
    let num = val.downcast::<CFNumber>()?;
    num.to_i64()
}

fn cf_dict_get_f64(dict: &CFDictionary<CFString, CFType>, key: &str) -> Option<f64> {
    let k = CFString::new(key);
    let val = dict.find(&k)?;
    let num = val.downcast::<CFNumber>()?;
    num.to_f64()
}

fn cf_dict_get_string(dict: &CFDictionary<CFString, CFType>, key: &str) -> Option<String> {
    let k = CFString::new(key);
    let val = dict.find(&k)?;
    let s = val.downcast::<CFString>()?;
    Some(s.to_string())
}

fn extract_cg_window_bounds(dict: &CFDictionary<CFString, CFType>) -> Option<(f64, f64, f64, f64)> {
    let bounds_key = CFString::new("kCGWindowBounds");
    let bounds_val = dict.find(&bounds_key)?;
    let bounds_untyped = bounds_val.downcast::<CFDictionary>()?;
    let bounds_dict: CFDictionary<CFString, CFType> =
        unsafe { TCFType::wrap_under_get_rule(bounds_untyped.as_concrete_TypeRef()) };
    let x = cf_dict_get_f64(&bounds_dict, "X").unwrap_or(0.0);
    let y = cf_dict_get_f64(&bounds_dict, "Y").unwrap_or(0.0);
    let w = cf_dict_get_f64(&bounds_dict, "Width").unwrap_or(0.0);
    let h = cf_dict_get_f64(&bounds_dict, "Height").unwrap_or(0.0);
    if w < 200.0 || h < 200.0 {
        return None;
    }
    Some((x, y, w, h))
}

fn query_cg_window_by_id(win_id: u32) -> Option<(i32, f64, f64, f64, f64)> {
    let arr: CFArray = copy_window_info(kCGWindowListOptionIncludingWindow, win_id)?;
    let ptr = arr.get(0)?;
    let dict_ref = *ptr as CFDictionaryRef;
    if dict_ref.is_null() {
        return None;
    }
    let dict: CFDictionary<CFString, CFType> = unsafe { TCFType::wrap_under_get_rule(dict_ref) };
    let owner_pid = cf_dict_get_i64(&dict, "kCGWindowOwnerPID").unwrap_or(0) as i32;
    if owner_pid <= 0 {
        return None;
    }
    let (x, y, w, h) = extract_cg_window_bounds(&dict)?;
    Some((owner_pid, x, y, w, h))
}

/// Pure CoreGraphics window search (thread-safe: never touches AppKit/NSWorkspace).
fn find_target_window_cg(
    target_exe: &str,
    known_pids: Option<&HashSet<i32>>,
) -> Option<(u32, i32, f64, f64, f64, f64)> {
    let arr: CFArray = copy_window_info(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
        kCGNullWindowID,
    )?;

    let targets: Vec<String> = target_exe
        .split(',')
        .map(|s| s.trim().trim_end_matches(".exe").to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let own_pid = std::process::id() as i32;
    let mut best: Option<(u32, i32, f64, f64, f64, f64, f64)> = None;

    for i in 0..arr.len() {
        let Some(ptr) = arr.get(i) else {
            continue;
        };
        let dict_ref = *ptr as CFDictionaryRef;
        if dict_ref.is_null() {
            continue;
        }
        let dict: CFDictionary<CFString, CFType> =
            unsafe { TCFType::wrap_under_get_rule(dict_ref) };

        let layer = cf_dict_get_i64(&dict, "kCGWindowLayer").unwrap_or(-1);
        if layer != 0 {
            continue;
        }
        let win_id = cf_dict_get_i64(&dict, "kCGWindowNumber").unwrap_or(0) as u32;
        if win_id == 0 {
            continue;
        }
        let owner_pid = cf_dict_get_i64(&dict, "kCGWindowOwnerPID").unwrap_or(0) as i32;
        if owner_pid <= 0 || owner_pid == own_pid {
            continue;
        }
        let owner_name = cf_dict_get_string(&dict, "kCGWindowOwnerName")
            .unwrap_or_default()
            .to_ascii_lowercase();

        let pid_match = known_pids.is_some_and(|p| p.contains(&owner_pid))
            || targets.iter().any(|t| {
                owner_name == *t || (t.contains("roblox") && owner_name.contains("roblox"))
            })
            || (targets.is_empty() && owner_name.contains("roblox"));
        if !pid_match {
            continue;
        }

        let Some((x, y, w, h)) = extract_cg_window_bounds(&dict) else {
            continue;
        };
        let area = w * h;
        if best.map(|b| area > b.6).unwrap_or(true) {
            best = Some((win_id, owner_pid, x, y, w, h, area));
        }
    }

    best.map(|(wid, pid, x, y, w, h, _)| (wid, pid, x, y, w, h))
}

pub struct OverlayPlatform {
    ns_window: Option<isize>,
    pub own_hwnd_shared: Arc<AtomicIsize>,
    overlay_shown_shared: Arc<AtomicBool>,
    only_when_active_shared: Arc<AtomicBool>,
    target_exe_shared: Arc<Mutex<String>>,
    overlay_bounds_cg_shared: Arc<Mutex<(f64, f64, f64, f64)>>,
    game_pid: Option<i32>,
    game_win_id: Option<u32>,
    last_target_scan: Instant,
    last_transparent: Option<bool>,
    last_visible: Option<bool>,
    last_pos: Option<(i32, i32)>,
    last_window_size_pt: Option<(i32, i32)>,
    last_fg_true: Option<Instant>,
    slash_was_down: bool,
    lbutton_was_down: bool,
}

impl OverlayPlatform {
    pub fn new(ctx: egui::Context, target_exe: String, only_when_game_active: bool) -> Self {
        let own_hwnd_shared = Arc::new(AtomicIsize::new(0));
        let overlay_shown_shared = Arc::new(AtomicBool::new(true));
        let only_when_active_shared = Arc::new(AtomicBool::new(only_when_game_active));
        let target_exe_shared = Arc::new(Mutex::new(target_exe));
        let overlay_bounds_cg_shared = Arc::new(Mutex::new((0.0, 0.0, 500.0, 550.0)));

        let w_shown = Arc::clone(&overlay_shown_shared);
        let w_only = Arc::clone(&only_when_active_shared);
        let w_exe = Arc::clone(&target_exe_shared);
        let w_bounds = Arc::clone(&overlay_bounds_cg_shared);
        std::thread::Builder::new()
            .name("chatoverlay-macos-watcher".to_string())
            .spawn(move || {
                visibility_watcher_loop(ctx, w_shown, w_only, w_exe, w_bounds);
            })
            .expect("Failed to spawn macOS window watcher");

        Self {
            ns_window: None,
            own_hwnd_shared,
            overlay_shown_shared,
            only_when_active_shared,
            target_exe_shared,
            overlay_bounds_cg_shared,
            game_pid: None,
            game_win_id: None,
            last_target_scan: Instant::now() - Duration::from_secs(5),
            last_transparent: None,
            last_visible: None,
            last_pos: None,
            last_window_size_pt: None,
            last_fg_true: None,
            slash_was_down: false,
            lbutton_was_down: false,
        }
    }

    pub fn attach_creation_context(&mut self, cc: &eframe::CreationContext<'_>) {
        let Ok(handle) = cc.window_handle() else {
            tracing::warn!("macOS: eframe CreationContext has no window_handle");
            return;
        };
        if let RawWindowHandle::AppKit(appkit) = handle.as_raw() {
            let ns_view = appkit.ns_view.as_ptr() as *mut AnyObject;
            if ns_view.is_null() {
                return;
            }
            autoreleasepool(|_| unsafe {
                let ns_win: *mut AnyObject = msg_send![ns_view, window];
                if ns_win.is_null() {
                    return;
                }
                let _: *mut AnyObject = msg_send![ns_win, retain];
                self.configure_ns_window(ns_win);
                self.ns_window = Some(ns_win as isize);
                self.own_hwnd_shared.store(ns_win as isize, Ordering::SeqCst);
                tracing::info!(
                    ns_window = ns_win as usize,
                    ax_trusted = AXIsProcessTrusted(),
                    listen_access = CGPreflightListenEventAccess(),
                    "macOS NSWindow overlay initialized"
                );
            });
        }
    }

    unsafe fn configure_ns_window(&mut self, ns_win: *mut AnyObject) {
        let clear_color: *mut AnyObject = msg_send![class!(NSColor), clearColor];
        let _: () = msg_send![ns_win, setOpaque: false];
        let _: () = msg_send![ns_win, setBackgroundColor: clear_color];
        let _: () = msg_send![ns_win, setHasShadow: false];
        let _: () = msg_send![ns_win, setLevel: NS_POPUP_MENU_WINDOW_LEVEL];
        let behavior = NS_WINDOW_COLLECTION_BEHAVIOR_CAN_JOIN_ALL_SPACES
            | NS_WINDOW_COLLECTION_BEHAVIOR_STATIONARY
            | NS_WINDOW_COLLECTION_BEHAVIOR_IGNORES_CYCLE
            | NS_WINDOW_COLLECTION_BEHAVIOR_FULLSCREEN_AUXILIARY;
        let _: () = msg_send![ns_win, setCollectionBehavior: behavior];
        let _: () = msg_send![ns_win, setIgnoresMouseEvents: true];
        self.last_transparent = Some(true);
    }

    fn backing_scale(&self) -> f64 {
        let Some(raw) = self.ns_window else {
            return 1.0;
        };
        autoreleasepool(|_| unsafe {
            let scale: f64 = msg_send![raw as *mut AnyObject, backingScaleFactor];
            if (0.5..=4.0).contains(&scale) {
                scale
            } else {
                1.0
            }
        })
    }

    #[cfg(test)]
    pub fn mock() -> Self {
        Self {
            ns_window: None,
            own_hwnd_shared: Arc::new(AtomicIsize::new(0)),
            overlay_shown_shared: Arc::new(AtomicBool::new(true)),
            only_when_active_shared: Arc::new(AtomicBool::new(false)),
            target_exe_shared: Arc::new(Mutex::new(String::new())),
            overlay_bounds_cg_shared: Arc::new(Mutex::new((0.0, 0.0, 500.0, 550.0))),
            game_pid: None,
            game_win_id: None,
            last_target_scan: Instant::now(),
            last_transparent: None,
            last_visible: None,
            last_pos: None,
            last_window_size_pt: None,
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
        let scale = self.backing_scale();
        if target_exe.trim().is_empty() {
            let h = primary_screen_height_pt();
            let w = (h * 16.0 / 9.0).round();
            return TargetWindowState {
                running_and_visible: true,
                foreground: true,
                left: 0,
                top: 0,
                width: (w * scale).round() as i32,
                height: (h * scale).round() as i32,
            };
        }

        let live = if let Some(wid) = self.game_win_id {
            query_cg_window_by_id(wid).map(|(pid, x, y, w, h)| (wid, pid, x, y, w, h))
        } else {
            None
        };

        let resolved = if live.is_some() {
            live
        } else if self.last_target_scan.elapsed() >= Duration::from_millis(400) {
            self.last_target_scan = Instant::now();
            let pids = running_roblox_pids(target_exe.trim());
            find_target_window_cg(target_exe.trim(), Some(&pids))
        } else {
            None
        };

        let Some((win_id, game_pid, x, y, w, h)) = resolved else {
            self.game_win_id = None;
            self.game_pid = None;
            return TargetWindowState::default();
        };

        self.game_win_id = Some(win_id);
        self.game_pid = Some(game_pid);
        let fg_pid = frontmost_app_pid();
        let own_pid = std::process::id() as i32;
        let raw_fg = fg_pid == Some(game_pid) || fg_pid == Some(own_pid);
        let is_fg = if raw_fg {
            self.last_fg_true = Some(Instant::now());
            true
        } else if fg_pid.is_none() {
            self.last_fg_true
                .map(|t| t.elapsed() < Duration::from_millis(300))
                .unwrap_or(false)
        } else {
            false
        };

        TargetWindowState {
            running_and_visible: true,
            foreground: is_fg,
            left: (x * scale).round() as i32,
            top: (y * scale).round() as i32,
            width: (w * scale).round() as i32,
            height: (h * scale).round() as i32,
        }
    }

    pub fn is_own_window_foreground(&self) -> bool {
        frontmost_app_pid() == Some(std::process::id() as i32)
    }

    pub fn is_target_process_running(&self, target_exe: &str) -> bool {
        if target_exe.trim().is_empty() {
            return true;
        }
        !running_roblox_pids(target_exe).is_empty()
    }

    pub fn is_target_game_foreground(&self, target_exe: &str) -> bool {
        if target_exe.trim().is_empty() {
            return self.is_own_window_foreground();
        }
        match (self.game_pid, frontmost_app_pid()) {
            (Some(g), Some(fg)) => g == fg,
            _ => false,
        }
    }

    pub fn sync_lbutton_state(&mut self) {
        self.lbutton_was_down =
            unsafe { CGEventSourceButtonState(CG_EVENT_SOURCE_COMBINED_SESSION_STATE, 0) };
    }

    pub fn poll_left_click_outside(&mut self, pointer_over_ui: bool) -> bool {
        let down = unsafe { CGEventSourceButtonState(CG_EVENT_SOURCE_COMBINED_SESSION_STATE, 0) };
        let rising = down && !self.lbutton_was_down;
        self.lbutton_was_down = down;
        rising && !pointer_over_ui
    }

    pub fn return_focus_to_game(&mut self) {
        if let Some(raw) = self.ns_window {
            autoreleasepool(|_| unsafe {
                let ns_win = raw as *mut AnyObject;
                let _: () = msg_send![ns_win, setIgnoresMouseEvents: true];
            });
            self.last_transparent = Some(true);
        }
        if let Some(pid) = self.game_pid {
            autoreleasepool(|_| unsafe {
                let app: *mut AnyObject = msg_send![
                    class!(NSRunningApplication),
                    runningApplicationWithProcessIdentifier: pid
                ];
                if !app.is_null() {
                    let _: bool = msg_send![
                        app,
                        activateWithOptions: NS_APPLICATION_ACTIVATE_IGNORING_OTHER_APPS
                    ];
                }
            });
        }
    }

    pub fn force_topmost_refresh(&mut self) {
        if let Some(raw) = self.ns_window {
            autoreleasepool(|_| unsafe {
                let ns_win = raw as *mut AnyObject;
                let _: () = msg_send![ns_win, setLevel: NS_POPUP_MENU_WINDOW_LEVEL];
                let _: () = msg_send![ns_win, orderFrontRegardless];
            });
        }
    }

    pub fn set_overlay_visible_and_anchor(&mut self, visible: bool, anchor_xy: Option<(i32, i32)>) {
        self.overlay_shown_shared.store(visible, Ordering::Relaxed);
        let Some(raw) = self.ns_window else {
            return;
        };
        let ns_win = raw as *mut AnyObject;

        autoreleasepool(|_| unsafe {
            if self.last_visible != Some(visible) {
                self.last_visible = Some(visible);
                let alpha: f64 = if visible { 1.0 } else { 0.0 };
                let _: () = msg_send![ns_win, setAlphaValue: alpha];
                if visible {
                    let _: () = msg_send![ns_win, setLevel: NS_POPUP_MENU_WINDOW_LEVEL];
                    let _: () = msg_send![ns_win, orderFrontRegardless];
                } else {
                    let _: () = msg_send![ns_win, setIgnoresMouseEvents: true];
                    self.last_transparent = Some(true);
                }
            }

            let frame: MacRect = msg_send![ns_win, frame];
            let cur_size_pt = (frame.size.width.round() as i32, frame.size.height.round() as i32);
            let resized = self.last_window_size_pt != Some(cur_size_pt);
            self.last_window_size_pt = Some(cur_size_pt);

            let screen_h = primary_screen_height_pt();
            if visible {
                if let Some((x_px, y_px)) = anchor_xy {
                    if self.last_pos != Some((x_px, y_px)) || resized {
                        let scale = self.backing_scale();
                        let x_pt = x_px as f64 / scale;
                        let y_top_pt = y_px as f64 / scale;
                        let pt = MacPoint {
                            x: x_pt,
                            y: screen_h - y_top_pt,
                        };
                        let _: () = msg_send![ns_win, setFrameTopLeftPoint: pt];
                        self.last_pos = Some((x_px, y_px));
                    }
                }
            }

            let updated_frame: MacRect = msg_send![ns_win, frame];
            let top_cg = screen_h - (updated_frame.origin.y + updated_frame.size.height);
            if let Ok(mut b) = self.overlay_bounds_cg_shared.lock() {
                *b = (
                    updated_frame.origin.x,
                    top_cg,
                    updated_frame.size.width,
                    updated_frame.size.height,
                );
            }
        });
    }

    pub fn cursor_logical_pos(&self, _pixels_per_point: f32) -> Option<egui::Pos2> {
        let raw = self.ns_window?;
        autoreleasepool(|_| unsafe {
            let mouse: MacPoint = msg_send![class!(NSEvent), mouseLocation];
            let frame: MacRect = msg_send![raw as *mut AnyObject, frame];
            let lx = (mouse.x - frame.origin.x) as f32;
            let ly = ((frame.origin.y + frame.size.height) - mouse.y) as f32;
            Some(egui::pos2(lx, ly))
        })
    }

    pub fn update_hit_test(
        &mut self,
        click_rects: &[egui::Rect],
        hover_rects: &[egui::Rect],
        pixels_per_point: f32,
        _allow_keyboard_focus: bool,
    ) -> (bool, bool) {
        let Some(pos) = self.cursor_logical_pos(pixels_per_point) else {
            return (false, false);
        };
        let pointer_over_click = click_rects.iter().any(|r| r.contains(pos));
        let pointer_over_hover = pointer_over_click || hover_rects.iter().any(|r| r.contains(pos));
        let want_transparent = !pointer_over_click;

        if self.last_transparent != Some(want_transparent) {
            if let Some(raw) = self.ns_window {
                autoreleasepool(|_| unsafe {
                    let _: () =
                        msg_send![raw as *mut AnyObject, setIgnoresMouseEvents: want_transparent];
                });
            }
            self.last_transparent = Some(want_transparent);
        }

        (pointer_over_click, pointer_over_hover)
    }

    pub fn focus_overlay(&mut self) {
        let Some(raw) = self.ns_window else {
            return;
        };
        autoreleasepool(|_| unsafe {
            let ns_win = raw as *mut AnyObject;
            let _: () = msg_send![ns_win, setIgnoresMouseEvents: false];
            let curr: *mut AnyObject = msg_send![class!(NSRunningApplication), currentApplication];
            if !curr.is_null() {
                let _: bool = msg_send![
                    curr,
                    activateWithOptions: NS_APPLICATION_ACTIVATE_IGNORING_OTHER_APPS
                ];
            }
            let _: () = msg_send![ns_win, makeKeyAndOrderFront: std::ptr::null_mut::<AnyObject>()];
        });
        self.last_transparent = Some(false);
    }

    pub fn poll_open_hotkey(&mut self, allow_bare_slash: bool, game_is_fg: bool) -> bool {
        if !game_is_fg || !allow_bare_slash {
            self.slash_was_down = false;
            return false;
        }
        unsafe {
            let flags = CGEventSourceFlagsState(CG_EVENT_SOURCE_COMBINED_SESSION_STATE);
            let blocked_mod = (flags
                & (CG_EVENT_FLAG_CONTROL_MASK
                    | CG_EVENT_FLAG_ALTERNATE_MASK
                    | CG_EVENT_FLAG_COMMAND_MASK))
                != 0;
            if blocked_mod {
                self.slash_was_down = false;
                return false;
            }
            let slash_down =
                CGEventSourceKeyState(CG_EVENT_SOURCE_COMBINED_SESSION_STATE, CG_VK_ANSI_SLASH);
            let rising = slash_down && !self.slash_was_down;
            self.slash_was_down = slash_down;
            rising
        }
    }
}

impl Drop for OverlayPlatform {
    fn drop(&mut self) {
        if let Some(raw) = self.ns_window.take() {
            autoreleasepool(|_| unsafe {
                let _: () = msg_send![raw as *mut AnyObject, release];
            });
        }
    }
}

/// Pure CoreGraphics/std::fs background watcher (zero AppKit calls off the main thread).
fn visibility_watcher_loop(
    ctx: egui::Context,
    overlay_shown: Arc<AtomicBool>,
    only_when_active: Arc<AtomicBool>,
    target_exe_shared: Arc<Mutex<String>>,
    overlay_bounds_cg_shared: Arc<Mutex<(f64, f64, f64, f64)>>,
) {
    let paths = discover_roblox_paths();
    let mut last_log_sig = snapshot_watch_sig(&paths);
    let mut last_log_check = Instant::now();
    let mut last_target_present = false;
    let mut last_cursor_inside = false;
    let mut last_cursor_pos = (-1.0_f64, -1.0_f64);
    let mut last_hotkey = false;

    loop {
        std::thread::sleep(Duration::from_millis(45));
        let mut wake = false;

        if last_log_check.elapsed() >= Duration::from_millis(450) {
            last_log_check = Instant::now();
            let sig = snapshot_watch_sig(&paths);
            if sig != last_log_sig {
                last_log_sig = sig;
                wake = true;
            }
        }

        if only_when_active.load(Ordering::Relaxed) {
            let exe = target_exe_shared
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            let is_vis = overlay_shown.load(Ordering::Relaxed);
            let found = find_target_window_cg(exe.trim(), None).is_some();
            if found != last_target_present || (found && !is_vis) || (!found && is_vis) {
                last_target_present = found;
                wake = true;
            }
        }

        if overlay_shown.load(Ordering::Relaxed) {
            if let Some((mx, my)) = current_cg_mouse_location() {
                if let Ok(b) = overlay_bounds_cg_shared.lock() {
                    let inside = mx >= b.0 && mx <= b.0 + b.2 && my >= b.1 && my <= b.1 + b.3;
                    let moved = (mx - last_cursor_pos.0).abs() > 0.5
                        || (my - last_cursor_pos.1).abs() > 0.5;
                    if inside != last_cursor_inside || (inside && moved) {
                        wake = true;
                    }
                    last_cursor_inside = inside;
                    last_cursor_pos = (mx, my);
                }
            }
        } else {
            last_cursor_inside = false;
        }

        let slash = unsafe {
            CGEventSourceKeyState(CG_EVENT_SOURCE_COMBINED_SESSION_STATE, CG_VK_ANSI_SLASH)
        };
        if slash && !last_hotkey {
            wake = true;
        }
        last_hotkey = slash;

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
        .or_else(|| paths.extra_app_storage_paths.iter().find(|p| p.is_file()).map(PathBuf::as_path));
    let app_mtime = resolved_storage
        .and_then(|p| std::fs::metadata(p).ok())
        .and_then(|m| m.modified().ok());
    let resolved_logs = paths
        .logs_dir
        .as_deref()
        .filter(|d| d.is_dir())
        .or_else(|| paths.extra_log_dirs.iter().find(|d| d.is_dir()).map(PathBuf::as_path));
    let best_log = resolved_logs.and_then(crate::game_adapter::latest_player_log_info);
    (
        best_log.as_ref().map(|(p, _, _)| p.clone()),
        best_log.as_ref().map(|(_, t, _)| *t),
        best_log.map(|(_, _, l)| l).unwrap_or(0),
        app_mtime,
    )
}

#[derive(Clone)]
struct TrayTargetIvars {
    tx: mpsc::Sender<TrayAction>,
    ctx: egui::Context,
}

declare_class!(
    struct ChatOverlayTrayTarget;

    unsafe impl ClassType for ChatOverlayTrayTarget {
        type Super = NSObject;
        type Mutability = mutability::InteriorMutable;
        const NAME: &'static str = "ChatOverlayTrayTarget";
    }

    impl DeclaredClass for ChatOverlayTrayTarget {
        type Ivars = TrayTargetIvars;
    }

    unsafe impl ChatOverlayTrayTarget {
        #[method_id(initWithSender:ctx:)]
        fn init_with(
            this: Allocated<Self>,
            tx: *mut c_void,
            ctx: *mut c_void,
        ) -> Option<Retained<Self>> {
            let sender = unsafe { Box::from_raw(tx as *mut mpsc::Sender<TrayAction>) };
            let egui_ctx = unsafe { Box::from_raw(ctx as *mut egui::Context) };
            let this = this.set_ivars(TrayTargetIvars {
                tx: *sender,
                ctx: *egui_ctx,
            });
            unsafe { msg_send_id![super(this), init] }
        }

        #[method(toggleChat:)]
        fn toggle_chat(&self, _sender: *mut AnyObject) {
            let _ = self.ivars().tx.send(TrayAction::ToggleChat);
            self.ivars().ctx.request_repaint();
        }

        #[method(openSettings:)]
        fn open_settings(&self, _sender: *mut AnyObject) {
            let _ = self.ivars().tx.send(TrayAction::OpenSettings);
            self.ivars().ctx.request_repaint();
        }

        #[method(openLog:)]
        fn open_log(&self, _sender: *mut AnyObject) {
            let _ = self.ivars().tx.send(TrayAction::OpenLog);
            self.ivars().ctx.request_repaint();
        }

        #[method(quitApp:)]
        fn quit_app(&self, _sender: *mut AnyObject) {
            let _ = self.ivars().tx.send(TrayAction::Quit);
            self.ivars().ctx.request_repaint();
        }
    }
);

pub struct TrayHandle {
    rx: mpsc::Receiver<TrayAction>,
    status_item: Option<isize>,
    _target: Option<Retained<ChatOverlayTrayTarget>>,
}

impl TrayHandle {
    pub fn spawn(ctx: egui::Context, _own_overlay_hwnd: Arc<AtomicIsize>) -> Self {
        let (tx, rx) = mpsc::channel();
        autoreleasepool(|_| unsafe {
            let bar: *mut AnyObject = msg_send![class!(NSStatusBar), systemStatusBar];
            if bar.is_null() {
                return Self {
                    rx,
                    status_item: None,
                    _target: None,
                };
            }
            let item: *mut AnyObject = msg_send![bar, statusItemWithLength: -1.0_f64];
            if item.is_null() {
                return Self {
                    rx,
                    status_item: None,
                    _target: None,
                };
            }
            let _: *mut AnyObject = msg_send![item, retain];

            let btn: *mut AnyObject = msg_send![item, button];
            if !btn.is_null() {
                const TRAY_ICON_PNG: &[u8] = include_bytes!("../../../assets/logo/app-icon-32.png");
                let mut set_img = false;
                let data: *mut AnyObject = msg_send![
                    class!(NSData),
                    dataWithBytes: TRAY_ICON_PNG.as_ptr() as *const c_void
                    length: TRAY_ICON_PNG.len()
                ];
                if !data.is_null() {
                    let img: *mut AnyObject = msg_send![class!(NSImage), alloc];
                    let img: *mut AnyObject = msg_send![img, initWithData: data];
                    if !img.is_null() {
                        let _: () = msg_send![img, setSize: MacSize { width: 18.0, height: 18.0 }];
                        let _: () = msg_send![img, setTemplate: Bool::NO];
                        let _: () = msg_send![btn, setImage: img];
                        let _: () = msg_send![img, release];
                        set_img = true;
                    }
                }
                if !set_img {
                    let title = nsstring("💬");
                    let _: () = msg_send![btn, setTitle: title];
                }
                let tip = nsstring("ChatOverlay");
                let _: () = msg_send![btn, setToolTip: tip];
            }

            let alloc = ChatOverlayTrayTarget::alloc();
            let target: Option<Retained<ChatOverlayTrayTarget>> = if !Allocated::as_ptr(&alloc).is_null() {
                let tx_ptr = Box::into_raw(Box::new(tx)) as *mut c_void;
                let ctx_ptr = Box::into_raw(Box::new(ctx)) as *mut c_void;
                msg_send_id![
                    alloc,
                    initWithSender: tx_ptr
                    ctx: ctx_ptr
                ]
            } else {
                None
            };

            if let Some(ref tgt) = target {
                let menu: *mut AnyObject = msg_send![class!(NSMenu), alloc];
                let menu: *mut AnyObject = msg_send![menu, init];
                let target_ptr: *const ChatOverlayTrayTarget = Retained::as_ptr(tgt);

                let add_item =
                    |title_ru: &'static str,
                     title_en: &'static str,
                     action_sel: objc2::runtime::Sel| {
                    let title = nsstring(crate::i18n::t(title_ru, title_en));
                    let key_eq = nsstring("");
                    let mi: *mut AnyObject = msg_send![class!(NSMenuItem), alloc];
                    let mi: *mut AnyObject = msg_send![
                        mi,
                        initWithTitle: title,
                        action: action_sel,
                        keyEquivalent: key_eq
                    ];
                    let _: () = msg_send![mi, setTarget: target_ptr];
                    let _: () = msg_send![menu, addItem: mi];
                    let _: () = msg_send![mi, release];
                };

                add_item("Открыть / скрыть чат", "Open / Hide Chat", sel!(toggleChat:));
                add_item("Настройки", "Settings", sel!(openSettings:));
                let sep1: *mut AnyObject = msg_send![class!(NSMenuItem), separatorItem];
                let _: () = msg_send![menu, addItem: sep1];
                add_item("Открыть ChatOverlay.log", "Open ChatOverlay.log", sel!(openLog:));
                let sep2: *mut AnyObject = msg_send![class!(NSMenuItem), separatorItem];
                let _: () = msg_send![menu, addItem: sep2];
                add_item("Выход (закрыть ChatOverlay)", "Exit ChatOverlay", sel!(quitApp:));

                let _: () = msg_send![item, setMenu: menu];
                let _: () = msg_send![menu, release];
            }

            Self {
                rx,
                status_item: Some(item as isize),
                _target: target,
            }
        })
    }

    pub fn try_recv(&self) -> Option<TrayAction> {
        self.rx.try_recv().ok()
    }

    pub fn cleanup_now(&self) {
        if let Some(raw) = self.status_item {
            autoreleasepool(|_| unsafe {
                let bar: *mut AnyObject = msg_send![class!(NSStatusBar), systemStatusBar];
                if !bar.is_null() {
                    let _: () = msg_send![bar, removeStatusItem: raw as *mut AnyObject];
                }
            });
        }
    }

    #[cfg(test)]
    pub fn mock() -> Self {
        let (_tx, rx) = mpsc::channel();
        Self {
            rx,
            status_item: None,
            _target: None,
        }
    }
}

impl Drop for TrayHandle {
    fn drop(&mut self) {
        self.cleanup_now();
        if let Some(raw) = self.status_item.take() {
            autoreleasepool(|_| unsafe {
                let _: () = msg_send![raw as *mut AnyObject, release];
            });
        }
    }
}

pub fn list_roblox_processes() -> Vec<(u32, String)> {
    let mut out = Vec::new();
    autoreleasepool(|_| unsafe {
        let ws: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        if ws.is_null() {
            return;
        }
        let apps: *mut AnyObject = msg_send![ws, runningApplications];
        if apps.is_null() {
            return;
        }
        let count: usize = msg_send![apps, count];
        for i in 0..count {
            let app: *mut AnyObject = msg_send![apps, objectAtIndex: i];
            if app.is_null() {
                continue;
            }
            let pid: i32 = msg_send![app, processIdentifier];
            if pid <= 0 {
                continue;
            }
            let name = nsstring_to_rust(msg_send![app, localizedName]).unwrap_or_default();
            let bundle = nsstring_to_rust(msg_send![app, bundleIdentifier]).unwrap_or_default();
            let low_name = name.to_ascii_lowercase();
            let low_bundle = bundle.to_ascii_lowercase();
            if low_name.contains("roblox") || low_bundle.contains("roblox") {
                out.push((pid as u32, if name.is_empty() { bundle } else { name }));
            }
        }
    });
    out
}

pub fn read_machine_identifiers() -> (Option<String>, Option<String>) {
    let out = Command::new("/usr/sbin/ioreg")
        .args(["-rd1", "-c", "IOPlatformExpertDevice"])
        .output();
    if let Ok(res) = out {
        if res.status.success() {
            let txt = String::from_utf8_lossy(&res.stdout);
            for line in txt.lines() {
                if line.contains("IOPlatformUUID") {
                    if let Some((_, rhs)) = line.split_once('=') {
                        let uuid = rhs.trim().trim_matches('"').trim();
                        if !uuid.is_empty() {
                            return (Some(uuid.to_string()), Some("macos-io".to_string()));
                        }
                    }
                }
            }
        }
    }
    (None, None)
}

pub fn detect_system_lang() -> Lang {
    if let Ok(out) = Command::new("/usr/bin/defaults")
        .args(["read", "-g", "AppleLanguages"])
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
            for line in s.lines() {
                let cleaned = line.trim().trim_matches(|c| matches!(c, '(' | ')' | '"' | ',' | ' '));
                if cleaned.is_empty() {
                    continue;
                }
                if cleaned.starts_with("ru")
                    || cleaned.starts_with("uk")
                    || cleaned.starts_with("be")
                    || cleaned.starts_with("kk")
                {
                    return Lang::Ru;
                }
                if cleaned.starts_with("en") {
                    return Lang::En;
                }
                return Lang::En;
            }
        }
    }
    if let Ok(val) = std::env::var("LANG") {
        let lower = val.to_ascii_lowercase();
        if lower.starts_with("ru") || lower.starts_with("uk") || lower.starts_with("be") || lower.starts_with("kk") {
            return Lang::Ru;
        }
        if lower.starts_with("en") {
            return Lang::En;
        }
    }
    Lang::En
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "HOME is not set".to_string())?;
    let launch_agents = home.join("Library").join("LaunchAgents");
    let plist_path = launch_agents.join("online.chatoverlay.client.plist");
    if !enabled {
        if plist_path.exists() {
            std::fs::remove_file(&plist_path)
                .map_err(|e| format!("Failed to remove LaunchAgent plist: {e}"))?;
        }
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    std::fs::create_dir_all(&launch_agents)
        .map_err(|e| format!("Failed to create LaunchAgents dir: {e}"))?;
    let exe_esc = xml_escape(&exe.display().to_string());
    let plist = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
           <key>Label</key><string>online.chatoverlay.client</string>\n\
           <key>ProgramArguments</key><array><string>{exe_esc}</string></array>\n\
           <key>RunAtLoad</key><true/>\n\
         </dict>\n\
         </plist>\n"
    );
    std::fs::write(&plist_path, plist).map_err(|e| format!("Failed to write plist: {e}"))?;
    Ok(())
}

pub fn open_external_url_native(url: &str) {
    let _ = Command::new("/usr/bin/open").arg(url).spawn();
}

pub fn open_log_file_with_system_viewer(path: &Path) {
    let _ = Command::new("/usr/bin/open").arg(path).spawn();
}

pub fn show_fatal_startup_dialog(message: &str) {
    let header = CFString::new(crate::i18n::t(
        "ChatOverlay — ошибка запуска",
        "ChatOverlay — Startup Error",
    ));
    let body = CFString::new(message);
    let ok_btn = CFString::new("OK");
    let mut flags: usize = 0;
    unsafe {
        CFUserNotificationDisplayAlert(
            0.0,
            0,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            header.as_concrete_TypeRef() as *const c_void,
            body.as_concrete_TypeRef() as *const c_void,
            ok_btn.as_concrete_TypeRef() as *const c_void,
            std::ptr::null(),
            std::ptr::null(),
            &mut flags,
        );
    }
}

pub fn default_target_process_name() -> &'static str {
    "RobloxPlayer,Roblox"
}

pub fn discover_roblox_paths() -> RobloxPaths {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return RobloxPaths::default();
    };
    let lib = home.join("Library");
    let logs_primary = lib.join("Logs").join("Roblox");
    let logs_container = lib
        .join("Containers")
        .join("com.roblox.RobloxPlayer")
        .join("Data")
        .join("Library")
        .join("Logs")
        .join("Roblox");

    let app_primary = lib
        .join("Application Support")
        .join("Roblox")
        .join("LocalStorage")
        .join("appStorage.json");
    let app_roblox_direct = lib
        .join("Roblox")
        .join("LocalStorage")
        .join("appStorage.json");
    let app_container = lib
        .join("Containers")
        .join("com.roblox.RobloxPlayer")
        .join("Data")
        .join("Library")
        .join("Application Support")
        .join("Roblox")
        .join("LocalStorage")
        .join("appStorage.json");
    let app_container_roblox = lib
        .join("Containers")
        .join("com.roblox.RobloxPlayer")
        .join("Data")
        .join("Library")
        .join("Roblox")
        .join("LocalStorage")
        .join("appStorage.json");

    let logs_dir = if logs_primary.is_dir() {
        Some(logs_primary.clone())
    } else if logs_container.is_dir() {
        Some(logs_container.clone())
    } else {
        Some(logs_primary.clone())
    };

    let candidates = [
        &app_primary,
        &app_roblox_direct,
        &app_container,
        &app_container_roblox,
    ];
    let app_storage_path = candidates
        .iter()
        .find(|p| p.is_file())
        .map(|p| (*p).clone())
        .or_else(|| Some(app_primary.clone()));

    RobloxPaths {
        logs_dir,
        app_storage_path,
        extra_log_dirs: vec![logs_primary, logs_container],
        extra_app_storage_paths: vec![
            app_primary,
            app_roblox_direct,
            app_container,
            app_container_roblox,
        ],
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
    if let Some(tmp) = std::env::var_os("TMPDIR").map(PathBuf::from) {
        if tmp != Path::new("/tmp") {
            bases.push(tmp);
        }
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
    let current_exe = std::env::current_exe()
        .map_err(|e| format!("Failed to locate current executable: {e}"))?;
    // Inside an ad-hoc signed .app bundle, replacing only Contents/MacOS/ChatOverlay breaks codesign & TCC permissions.
    if current_exe.to_string_lossy().contains(".app/Contents/MacOS/") {
        return Err(crate::i18n::t(
            "На macOS скачайте новую версию вручную с сайта https://chatoverlay.online",
            "On macOS, please download the latest version manually from https://chatoverlay.online",
        )
        .to_string());
    }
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
    true
}

pub fn platform_notice() -> Option<&'static str> {
    let ax = unsafe { AXIsProcessTrusted() };
    let listen = unsafe { CGPreflightListenEventAccess() };
    if !ax || !listen {
        Some(crate::i18n::t(
            "macOS: выдайте права «Универсальный доступ» и «Мониторинг ввода» в Настройках для клавиши /",
            "macOS: grant Accessibility & Input Monitoring in System Settings for the / hotkey",
        ))
    } else {
        None
    }
}
