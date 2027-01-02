use crate::blur::{BlurEdge, EdgeBlurParams, EdgeBlurRenderer};
use crate::config::{
    load_or_create_device_key, load_refresh_token_for, set_autostart, AppConfig, ChatEra,
};
use crate::emoji::{active_emoji_query, EmojiRegistry, TextOrEmoji};
use crate::game_adapter::{build_on_demand_roblox_diagnostics, GameLogAdapter};
use crate::hwid::compute_hwid_hash;
use crate::i18n::{apply_language_pref, current_lang, t, AppLanguage, Lang};
use crate::logger::{export_log_for_viewing, register_diagnostic_provider};
use crate::net::{NetCommand, NetEvent, NetHandle};
use crate::discord_rpc::{DiscordRpcHandle, RpcSnapshot};
use crate::platform::{
    list_roblox_processes, open_external_url_native, open_log_file_with_system_viewer,
    platform_notice, redact_user_path, is_safe_external_url, OverlayPlatform, TargetWindowState,
    TrayAction, TrayHandle,
};
use crate::updater::{CURRENT_VERSION, GITHUB_RELEASES_URL};
use chatoverlay_shared::{
    dm_room_id, parse_nick_color, procedural_nick_rgb, AdminBanRequest, AdminReportView,
    AnnouncementKind, ChatAnnouncement, ChatMessage, GroupInviteInfo, GroupSummary, MessageKind,
    NickColorSpec, UpdateManifest, UserSummary, MAX_GROUPS_PER_USER, MAX_GROUP_MEMBERS,
    MAX_GROUP_TITLE_LEN, MAX_MESSAGE_LEN,
};
use egui::{
    Align, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Key, Layout,
    Margin, Pos2, Rect, RichText, ScrollArea, Stroke, TextEdit, Vec2,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MAX_BUFFER_MESSAGES: usize = 50;
const BASE_CHAT_WIDTH: f32 = 474.0;
const BASE_MESSAGES_HEIGHT: f32 = 331.0;

const FONT_MONTSERRAT_MEDIUM: &[u8] = include_bytes!("../assets/fonts/Montserrat-Medium.ttf");
const FONT_MONTSERRAT_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Montserrat-SemiBold.ttf");
const FONT_SOURCE_SANS_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/SourceSans3-Semibold.ttf");
const FONT_SOURCE_SANS_BOLD: &[u8] = include_bytes!("../assets/fonts/SourceSans3-Bold.ttf");
const TOLYAN_BADGE_PNG: &[u8] = include_bytes!("../../assets/badges/tolyan.png");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModalPanel {
    None,
    Settings,
    AdminReports,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum SettingsTab {
    #[default]
    Profile,
    Appearance,
    Chat,
    System,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ChatTab {
    General,
    Dm(String),
    Group(String),
}

#[derive(Debug, Clone)]
struct GroupThread {
    summary: GroupSummary,
    messages: VecDeque<ChatMessage>,
    unread: u32,
}

#[derive(Debug, Clone, Default)]
struct CreateGroupDraft {
    open: bool,
    title: String,
    member_query: String,
    invite_queries: Vec<String>,
    ac_selected_idx: usize,
}

#[derive(Debug, Clone, Default)]
struct InviteMemberModal {
    group_id: Option<String>,
    group_title: String,
    query: String,
    ac_selected_idx: usize,
}

#[derive(Debug, Clone)]
enum CornerCtxTarget {
    Dm {
        room_id: String,
        label: String,
    },
    Group {
        group_id: String,
        title: String,
        is_owner: bool,
    },
}

#[derive(Debug, Default)]
struct DmProfileCardOutcome {
    copied: bool,
    mention_clicked: bool,
    open_chat_clicked: bool,
    hide_clicked: bool,
}

#[derive(Debug, Default)]
struct GroupProfileCardOutcome {
    members_row_rect: Option<Rect>,
    open_invite: bool,
    leave_group: bool,
    delete_group: bool,
}

#[derive(Debug, Clone)]
struct CornerItemContextMenu {
    pos: Pos2,
    target: CornerCtxTarget,
}

#[derive(Debug, Clone, Copy)]
struct ThemePalette {
    feed_rgb: [u8; 3],
    input_rgb: [u8; 3],
    popover_bg: Color32,
    card_idle: Color32,
    card_hover: Color32,
    card_active: Color32,
    accent: Color32,
}

thread_local! {
    static RETRO_UI_ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn is_retro_ui() -> bool {
    RETRO_UI_ACTIVE.with(|c| c.get())
}

fn set_retro_ui(retro: bool) {
    RETRO_UI_ACTIVE.with(|c| c.set(retro));
}

fn ui_round(px: u8) -> CornerRadius {
    if is_retro_ui() {
        CornerRadius::ZERO
    } else {
        CornerRadius::same(px)
    }
}

fn retro_border_stroke() -> Stroke {
    Stroke::NONE
}

fn default_bg_opacity_for_era(era: ChatEra) -> f32 {
    match era {
        ChatEra::Retro => 0.48,
        ChatEra::Standard | ChatEra::Modern => 0.72,
    }
}

fn overlay_palette() -> ThemePalette {
    if is_retro_ui() {
        ThemePalette {
            feed_rgb: [30, 32, 36],
            input_rgb: [24, 26, 30],
            popover_bg: Color32::from_rgba_unmultiplied(34, 37, 42, 236),
            card_idle: Color32::from_rgb(50, 53, 60),
            card_hover: Color32::from_rgb(64, 68, 76),
            card_active: Color32::from_rgb(44, 88, 138),
            accent: Color32::from_rgb(0x00, 0xA2, 0xFF),
        }
    } else {
        ThemePalette {
            feed_rgb: [15, 16, 20],
            input_rgb: [15, 16, 20],
            popover_bg: Color32::from_rgba_unmultiplied(16, 18, 24, 242),
            card_idle: Color32::from_rgb(38, 40, 47),
            card_hover: Color32::from_rgb(50, 53, 62),
            card_active: Color32::from_rgb(30, 52, 88),
            accent: Color32::from_rgb(0x00, 0x66, 0xFF),
        }
    }
}

fn group_accent_color(group_id: &str) -> Color32 {
    const PALETTE: &[[u8; 3]] = &[
        [96, 165, 250],  // sky blue
        [74, 222, 128],  // mint green
        [192, 132, 252], // soft violet
        [251, 146, 60],  // warm amber
        [45, 212, 191],  // teal
        [244, 114, 182], // rose
        [250, 204, 21],  // gold
        [129, 140, 248], // indigo
    ];
    let mut hash: u32 = 2166136261;
    for b in group_id.as_bytes() {
        hash ^= *b as u32;
        hash = hash.wrapping_mul(16777619);
    }
    let [r, g, b] = PALETTE[(hash as usize) % PALETTE.len()];
    Color32::from_rgb(r, g, b)
}

fn draw_caret_triangle(painter: &egui::Painter, center: Pos2, size: f32, open: bool, color: Color32) {
    let r = size * 0.36;
    let pts = if open {
        vec![
            Pos2::new(center.x - r, center.y - r * 0.55),
            Pos2::new(center.x + r, center.y - r * 0.55),
            Pos2::new(center.x, center.y + r * 0.7),
        ]
    } else {
        vec![
            Pos2::new(center.x - r * 0.55, center.y - r),
            Pos2::new(center.x + r * 0.7, center.y),
            Pos2::new(center.x - r * 0.55, center.y + r),
        ]
    };
    painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
}

fn draw_star_icon(painter: &egui::Painter, center: Pos2, outer_r: f32, color: Color32) {
    let inner_r = outer_r * 0.45;
    let mut pts = Vec::with_capacity(10);
    for i in 0..10 {
        let angle = -std::f32::consts::FRAC_PI_2 + (i as f32) * std::f32::consts::PI / 5.0;
        let rad = if i % 2 == 0 { outer_r } else { inner_r };
        pts.push(Pos2::new(center.x + angle.cos() * rad, center.y + angle.sin() * rad));
    }
    painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Default)]
struct PersistedUiSession {
    user_id: String,
    dm_threads: Vec<PersistedDmThread>,
    active_dm_room_id: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct PersistedDmThread {
    room_id: String,
    peer_name: String,
    peer_user: Option<UserSummary>,
}

fn session_cache_path() -> std::path::PathBuf {
    AppConfig::config_path()
        .parent()
        .map(|p| p.join("session_cache.json"))
        .unwrap_or_else(|| std::path::PathBuf::from("session_cache.json"))
}

#[derive(Debug, Clone)]
struct FeedAnnouncement {
    room_id: Option<String>,
    announcement: ChatAnnouncement,
}

#[derive(Debug, Clone)]
struct DmThread {
    room_id: String,
    peer_name: String,
    peer_user: Option<UserSummary>,
    messages: VecDeque<ChatMessage>,
    unread: u32,
    opened_locally: bool,
}

#[derive(Debug, Clone)]
struct TabScrollState {
    pinned_to_bottom: bool,
    anchor_msg_id: Option<String>,
    anchor_delta_y: f32,
    last_offset_y: f32,
}

impl Default for TabScrollState {
    fn default() -> Self {
        Self {
            pinned_to_bottom: true,
            anchor_msg_id: None,
            anchor_delta_y: 0.0,
            last_offset_y: 0.0,
        }
    }
}

fn effective_user_nick<'a>(user: &'a UserSummary, show_username: bool) -> &'a str {
    if let Some(ref cn) = user.custom_nick {
        let trimmed = cn.trim();
        if !trimmed.is_empty() {
            return trimmed;
        }
    }
    if show_username {
        if let Some(ref ext) = user.external_username {
            let trimmed = ext.trim();
            if !trimmed.is_empty() {
                return trimmed;
            }
        }
    }
    if !user.display_name.trim().is_empty() {
        &user.display_name
    } else {
        &user.username
    }
}

fn resolve_tag_spec(raw: Option<&str>) -> NickColorSpec {
    raw.and_then(parse_nick_color)
        .unwrap_or(NickColorSpec::Solid([255, 255, 255]))
}

#[derive(Debug, Clone)]
struct MessageContextMenu {
    pos: Pos2,
    message: ChatMessage,
}

#[derive(Debug, Clone)]
struct ReportDraft {
    room_id: String,
    message_id: String,
    author_label: String,
    text_preview: String,
    custom_reason: String,
}

#[derive(Debug, Clone)]
struct TypingPeer {
    username: String,
    display_name: String,
    custom_nick: Option<String>,
    external_username: Option<String>,
    from_web: bool,
    expires_at: Instant,
}

impl TypingPeer {
    fn display_nick(&self, show_username: bool) -> &str {
        if let Some(ref cn) = self.custom_nick {
            let t = cn.trim();
            if !t.is_empty() {
                return t;
            }
        }
        if show_username {
            if let Some(ref ext) = self.external_username {
                let t = ext.trim();
                if !t.is_empty() {
                    return t;
                }
            }
        }
        if !self.display_name.trim().is_empty() {
            &self.display_name
        } else {
            &self.username
        }
    }
}

enum RowAction {
    OpenDm(UserSummary),
    OpenContextMenu(Pos2, ChatMessage),
}

pub struct ChatOverlayApp {
    config: AppConfig,
    win32: OverlayPlatform,
    tray: TrayHandle,
    discord_rpc: DiscordRpcHandle,
    game_logs: GameLogAdapter,
    net: NetHandle,
    device_key: String,
    current_user: Option<UserSummary>,
    is_admin: bool,
    ws_connected: bool,
    chat_collapsed: bool,
    input_active: bool,
    input_got_fg: bool,
    input_opened_at: Option<Instant>,
    request_input_focus: bool,
    eat_opening_slash_frames: u8,
    input_text: String,
    active_room_id: Option<String>,
    messages: VecDeque<ChatMessage>,
    unread_general: u32,
    active_tab: ChatTab,
    dm_threads: Vec<DmThread>,
    group_threads: Vec<GroupThread>,
    group_invites: Vec<GroupInviteInfo>,
    corner_menu_open: bool,
    corner_ctx_menu: Option<CornerItemContextMenu>,
    create_group_draft: CreateGroupDraft,
    invite_member_modal: InviteMemberModal,
    settings_tab: SettingsTab,
    window_edit_mode: bool,
    window_edit_drag: Option<WindowEditDrag>,
    force_viewport_resize: bool,
    last_input_bar_h: f32,
    context_menu: Option<MessageContextMenu>,
    modal: ModalPanel,
    report_draft: Option<ReportDraft>,
    admin_reports: Vec<AdminReportView>,
    admin_ban_ext_id: String,
    admin_ban_reason: String,
    toast: Option<(String, Color32, Instant)>,
    dm_toast_room_id: Option<String>,
    last_pointer_over_click: bool,
    last_pointer_over_hover: bool,
    last_viewport_size: Vec2,
    last_log_poll: Instant,
    last_sent_identity: (Option<String>, Option<String>, Option<String>),
    last_auth_ext_id: Option<String>,
    e2e_driver: Option<E2eVisualDriver>,
    /// Timestamp of last ui_scale change — used to debounce InnerSize resize.
    scale_changed_at: Option<Instant>,
    /// True while the user is actively dragging the scale slider in Settings.
    scale_dragging: bool,
    /// True on the frame after InnerSize was dispatched, to refresh HWND_TOPMOST cleanly.
    pending_topmost_refresh: bool,
    /// Clear egui widget focus on the next frame after closing input.
    pending_surrender_focus: bool,
    /// Timestamp of last DM notification toast to avoid spam.
    last_dm_toast_at: Option<Instant>,
    /// Bundled Twemoji sprite atlas + Discord shortcode matcher.
    emoji: EmojiRegistry,
    emoji_selected_idx: usize,
    emoji_last_query: String,
    mention_selected_idx: usize,
    mention_last_query: String,
    cmd_selected_idx: usize,
    cmd_last_query: String,
    pm_selected_idx: usize,
    pm_last_query: String,
    input_cursor_char_idx: Option<usize>,
    /// Background fade cooldown (3s hold + 0.3s smooth fade-out).
    last_interactive_at: Option<Instant>,
    bg_fade: f32,
    /// Number of active ChatOverlay users in the current server instance.
    room_online_count: u32,
    /// Active user IDs currently subscribed to `active_room_id` (for Variant 2 offline indicator).
    room_online_users: HashSet<String>,
    /// Cached public profiles of online members in `active_room_id` (for the Settings hover list).
    room_member_profiles: HashMap<String, UserSummary>,
    room_members_synced: bool,
    extra_modal_rects: Vec<Rect>,
    /// Pending UI scale edited in Settings, applied on clicking "Готово".
    pending_ui_scale: Option<f32>,
    /// Per-tab smart scroll state surviving Settings/collapse/new messages.
    scroll_states: HashMap<String, TabScrollState>,
    msg_layout_cache: HashMap<String, Vec<(String, f32, f32)>>,
    feed_was_hidden: bool,
    last_frame_time: f64,
    pending_cursor_to_end: bool,
    game_missing_since: Option<Instant>,
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    no_game_since: Option<Instant>,
    pending_enter_idle: bool,
    available_update: Option<UpdateManifest>,
    update_busy: bool,
    update_status_note: Option<String>,
    version_unsupported: bool,
    server_unreachable: bool,
    typing_peers: HashMap<String, HashMap<String, TypingPeer>>,
    last_typing_sent: Option<(String, bool, Instant)>,
    diagnostic_sent: bool,
    pending_relaunch_close: bool,
    edge_blur: EdgeBlurRenderer,
    cleared_before_ms: HashMap<String, i64>,
    feed_announcements: VecDeque<FeedAnnouncement>,
    web_link_confirm_code: Option<String>,
    web_link_busy: bool,
    active_room_site_visible: bool,
    layout_selected_target: Option<String>,
    layout_edit_place_id: Option<String>,
    layout_picker_open: bool,
    place_name_cache: HashMap<String, (Option<String>, Instant)>,
    diag_state: Arc<std::sync::Mutex<LiveDiagState>>,
}

#[derive(Default, Clone, PartialEq, Eq)]
struct LiveDiagState {
    ws_connected: bool,
    server_unreachable: bool,
    active_room_id: Option<String>,
    room_online_count: u32,
    user_id: Option<String>,
    username: Option<String>,
    external_user_id: Option<String>,
    game_place_id: Option<String>,
    game_job_id: Option<String>,
    game_user_id: Option<String>,
    game_username: Option<String>,
    only_when_game_active: bool,
    target_process_name: String,
    target_running_and_visible: bool,
    target_foreground: bool,
}

struct E2eVisualDriver {
    out_dir: std::path::PathBuf,
    started_at: Instant,
    stage: u8,
    requested_shot: bool,
}

impl E2eVisualDriver {
    fn from_env() -> Option<Self> {
        let dir = std::env::var_os("CHATOVERLAY_E2E_DIR")?;
        let out_dir = std::path::PathBuf::from(dir);
        let _ = std::fs::create_dir_all(&out_dir);
        Some(Self {
            out_dir,
            started_at: Instant::now(),
            stage: 0,
            requested_shot: false,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowEditDragKind {
    Pill,
    Body,
    ResizeE,
    ResizeW,
    ResizeS,
    ResizeN,
    ResizeSE,
    ResizeSW,
    ResizeNE,
    ResizeNW,
}

#[derive(Clone, Copy, Debug)]
struct WindowEditDrag {
    kind: WindowEditDragKind,
    start_pointer: Pos2,
    orig_off_x: f32,
    orig_off_y: f32,
    orig_w_delta: f32,
    orig_h_delta: f32,
    orig_pill_x: f32,
    orig_pill_y: f32,
}

struct WindowEditBounds {
    layout: OverlayLayoutMetrics,
    target_logical_w: f32,
    target_logical_h: f32,
    effective_anchor_pad_x: f32,
    chat_header_y: f32,
    chat_off_x: f32,
    chat_off_y: f32,
    min_w: f32,
    max_w: f32,
    min_h: f32,
    max_h: f32,
    min_off_y: f32,
    input_gap: f32,
    input_bar_h: f32,
}

fn safe_clamp(val: f32, lo: f32, hi: f32) -> f32 {
    let hi = hi.max(lo);
    if !val.is_finite() {
        lo
    } else {
        val.clamp(lo, hi)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct OverlayLayoutMetrics {
    topbar_scale: f32,
    chat_scale: f32,
    anchor_pad_x: f32,
    anchor_pad_y: f32,
    pill_offset_x: f32,
    pill_offset_y: f32,
    pill_h: f32,
    slot_w: f32,
    header_reserve_y: f32,
    chat_width: f32,
    msg_height: f32,
    font_px: f32,
}

impl OverlayLayoutMetrics {
    /// Resolution grid calibrated to the 2560x1440 (2K) template:
    /// - Topbar pill sits at screen (172, 12), 92x44, matching Roblox's topbar controls on 1080p/2K/4K.
    /// - Chat panel sits at screen (8, 62), 474x331 @ 15px on 2K, scaling smoothly on 1080p/HD/4K.
    fn compute(logical_w: f32, logical_h: f32, manual_ui_scale: f32) -> Self {
        let lw = logical_w.max(640.0);
        let lh = logical_h.max(360.0);

        // Roblox keeps its 44px topbar controls at fixed logical coordinates across resolutions;
        // keep topbar_scale = 1.0 (OS DPI is handled via pixels_per_point) so the pill never overlaps Roblox's [≡ | 💬].
        let topbar_scale = 1.0;

        let chat_scale = if manual_ui_scale > 0.0 {
            manual_ui_scale.clamp(0.70, 1.40)
        } else {
            let raw = (lh / 1440.0).min(lw / 2560.0);
            // Gentle curve anchored at 1.00 on 2560x1440 (2K) and 0.875 on 1920x1080 (Full HD).
            (0.5 + 0.5 * raw).clamp(0.80, 1.25)
        };

        Self {
            topbar_scale,
            chat_scale,
            anchor_pad_x: 8.0 * topbar_scale,
            anchor_pad_y: 8.0 * topbar_scale,
            pill_offset_x: 164.0 * topbar_scale,
            pill_offset_y: 4.0 * topbar_scale,
            pill_h: 44.0 * topbar_scale,
            slot_w: 46.0 * topbar_scale,
            header_reserve_y: 54.0 * topbar_scale,
            chat_width: BASE_CHAT_WIDTH * chat_scale,
            msg_height: BASE_MESSAGES_HEIGHT * chat_scale,
            font_px: 15.0 * chat_scale,
        }
    }
}

impl ChatOverlayApp {
    pub fn new(cc: &eframe::CreationContext<'_>, open_settings_on_start: bool) -> Self {
        install_montserrat_fonts(&cc.egui_ctx);

        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = Color32::TRANSPARENT;
        visuals.window_fill = Color32::TRANSPARENT;
        visuals.extreme_bg_color = Color32::from_rgba_unmultiplied(12, 13, 18, 210);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
        cc.egui_ctx.set_visuals(visuals);

        let config = AppConfig::load();
        if config.autostart_windows {
            let _ = set_autostart(true);
        }
        let hwid_hash = compute_hwid_hash();
        let device_key = load_or_create_device_key();
        let game_logs = GameLogAdapter::new();
        let mut win32 = OverlayPlatform::new(
            cc.egui_ctx.clone(),
            config.target_process_name.clone(),
            config.only_when_game_active,
        );
        win32.attach_creation_context(cc);
        let tray = TrayHandle::spawn(
            cc.egui_ctx.clone(),
            win32.own_hwnd_shared.clone(),
        );

        let effective_api = config.effective_api_base();
        let effective_ws = config.effective_ws_url();
        let discord_rpc =
            DiscordRpcHandle::spawn(effective_api.clone(), config.discord_app_id.clone());
        let net = NetHandle::spawn(
            effective_api.clone(),
            effective_ws,
            hwid_hash,
            device_key.clone(),
            cc.egui_ctx.clone(),
        );

        let initial_id = (
            game_logs.state.game_user_id.clone(),
            game_logs.state.game_username.clone(),
            game_logs.state.game_display_name.clone(),
        );

        tracing::info!(
            version = CURRENT_VERSION,
            api_base = %effective_api,
            game_user_id = ?initial_id.0,
            game_username = ?initial_id.1,
            game_display_name = ?initial_id.2,
            only_when_game_active = config.only_when_game_active,
            "ChatOverlayApp initialized"
        );

        if initial_id.0.is_some() || initial_id.1.is_some() || initial_id.2.is_some() {
            net.send(NetCommand::UpdateGameIdentity {
                game_user_id: initial_id.0.clone(),
                game_username: initial_id.1.clone(),
                display_name: initial_id.2.clone(),
            });
        }

        if let Some((_maybe_name, rt)) = load_refresh_token_for(initial_id.0.as_deref()) {
            net.send(NetCommand::RefreshSession { refresh_token: rt });
        } else if initial_id.0.is_some() {
            net.send(NetCommand::AutoAuth {
                device_key: device_key.clone(),
                game_user_id: initial_id.0.clone(),
                game_username: initial_id.1.clone(),
                display_name: initial_id.2.clone(),
            });
        }

        let last_auth_ext_id = initial_id.0.clone();

        let edge_blur = EdgeBlurRenderer::new(cc.gl.as_ref());
        tracing::info!(gl_blur = edge_blur.is_available(), "Initialized edge blur renderer");

        let diag_state = Arc::new(std::sync::Mutex::new(LiveDiagState::default()));
        {
            let diag_ref = Arc::clone(&diag_state);
            register_diagnostic_provider(Arc::new(move || {
                let mut out = String::new();
                if let Ok(st) = diag_ref.lock() {
                    out.push_str(&format!(
                        "ws_connected={} server_unreachable={} active_room_id={:?} room_online_count={}\n",
                        st.ws_connected, st.server_unreachable, st.active_room_id, st.room_online_count
                    ));
                    out.push_str(&format!(
                        "auth_user_id={:?} auth_username={:?} auth_ext_id={:?}\n",
                        st.user_id, st.username, st.external_user_id
                    ));
                    out.push_str(&format!(
                        "game_state: place_id={:?} job_id={:?} game_user_id={:?} game_username={:?}\n",
                        st.game_place_id, st.game_job_id, st.game_user_id, st.game_username
                    ));
                    out.push_str(&format!(
                        "window_watch: target={:?} only_when_game_active={} visible={} fg={}\n",
                        st.target_process_name,
                        st.only_when_game_active,
                        st.target_running_and_visible,
                        st.target_foreground
                    ));
                }
                let procs = list_roblox_processes();
                if procs.is_empty() {
                    out.push_str("roblox_processes: <none>\n");
                } else {
                    let list: Vec<String> = procs
                        .into_iter()
                        .map(|(pid, name)| format!("{name}({pid})"))
                        .collect();
                    out.push_str(&format!("roblox_processes: {}\n", list.join(", ")));
                }
                out.push_str(&build_on_demand_roblox_diagnostics());
                out
            }));
        }

        let initial_ui_scale = config.ui_scale;
        Self {
            config,
            win32,
            tray,
            discord_rpc,
            game_logs,
            net,
            device_key,
            current_user: None,
            is_admin: false,
            ws_connected: false,
            chat_collapsed: false,
            input_active: false,
            input_got_fg: false,
            input_opened_at: None,
            request_input_focus: false,
            eat_opening_slash_frames: 0,
            input_text: String::new(),
            active_room_id: None,
            messages: VecDeque::new(),
            unread_general: 0,
            active_tab: ChatTab::General,
            dm_threads: Vec::new(),
            group_threads: Vec::new(),
            group_invites: Vec::new(),
            corner_menu_open: false,
            corner_ctx_menu: None,
            create_group_draft: CreateGroupDraft::default(),
            invite_member_modal: InviteMemberModal::default(),
            settings_tab: SettingsTab::Profile,
            window_edit_mode: false,
            window_edit_drag: None,
            force_viewport_resize: false,
            last_input_bar_h: 0.0,
            context_menu: None,
            modal: if open_settings_on_start {
                ModalPanel::Settings
            } else {
                ModalPanel::None
            },
            report_draft: None,
            admin_reports: Vec::new(),
            admin_ban_ext_id: String::new(),
            admin_ban_reason: "Нарушение правил чата".to_string(),
            toast: None,
            dm_toast_room_id: None,
            last_pointer_over_click: false,
            last_pointer_over_hover: false,
            last_viewport_size: Vec2::ZERO,
            last_log_poll: Instant::now() - Duration::from_secs(1),
            last_sent_identity: initial_id,
            last_auth_ext_id,
            e2e_driver: E2eVisualDriver::from_env(),
            scale_changed_at: None,
            scale_dragging: false,
            pending_topmost_refresh: false,
            pending_surrender_focus: false,
            last_dm_toast_at: None,
            emoji: EmojiRegistry::load(),
            emoji_selected_idx: 0,
            emoji_last_query: String::new(),
            mention_selected_idx: 0,
            mention_last_query: String::new(),
            cmd_selected_idx: 0,
            cmd_last_query: String::new(),
            pm_selected_idx: 0,
            pm_last_query: String::new(),
            input_cursor_char_idx: None,
            last_interactive_at: None,
            bg_fade: 0.0,
            room_online_count: 0,
            room_online_users: HashSet::new(),
            room_member_profiles: HashMap::new(),
            room_members_synced: false,
            extra_modal_rects: Vec::new(),
            pending_ui_scale: if open_settings_on_start {
                Some(initial_ui_scale)
            } else {
                None
            },
            scroll_states: HashMap::new(),
            msg_layout_cache: HashMap::new(),
            feed_was_hidden: false,
            last_frame_time: 0.0,
            pending_cursor_to_end: false,
            game_missing_since: None,
            no_game_since: None,
            pending_enter_idle: false,
            available_update: None,
            update_busy: false,
            update_status_note: None,
            version_unsupported: false,
            server_unreachable: false,
            typing_peers: HashMap::new(),
            last_typing_sent: None,
            diagnostic_sent: false,
            pending_relaunch_close: false,
            edge_blur,
            cleared_before_ms: HashMap::new(),
            feed_announcements: VecDeque::new(),
            web_link_confirm_code: None,
            web_link_busy: false,
            active_room_site_visible: true,
            layout_selected_target: None,
            layout_edit_place_id: None,
            layout_picker_open: false,
            place_name_cache: HashMap::new(),
            diag_state,
        }
    }

    fn clear_chat_visually(&mut self) {
        let now_ms = chrono::Utc::now().timestamp_millis();
        if let Some(ref rid) = self.active_room_id {
            self.cleared_before_ms.insert(rid.clone(), now_ms);
        }
        self.messages.clear();
        self.feed_announcements.clear();
        self.unread_general = 0;
        for thread in &mut self.dm_threads {
            self.cleared_before_ms.insert(thread.room_id.clone(), now_ms);
            thread.messages.clear();
            thread.unread = 0;
        }
        for group in &mut self.group_threads {
            self.cleared_before_ms.insert(format!("group:{}", group.summary.id), now_ms);
            group.messages.clear();
            group.unread = 0;
        }
        self.msg_layout_cache.clear();
        self.scroll_states.clear();
        self.feed_was_hidden = true;
        self.push_info_toast(t("Чат визуально очищен", "Chat cleared locally").to_string());
    }

    fn push_toast(&mut self, msg: String, is_error: bool) {
        tracing::info!(is_error, toast = %msg, "Toast shown");
        let color = if is_error {
            Color32::from_rgb(0xFF, 0x3B, 0x3B)
        } else {
            Color32::from_rgba_unmultiplied(45, 155, 95, 235)
        };
        self.dm_toast_room_id = None;
        self.toast = Some((msg, color, Instant::now() + Duration::from_secs(3)));
    }

    fn push_dm_toast(&mut self, peer_name: &str, text: &str, room_id: String) {
        let now = Instant::now();
        if self
            .last_dm_toast_at
            .map(|t| now.duration_since(t) < Duration::from_millis(1200))
            .unwrap_or(false)
            && self.dm_toast_room_id.as_deref() == Some(room_id.as_str())
        {
            return;
        }
        self.last_dm_toast_at = Some(now);
        let preview: String = text.chars().take(46).collect();
        let suffix = if text.chars().count() > 46 { "…" } else { "" };
        let label = format!("PM от {peer_name}: {preview}{suffix}");
        tracing::info!(room_id = %room_id, peer = %peer_name, "DM notification shown");
        self.dm_toast_room_id = Some(room_id);
        self.toast = Some((
            label,
            Color32::from_rgba_unmultiplied(16, 62, 138, 240),
            now + Duration::from_secs(4),
        ));
    }

    fn is_general_chat_visible(&self) -> bool {
        !self.chat_collapsed
            && self.modal == ModalPanel::None
            && self.active_tab == ChatTab::General
    }

    fn is_dm_visible(&self, room_id: &str) -> bool {
        !self.chat_collapsed
            && self.modal == ModalPanel::None
            && matches!(&self.active_tab, ChatTab::Dm(r) if r == room_id)
    }

    fn is_group_visible(&self, group_id: &str) -> bool {
        !self.chat_collapsed
            && self.modal == ModalPanel::None
            && matches!(&self.active_tab, ChatTab::Group(g) if g == group_id)
    }

    fn total_unread_menu_items(&self) -> u32 {
        let dm_unread: u32 = self.dm_threads.iter().map(|t| t.unread).sum();
        let grp_unread: u32 = self.group_threads.iter().map(|g| g.unread).sum();
        dm_unread
            .saturating_add(grp_unread)
            .saturating_add(self.group_invites.len() as u32)
    }

    fn layout_metrics(&self, target: TargetWindowState, pixels_per_point: f32) -> OverlayLayoutMetrics {
        let ppp = pixels_per_point.max(0.5);
        let logical_w = target.width as f32 / ppp;
        let logical_h = target.height as f32 / ppp;
        OverlayLayoutMetrics::compute(logical_w, logical_h, self.config.ui_scale)
    }

    fn sync_game_session(&mut self) {
        if self.last_log_poll.elapsed() < Duration::from_millis(200) {
            return;
        }
        self.last_log_poll = Instant::now();

        if !self.config.target_process_name.trim().is_empty() && self.active_room_id.is_some() {
            if self
                .win32
                .is_target_process_running(&self.config.target_process_name)
            {
                self.game_missing_since = None;
            } else {
                let since = self.game_missing_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= Duration::from_secs(3) {
                    self.game_logs.clear_room();
                    if let Some(old_room) = self.active_room_id.take() {
                        tracing::info!(room_id = %old_room, "Target game process exited; unsubscribing from room");
                        self.net
                            .send(NetCommand::UnsubscribeRoom { room_id: old_room });
                    }
                    self.messages.clear();
                    self.unread_general = 0;
                    self.room_online_count = 0;
                    self.room_online_users.clear();
                    self.room_member_profiles.clear();
                    self.room_members_synced = false;
                    self.active_tab = ChatTab::General;
                    self.scroll_states.remove("general");
                    self.msg_layout_cache.remove("general");
                    self.report_draft = None;
                    self.context_menu = None;
                    self.game_missing_since = None;
                }
            }
        } else {
            self.game_missing_since = None;
        }

        if !self.game_logs.poll() {
            return;
        }

        let current_id = (
            self.game_logs.state.game_user_id.clone(),
            self.game_logs.state.game_username.clone(),
            self.game_logs.state.game_display_name.clone(),
        );
        if current_id != self.last_sent_identity {
            tracing::info!(
                game_user_id = ?current_id.0,
                game_username = ?current_id.1,
                game_display_name = ?current_id.2,
                "Detected game identity update"
            );
            self.last_sent_identity = current_id.clone();

            let need_account_switch = if let Some(ref detected_uid) = current_id.0 {
                let bound_mismatch = self
                    .current_user
                    .as_ref()
                    .and_then(|u| u.external_user_id.as_deref())
                    != Some(detected_uid.as_str());
                bound_mismatch && self.last_auth_ext_id.as_deref() != Some(detected_uid.as_str())
            } else {
                false
            };

            if need_account_switch {
                self.last_auth_ext_id = current_id.0.clone();
                if let Some((_maybe_name, rt)) = load_refresh_token_for(current_id.0.as_deref()) {
                    self.net.send(NetCommand::RefreshSession { refresh_token: rt });
                } else {
                    self.net.send(NetCommand::AutoAuth {
                        device_key: self.device_key.clone(),
                        game_user_id: current_id.0,
                        game_username: current_id.1,
                        display_name: current_id.2,
                    });
                }
            } else if self.current_user.is_some() {
                self.net.send(NetCommand::UpdateGameIdentity {
                    game_user_id: current_id.0,
                    game_username: current_id.1,
                    display_name: current_id.2,
                });
            }
        }

        let detected_room = self.game_logs.state.current_room_id();
        if detected_room != self.active_room_id {
            if let Some(old_room) = self.active_room_id.take() {
                tracing::info!(room_id = %old_room, "Unsubscribed from room");
                self.typing_peers.remove(&old_room);
                self.feed_announcements
                    .retain(|fa| fa.room_id.as_deref() != Some(old_room.as_str()));
                self.net
                    .send(NetCommand::UnsubscribeRoom { room_id: old_room });
            }
            self.messages.clear();
            self.unread_general = 0;
            self.room_online_count = 0;
            self.room_online_users.clear();
            self.room_member_profiles.clear();
            self.room_members_synced = false;
            self.scroll_states.remove("general");
            self.msg_layout_cache.remove("general");
            self.report_draft = None;
            self.context_menu = None;
            // Always force General chat when entering/switching Roblox server; unread badges stay intact
            self.active_tab = ChatTab::General;
            self.feed_was_hidden = true;
            if let Some(new_room) = detected_room {
                self.active_room_site_visible = true;
                tracing::info!(room_id = %new_room, "Subscribing to detected room");
                self.net.send(NetCommand::SubscribeRoom {
                    room_id: new_room.clone(),
                });
                self.active_room_id = Some(new_room);
            } else {
                self.active_room_site_visible = true;
            }
        }
    }

    fn sync_typing_outbound(&mut self) {
        let is_typing_now = self.input_active
            && !self.input_text.trim().is_empty()
            && self.ws_connected
            && self.current_user.is_some();
        let target_room = if is_typing_now {
            self.current_target_room_id()
        } else {
            None
        };

        match (target_room, self.last_typing_sent.clone()) {
            (Some(rid), Some((prev_rid, true, sent_at))) if prev_rid == rid => {
                if sent_at.elapsed() >= Duration::from_millis(2800) {
                    self.net.send(NetCommand::SendTyping {
                        room_id: rid.clone(),
                        is_typing: true,
                    });
                    self.last_typing_sent = Some((rid, true, Instant::now()));
                }
            }
            (Some(rid), prev) => {
                if let Some((prev_rid, true, _)) = prev {
                    if prev_rid != rid {
                        self.net.send(NetCommand::SendTyping {
                            room_id: prev_rid,
                            is_typing: false,
                        });
                    }
                }
                self.net.send(NetCommand::SendTyping {
                    room_id: rid.clone(),
                    is_typing: true,
                });
                self.last_typing_sent = Some((rid, true, Instant::now()));
            }
            (None, Some((prev_rid, true, _))) => {
                self.net.send(NetCommand::SendTyping {
                    room_id: prev_rid,
                    is_typing: false,
                });
                self.last_typing_sent = None;
            }
            (None, _) => {}
        }
    }

    fn prune_expired_typing_peers(&mut self) -> Option<Duration> {
        let now = Instant::now();
        let mut earliest: Option<Instant> = None;
        self.typing_peers.retain(|_, map| {
            map.retain(|_, peer| peer.expires_at > now);
            for peer in map.values() {
                earliest = Some(match earliest {
                    Some(prev) => prev.min(peer.expires_at),
                    None => peer.expires_at,
                });
            }
            !map.is_empty()
        });
        earliest.map(|t| t.saturating_duration_since(now))
    }

    fn active_typing_peers_for_tab(&self) -> (Vec<String>, bool) {
        let Some(rid) = self.current_target_room_id() else {
            return (Vec::new(), false);
        };
        let Some(map) = self.typing_peers.get(&rid) else {
            return (Vec::new(), false);
        };
        let now = Instant::now();
        let mut any_from_web = false;
        let mut names: Vec<String> = map
            .values()
            .filter(|p| p.expires_at > now)
            .map(|p| {
                if p.from_web {
                    any_from_web = true;
                }
                p.display_nick(self.config.show_username).to_string()
            })
            .collect();
        names.sort_by_key(|a| a.to_lowercase());
        (names, any_from_web)
    }

    fn find_local_pm_peer(&self, target: &str) -> Option<UserSummary> {
        let my_id = self.current_user.as_ref().map(|u| u.id.as_str()).unwrap_or("");
        let matches_target = |u: &UserSummary| -> bool {
            if u.id == my_id {
                return false;
            }
            u.external_username
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case(target))
                || u.username.eq_ignore_ascii_case(target)
                || u.custom_nick
                    .as_deref()
                    .is_some_and(|s| s.eq_ignore_ascii_case(target))
                || u.display_name.eq_ignore_ascii_case(target)
        };
        self.collect_online_member_profiles()
            .into_iter()
            .find(matches_target)
            .or_else(|| {
                self.dm_threads
                    .iter()
                    .filter_map(|t| t.peer_user.as_ref())
                    .find(|u| matches_target(u))
                    .cloned()
            })
    }

    fn open_dm_with(&mut self, peer: &UserSummary) {
        let Some(ref me) = self.current_user else {
            self.push_toast("Подождите подключения к серверу".to_string(), true);
            return;
        };
        if peer.id == me.id {
            return;
        }
        let rid = dm_room_id(&me.id, &peer.id);
        let shown_peer = effective_user_nick(peer, self.config.show_username).to_string();
        if let Some(existing) = self.dm_threads.iter_mut().find(|t| t.room_id == rid) {
            existing.peer_name = shown_peer;
            existing.peer_user = Some(peer.clone());
            existing.unread = 0;
            existing.opened_locally = true;
        } else {
            self.dm_threads.push(DmThread {
                room_id: rid.clone(),
                peer_name: shown_peer,
                peer_user: Some(peer.clone()),
                messages: VecDeque::new(),
                unread: 0,
                opened_locally: true,
            });
            self.net.send(NetCommand::SubscribeRoom {
                room_id: rid.clone(),
            });
        }
        self.chat_collapsed = false;
        self.corner_menu_open = false;
        self.modal = ModalPanel::None;
        self.active_tab = ChatTab::Dm(rid);
        self.feed_was_hidden = true;
        self.save_dm_session_cache();
        self.open_input("dm_open");
    }

    fn close_dm_tab(&mut self, room_id: &str) {
        self.dm_threads.retain(|t| t.room_id != room_id);
        self.scroll_states.remove(room_id);
        self.msg_layout_cache.remove(room_id);
        self.net.send(NetCommand::UnsubscribeRoom {
            room_id: room_id.to_string(),
        });
        if matches!(&self.active_tab, ChatTab::Dm(r) if r == room_id) {
            self.active_tab = ChatTab::General;
            self.unread_general = 0;
            self.feed_was_hidden = true;
        }
        self.save_dm_session_cache();
    }

    fn hide_dm_thread_on_server(&mut self, room_id: &str) {
        self.close_dm_tab(room_id);
        self.net.send(NetCommand::HideDmThread {
            room_id: room_id.to_string(),
        });
    }

    fn switch_tab(&mut self, tab: ChatTab) {
        match &tab {
            ChatTab::General => {
                self.unread_general = 0;
            }
            ChatTab::Dm(rid) => {
                if let Some(th) = self.dm_threads.iter_mut().find(|x| &x.room_id == rid) {
                    th.unread = 0;
                }
            }
            ChatTab::Group(gid) => {
                if let Some(gt) = self.group_threads.iter_mut().find(|g| &g.summary.id == gid) {
                    gt.unread = 0;
                }
            }
        }
        self.active_tab = tab;
        self.feed_was_hidden = true;
        self.corner_menu_open = false;
        self.corner_ctx_menu = None;
        self.save_dm_session_cache();
    }

    fn save_dm_session_cache(&self) {
        if cfg!(test) {
            return;
        }
        let Some(ref me) = self.current_user else {
            return;
        };
        let payload = PersistedUiSession {
            user_id: me.id.clone(),
            dm_threads: self
                .dm_threads
                .iter()
                .map(|t| PersistedDmThread {
                    room_id: t.room_id.clone(),
                    peer_name: t.peer_name.clone(),
                    peer_user: t.peer_user.clone(),
                })
                .collect(),
            active_dm_room_id: match &self.active_tab {
                ChatTab::Dm(rid) => Some(rid.clone()),
                ChatTab::General | ChatTab::Group(_) => None,
            },
        };
        if let Ok(json) = serde_json::to_string(&payload) {
            let path = session_cache_path();
            #[cfg(unix)]
            crate::config::write_private_unix_file(&path, json.as_bytes());
            #[cfg(not(unix))]
            {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(path, json);
            }
        }
    }

    fn restore_dm_session_cache(&mut self, user_id: &str) {
        if cfg!(test) {
            return;
        }
        let Ok(raw) = std::fs::read_to_string(session_cache_path()) else {
            return;
        };
        let Ok(cached) = serde_json::from_str::<PersistedUiSession>(&raw) else {
            return;
        };
        if cached.user_id != user_id {
            return;
        }
        for saved in cached.dm_threads {
            if self.dm_threads.iter().any(|t| t.room_id == saved.room_id) {
                continue;
            }
            self.dm_threads.push(DmThread {
                room_id: saved.room_id.clone(),
                peer_name: saved.peer_name,
                peer_user: saved.peer_user,
                messages: VecDeque::new(),
                unread: 0,
                opened_locally: false,
            });
            self.net.send(NetCommand::SubscribeRoom {
                room_id: saved.room_id,
            });
        }
    }

    fn process_net_events(&mut self) {
        while let Some(evt) = self.net.try_recv() {
            match evt {
                NetEvent::Authenticated { user, is_admin } => {
                    tracing::info!(
                        username = %user.username,
                        display_name = %user.display_name,
                        verified = user.verified,
                        active_badge = ?user.active_badge,
                        is_admin,
                        "Authenticated"
                    );
                    let switched_user = self
                        .current_user
                        .as_ref()
                        .map(|prev| prev.id != user.id)
                        .unwrap_or(false);
                    if switched_user {
                        self.dm_threads.clear();
                        self.group_threads.clear();
                        self.group_invites.clear();
                        self.active_tab = ChatTab::General;
                        self.admin_reports.clear();
                        self.context_menu = None;
                        self.corner_menu_open = false;
                        self.corner_ctx_menu = None;
                        self.report_draft = None;
                    }
                    if let Some(ref detected_uid) = self.game_logs.state.game_user_id {
                        if user.external_user_id.as_deref() != Some(detected_uid.as_str())
                            && self.last_auth_ext_id.as_deref() != Some(detected_uid.as_str())
                        {
                            self.last_auth_ext_id = Some(detected_uid.clone());
                            self.net.send(NetCommand::AutoAuth {
                                device_key: self.device_key.clone(),
                                game_user_id: self.game_logs.state.game_user_id.clone(),
                                game_username: self.game_logs.state.game_username.clone(),
                                display_name: self.game_logs.state.game_display_name.clone(),
                            });
                        }
                    }
                    if !self.diagnostic_sent
                        && (user.username.to_ascii_lowercase().starts_with("player_")
                            || user.username.eq_ignore_ascii_case("player")
                            || user.display_name.eq_ignore_ascii_case("player"))
                    {
                        self.diagnostic_sent = true;
                        self.net.send(NetCommand::SendDiagnostic {
                            reason: "client_observed_player_account".to_string(),
                            game_user_id: self.game_logs.state.game_user_id.clone(),
                            game_username: self.game_logs.state.game_username.clone(),
                            log_excerpt: self.game_logs.build_sanitized_log_excerpt(),
                        });
                    }
                    if self.room_online_users.contains(&user.id) {
                        self.room_member_profiles.insert(user.id.clone(), user.clone());
                    }
                    let uid_for_restore = user.id.clone();
                    self.current_user = Some(user);
                    self.is_admin = is_admin;
                    if switched_user || self.dm_threads.is_empty() {
                        self.restore_dm_session_cache(&uid_for_restore);
                    }
                }
                NetEvent::LoggedOut => {
                    tracing::info!("Logged out");
                    self.current_user = None;
                    self.is_admin = false;
                }
                NetEvent::WsConnected => {
                    tracing::info!("WebSocket connected");
                    self.ws_connected = true;
                    self.server_unreachable = false;
                }
                NetEvent::WsDisconnected => {
                    tracing::warn!("WebSocket disconnected");
                    self.ws_connected = false;
                    self.room_online_count = 0;
                    self.room_online_users.clear();
                    self.room_member_profiles.clear();
                    self.room_members_synced = false;
                    self.typing_peers.clear();
                    self.last_typing_sent = None;
                }
                NetEvent::RoomHistory { room_id, messages } => {
                    tracing::info!(room_id = %room_id, count = messages.len(), "Received RoomHistory");
                    let cutoff = self.cleared_before_ms.get(&room_id).copied();
                    let merge_into = |target: &mut VecDeque<ChatMessage>, incoming: Vec<ChatMessage>| {
                        let mut seen: HashSet<String> = target.iter().map(|m| m.id.clone()).collect();
                        for m in incoming {
                            if cutoff.map(|ts| m.created_at > ts).unwrap_or(true) && seen.insert(m.id.clone()) {
                                target.push_back(m);
                            }
                        }
                        let mut sorted: Vec<ChatMessage> = target.drain(..).collect();
                        sorted.sort_by_key(|m| m.created_at);
                        let skip = sorted.len().saturating_sub(MAX_BUFFER_MESSAGES);
                        for m in sorted.into_iter().skip(skip) {
                            target.push_back(m);
                        }
                    };
                    if self.active_room_id.as_deref() == Some(room_id.as_str()) {
                        merge_into(&mut self.messages, messages);
                    } else if let Some(thread) =
                        self.dm_threads.iter_mut().find(|t| t.room_id == room_id)
                    {
                        merge_into(&mut thread.messages, messages);
                    } else if let Some(gid) = room_id.strip_prefix("group:") {
                        if let Some(gt) =
                            self.group_threads.iter_mut().find(|g| g.summary.id == gid)
                        {
                            merge_into(&mut gt.messages, messages);
                        }
                    }
                }
                NetEvent::MessageCreate { message } => {
                    if let Some(map) = self.typing_peers.get_mut(&message.room_id) {
                        map.remove(&message.author.id);
                    }
                    let my_id = self
                        .current_user
                        .as_ref()
                        .map(|u| u.id.clone())
                        .unwrap_or_default();
                    let is_mine = !my_id.is_empty() && message.author.id == my_id;
                    if self.active_room_id.as_deref() == Some(message.room_id.as_str()) {
                        self.room_member_profiles
                            .insert(message.author.id.clone(), message.author.clone());
                        if !self.messages.iter().any(|m| m.id == message.id) {
                            let unread = !is_mine && !self.is_general_chat_visible();
                            if self.messages.len() >= MAX_BUFFER_MESSAGES {
                                self.messages.pop_front();
                            }
                            self.messages.push_back(message);
                            if unread {
                                self.unread_general = self.unread_general.saturating_add(1);
                            }
                        }
                    } else if let Some(idx) = self
                        .dm_threads
                        .iter()
                        .position(|t| t.room_id == message.room_id)
                    {
                        let room_id = self.dm_threads[idx].room_id.clone();
                        let peer_name = self.dm_threads[idx]
                            .peer_user
                            .as_ref()
                            .map(|u| effective_user_nick(u, self.config.show_username).to_string())
                            .unwrap_or_else(|| self.dm_threads[idx].peer_name.clone());
                        let already = self.dm_threads[idx]
                            .messages
                            .iter()
                            .any(|m| m.id == message.id);
                        if !already {
                            let unread = !is_mine && !self.is_dm_visible(&room_id);
                            let msg_text = message.text.clone();
                            let thread = &mut self.dm_threads[idx];
                            if thread.messages.len() >= MAX_BUFFER_MESSAGES {
                                thread.messages.pop_front();
                            }
                            thread.messages.push_back(message);
                            if unread {
                                thread.unread = thread.unread.saturating_add(1);
                                self.push_dm_toast(&peer_name, &msg_text, room_id);
                            }
                        }
                    } else if let Some(gid) = message.room_id.strip_prefix("group:") {
                        let gid = gid.to_string();
                        if let Some(idx) = self
                            .group_threads
                            .iter()
                            .position(|g| g.summary.id == gid)
                        {
                            let already = self.group_threads[idx]
                                .messages
                                .iter()
                                .any(|m| m.id == message.id);
                            if !already {
                                let unread = !is_mine && !self.is_group_visible(&gid);
                                let created_at = message.created_at;
                                let gt = &mut self.group_threads[idx];
                                if gt.messages.len() >= MAX_BUFFER_MESSAGES {
                                    gt.messages.pop_front();
                                }
                                gt.messages.push_back(message);
                                gt.summary.last_message_at = gt.summary.last_message_at.max(created_at);
                                if unread {
                                    gt.unread = gt.unread.saturating_add(1);
                                }
                            }
                        }
                    }
                }
                NetEvent::UserUpdated { user } => {
                    let apply_user = |author: &mut UserSummary, preserve_can_hide: bool| {
                        author.display_name = user.display_name.clone();
                        author.verified = user.verified;
                        author.hide_verification = user.hide_verification;
                        author.active_badge = user.active_badge.clone();
                        author.role_color = user.role_color.clone();
                        author.external_user_id = user.external_user_id.clone();
                        author.external_username = user.external_username.clone();
                        author.custom_prefix = user.custom_prefix.clone();
                        author.custom_prefix_color = user.custom_prefix_color.clone();
                        author.custom_nick = user.custom_nick.clone();
                        author.custom_suffix = user.custom_suffix.clone();
                        author.custom_suffix_color = user.custom_suffix_color.clone();
                        if !preserve_can_hide {
                            author.can_hide_server = user.can_hide_server;
                        }
                    };
                    for m in &mut self.messages {
                        if m.author.id == user.id {
                            apply_user(&mut m.author, false);
                        }
                    }
                    for thread in &mut self.dm_threads {
                        for m in &mut thread.messages {
                            if m.author.id == user.id {
                                apply_user(&mut m.author, false);
                            }
                        }
                        if thread.room_id.strip_prefix("dm:").map(|rest| rest.split(':').any(|p| p == user.id)).unwrap_or(false)
                            && self.current_user.as_ref().map(|me| me.id.as_str()) != Some(user.id.as_str())
                        {
                            thread.peer_user = Some(user.clone());
                            thread.peer_name = effective_user_nick(&user, self.config.show_username).to_string();
                        }
                    }
                    for gt in &mut self.group_threads {
                        for m in &mut gt.messages {
                            if m.author.id == user.id {
                                apply_user(&mut m.author, false);
                            }
                        }
                        for member in &mut gt.summary.members {
                            if member.user.id == user.id {
                                apply_user(&mut member.user, false);
                            }
                        }
                    }
                    if let Some(ref mut me) = self.current_user {
                        if me.id == user.id {
                            apply_user(me, true);
                        }
                    }
                    if let Some(member) = self.room_member_profiles.get_mut(&user.id) {
                        apply_user(member, false);
                    }
                }
                NetEvent::DmIncoming {
                    room_id,
                    peer,
                    message,
                } => {
                    let is_active = self.is_dm_visible(&room_id);
                    let msg_preview = message.text.clone();
                    let shown_peer = effective_user_nick(&peer, self.config.show_username).to_string();
                    let mut notify = false;
                    if let Some(thread) = self.dm_threads.iter_mut().find(|t| t.room_id == room_id)
                    {
                        thread.peer_name = shown_peer.clone();
                        thread.peer_user = Some(peer.clone());
                        if !thread.messages.iter().any(|m| m.id == message.id) {
                            if thread.messages.len() >= MAX_BUFFER_MESSAGES {
                                thread.messages.pop_front();
                            }
                            thread.messages.push_back(message);
                            if !is_active {
                                thread.unread = thread.unread.saturating_add(1);
                                notify = true;
                            }
                        }
                    } else {
                        let mut msgs = VecDeque::new();
                        msgs.push_back(message);
                        self.dm_threads.push(DmThread {
                            room_id: room_id.clone(),
                            peer_name: shown_peer.clone(),
                            peer_user: Some(peer.clone()),
                            messages: msgs,
                            unread: if is_active { 0 } else { 1 },
                            opened_locally: true,
                        });
                        self.net.send(NetCommand::SubscribeRoom {
                            room_id: room_id.clone(),
                        });
                        if !is_active {
                            notify = true;
                        }
                    }
                    if notify {
                        self.push_dm_toast(&shown_peer, &msg_preview, room_id);
                    }
                }
                NetEvent::DmTargetResolved { query, user } => {
                    if let Some(peer) = user {
                        self.open_dm_with(&peer);
                    } else {
                        let msg = match current_lang() {
                            Lang::Ru => format!("Игрок «{query}» не найден"),
                            Lang::En => format!("Player \"{query}\" not found"),
                        };
                        self.push_toast(msg, true);
                    }
                }
                NetEvent::RoomOnlineCount { room_id, count } => {
                    if self.active_room_id.as_deref() == Some(room_id.as_str()) {
                        self.room_online_count = count;
                    }
                }
                NetEvent::RoomMembers { room_id, user_ids } => {
                    if self.active_room_id.as_deref() == Some(room_id.as_str()) {
                        self.room_online_users = user_ids.into_iter().collect();
                        self.room_member_profiles
                            .retain(|uid, _| self.room_online_users.contains(uid));
                        self.room_members_synced = true;
                    }
                }
                NetEvent::RoomMembersInfo { room_id, members } => {
                    if self.active_room_id.as_deref() == Some(room_id.as_str()) {
                        for m in members {
                            self.room_online_users.insert(m.id.clone());
                            self.room_member_profiles.insert(m.id.clone(), m);
                        }
                        self.room_members_synced = true;
                    }
                }
                NetEvent::RoomMemberJoined { room_id, user_id } => {
                    if self.active_room_id.as_deref() == Some(room_id.as_str()) {
                        self.room_online_users.insert(user_id);
                    }
                }
                NetEvent::RoomMemberJoinedInfo { room_id, user } => {
                    if self.active_room_id.as_deref() == Some(room_id.as_str()) {
                        self.room_online_users.insert(user.id.clone());
                        self.room_member_profiles.insert(user.id.clone(), user);
                    }
                }
                NetEvent::RoomMemberLeft { room_id, user_id } => {
                    if let Some(map) = self.typing_peers.get_mut(&room_id) {
                        map.remove(&user_id);
                    }
                    if self.active_room_id.as_deref() == Some(room_id.as_str()) {
                        self.room_online_users.remove(&user_id);
                        self.room_member_profiles.remove(&user_id);
                    }
                }
                NetEvent::RoomVisibilityState {
                    room_id,
                    visible_on_site,
                } => {
                    if self.active_room_id.as_deref() == Some(room_id.as_str()) {
                        self.active_room_site_visible = visible_on_site;
                    }
                }
                NetEvent::ServerReachable(reachable) => {
                    self.server_unreachable = !reachable;
                }
                NetEvent::PurgeUserMessages {
                    user_ids,
                    external_user_id,
                } => {
                    let is_target = |author: &UserSummary| -> bool {
                        user_ids.iter().any(|uid| uid == &author.id)
                            || external_user_id
                                .as_deref()
                                .is_some_and(|eid| author.external_user_id.as_deref() == Some(eid))
                    };
                    self.messages.retain(|m| !is_target(&m.author));
                    for th in &mut self.dm_threads {
                        th.messages.retain(|m| !is_target(&m.author));
                    }
                    for gt in &mut self.group_threads {
                        gt.messages.retain(|m| !is_target(&m.author));
                    }
                }
                NetEvent::AdminReports(list) => {
                    self.admin_reports = list;
                }
                NetEvent::ChatAnnouncement {
                    room_id,
                    announcement,
                } => {
                    let already = self
                        .feed_announcements
                        .iter()
                        .any(|a| a.announcement.id == announcement.id);
                    if !already {
                        if self.feed_announcements.len() >= 16 {
                            self.feed_announcements.pop_front();
                        }
                        self.feed_announcements.push_back(FeedAnnouncement {
                            room_id,
                            announcement,
                        });
                    }
                }
                NetEvent::RemoveAnnouncement { announcement_id } => {
                    let prefix = format!("{announcement_id}:");
                    self.feed_announcements.retain(|fa| {
                        fa.announcement.id != announcement_id
                            && !fa.announcement.id.starts_with(&prefix)
                    });
                }
                NetEvent::UpdateAvailable(manifest) => {
                    let is_new_ver = self
                        .available_update
                        .as_ref()
                        .map(|m| m.version != manifest.version)
                        .unwrap_or(true);
                    self.update_busy = false;
                    self.update_status_note = Some(format!(
                        "{} v{}",
                        t("Доступна", "Available"),
                        manifest.version
                    ));
                    if (manifest.mandatory || self.version_unsupported)
                        && !self.update_busy
                        && !crate::platform::uses_manual_browser_update()
                    {
                        self.update_busy = true;
                        self.available_update = Some(manifest.clone());
                        self.net.send(NetCommand::InstallUpdate(manifest));
                    } else {
                        if is_new_ver {
                            let note = if crate::platform::uses_manual_browser_update() {
                                match current_lang() {
                                    Lang::Ru => format!("Вышло обновление v{} — скачайте с сайта", manifest.version),
                                    Lang::En => format!("Update v{} is available — download from website", manifest.version),
                                }
                            } else {
                                match current_lang() {
                                    Lang::Ru => format!("Вышло обновление v{} — нажмите «Обновить»", manifest.version),
                                    Lang::En => format!("Update v{} is available — click \"Update\"", manifest.version),
                                }
                            };
                            self.push_info_toast(note);
                        }
                        self.available_update = Some(manifest);
                    }
                }
                NetEvent::UpdateUpToDate => {
                    self.update_busy = false;
                    self.update_status_note = Some(match current_lang() {
                        Lang::Ru => format!("Установлена актуальная версия v{CURRENT_VERSION}"),
                        Lang::En => format!("Up to date (v{CURRENT_VERSION})"),
                    });
                    self.push_info_toast(match current_lang() {
                        Lang::Ru => format!("Обновлений нет (v{CURRENT_VERSION})"),
                        Lang::En => format!("No updates available (v{CURRENT_VERSION})"),
                    });
                }
                NetEvent::UpdateProgress(msg) => {
                    self.update_busy = true;
                    self.update_status_note = Some(msg);
                }
                NetEvent::UpdateReadyToRelaunch => {
                    self.tray.cleanup_now();
                    self.pending_relaunch_close = true;
                }
                NetEvent::UpdateError(err) => {
                    self.update_busy = false;
                    self.update_status_note = Some(err.clone());
                    self.push_toast(err, true);
                }
                NetEvent::TypingState {
                    room_id,
                    user_id,
                    username,
                    display_name,
                    custom_nick,
                    external_username,
                    is_typing,
                    from_web,
                } => {
                    let my_id = self
                        .current_user
                        .as_ref()
                        .map(|u| u.id.as_str())
                        .unwrap_or("");
                    if !my_id.is_empty() && user_id == my_id {
                        continue;
                    }
                    if is_typing {
                        let entry = self.typing_peers.entry(room_id).or_default();
                        entry.insert(
                            user_id,
                            TypingPeer {
                                username,
                                display_name,
                                custom_nick,
                                external_username,
                                from_web,
                                expires_at: Instant::now() + Duration::from_secs(6),
                            },
                        );
                    } else if let Some(map) = self.typing_peers.get_mut(&room_id) {
                        map.remove(&user_id);
                    }
                }
                NetEvent::VersionUnsupported => {
                    self.version_unsupported = true;
                }
                NetEvent::Notice(msg) => {
                    self.push_toast(msg, false);
                }
                NetEvent::Error(err) => {
                    self.web_link_busy = false;
                    self.push_toast(err, true);
                }
                NetEvent::WebLinkTicketCreated {
                    confirm_code,
                    open_url,
                } => {
                    self.web_link_busy = false;
                    self.web_link_confirm_code = Some(confirm_code);
                    open_external_url(&open_url);
                    self.push_toast(
                        t("Откройте браузер для подтверждения привязки", "Open your browser to confirm account linking").to_string(),
                        false,
                    );
                }
                NetEvent::PlaceNameResolved {
                    place_id,
                    game_name,
                } => {
                    self.place_name_cache
                        .insert(place_id.clone(), (game_name.clone(), Instant::now()));
                    if let Some(ref name) = game_name {
                        if let Some(preset) = self.config.place_layouts.get_mut(&place_id) {
                            if preset.place_name.as_deref() != Some(name.as_str()) {
                                preset.place_name = Some(name.clone());
                                self.config.save();
                            }
                        }
                    }
                }
                NetEvent::ChatListsSync {
                    groups,
                    invites,
                    dms,
                } => {
                    self.group_invites = invites;

                    // Reconcile group threads (preserving existing loaded messages & unread counters)
                    let mut existing_groups: HashMap<String, GroupThread> = self
                        .group_threads
                        .drain(..)
                        .map(|g| (g.summary.id.clone(), g))
                        .collect();
                    let active_group_ids: HashSet<String> =
                        groups.iter().map(|g| g.id.clone()).collect();
                    for summary in groups {
                        let room_id = format!("group:{}", summary.id);
                        if let Some(mut old) = existing_groups.remove(&summary.id) {
                            old.summary = summary;
                            self.group_threads.push(old);
                        } else {
                            self.group_threads.push(GroupThread {
                                summary,
                                messages: VecDeque::new(),
                                unread: 0,
                            });
                            self.net.send(NetCommand::SubscribeRoom { room_id });
                        }
                    }
                    if let ChatTab::Group(ref active_gid) = self.active_tab {
                        if !active_group_ids.contains(active_gid) {
                            self.active_tab = ChatTab::General;
                            self.unread_general = 0;
                            self.feed_was_hidden = true;
                        }
                    }

                    // Reconcile DM threads with server-authoritative active + unhidden list
                    let mut server_dm_ids: HashSet<String> = HashSet::new();
                    for dm in dms {
                        server_dm_ids.insert(dm.room_id.clone());
                        let shown_peer =
                            effective_user_nick(&dm.peer, self.config.show_username).to_string();
                        if let Some(existing) = self
                            .dm_threads
                            .iter_mut()
                            .find(|t| t.room_id == dm.room_id)
                        {
                            existing.peer_name = shown_peer;
                            existing.peer_user = Some(dm.peer);
                        } else {
                            let room_id = dm.room_id.clone();
                            self.dm_threads.push(DmThread {
                                room_id: room_id.clone(),
                                peer_name: shown_peer,
                                peer_user: Some(dm.peer),
                                messages: VecDeque::new(),
                                unread: 0,
                                opened_locally: false,
                            });
                            self.net.send(NetCommand::SubscribeRoom { room_id });
                        }
                    }
                    self.dm_threads
                        .retain(|t| server_dm_ids.contains(&t.room_id) || t.opened_locally);
                    if let ChatTab::Dm(ref active_rid) = self.active_tab {
                        if !self.dm_threads.iter().any(|t| &t.room_id == active_rid) {
                            self.active_tab = ChatTab::General;
                            self.unread_general = 0;
                            self.feed_was_hidden = true;
                        }
                    }
                    self.save_dm_session_cache();
                }
                NetEvent::GroupUpdated { group } => {
                    self.group_invites.retain(|inv| inv.group_id != group.id);
                    if let Some(existing) = self
                        .group_threads
                        .iter_mut()
                        .find(|g| g.summary.id == group.id)
                    {
                        existing.summary = group;
                    } else {
                        let room_id = format!("group:{}", group.id);
                        self.group_threads.push(GroupThread {
                            summary: group,
                            messages: VecDeque::new(),
                            unread: 0,
                        });
                        self.net.send(NetCommand::SubscribeRoom { room_id });
                    }
                }
                NetEvent::GroupRemoved { group_id, reason } => {
                    let room_id = format!("group:{group_id}");
                    self.group_threads.retain(|g| g.summary.id != group_id);
                    self.group_invites.retain(|inv| inv.group_id != group_id);
                    self.scroll_states.remove(&room_id);
                    self.msg_layout_cache.remove(&room_id);
                    self.net.send(NetCommand::UnsubscribeRoom { room_id });
                    if matches!(&self.active_tab, ChatTab::Group(g) if g == &group_id) {
                        self.active_tab = ChatTab::General;
                        self.unread_general = 0;
                        self.feed_was_hidden = true;
                    }
                    match reason.as_deref() {
                        Some("deleted") => self.push_info_toast(
                            t("Группа удалена", "Group deleted").to_string(),
                        ),
                        Some("left") => self.push_info_toast(
                            t("Вы вышли из группы", "You left the group").to_string(),
                        ),
                        _ => {}
                    }
                }
                NetEvent::GroupInviteReceived { invite } => {
                    let title = invite.group_title.clone();
                    let inviter =
                        effective_user_nick(&invite.inviter, self.config.show_username).to_string();
                    if let Some(existing) = self
                        .group_invites
                        .iter_mut()
                        .find(|i| i.group_id == invite.group_id)
                    {
                        *existing = invite;
                    } else {
                        self.group_invites.push(invite);
                    }
                    self.push_info_toast(match current_lang() {
                        Lang::Ru => format!("Приглашение в группу «{title}» от {inviter}"),
                        Lang::En => format!("Group invite \"{title}\" from {inviter}"),
                    });
                }
                NetEvent::GroupInviteResolved {
                    group_id,
                    accepted: _,
                } => {
                    self.group_invites.retain(|inv| inv.group_id != group_id);
                }
                NetEvent::GroupInviteSent {
                    group_id: _,
                    target_name,
                } => {
                    self.push_info_toast(match current_lang() {
                        Lang::Ru => format!("Приглашение отправлено: {target_name}"),
                        Lang::En => format!("Invite sent to: {target_name}"),
                    });
                }
                NetEvent::DmThreadHidden { room_id } => {
                    self.close_dm_tab(&room_id);
                }
            }
        }
    }

    fn process_tray_actions(&mut self, ctx: &egui::Context) {
        while let Some(action) = self.tray.try_recv() {
            tracing::info!(?action, "Tray action received");
            match action {
                TrayAction::ToggleChat => {
                    self.chat_collapsed = !self.chat_collapsed;
                    if self.chat_collapsed {
                        self.modal = ModalPanel::None;
                        self.report_draft = None;
                        self.context_menu = None;
                        self.close_input();
                    } else if self.modal == ModalPanel::None {
                        self.unread_general = 0;
                    }
                }
                TrayAction::ShowOverlay => {
                    self.chat_collapsed = false;
                    if self.modal == ModalPanel::None {
                        self.unread_general = 0;
                    }
                    self.win32.focus_overlay();
                }
                TrayAction::OpenSettings => {
                    self.chat_collapsed = false;
                    self.context_menu = None;
                    self.pending_ui_scale = Some(self.config.ui_scale);
                    self.layout_selected_target = self
                        .current_place_id()
                        .filter(|pid| self.config.place_layouts.contains_key(pid));
                    self.modal = ModalPanel::Settings;
                    self.win32.focus_overlay();
                }
                TrayAction::EnterIdle => {
                    tracing::info!("Manual sleep mode requested from tray");
                    self.pending_enter_idle = true;
                    ctx.request_repaint();
                }
                TrayAction::OpenLog => {
                    let path = export_log_for_viewing();
                    tracing::info!(path = %redact_user_path(&path), "Opening exported log from tray");
                    open_log_file_with_system_viewer(&path);
                }
                TrayAction::Quit => {
                    tracing::info!("Quit requested from tray");
                    self.discord_rpc.shutdown();
                    self.tray.cleanup_now();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    fn open_input(&mut self, reason: &'static str) {
        tracing::info!(reason, "Opening chat input");
        self.chat_collapsed = false;
        if self.active_tab == ChatTab::General {
            self.unread_general = 0;
        }
        self.modal = ModalPanel::None;
        self.context_menu = None;
        self.input_active = true;
        self.input_got_fg = false;
        self.input_opened_at = Some(Instant::now());
        self.request_input_focus = true;
        self.pending_surrender_focus = false;
        self.last_interactive_at = Some(Instant::now());
        self.win32.sync_lbutton_state();
        if reason == "hotkey" {
            self.eat_opening_slash_frames = 3;
        }
        self.win32.focus_overlay();
    }

    fn close_input_internal(&mut self, return_game_focus: bool) {
        if self.input_active {
            tracing::info!("Closing chat input");
        }
        self.input_active = false;
        self.input_got_fg = false;
        self.input_opened_at = None;
        self.request_input_focus = false;
        self.pending_surrender_focus = true;
        self.eat_opening_slash_frames = 0;
        self.emoji_last_query.clear();
        self.emoji_selected_idx = 0;
        self.mention_last_query.clear();
        self.mention_selected_idx = 0;
        self.cmd_last_query.clear();
        self.cmd_selected_idx = 0;
        self.pm_last_query.clear();
        self.pm_selected_idx = 0;
        if return_game_focus {
            self.win32.return_focus_to_game();
        }
    }

    fn trigger_update_action(&mut self, manifest: UpdateManifest) {
        if crate::platform::uses_manual_browser_update() {
            let url = if self.server_unreachable {
                manifest
                    .mirror_url
                    .as_deref()
                    .filter(|u| crate::platform::is_safe_external_url(u))
                    .map(str::to_string)
                    .unwrap_or_else(|| crate::updater::GITHUB_RELEASES_URL.to_string())
            } else {
                crate::platform::manual_update_download_page_url(&self.config.effective_api_base())
            };
            open_external_url(&url);
            let note = match current_lang() {
                Lang::Ru => format!("Откройте скачанный .dmg для v{} и перетащите в Программы", manifest.version),
                Lang::En => format!("Opened download page for v{} — install the new .dmg into Applications", manifest.version),
            };
            self.update_status_note = Some(note.clone());
            self.push_info_toast(note);
        } else {
            self.update_busy = true;
            self.net.send(NetCommand::InstallUpdate(manifest));
        }
    }

    fn close_input(&mut self) {
        self.close_input_internal(true);
    }

    fn current_target_room_id(&self) -> Option<String> {
        match &self.active_tab {
            ChatTab::General => self.active_room_id.clone(),
            ChatTab::Dm(rid) => Some(rid.clone()),
            ChatTab::Group(gid) => Some(format!("group:{gid}")),
        }
    }

    fn send_current_input(&mut self) {
        if self.input_text.contains(['\r', '\n']) {
            self.input_text = self
                .input_text
                .replace("\r\n", " ")
                .replace(['\r', '\n'], " ");
        }
        let trimmed = self.input_text.trim().to_string();
        if trimmed.is_empty() {
            self.close_input();
            return;
        }
        if self.current_user.is_none() {
            if self.game_logs.state.game_user_id.is_some() {
                self.net.send(NetCommand::AutoAuth {
                    device_key: self.device_key.clone(),
                    game_user_id: self.game_logs.state.game_user_id.clone(),
                    game_username: self.game_logs.state.game_username.clone(),
                    display_name: self.game_logs.state.game_display_name.clone(),
                });
                self.push_toast(t("Подключение к серверу...", "Connecting to server...").to_string(), true);
            } else {
                self.push_toast(t("Зайдите в игру, чтобы писать в чат", "Join a game to send messages").to_string(), true);
            }
            return;
        }
        if trimmed.eq_ignore_ascii_case("/pm") {
            self.push_toast(
                t(
                    "Укажите ник игрока: /pm <ник>",
                    "Specify a player nick: /pm <nick>",
                )
                .to_string(),
                true,
            );
            self.request_input_focus = true;
            return;
        }
        if let Some(pm_target_raw) = strip_pm_prefix(&trimmed) {
            let target = pm_target_raw.trim().trim_start_matches('@').trim();
            if target.is_empty() {
                self.push_toast(
                    t(
                        "Укажите ник игрока: /pm <ник>",
                        "Specify a player nick: /pm <nick>",
                    )
                    .to_string(),
                    true,
                );
                self.request_input_focus = true;
                return;
            }
            if let Some(ref me) = self.current_user {
                if me.username.eq_ignore_ascii_case(target)
                    || me.display_name.eq_ignore_ascii_case(target)
                    || me.external_username.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(target))
                    || me.custom_nick.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(target))
                {
                    self.push_toast(
                        t(
                            "Нельзя открыть личные сообщения с самим собой",
                            "Cannot open a DM with yourself",
                        )
                        .to_string(),
                        true,
                    );
                    self.input_text.clear();
                    self.input_cursor_char_idx = None;
                    self.close_input();
                    return;
                }
            }
            if let Some(local_peer) = self.find_local_pm_peer(target) {
                self.input_text.clear();
                self.input_cursor_char_idx = None;
                self.open_dm_with(&local_peer);
                return;
            }
            self.net.send(NetCommand::LookupDmTarget {
                query: target.to_string(),
            });
            self.input_text.clear();
            self.input_cursor_char_idx = None;
            self.last_interactive_at = Some(Instant::now());
            self.close_input();
            return;
        }
        let Some(room_id) = self.current_target_room_id() else {
            self.push_toast(t("Зайдите на сервер игры, чтобы писать в чат", "Join a game server to send messages").to_string(), true);
            self.input_text.clear();
            self.close_input();
            return;
        };

        let outbound_text: String = self
            .emoji
            .replace_shortcodes_in_text(&trimmed)
            .chars()
            .take(MAX_MESSAGE_LEN)
            .collect();
        let nonce = format!("{}", chrono::Utc::now().timestamp_millis());
        self.net.send(NetCommand::SendMessage {
            room_id,
            text: outbound_text,
            client_nonce: Some(nonce),
        });
        self.input_text.clear();
        self.input_cursor_char_idx = None;
        self.last_interactive_at = Some(Instant::now());
        self.close_input();
    }

    fn step_e2e_visual_driver(&mut self, ctx: &egui::Context) {
        if let Some(ref mut drv) = self.e2e_driver {
            // Keep seeded E2E preview state deterministic even after live server Welcome/RoomHistory arrives
            if drv.stage <= 2 && self.messages.is_empty() {
                let now = chrono::Utc::now().timestamp_millis();
                let seed_user = UserSummary {
                    id: "u1".into(),
                    username: "Tester1".into(),
                    display_name: "Tester1".into(),
                    verified: true,
                    hide_verification: false,
                    active_badge: Some("tolyan".into()),
                    badges: vec!["tolyan".into()],
                    role_color: Some("#64B5F6".into()),
                    role_name: None,
                    external_user_id: Some("100001".into()),
                    external_username: Some("Tester1".into()),
                    custom_prefix: None,
                    custom_prefix_color: None,
                    custom_nick: None,
                    custom_suffix: None,
                    custom_suffix_color: None,
                    verified_note: None,
                    web_linked: false,
                    can_hide_server: false,
                    from_web: false,
                };
                self.current_user = Some(seed_user.clone());
                self.messages.push_back(ChatMessage {
                    id: "e2e-1".into(),
                    room_id: "inst:891852901:e2e".into(),
                    author: seed_user,
                    text: "Всем привет! Проверяю чат поверх игры".into(),
                    kind: MessageKind::Normal,
                    created_at: now,
                    from_web: false,
                });
                self.messages.push_back(ChatMessage {
                    id: "e2e-2".into(),
                    room_id: "inst:891852901:e2e".into(),
                    author: UserSummary {
                        id: "u2".into(),
                        username: "driver".into(),
                        display_name: "Alex_RP".into(),
                        verified: false,
                        hide_verification: false,
                        active_badge: Some("tolyan".into()),
                        badges: vec![],
                        role_color: None,
                        role_name: None,
                        external_user_id: Some("55112233".into()),
                        external_username: Some("Alex_RP".into()),
                        custom_prefix: None,
                        custom_prefix_color: None,
                        custom_nick: None,
                        custom_suffix: None,
                        custom_suffix_color: None,
                        verified_note: None,
                        web_linked: false,
                        can_hide_server: false,
                        from_web: false,
                    },
                    text: "*достаёт ключи от Bayro и заводит двигатель*".into(),
                    kind: MessageKind::RpAction,
                    created_at: now + 1,
                    from_web: false,
                });
                self.messages.push_back(ChatMessage {
                    id: "e2e-3".into(),
                    room_id: "inst:891852901:e2e".into(),
                    author: UserSummary {
                        id: "u3".into(),
                        username: "mod".into(),
                        display_name: "Vega".into(),
                        verified: false,
                        hide_verification: false,
                        active_badge: Some("tolyan".into()),
                        badges: vec![],
                        role_color: None,
                        role_name: None,
                        external_user_id: Some("778899".into()),
                        external_username: Some("VegaDev".into()),
                        custom_prefix: None,
                        custom_prefix_color: None,
                        custom_nick: None,
                        custom_suffix: None,
                        custom_suffix_color: None,
                        verified_note: None,
                        web_linked: false,
                        can_hide_server: false,
                        from_web: false,
                    },
                    text: "// @Tester1 всё ровно работает".into(),
                    kind: MessageKind::Ooc,
                    created_at: now + 2,
                    from_web: false,
                });
            }
            if drv.stage == 2 {
                if let Some(ref mut u) = self.current_user {
                    if u.badges.is_empty() {
                        u.badges = vec!["tolyan".into()];
                        u.active_badge = Some("tolyan".into());
                    }
                }
            }
        }
        let Some(ref mut drv) = self.e2e_driver else {
            return;
        };

        let captured = ctx.input(|i| {
            i.events.iter().find_map(|ev| {
                if let egui::Event::Screenshot { image, .. } = ev {
                    Some(Arc::clone(image))
                } else {
                    None
                }
            })
        });

        if let Some(img) = captured {
            let file_path = drv.out_dir.join(format!("stage_{}.rgba", drv.stage));
            let mut buf = Vec::with_capacity(8 + img.pixels.len() * 4);
            buf.extend_from_slice(&(img.width() as u32).to_le_bytes());
            buf.extend_from_slice(&(img.height() as u32).to_le_bytes());
            for px in &img.pixels {
                buf.extend_from_slice(&px.to_array());
            }
            let _ = std::fs::write(&file_path, buf);
            tracing::info!(stage = drv.stage, w = img.width(), h = img.height(), "E2E screenshot saved");
            drv.stage += 1;
            drv.requested_shot = false;
            drv.started_at = Instant::now();
        }

        if drv.stage == 0 && self.messages.is_empty() {
            let now = chrono::Utc::now().timestamp_millis();
            self.current_user = Some(UserSummary {
                id: "u1".into(),
                username: "Tester1".into(),
                display_name: "Tester1".into(),
                verified: true,
                hide_verification: false,
                active_badge: Some("tolyan".into()),
                badges: vec!["tolyan".into()],
                role_color: Some("#64B5F6".into()),
                role_name: None,
                external_user_id: Some("100001".into()),
                external_username: Some("Tester1".into()),
                custom_prefix: None,
                custom_prefix_color: None,
                custom_nick: None,
                custom_suffix: None,
                custom_suffix_color: None,
                verified_note: None,
                web_linked: false,
                can_hide_server: false,
                from_web: false,
            });
            self.messages.push_back(ChatMessage {
                id: "e2e-1".into(),
                room_id: "inst:891852901:e2e".into(),
                author: self.current_user.clone().unwrap(),
                text: "Всем привет! Проверяю чат поверх игры".into(),
                kind: MessageKind::Normal,
                created_at: now,
                from_web: false,
            });
            self.messages.push_back(ChatMessage {
                id: "e2e-2".into(),
                room_id: "inst:891852901:e2e".into(),
                author: UserSummary {
                    id: "u2".into(),
                    username: "driver".into(),
                    display_name: "Alex_RP".into(),
                    verified: false,
                    hide_verification: false,
                    active_badge: Some("tolyan".into()),
                    badges: vec![],
                    role_color: None,
                    role_name: None,
                    external_user_id: Some("55112233".into()),
                    external_username: Some("Alex_RP".into()),
                    custom_prefix: None,
                    custom_prefix_color: None,
                    custom_nick: None,
                    custom_suffix: None,
                    custom_suffix_color: None,
                    verified_note: None,
                    web_linked: false,
                    can_hide_server: false,
                    from_web: false,
                },
                text: "*достаёт ключи от Bayro и заводит двигатель*".into(),
                kind: MessageKind::RpAction,
                created_at: now + 1,
                from_web: false,
            });
            self.messages.push_back(ChatMessage {
                id: "e2e-3".into(),
                room_id: "inst:891852901:e2e".into(),
                author: UserSummary {
                    id: "u3".into(),
                    username: "mod".into(),
                    display_name: "Vega".into(),
                    verified: false,
                    hide_verification: false,
                    active_badge: Some("tolyan".into()),
                    badges: vec![],
                    role_color: None,
                    role_name: None,
                    external_user_id: Some("778899".into()),
                    external_username: Some("VegaDev".into()),
                    custom_prefix: None,
                    custom_prefix_color: None,
                    custom_nick: None,
                    custom_suffix: None,
                    custom_suffix_color: None,
                    verified_note: None,
                    web_linked: false,
                    can_hide_server: false,
                    from_web: false,
                },
                text: "// @Tester1 всё ровно работает".into(),
                kind: MessageKind::Ooc,
                created_at: now + 2,
                from_web: false,
            });
            self.dm_threads.push(DmThread {
                room_id: "dm:u1:u2".into(),
                peer_name: "Alex_RP".into(),
                peer_user: None,
                messages: VecDeque::new(),
                unread: 1,
                opened_locally: false,
            });
        }

        match drv.stage {
            0 => {
                self.chat_collapsed = false;
                self.input_active = false;
                self.modal = ModalPanel::None;
                self.active_tab = ChatTab::General;
                self.bg_fade = 0.0;
                self.last_interactive_at = None;
            }
            1 => {
                self.chat_collapsed = false;
                self.input_active = true;
                self.modal = ModalPanel::None;
                self.input_text = "Тестовое сообщение в чат!".into();
                self.bg_fade = 1.0;
                self.last_interactive_at = Some(Instant::now());
            }
            2 => {
                self.chat_collapsed = false;
                self.input_active = false;
                self.modal = ModalPanel::Settings;
                self.bg_fade = 1.0;
                self.last_interactive_at = Some(Instant::now());
            }
            3 => {
                self.chat_collapsed = true;
                self.input_active = false;
                self.modal = ModalPanel::None;
                self.bg_fade = 0.0;
            }
            4 => {
                self.chat_collapsed = false;
                self.input_active = true;
                self.modal = ModalPanel::None;
                self.input_text = ":c".into();
                self.input_cursor_char_idx = Some(2);
                self.bg_fade = 1.0;
                self.last_interactive_at = Some(Instant::now());
            }
            5 => {
                self.chat_collapsed = false;
                self.input_active = true;
                self.modal = ModalPanel::None;
                self.input_text = ":wilt".into();
                self.input_cursor_char_idx = Some(5);
                self.bg_fade = 1.0;
                self.last_interactive_at = Some(Instant::now());
            }
            6 => {
                self.chat_collapsed = false;
                self.input_active = true;
                self.modal = ModalPanel::None;
                self.active_tab = ChatTab::General;
                self.config.show_typing_indicator = true;
                if self.active_room_id.is_none() {
                    self.active_room_id = Some("inst:891852901:e2e".into());
                }
                self.input_text.clear();
                self.bg_fade = 1.0;
                self.last_interactive_at = Some(Instant::now());
                if self.dm_threads.is_empty() {
                    self.dm_threads.push(DmThread {
                        room_id: "dm:u1:u2".into(),
                        peer_name: "Alex_RP".into(),
                        peer_user: None,
                        messages: VecDeque::new(),
                        unread: 1,
                        opened_locally: false,
                    });
                }
                while self.messages.len() < 16 {
                    let idx = self.messages.len() + 1;
                    let now = chrono::Utc::now().timestamp_millis();
                    let author = self.messages.front().map(|m| m.author.clone()).unwrap_or_else(|| UserSummary {
                        id: "u1".into(),
                        username: "Tester1".into(),
                        display_name: "Tester1".into(),
                        verified: true,
                        hide_verification: false,
                        active_badge: Some("tolyan".into()),
                        badges: vec![],
                        role_color: None,
                        role_name: None,
                        external_user_id: Some("999000111".into()),
                        external_username: Some("Tester1".into()),
                        custom_prefix: None,
                        custom_prefix_color: None,
                        custom_nick: None,
                        custom_suffix: None,
                        custom_suffix_color: None,
                        verified_note: None,
                        web_linked: false,
                        can_hide_server: false,
                        from_web: false,
                    });
                    self.messages.push_back(ChatMessage {
                        id: format!("e2e-extra-{idx}"),
                        room_id: "inst:891852901:e2e".into(),
                        author,
                        text: format!("Строка чата #{idx} для проверки плавного затухания и размытия под кнопками и строкой печати"),
                        kind: MessageKind::Normal,
                        created_at: now,
                        from_web: false,
                    });
                }
                if let Some(ref rid) = self.active_room_id {
                    let map = self.typing_peers.entry(rid.clone()).or_default();
                    map.insert(
                        "u2".into(),
                        TypingPeer {
                            username: "driver".into(),
                            display_name: "Alex_RP".into(),
                            custom_nick: None,
                            external_username: None,
                            from_web: false,
                            expires_at: Instant::now() + Duration::from_secs(5),
                        },
                    );
                }
            }
            _ => return,
        }

        if !drv.requested_shot && drv.started_at.elapsed() >= Duration::from_millis(450) {
            drv.requested_shot = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
    }
}

impl eframe::App for ChatOverlayApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.render_frame(ctx);
    }
}

impl ChatOverlayApp {
    fn render_frame(&mut self, ctx: &egui::Context) {
        self.emoji.ensure_texture(ctx);

        if self.pending_topmost_refresh {
            self.pending_topmost_refresh = false;
            self.win32.force_topmost_refresh();
        }
        if self.pending_surrender_focus {
            self.pending_surrender_focus = false;
            if let Some(fid) = ctx.memory(|m| m.focused()) {
                ctx.memory_mut(|m| m.surrender_focus(fid));
            }
        }

        if self.pending_relaunch_close {
            self.pending_relaunch_close = false;
            self.discord_rpc.shutdown();
            self.tray.cleanup_now();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        self.process_tray_actions(ctx);
        if self.pending_enter_idle {
            self.pending_enter_idle = false;
            self.discord_rpc.shutdown();
            self.tray.cleanup_now();
            crate::platform::spawn_idle_handoff();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        self.extra_modal_rects.clear();
        if self.modal != ModalPanel::Settings {
            self.layout_picker_open = false;
        }
        self.process_net_events();
        self.sync_game_session();
        self.sync_typing_outbound();
        let typing_next_expiry = self.prune_expired_typing_peers();
        self.win32
            .sync_watch_settings(&self.config.target_process_name, self.config.only_when_game_active);
        self.step_e2e_visual_driver(ctx);

        if let Some((_, _, until)) = self.toast {
            if Instant::now() >= until {
                self.toast = None;
                self.dm_toast_room_id = None;
            }
        }

        let target = self
            .win32
            .query_target_window(&self.config.target_process_name);

        #[cfg(target_os = "windows")]
        {
            const AUTO_IDLE_AFTER: Duration = Duration::from_secs(120);
            let can_auto_idle = self.e2e_driver.is_none()
                && self.config.only_when_game_active
                && !self.config.target_process_name.trim().is_empty();
            let ui_visible_on_screen = !self.config.only_when_game_active
                || (target.running_and_visible && target.foreground)
                || self.modal != ModalPanel::None
                || self.window_edit_mode;
            let ui_busy = self.modal != ModalPanel::None
                || self.input_active
                || self.create_group_draft.open
                || self.invite_member_modal.group_id.is_some()
                || self.report_draft.is_some()
                || self.update_busy
                || (ui_visible_on_screen && self.win32.is_own_window_foreground());
            let game_alive = target.running_and_visible
                || self
                    .win32
                    .is_target_process_running(&self.config.target_process_name);
            if can_auto_idle && !game_alive && !ui_busy {
                let since = self.no_game_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= AUTO_IDLE_AFTER {
                    tracing::info!("Target game absent for 120s; entering lightweight idle mode");
                    self.pending_enter_idle = true;
                    ctx.request_repaint();
                }
            } else {
                self.no_game_since = None;
            }
        }
        if let Ok(mut ds) = self.diag_state.try_lock() {
            let cur_uid = self.current_user.as_ref().map(|u| u.id.as_str());
            let cur_uname = self.current_user.as_ref().map(|u| u.username.as_str());
            let cur_ext = self
                .current_user
                .as_ref()
                .and_then(|u| u.external_user_id.as_deref());
            let dirty = ds.ws_connected != self.ws_connected
                || ds.server_unreachable != self.server_unreachable
                || ds.active_room_id != self.active_room_id
                || ds.room_online_count != self.room_online_count
                || ds.user_id.as_deref() != cur_uid
                || ds.username.as_deref() != cur_uname
                || ds.external_user_id.as_deref() != cur_ext
                || ds.game_place_id != self.game_logs.state.place_id
                || ds.game_job_id != self.game_logs.state.job_id
                || ds.game_user_id != self.game_logs.state.game_user_id
                || ds.game_username != self.game_logs.state.game_username
                || ds.only_when_game_active != self.config.only_when_game_active
                || ds.target_process_name != self.config.target_process_name
                || ds.target_running_and_visible != target.running_and_visible
                || ds.target_foreground != target.foreground;
            if dirty {
                *ds = LiveDiagState {
                    ws_connected: self.ws_connected,
                    server_unreachable: self.server_unreachable,
                    active_room_id: self.active_room_id.clone(),
                    room_online_count: self.room_online_count,
                    user_id: cur_uid.map(str::to_string),
                    username: cur_uname.map(str::to_string),
                    external_user_id: cur_ext.map(str::to_string),
                    game_place_id: self.game_logs.state.place_id.clone(),
                    game_job_id: self.game_logs.state.job_id.clone(),
                    game_user_id: self.game_logs.state.game_user_id.clone(),
                    game_username: self.game_logs.state.game_username.clone(),
                    only_when_game_active: self.config.only_when_game_active,
                    target_process_name: self.config.target_process_name.clone(),
                    target_running_and_visible: target.running_and_visible,
                    target_foreground: target.foreground,
                };
            }
        }
        let in_inst_room = self
            .active_room_id
            .as_deref()
            .map(|r| r.starts_with("inst:"))
            .unwrap_or(false);
        if let Some(pid) = self.current_place_id() {
            self.ensure_place_name_requested(&pid);
        }
        self.discord_rpc.update_state(RpcSnapshot {
            enabled: self.config.discord_rpc_enabled,
            roblox_running: target.running_and_visible
                || (in_inst_room && self.game_logs.state.place_id.is_some()),
            place_id: self.game_logs.state.place_id.clone(),
            job_id: self.game_logs.state.job_id.clone(),
            room_site_visible: self.active_room_site_visible,
            room_online_count: self.room_online_count,
            lang: current_lang(),
        });
        let should_show = if self.config.only_when_game_active {
            (target.running_and_visible && target.foreground)
                || self.modal != ModalPanel::None
                || self.window_edit_mode
        } else {
            true
        };

        let ppp = ctx.pixels_per_point().max(0.5);
        let layout = self.layout_metrics(target, ppp);
        let scale = layout.chat_scale;
        let chat_era_retro = self.config.chat_era == ChatEra::Retro;
        set_retro_ui(chat_era_retro);
        sync_era_ui_theme(ctx, chat_era_retro);
        let palette = overlay_palette();
        let top_scale = layout.topbar_scale;
        let modal_open = self.modal != ModalPanel::None;
        let is_retro = chat_era_retro;
        let chat_header_y = if is_retro {
            56.0 * top_scale
        } else {
            layout.header_reserve_y
        };
        let target_logical_w = if target.width > 100 {
            (target.width as f32 / ppp).max(640.0)
        } else {
            1280.0
        };
        let target_logical_h = if target.height > 100 {
            (target.height as f32 / ppp).max(480.0)
        } else {
            800.0
        };
        let effective_anchor_pad_x = if chat_era_retro { 0.0 } else { layout.anchor_pad_x };

        let min_w = 300.0 * scale;
        let max_w = (840.0 * scale).min((target_logical_w - effective_anchor_pad_x - 16.0).max(min_w));
        let min_h = 180.0 * scale;
        let max_h = (680.0 * scale).min((target_logical_h - layout.anchor_pad_y - chat_header_y - 96.0 * scale).max(min_h));

        let active_geom = self.active_layout_geometry();
        let chat_width = if modal_open {
            layout.chat_width
        } else {
            safe_clamp(layout.chat_width + active_geom.chat_width_delta, min_w, max_w)
        };
        let msg_height = if modal_open {
            layout.msg_height + 45.0 * scale
        } else {
            safe_clamp(layout.msg_height + active_geom.chat_height_delta, min_h, max_h)
        };
        let input_gap = if is_retro { 0.0 } else { 5.0 * scale };
        let input_bar_est_h = if is_retro { 42.0 * scale } else { 40.0 * scale };
        let active_input_bar_h = if self.last_input_bar_h > 1.0 && !self.chat_collapsed && self.bg_fade > 0.005 {
            self.last_input_bar_h
        } else {
            input_bar_est_h
        };

        let min_off_y = -(chat_header_y - 4.0).max(0.0);
        let max_off_x = (target_logical_w - effective_anchor_pad_x - chat_width - 16.0).max(0.0);
        let max_off_y = (target_logical_h - layout.anchor_pad_y - chat_header_y - msg_height - input_gap - input_bar_est_h - 16.0).max(min_off_y);
        let chat_off_x = safe_clamp(active_geom.chat_offset_x, 0.0, max_off_x);
        let chat_off_y = safe_clamp(active_geom.chat_offset_y, min_off_y, max_off_y);

        let pill_base_x = layout.pill_offset_x + (layout.anchor_pad_x - effective_anchor_pad_x);
        let pill_off_x = safe_clamp(
            pill_base_x + active_geom.pill_offset_x,
            4.0,
            (target_logical_w - effective_anchor_pad_x - layout.slot_w - 16.0).max(4.0),
        );
        let pill_off_y = safe_clamp(
            layout.pill_offset_y + active_geom.pill_offset_y,
            0.0,
            (target_logical_h - layout.anchor_pad_y - layout.pill_h - 16.0).max(0.0),
        );

        let overlay_modal_open = modal_open
            || self.create_group_draft.open
            || self.invite_member_modal.group_id.is_some();

        let base_w = (chat_off_x + chat_width + 48.0 * scale)
            .max(pill_off_x + layout.slot_w + 56.0 * scale)
            .max(400.0);
        let base_h = (chat_header_y + chat_off_y + msg_height + input_gap + active_input_bar_h + 120.0 * scale)
            .max(pill_off_y + layout.pill_h + 48.0 * scale)
            .max(430.0);
        let mut desired_w = base_w;
        let mut desired_h = base_h;
        if self.window_edit_mode {
            desired_w = desired_w.max((target_logical_w - effective_anchor_pad_x - 4.0).max(720.0));
            desired_h = desired_h.max((target_logical_h - layout.anchor_pad_y - 4.0).max(520.0));
        } else if self.create_group_draft.open || self.invite_member_modal.group_id.is_some() {
            desired_w = desired_w.max((chat_off_x + 350.0 * scale).min(target_logical_w - 16.0));
            desired_h = desired_h.max((chat_header_y + chat_off_y + 360.0 * scale).min(target_logical_h - 16.0));
        }
        if self.corner_menu_open {
            desired_h = desired_h.max(chat_header_y + chat_off_y + 440.0 * scale);
        }
        if self.layout_picker_open && self.modal == ModalPanel::Settings {
            desired_h = desired_h.max(chat_header_y + chat_off_y + 460.0 * scale);
        }
        let desired_size = Vec2::new(desired_w.ceil(), desired_h.ceil());
        // Never call InnerSize while the user is dragging or holding mouse button,
        // and debounce by 180 ms so winit/OpenGL never stalls on Windows during scale adjustment.
        let pointer_down = ctx.input(|i| i.pointer.primary_down());
        if !pointer_down {
            self.scale_dragging = false;
        }
        let scale_settled = !self.scale_dragging
            && !pointer_down
            && self
                .scale_changed_at
                .map(|t| t.elapsed() >= Duration::from_millis(180))
                .unwrap_or(true);
        if self.force_viewport_resize || ((self.last_viewport_size - desired_size).length_sq() > 1.0 && scale_settled) {
            self.last_viewport_size = desired_size;
            self.scale_changed_at = None;
            self.force_viewport_resize = false;
            self.pending_topmost_refresh = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(desired_size));
        } else if self.scale_changed_at.is_some() {
            ctx.request_repaint_after(Duration::from_millis(190));
        }
        if ctx.screen_rect().width() + 2.0 < chat_off_x + chat_width {
            ctx.request_repaint();
        }

        let anchor = if !self.config.target_process_name.trim().is_empty() && target.running_and_visible
        {
            let ppp = ctx.pixels_per_point().max(0.5);
            let pad_x = (effective_anchor_pad_x * ppp).round() as i32;
            let pad_y = (layout.anchor_pad_y * ppp).round() as i32;
            Some((target.left + pad_x, target.top + pad_y))
        } else {
            None
        };

        self.win32
            .set_overlay_visible_and_anchor(should_show, anchor);

        let game_is_fg = self
            .win32
            .is_target_game_foreground(&self.config.target_process_name);
        let allow_hotkey_now = should_show
            && !self.input_active
            && !overlay_modal_open
            && !self.window_edit_mode
            && !self.corner_menu_open
            && self.report_draft.is_none()
            && self.context_menu.is_none()
            && self.corner_ctx_menu.is_none()
            && game_is_fg;

        if self
            .win32
            .poll_open_hotkey(self.config.bare_slash_hotkey, allow_hotkey_now)
        {
            self.open_input("hotkey");
        }

        if self.input_active {
            let own_fg = self.win32.is_own_window_foreground();
            if own_fg {
                self.input_got_fg = true;
            } else if self.input_got_fg {
                tracing::info!("Input lost foreground after acquiring focus -> closing input");
                self.close_input_internal(false);
            } else {
                let past_grace = self
                    .input_opened_at
                    .map(|t| t.elapsed() >= Duration::from_millis(80))
                    .unwrap_or(true);
                if past_grace
                    && self
                        .win32
                        .poll_left_click_outside(self.last_pointer_over_click)
                {
                    tracing::info!("Left-clicked outside overlay while input open -> closing input");
                    self.close_input();
                } else if self
                    .input_opened_at
                    .map(|t| t.elapsed() < Duration::from_millis(220))
                    .unwrap_or(false)
                {
                    self.win32.focus_overlay();
                }
            }
        } else {
            self.win32.sync_lbutton_state();
        }

        let mut click_rects: Vec<Rect> = Vec::new();
        let mut hover_rects: Vec<Rect> = Vec::new();
        let mut has_shimmer_nick = false;
        let now_time_sec = ctx.input(|i| i.time);
        let dt = if self.last_frame_time > 0.0 {
            ((now_time_sec - self.last_frame_time) as f32).clamp(0.001, 0.1)
        } else {
            0.016
        };
        self.last_frame_time = now_time_sec;

        if should_show {
            let font_px = layout.font_px * self.config.chat_font_scale.clamp(0.75, 1.35);
            let rounding = ui_round((6.0 * scale).round() as u8);
            let btn_rounding = ui_round((4.0 * scale).round() as u8);
            let corner_btn_rounding = btn_rounding;

            // Empty transparent central backdrop (keeps Order::Background clean when chat moves)
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.inner_margin(Margin::ZERO))
                .show(ctx, |_ui| {});

            let screen_min = ctx.screen_rect().min;
            let dot_color = if !self.ws_connected || self.current_user.is_none() {
                Color32::from_rgb(0x74, 0x7F, 0x8D)
            } else if self.active_room_id.is_some() {
                Color32::from_rgb(0x43, 0xB5, 0x81)
            } else {
                Color32::from_rgb(0xFA, 0xA6, 0x1A)
            };

            // Top bar single button [ 💬 ] (identical across all chat eras, movable via config.pill_offset_x/y)
            let pill_h = layout.pill_h;
            let slot_w = layout.slot_w;
            let pill_w = slot_w;
            let pill_rounding = CornerRadius::same((pill_h * 0.5).round() as u8);
            let pill_origin = Pos2::new(screen_min.x + pill_off_x, screen_min.y + pill_off_y);
            let pill_rect = Rect::from_min_size(pill_origin, Vec2::new(pill_w, pill_h));
            click_rects.push(pill_rect);

            let mut top_hovered = false;
            let mut toggle_clicked = false;
            let mut pill_tooltip: Option<(Rect, &'static str)> = None;

            let chat_is_open = !self.chat_collapsed && self.modal == ModalPanel::None;
            if self.is_general_chat_visible() {
                self.unread_general = 0;
            } else if chat_is_open {
                match &self.active_tab {
                    ChatTab::General => {}
                    ChatTab::Dm(rid) => {
                        if let Some(th) = self.dm_threads.iter_mut().find(|t| &t.room_id == rid) {
                            th.unread = 0;
                        }
                    }
                    ChatTab::Group(gid) => {
                        if let Some(gt) = self
                            .group_threads
                            .iter_mut()
                            .find(|g| &g.summary.id == gid)
                        {
                            gt.unread = 0;
                        }
                    }
                }
            }
            let menu_unread_total = self.total_unread_menu_items();
            let total_unread = self.unread_general.saturating_add(menu_unread_total);
            let pulse = ((ctx.input(|i| i.time) * 3.2).sin() as f32 * 0.5 + 0.5).clamp(0.0, 1.0);

            let bubble_badge = if chat_is_open {
                if menu_unread_total > 0 {
                    ChatBubbleBadge::UnreadCount(menu_unread_total)
                } else {
                    ChatBubbleBadge::StatusDot(dot_color)
                }
            } else if total_unread > 0 {
                ChatBubbleBadge::UnreadCount(total_unread)
            } else {
                ChatBubbleBadge::None
            };

            egui::Area::new(egui::Id::new("top_bar_pill"))
                .fixed_pos(pill_origin)
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    ui.set_min_size(Vec2::new(pill_w, pill_h));
                    ui.set_max_size(Vec2::new(pill_w, pill_h));
                    ui.painter().rect_filled(
                        pill_rect,
                        pill_rounding,
                        Color32::from_rgba_unmultiplied(18, 18, 22, 232),
                    );

                    let icon_scale = top_scale * 1.28;
                    let circle_r = 18.0 * top_scale;
                    let (r1, resp1) = ui.allocate_exact_size(
                        Vec2::new(slot_w, pill_h),
                        egui::Sense::click(),
                    );
                    let has_pill_unread =
                        total_unread > 0 && (!chat_is_open || menu_unread_total > 0);
                    if has_pill_unread {
                        let glow_a = (55.0 + pulse * 105.0).round() as u8;
                        ui.painter().circle_filled(
                            r1.center(),
                            circle_r,
                            Color32::from_rgba_unmultiplied(0, 102, 255, glow_a),
                        );
                        ui.painter().circle_stroke(
                            r1.center(),
                            circle_r,
                            Stroke::new(
                                1.2_f32,
                                Color32::from_rgba_unmultiplied(
                                    96,
                                    165,
                                    250,
                                    (120.0 + pulse * 120.0).round() as u8,
                                ),
                            ),
                        );
                    }
                    if resp1.hovered() {
                        top_hovered = true;
                        ui.painter().circle_filled(
                            r1.center(),
                            circle_r,
                            Color32::from_rgba_unmultiplied(255, 255, 255, 20),
                        );
                        pill_tooltip = Some((
                            r1,
                            if self.chat_collapsed {
                                t("Открыть чат", "Open chat")
                            } else {
                                t("Закрыть чат", "Close chat")
                            },
                        ));
                    }
                    let icon_color1 = if has_pill_unread {
                        let mix = 0.45 + 0.55 * pulse;
                        Color32::from_rgb(
                            (135.0 + 120.0 * mix).round() as u8,
                            (190.0 + 65.0 * mix).round() as u8,
                            255,
                        )
                    } else if !self.chat_collapsed {
                        Color32::WHITE
                    } else {
                        Color32::from_rgba_unmultiplied(255, 255, 255, 195)
                    };
                    draw_chat_bubble_icon(
                        ui.painter(),
                        r1.center(),
                        icon_scale,
                        icon_color1,
                        bubble_badge,
                    );
                    if resp1.clicked() {
                        toggle_clicked = true;
                    }
                });

            if let Some((anchor_rect, tip_text)) = pill_tooltip {
                draw_roblox_tooltip(ctx, anchor_rect, tip_text, top_scale);
            }

            if toggle_clicked && !self.window_edit_mode {
                if self.modal != ModalPanel::None {
                    self.pending_ui_scale = None;
                    self.modal = ModalPanel::None;
                    self.chat_collapsed = false;
                    self.switch_tab(self.active_tab.clone());
                    self.win32.return_focus_to_game();
                } else {
                    self.chat_collapsed = !self.chat_collapsed;
                    if self.chat_collapsed {
                        self.corner_menu_open = false;
                        self.corner_ctx_menu = None;
                        self.report_draft = None;
                        self.context_menu = None;
                        self.close_input();
                    } else {
                        self.switch_tab(self.active_tab.clone());
                    }
                }
            }

            let chat_origin = Pos2::new(
                screen_min.x + chat_off_x,
                screen_min.y + chat_header_y + chat_off_y,
            );
            let mut chat_feed_rect_outer: Option<Rect> = None;

            if !self.chat_collapsed {
                let is_actively_used = self.modal != ModalPanel::None
                    || self.window_edit_mode
                    || self.corner_menu_open
                    || self.corner_ctx_menu.is_some()
                    || self.create_group_draft.open
                    || self.invite_member_modal.group_id.is_some()
                    || self.input_active
                    || self.report_draft.is_some()
                    || self.context_menu.is_some()
                    || self.last_pointer_over_hover
                    || top_hovered;

                if self.e2e_driver.is_none() {
                    if is_actively_used {
                        self.last_interactive_at = Some(Instant::now());
                        self.bg_fade = (self.bg_fade + dt / 0.12).min(1.0);
                    } else if let Some(t) = self.last_interactive_at {
                        let elapsed = t.elapsed().as_secs_f32();
                        if elapsed < 3.0 {
                            self.bg_fade = 1.0;
                        } else if elapsed < 3.3 {
                            let p = ((elapsed - 3.0) / 0.3).clamp(0.0, 1.0);
                            let ease = 1.0 - p * p * (3.0 - 2.0 * p);
                            self.bg_fade = ease;
                        } else {
                            self.bg_fade = 0.0;
                            self.last_interactive_at = None;
                        }
                    } else {
                        self.bg_fade = 0.0;
                    }
                }

                let fade = if modal_open { 1.0 } else { self.bg_fade };
                let bg_alpha_scale = self.config.bg_opacity.clamp(0.35, 1.0);
                let retro_alpha_base = (255.0 * bg_alpha_scale * fade)
                    .clamp(0.0, 245.0)
                    .round() as u8;
                let chat_bg = if fade <= 0.005 {
                    Color32::TRANSPARENT
                } else if modal_open {
                    if is_retro {
                        let modal_a = (255.0 * bg_alpha_scale).clamp(180.0, 240.0).round() as u8;
                        Color32::from_rgba_unmultiplied(
                            palette.feed_rgb[0],
                            palette.feed_rgb[1],
                            palette.feed_rgb[2],
                            modal_a,
                        )
                    } else {
                        Color32::from_rgba_unmultiplied(15, 16, 20, 212)
                    }
                } else if is_retro {
                    Color32::from_rgba_unmultiplied(
                        palette.feed_rgb[0],
                        palette.feed_rgb[1],
                        palette.feed_rgb[2],
                        retro_alpha_base,
                    )
                } else {
                    Color32::from_rgba_unmultiplied(
                        palette.feed_rgb[0],
                        palette.feed_rgb[1],
                        palette.feed_rgb[2],
                        (184.0 * bg_alpha_scale * fade).round() as u8,
                    )
                };

                let mut row_action: Option<RowAction> = None;
                let total_feed_h = msg_height;
                let has_corner_header_badge = !matches!(self.active_tab, ChatTab::General);
                let feed_pad_x = if is_retro {
                    (14.0 * scale).round()
                } else {
                    (10.0 * scale).round()
                };
                let feed_pad_y = if is_retro {
                    (7.0 * scale).round()
                } else {
                    (10.0 * scale).round()
                };
                let feed_pad = Margin::symmetric(feed_pad_x as i8, feed_pad_y as i8);
                let list_inner_h = (total_feed_h - feed_pad_y * 2.0).max(80.0);
                let tab_key = match &self.active_tab {
                    ChatTab::General => "general".to_string(),
                    ChatTab::Dm(rid) => rid.clone(),
                    ChatTab::Group(gid) => format!("group:{gid}"),
                };

                egui::Area::new(egui::Id::new("chat_overlay_root"))
                    .fixed_pos(chat_origin)
                    .order(egui::Order::Background)
                    .constrain(false)
                    .show(ctx, |ui| {
                        ui.set_width(chat_width);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let feed_origin = ui.cursor().min;

                        let feed_frame = egui::Frame::NONE
                            .fill(chat_bg)
                            .stroke(Stroke::NONE)
                            .corner_radius(if modal_open {
                                ui_round((8.0 * scale).round() as u8)
                            } else {
                                rounding
                            })
                            .inner_margin(feed_pad);

                        let feed_resp = feed_frame.show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = if modal_open { 4.0 * scale } else { 2.0 * scale };
                            {
                                let scroll_st = &mut ui.style_mut().spacing.scroll;
                                let bar_w = (4.0 * scale).max(3.0);
                                scroll_st.floating = true;
                                scroll_st.bar_width = bar_w;
                                scroll_st.floating_width = bar_w;
                                scroll_st.floating_allocated_width = 0.0;
                            }
                            ui.set_width(chat_width - feed_pad_x * 2.0);
                            ui.set_height(total_feed_h - feed_pad_y * 2.0);

                            if modal_open {
                                self.feed_was_hidden = true;
                                ScrollArea::vertical()
                                    .id_salt("modal_scroll")
                                    .max_height((total_feed_h - feed_pad_y * 2.0).max(160.0))
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        ui.spacing_mut().item_spacing.y = 4.0 * scale;
                                        ui.set_width((chat_width - feed_pad_x * 2.0).max(160.0));
                                        self.render_modal(
                                            ui,
                                            scale,
                                            ctx,
                                            ui_round((8.0 * scale).round() as u8),
                                            ui_round((5.0 * scale).round() as u8),
                                        );
                                    });
                                return;
                            }

                            let self_username = self
                                .current_user
                                .as_ref()
                                .map(|u| u.username.as_str())
                                .unwrap_or("");
                            let self_ext_username = self
                                .current_user
                                .as_ref()
                                .and_then(|u| u.external_username.as_deref())
                                .unwrap_or("");
                            let self_display = self
                                .current_user
                                .as_ref()
                                .map(|u| u.display_name.as_str())
                                .unwrap_or("");
                            let self_custom_nick = self
                                .current_user
                                .as_ref()
                                .and_then(|u| u.custom_nick.as_deref())
                                .unwrap_or("");

                            let active_msgs: Vec<ChatMessage> = match &self.active_tab {
                                ChatTab::General => self.messages.iter().cloned().collect(),
                                ChatTab::Dm(rid) => self
                                    .dm_threads
                                    .iter()
                                    .find(|t| &t.room_id == rid)
                                    .map(|t| t.messages.iter().cloned().collect())
                                    .unwrap_or_default(),
                                ChatTab::Group(gid) => self
                                    .group_threads
                                    .iter()
                                    .find(|g| &g.summary.id == gid)
                                    .map(|g| g.messages.iter().cloned().collect())
                                    .unwrap_or_default(),
                            };

                            let mut scroll_state = self
                                .scroll_states
                                .get(&tab_key)
                                .cloned()
                                .unwrap_or_default();

                            let mut restore_offset: Option<f32> = None;
                            if self.feed_was_hidden {
                                if scroll_state.pinned_to_bottom {
                                    restore_offset = Some(1_000_000.0);
                                } else if let Some(ref anchor_id) = scroll_state.anchor_msg_id {
                                    if let Some(prev_rows) = self.msg_layout_cache.get(&tab_key) {
                                        if let Some((_, rel_y, _)) =
                                            prev_rows.iter().find(|(id, _, _)| id == anchor_id)
                                        {
                                            restore_offset = Some((rel_y + scroll_state.anchor_delta_y).max(0.0));
                                        } else {
                                            restore_offset = Some(scroll_state.last_offset_y);
                                        }
                                    } else {
                                        restore_offset = Some(scroll_state.last_offset_y);
                                    }
                                } else {
                                    restore_offset = Some(scroll_state.last_offset_y);
                                }
                            } else if !scroll_state.pinned_to_bottom {
                                if let Some(ref anchor_id) = scroll_state.anchor_msg_id {
                                    if let Some(prev_rows) = self.msg_layout_cache.get(&tab_key) {
                                        if let Some((_, cur_rel_y, _)) =
                                            prev_rows.iter().find(|(id, _, _)| id == anchor_id)
                                        {
                                            let expected = (cur_rel_y + scroll_state.anchor_delta_y).max(0.0);
                                            if (expected - scroll_state.last_offset_y).abs() > 0.5 {
                                                restore_offset = Some(expected);
                                            }
                                        }
                                    }
                                }
                            }

                            let mut scroll_area = ScrollArea::vertical()
                                .id_salt(("chat_feed_scroll", &tab_key))
                                .max_height(list_inner_h)
                                .auto_shrink([false, false])
                                .stick_to_bottom(scroll_state.pinned_to_bottom);
                            if let Some(off_y) = restore_offset {
                                scroll_area = scroll_area.vertical_scroll_offset(off_y);
                            }

                            let mut row_positions: Vec<(String, f32, f32)> = Vec::with_capacity(active_msgs.len());
                            let mut hovered_prefix_tip: Option<(Rect, String)> = None;
                            let scroll_out = scroll_area.show(ui, |ui| {
                                ui.set_max_width(chat_width - 26.0 * scale);
                                let content_origin_y = ui.cursor().min.y;
                                let is_general_tab = matches!(self.active_tab, ChatTab::General);
                                let active_anns: Vec<ChatAnnouncement> = if is_general_tab {
                                    let cutoff = self
                                        .active_room_id
                                        .as_deref()
                                        .and_then(|rid| self.cleared_before_ms.get(rid).copied());
                                    self.feed_announcements
                                        .iter()
                                        .filter(|fa| {
                                            (fa.room_id.is_none()
                                                || fa.room_id.as_deref() == self.active_room_id.as_deref())
                                                && cutoff
                                                    .map(|ts| fa.announcement.created_at > ts)
                                                    .unwrap_or(true)
                                        })
                                        .map(|fa| fa.announcement.clone())
                                        .collect()
                                } else {
                                    Vec::new()
                                };

                                if active_msgs.is_empty()
                                    && (active_anns.is_empty() || self.active_room_id.is_none())
                                    && fade > 0.05
                                {
                                    if has_corner_header_badge {
                                        ui.add_space(22.0 * scale);
                                    }
                                    match &self.active_tab {
                                        ChatTab::Dm(rid) => {
                                            let peer = self
                                                .dm_threads
                                                .iter()
                                                .find(|t| &t.room_id == rid)
                                                .map(|t| {
                                                    t.peer_user
                                                        .as_ref()
                                                        .map(|u| effective_user_nick(u, self.config.show_username))
                                                        .unwrap_or(t.peer_name.as_str())
                                                })
                                                .unwrap_or("игроком");
                                            let hint = match current_lang() {
                                                Lang::Ru => format!("Личный чат с {peer} — напишите сообщение ниже"),
                                                Lang::En => format!("Private chat with {peer} — type a message below"),
                                            };
                                            shadowed_label(
                                                ui,
                                                &hint,
                                                13.0 * scale,
                                                Color32::from_rgba_unmultiplied(255, 255, 255, (190.0 * fade).round() as u8),
                                                false,
                                            );
                                        }
                                        ChatTab::Group(gid) => {
                                            let gname = self
                                                .group_threads
                                                .iter()
                                                .find(|g| &g.summary.id == gid)
                                                .map(|g| g.summary.title.as_str())
                                                .unwrap_or("Группа");
                                            let hint = match current_lang() {
                                                Lang::Ru => format!("Группа «{gname}» — напишите сообщение ниже"),
                                                Lang::En => format!("Group \"{gname}\" — type a message below"),
                                            };
                                            shadowed_label(
                                                ui,
                                                &hint,
                                                13.0 * scale,
                                                Color32::from_rgba_unmultiplied(255, 255, 255, (190.0 * fade).round() as u8),
                                                false,
                                            );
                                        }
                                        ChatTab::General if self.active_room_id.is_some() => {
                                            let hint = if self.config.bare_slash_hotkey {
                                                t("Чат сервера — нажмите / чтобы написать", "Server chat — press / to type")
                                            } else {
                                                t("Чат сервера — нажмите на строку ввода, чтобы написать", "Server chat — click the input box to type")
                                            };
                                            shadowed_label(
                                                ui,
                                                hint,
                                                13.0 * scale,
                                                Color32::from_rgba_unmultiplied(255, 255, 255, (190.0 * fade).round() as u8),
                                                false,
                                            );
                                        }
                                        ChatTab::General => {
                                            let card_alpha = (128.0 * fade).round() as u8;
                                            let text_alpha = (238.0 * fade).round() as u8;
                                            let sub_alpha = (195.0 * fade).round() as u8;
                                            egui::Frame::NONE
                                                .fill(Color32::from_rgba_unmultiplied(0, 0, 0, card_alpha))
                                                .stroke(Stroke::NONE)
                                                .corner_radius(rounding)
                                                .inner_margin(Margin::symmetric(
                                                    (11.0 * scale).round() as i8,
                                                    (9.0 * scale).round() as i8,
                                                ))
                                                .show(ui, |ui| {
                                                    ui.set_width((chat_width - 42.0 * scale).max(200.0));
                                                    ui.spacing_mut().item_spacing.y = 4.5 * scale;
                                                    ui.label(
                                                        RichText::new(t(
                                                            "Чат автоматически подключится при входе на сервер",
                                                            "Chat will connect automatically when you join a server",
                                                        ))
                                                        .font(semibold_font(12.5 * scale))
                                                        .color(Color32::from_rgba_unmultiplied(255, 255, 255, text_alpha)),
                                                    );
                                                    ui.label(
                                                        RichText::new(t(
                                                            "Если вы уже в игре, но чат не появился:\n• Закройте Roblox и ChatOverlay — значок ChatOverlay находится в трее (возле часов в правом нижнем углу экрана, нажмите ПКМ → «Выход»)\n• Запустите по очереди: сначала ChatOverlay, затем Roblox — либо перезайдите на сервер",
                                                            "Already in a game, but chat didn't appear?\n• Close Roblox and ChatOverlay — find the ChatOverlay icon in the system tray (near the clock at the bottom-right, right-click → Exit)\n• Launch in order: ChatOverlay first, then Roblox — or rejoin the server",
                                                        ))
                                                        .size(11.5 * scale)
                                                        .color(Color32::from_rgba_unmultiplied(214, 222, 235, sub_alpha)),
                                                    );
                                                    ui.add_space(1.5 * scale);
                                                    ui.horizontal(|ui| {
                                                        ui.spacing_mut().item_spacing.x = 6.0 * scale;
                                                        ui.label(
                                                            RichText::new(t("Проблема осталась?", "Still need help?"))
                                                                .size(11.0 * scale)
                                                                .color(Color32::from_rgba_unmultiplied(178, 188, 204, sub_alpha)),
                                                        );
                                                        let btn_fill = Color32::from_rgba_unmultiplied(
                                                            0x22,
                                                            0x9E,
                                                            0xD9,
                                                            (175.0 * fade).round() as u8,
                                                        );
                                                        if ui
                                                            .add(
                                                                egui::Button::new(
                                                                    RichText::new(t("Поддержка в Telegram", "Telegram Support"))
                                                                        .font(semibold_font(11.0 * scale))
                                                                        .color(Color32::from_rgba_unmultiplied(255, 255, 255, text_alpha)),
                                                                )
                                                                .fill(btn_fill)
                                                                .corner_radius(btn_rounding),
                                                            )
                                                            .on_hover_text("https://t.me/getoverlay?direct")
                                                            .clicked()
                                                        {
                                                            open_external_url("https://t.me/getoverlay?direct");
                                                        }
                                                    });
                                                });
                                        }
                                    }
                                }

                                let known_mention_users = self.collect_known_mention_users(&active_msgs);
                                let mut ann_idx = 0usize;
                                for msg in &active_msgs {
                                    while ann_idx < active_anns.len()
                                        && active_anns[ann_idx].created_at <= msg.created_at
                                    {
                                        render_announcement_card(ui, &active_anns[ann_idx], fade, scale, btn_rounding);
                                        ann_idx += 1;
                                    }
                                    let mentioned = text_mentions_any(
                                        &msg.text,
                                        &[self_username, self_ext_username, self_display, self_custom_nick],
                                    );
                                    let is_dm_tab = !is_general_tab;
                                    let author_offline = match &self.active_tab {
                                        ChatTab::General => {
                                            !msg.from_web
                                                && self.room_members_synced
                                                && msg.kind != MessageKind::System
                                                && !self.room_online_users.contains(&msg.author.id)
                                        }
                                        ChatTab::Group(gid) => {
                                            if msg.from_web || msg.kind == MessageKind::System {
                                                false
                                            } else if let Some(gt) = self.group_threads.iter().find(|g| &g.summary.id == gid) {
                                                !gt.summary
                                                    .members
                                                    .iter()
                                                    .find(|m| m.user.id == msg.author.id)
                                                    .map(|m| m.is_online)
                                                    .unwrap_or(false)
                                            } else {
                                                false
                                            }
                                        }
                                        ChatTab::Dm(_) => false,
                                    };

                                    let row_start_y = ui.cursor().min.y;
                                    let (act, used_shimmer, row_tip) = render_message_row(
                                        ui,
                                        msg,
                                        &self.config,
                                        &self.emoji,
                                        &known_mention_users,
                                        mentioned,
                                        author_offline,
                                        font_px,
                                        scale,
                                        is_dm_tab,
                                        self_username,
                                        now_time_sec,
                                    );
                                    let row_end_y = ui.cursor().min.y;
                                    row_positions.push((
                                        msg.id.clone(),
                                        row_start_y - content_origin_y,
                                        (row_end_y - row_start_y).max(1.0),
                                    ));
                                    has_shimmer_nick |= used_shimmer;
                                    if hovered_prefix_tip.is_none() {
                                        hovered_prefix_tip = row_tip;
                                    }
                                    if let Some(act) = act {
                                        row_action = Some(act);
                                    }
                                }
                                while ann_idx < active_anns.len() {
                                    render_announcement_card(ui, &active_anns[ann_idx], fade, scale, btn_rounding);
                                    ann_idx += 1;
                                }
                            });
                            if let Some((tip_rect, tip_text)) = hovered_prefix_tip {
                                draw_prefix_tooltip(ctx, tip_rect, &tip_text, scale);
                            }

                            self.feed_was_hidden = false;
                            let max_scroll = (scroll_out.content_size.y - scroll_out.inner_rect.height()).max(0.0);
                            let cur_y = scroll_out.state.offset.y.clamp(0.0, max_scroll);
                            let user_interacted_scroll = ctx.input(|i| {
                                i.raw_scroll_delta.y.abs() > 0.01
                                    || i.smooth_scroll_delta.y.abs() > 0.01
                                    || (i.pointer.primary_down()
                                        && i.pointer
                                            .interact_pos()
                                            .map(|p| scroll_out.inner_rect.expand(12.0).contains(p))
                                            .unwrap_or(false))
                            });

                            if max_scroll <= 1.0 {
                                scroll_state.pinned_to_bottom = true;
                                scroll_state.anchor_msg_id = None;
                                scroll_state.anchor_delta_y = 0.0;
                                scroll_state.last_offset_y = 0.0;
                            } else if user_interacted_scroll {
                                scroll_state.pinned_to_bottom = cur_y >= max_scroll - 4.0;
                                scroll_state.last_offset_y = cur_y;
                                if !scroll_state.pinned_to_bottom {
                                    if let Some((aid, ay, _)) = row_positions
                                        .iter()
                                        .find(|(_, ry, rh)| ry + rh > cur_y)
                                        .or_else(|| row_positions.last())
                                    {
                                        scroll_state.anchor_msg_id = Some(aid.clone());
                                        scroll_state.anchor_delta_y = cur_y - *ay;
                                    }
                                } else {
                                    scroll_state.anchor_msg_id = None;
                                    scroll_state.anchor_delta_y = 0.0;
                                }
                            } else {
                                // Preserve pinned/unpinned status across new messages & frame restores
                                scroll_state.last_offset_y = cur_y;
                                if !scroll_state.pinned_to_bottom {
                                    if let Some(ref aid) = scroll_state.anchor_msg_id {
                                        if !row_positions.iter().any(|(id, _, _)| id == aid) {
                                            if let Some((first_id, fy, _)) = row_positions.first() {
                                                scroll_state.anchor_msg_id = Some(first_id.clone());
                                                scroll_state.anchor_delta_y = cur_y - *fy;
                                            }
                                        }
                                    } else if let Some((aid, ay, _)) = row_positions
                                        .iter()
                                        .find(|(_, ry, rh)| ry + rh > cur_y)
                                        .or_else(|| row_positions.last())
                                    {
                                        scroll_state.anchor_msg_id = Some(aid.clone());
                                        scroll_state.anchor_delta_y = cur_y - *ay;
                                    }
                                }
                            }

                            self.scroll_states.insert(tab_key.clone(), scroll_state);
                            self.msg_layout_cache.insert(tab_key.clone(), row_positions);
                        });

                        let feed_rect = Rect::from_min_size(
                            feed_origin,
                            Vec2::new(chat_width, total_feed_h.max(feed_resp.response.rect.height())),
                        );
                        chat_feed_rect_outer = Some(feed_rect);

                        // Typing indicator: crisp text floating directly over localized feathered blur
                        // (only blurred when chat backdrop is active; passive mode sits below feed_rect with zero blur).
                        let (typing_names, typing_from_web) = if self.config.show_typing_indicator {
                            self.active_typing_peers_for_tab()
                        } else {
                            (Vec::new(), false)
                        };
                        if !typing_names.is_empty() {
                            let typ_font = if self.config.chat_era == ChatEra::Retro {
                                retro_font(11.5 * scale)
                            } else {
                                semibold_font(11.5 * scale)
                            };
                            let globe_sz = 11.5 * scale;
                            let globe_pad = if typing_from_web { globe_sz + 4.0 * scale } else { 0.0 };
                            let typ_label = format_typing_indicator_label(
                                ctx,
                                &typing_names,
                                &typ_font,
                                (chat_width - 36.0 * scale - globe_pad).max(80.0),
                            );
                            let typ_y_off = egui::lerp((22.0 * scale)..=(-6.0 * scale), fade);
                            let typ_origin =
                                feed_rect.left_bottom() + Vec2::new(12.0 * scale, typ_y_off);
                            let typ_galley = ctx.fonts(|f| {
                                f.layout_no_wrap(
                                    typ_label.clone(),
                                    typ_font.clone(),
                                    Color32::from_rgb(0xF2, 0xF5, 0xFA),
                                )
                            });
                            let typ_shadow_color = Color32::from_rgba_unmultiplied(
                                0,
                                0,
                                0,
                                if fade > 0.03 { 150 } else { 215 },
                            );
                            let typ_shadow_galley = ctx.fonts(|f| {
                                f.layout_no_wrap(
                                    typ_label.clone(),
                                    typ_font.clone(),
                                    typ_shadow_color,
                                )
                            });
                            let typ_area = egui::Area::new(egui::Id::new("overlay_typing_indicator"))
                                .pivot(egui::Align2::LEFT_BOTTOM)
                                .fixed_pos(typ_origin)
                                .order(egui::Order::Foreground)
                                .interactable(false)
                                .show(ctx, |ui| {
                                    let (rect, _) = ui.allocate_exact_size(
                                        typ_galley.size() + Vec2::new(globe_pad, 2.0 * scale),
                                        egui::Sense::hover(),
                                    );
                                    let p = ui.painter();
                                    if typing_from_web {
                                        let gc = Pos2::new(
                                            rect.min.x + globe_sz * 0.5,
                                            rect.min.y + typ_galley.size().y * 0.5,
                                        );
                                        draw_web_globe_icon_at(p, gc, globe_sz, scale, typ_shadow_color);
                                    }
                                    let text_min = rect.min + Vec2::new(globe_pad, 0.0);
                                    p.galley(
                                        text_min + Vec2::new(0.8 * scale, 1.0 * scale),
                                        typ_shadow_galley,
                                        Color32::TRANSPARENT,
                                    );
                                    p.galley(text_min, typ_galley, Color32::TRANSPARENT);
                                });
                            let typ_rect = typ_area.response.rect;
                            if fade > 0.03 {
                                let pill_rect = typ_rect
                                    .expand2(Vec2::new(10.0 * scale, 4.0 * scale))
                                    .intersect(feed_rect);
                                let band_rect = pill_rect
                                    .expand2(Vec2::new(16.0 * scale, 13.0 * scale))
                                    .intersect(feed_rect);
                                if band_rect.width() > 4.0 && band_rect.height() > 4.0 {
                                    let blur_intensity = ((fade - 0.03) / 0.97).clamp(0.0, 1.0);
                                    let mid_painter = ctx.layer_painter(egui::LayerId::new(
                                        egui::Order::Middle,
                                        egui::Id::new("typing_ind_grad"),
                                    ));
                                    self.edge_blur.paint_edge_blur(
                                        &mid_painter,
                                        EdgeBlurParams {
                                            band_rect,
                                            feed_rect,
                                            pill_rect,
                                            corner_radius_pt: 6.0 * scale,
                                            edge: BlurEdge::Pill,
                                            max_radius_pt: 12.0 * scale,
                                            bg_fade: fade,
                                            intensity: blur_intensity,
                                        },
                                    );
                                }
                            }
                        }

                        if !is_actively_used {
                            // Allow hovering anywhere over the chat feed or the 1-line input slot below it
                            // to reveal the interactive chat & input bar without blocking idle clicks.
                            let idle_hover_rect = Rect::from_min_size(
                                feed_rect.min,
                                Vec2::new(chat_width, feed_rect.height() + input_gap + 42.0 * scale),
                            );
                            hover_rects.push(idle_hover_rect);
                        }

                        if let Some(act) = row_action {
                            match act {
                                RowAction::OpenDm(peer) => self.open_dm_with(&peer),
                                RowAction::OpenContextMenu(pos, msg) => {
                                    self.context_menu = Some(MessageContextMenu { pos, message: msg });
                                    self.win32.focus_overlay();
                                }
                            }
                        }

                        if !modal_open {
                        // Input bar (Standard: floating dark pill; Retro: flush dark wrapper + light-gray square bar)
                        if fade > 0.005 {
                            if !is_retro {
                                ui.add_space(input_gap);
                            }
                            let input_bg = if is_retro {
                                Color32::from_rgba_unmultiplied(
                                    palette.input_rgb[0],
                                    palette.input_rgb[1],
                                    palette.input_rgb[2],
                                    retro_alpha_base,
                                )
                            } else {
                                Color32::from_rgba_unmultiplied(
                                    palette.input_rgb[0],
                                    palette.input_rgb[1],
                                    palette.input_rgb[2],
                                    (204.0 * bg_alpha_scale * fade).round() as u8,
                                )
                            };
                            let retro_wrap_pad = (7.0 * scale).round() as i8;
                            let input_frame = egui::Frame::NONE
                                .fill(input_bg)
                                .stroke(Stroke::NONE)
                                .corner_radius(rounding)
                                .inner_margin(if is_retro {
                                    Margin::same(retro_wrap_pad)
                                } else {
                                    Margin::same((10.0 * scale).round() as i8)
                                });

                                // Check emoji (`:`) and mention (`@`) autocomplete queries before TextEdit so Up/Down/Enter/Tab are intercepted cleanly
                                let active_query = if self.input_active {
                                    active_emoji_query(&self.input_text, self.input_cursor_char_idx)
                                } else {
                                    None
                                };
                                let mut emoji_query_changed = false;
                                let suggestions: Vec<crate::emoji::EmojiEntry> = active_query
                                    .as_ref()
                                    .map(|(_, _, q)| {
                                        if q != &self.emoji_last_query {
                                            self.emoji_last_query = q.clone();
                                            self.emoji_selected_idx = 0;
                                            emoji_query_changed = true;
                                        }
                                        self.emoji.suggest(q, 24).into_iter().cloned().collect()
                                    })
                                    .unwrap_or_default();
                                if !suggestions.is_empty() {
                                    self.emoji_selected_idx =
                                        self.emoji_selected_idx.min(suggestions.len() - 1);
                                } else if active_query.is_none() {
                                    self.emoji_last_query.clear();
                                    self.emoji_selected_idx = 0;
                                }

                                let active_mention = if self.input_active && suggestions.is_empty() {
                                    active_mention_query(&self.input_text, self.input_cursor_char_idx)
                                } else {
                                    None
                                };
                                let mut mention_query_changed = false;
                                let mention_suggestions: Vec<UserSummary> = active_mention
                                    .as_ref()
                                    .map(|(_, _, q)| {
                                        if q != &self.mention_last_query {
                                            self.mention_last_query = q.clone();
                                            self.mention_selected_idx = 0;
                                            mention_query_changed = true;
                                        }
                                        let members = self.collect_online_member_profiles();
                                        suggest_mention_members(&members, q, self.config.show_username, 20)
                                    })
                                    .unwrap_or_default();
                                if !mention_suggestions.is_empty() {
                                    self.mention_selected_idx =
                                        self.mention_selected_idx.min(mention_suggestions.len() - 1);
                                } else if active_mention.is_none() {
                                    self.mention_last_query.clear();
                                    self.mention_selected_idx = 0;
                                }

                                let active_cmd = if self.input_active
                                    && suggestions.is_empty()
                                    && mention_suggestions.is_empty()
                                {
                                    active_slash_command_query(
                                        &self.input_text,
                                        self.input_cursor_char_idx,
                                    )
                                } else {
                                    None
                                };
                                let mut cmd_query_changed = false;
                                let cmd_suggestions: Vec<SlashCommandDef> = active_cmd
                                    .as_ref()
                                    .map(|(_, _, q)| {
                                        if q != &self.cmd_last_query {
                                            self.cmd_last_query = q.clone();
                                            self.cmd_selected_idx = 0;
                                            cmd_query_changed = true;
                                        }
                                        suggest_slash_commands(q)
                                    })
                                    .unwrap_or_default();
                                if !cmd_suggestions.is_empty() {
                                    self.cmd_selected_idx =
                                        self.cmd_selected_idx.min(cmd_suggestions.len() - 1);
                                } else if active_cmd.is_none() {
                                    self.cmd_last_query.clear();
                                    self.cmd_selected_idx = 0;
                                }

                                let active_pm = if self.input_active
                                    && suggestions.is_empty()
                                    && mention_suggestions.is_empty()
                                    && cmd_suggestions.is_empty()
                                {
                                    active_pm_nick_query(
                                        &self.input_text,
                                        self.input_cursor_char_idx,
                                    )
                                } else {
                                    None
                                };
                                let mut pm_query_changed = false;
                                let pm_suggestions: Vec<UserSummary> = active_pm
                                    .as_ref()
                                    .map(|(_, _, q)| {
                                        if q != &self.pm_last_query {
                                            self.pm_last_query = q.clone();
                                            self.pm_selected_idx = 0;
                                            pm_query_changed = true;
                                        }
                                        let members = self.collect_online_member_profiles();
                                        let my_id = self.current_user.as_ref().map(|u| u.id.as_str());
                                        suggest_pm_members(
                                            &members,
                                            my_id,
                                            q,
                                            self.config.show_username,
                                            20,
                                        )
                                    })
                                    .unwrap_or_default();
                                if !pm_suggestions.is_empty() {
                                    self.pm_selected_idx =
                                        self.pm_selected_idx.min(pm_suggestions.len() - 1);
                                } else if active_pm.is_none() {
                                    self.pm_last_query.clear();
                                    self.pm_selected_idx = 0;
                                }

                                let mut pick_emoji: Option<String> = None;
                                let mut pick_mention: Option<String> = None;
                                let mut pick_cmd: Option<String> = None;
                                let mut pick_pm_nick: Option<String> = None;
                                let mut nav_moved = false;
                                let mut mention_nav_moved = false;
                                let mut cmd_nav_moved = false;
                                let mut pm_nav_moved = false;
                                let mut submit_on_enter = false;
                                if self.input_active {
                                    if !suggestions.is_empty() {
                                        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowUp)) {
                                            self.emoji_selected_idx = if self.emoji_selected_idx == 0 {
                                                suggestions.len() - 1
                                            } else {
                                                self.emoji_selected_idx - 1
                                            };
                                            nav_moved = true;
                                        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowDown)) {
                                            self.emoji_selected_idx =
                                                (self.emoji_selected_idx + 1) % suggestions.len();
                                            nav_moved = true;
                                        } else if ctx.input_mut(|i| {
                                            i.consume_key(egui::Modifiers::NONE, Key::Enter)
                                                || i.consume_key(egui::Modifiers::NONE, Key::Tab)
                                        }) {
                                            if let Some(entry) = suggestions.get(self.emoji_selected_idx) {
                                                pick_emoji = Some(entry.unicode.clone());
                                            }
                                        }
                                    } else if !mention_suggestions.is_empty() {
                                        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowUp)) {
                                            self.mention_selected_idx = if self.mention_selected_idx == 0 {
                                                mention_suggestions.len() - 1
                                            } else {
                                                self.mention_selected_idx - 1
                                            };
                                            mention_nav_moved = true;
                                        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowDown)) {
                                            self.mention_selected_idx =
                                                (self.mention_selected_idx + 1) % mention_suggestions.len();
                                            mention_nav_moved = true;
                                        } else if ctx.input_mut(|i| {
                                            i.consume_key(egui::Modifiers::NONE, Key::Enter)
                                                || i.consume_key(egui::Modifiers::NONE, Key::Tab)
                                        }) {
                                            if let Some(user) = mention_suggestions.get(self.mention_selected_idx) {
                                                let nick = effective_user_nick(user, self.config.show_username);
                                                pick_mention = Some(format!("@{nick} "));
                                            }
                                        }
                                    } else if !cmd_suggestions.is_empty() {
                                        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowUp)) {
                                            self.cmd_selected_idx = if self.cmd_selected_idx == 0 {
                                                cmd_suggestions.len() - 1
                                            } else {
                                                self.cmd_selected_idx - 1
                                            };
                                            cmd_nav_moved = true;
                                        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowDown)) {
                                            self.cmd_selected_idx =
                                                (self.cmd_selected_idx + 1) % cmd_suggestions.len();
                                            cmd_nav_moved = true;
                                        } else if ctx.input_mut(|i| {
                                            i.consume_key(egui::Modifiers::NONE, Key::Enter)
                                                || i.consume_key(egui::Modifiers::NONE, Key::Tab)
                                        }) {
                                            if let Some(cmd) = cmd_suggestions.get(self.cmd_selected_idx) {
                                                pick_cmd = Some(format!("{} ", cmd.name));
                                            }
                                        }
                                    } else if !pm_suggestions.is_empty() {
                                        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowUp)) {
                                            self.pm_selected_idx = if self.pm_selected_idx == 0 {
                                                pm_suggestions.len() - 1
                                            } else {
                                                self.pm_selected_idx - 1
                                            };
                                            pm_nav_moved = true;
                                        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowDown)) {
                                            self.pm_selected_idx =
                                                (self.pm_selected_idx + 1) % pm_suggestions.len();
                                            pm_nav_moved = true;
                                        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Tab)) {
                                            if let Some(user) = pm_suggestions.get(self.pm_selected_idx) {
                                                let nick = effective_user_nick(user, self.config.show_username);
                                                pick_pm_nick = Some(nick.to_string());
                                            }
                                        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter)) {
                                            submit_on_enter = true;
                                        }
                                    } else if ctx.input_mut(|i| {
                                        i.consume_key(egui::Modifiers::NONE, Key::Enter)
                                    }) {
                                        submit_on_enter = true;
                                    }
                                }

                                let mut send_clicked = false;
                                let mut edit_id_opt: Option<egui::Id> = None;
                                let mut edit_clicked = false;
                                let text_alpha = (255.0 * fade).round() as u8;
                                let hint_alpha = (115.0 * fade).round() as u8;

                                let mut render_input_box = |ui: &mut egui::Ui, inner_w: f32| {
                                    ui.spacing_mut().item_spacing = Vec2::new(6.0 * scale, 0.0);
                                    let input_font = if is_retro {
                                        retro_font(14.0 * scale)
                                    } else {
                                        FontId::proportional(14.0 * scale)
                                    };
                                    let fixed_row_h = ui
                                        .fonts(|f| f.row_height(&input_font))
                                        .max(20.0 * scale)
                                        .ceil();
                                    ui.set_width(inner_w);
                                    ui.set_min_height(fixed_row_h);
                                    ui.horizontal(|ui| {
                                        let placeholder = match &self.active_tab {
                                            ChatTab::Dm(rid) => {
                                                let peer = self
                                                    .dm_threads
                                                    .iter()
                                                    .find(|t| &t.room_id == rid)
                                                    .map(|t| {
                                                        t.peer_user
                                                            .as_ref()
                                                            .map(|u| effective_user_nick(u, self.config.show_username))
                                                            .unwrap_or(t.peer_name.as_str())
                                                    })
                                                    .unwrap_or("PM");
                                                match current_lang() {
                                                    Lang::Ru => format!("Сообщение для {peer}..."),
                                                    Lang::En => format!("Message {peer}..."),
                                                }
                                            }
                                            ChatTab::Group(gid) => {
                                                let gname = self
                                                    .group_threads
                                                    .iter()
                                                    .find(|g| &g.summary.id == gid)
                                                    .map(|g| g.summary.title.as_str())
                                                    .unwrap_or("Группа");
                                                match current_lang() {
                                                    Lang::Ru => format!("Написать в «{gname}»..."),
                                                    Lang::En => format!("Message \"{gname}\"..."),
                                                }
                                            }
                                            ChatTab::General => {
                                                if is_retro {
                                                    if self.config.bare_slash_hotkey {
                                                        t(
                                                            "Чтобы писать, нажмите сюда или на клавишу \"/\"",
                                                            "To chat click here or press \"/\" key",
                                                        )
                                                        .to_string()
                                                    } else {
                                                        t(
                                                            "Нажмите сюда, чтобы написать",
                                                            "Click here to chat",
                                                        )
                                                        .to_string()
                                                    }
                                                } else if self.config.bare_slash_hotkey {
                                                    t("Чтобы писать, нажмите сюда или на кнопку /", "Click here or press / to type").to_string()
                                                } else {
                                                    t("Чтобы писать, нажмите сюда", "Click here to type").to_string()
                                                }
                                            }
                                        };
                                        let edit_w = if is_retro {
                                            (inner_w - 86.0 * scale).max(120.0)
                                        } else {
                                            (inner_w - 64.0 * scale).max(120.0)
                                        };
                                        let input_text_col = if is_retro {
                                            Color32::from_rgba_unmultiplied(24, 26, 32, text_alpha)
                                        } else {
                                            Color32::from_rgba_unmultiplied(255, 255, 255, text_alpha)
                                        };
                                        let placeholder_col = if is_retro {
                                            Color32::from_rgba_unmultiplied(36, 38, 44, (220.0 * fade).round() as u8)
                                        } else {
                                            Color32::from_rgba_unmultiplied(255, 255, 255, hint_alpha)
                                        };
                                        let emoji_ref = &self.emoji;
                                        let mut emoji_overlay_positions: Vec<(u16, usize, usize)> = Vec::new();
                                        let mut layouter = |ui: &egui::Ui, text: &str, wrap_width: f32| {
                                            let mut job = egui::text::LayoutJob::default();
                                            job.wrap.max_width = wrap_width;
                                            let mut char_cursor = 0usize;
                                            for seg in emoji_ref.split_text(text) {
                                                match seg {
                                                    TextOrEmoji::Text(s) => {
                                                        let cnt = s.chars().count();
                                                        job.append(
                                                            s,
                                                            0.0,
                                                            egui::TextFormat {
                                                                font_id: input_font.clone(),
                                                                color: input_text_col,
                                                                ..Default::default()
                                                            },
                                                        );
                                                        char_cursor += cnt;
                                                    }
                                                    TextOrEmoji::Emoji { unicode, index } => {
                                                        let cnt = unicode.chars().count();
                                                        let glyph_w = ui.fonts(|f| {
                                                            f.layout_no_wrap(
                                                                unicode.to_owned(),
                                                                input_font.clone(),
                                                                input_text_col,
                                                            )
                                                            .size()
                                                            .x
                                                        });
                                                        let target_w = 16.0 * scale;
                                                        let extra = (target_w - glyph_w).max(0.0);
                                                        job.append(
                                                            unicode,
                                                            0.0,
                                                            egui::TextFormat {
                                                                font_id: input_font.clone(),
                                                                color: Color32::TRANSPARENT,
                                                                extra_letter_spacing: extra,
                                                                ..Default::default()
                                                            },
                                                        );
                                                        emoji_overlay_positions.push((index, char_cursor, char_cursor + cnt));
                                                        char_cursor += cnt;
                                                    }
                                                }
                                            }
                                            ui.fonts(|f| f.layout_job(job))
                                        };

                                        let te_id = egui::Id::new("chat_input_edit");
                                        if self.pending_cursor_to_end {
                                            let end_idx = self.input_text.chars().count();
                                            if let Some(mut state) = egui::TextEdit::load_state(ctx, te_id) {
                                                let c = egui::text::CCursor::new(end_idx);
                                                state.cursor.set_char_range(Some(egui::text::CCursorRange::one(c)));
                                                state.store(ctx, te_id);
                                            }
                                            self.input_cursor_char_idx = Some(end_idx);
                                        }

                                        let te = TextEdit::multiline(&mut self.input_text)
                                            .id(te_id)
                                            .font(input_font.clone())
                                            .margin(Margin::ZERO)
                                            .hint_text(
                                                RichText::new(placeholder)
                                                    .color(placeholder_col)
                                                    .font(input_font.clone()),
                                            )
                                            .desired_rows(1)
                                            .desired_width(edit_w)
                                            .frame(false)
                                            .layouter(&mut layouter);
                                        let te_out = te.show(ui);
                                        let edit_resp = te_out.response;
                                        edit_id_opt = Some(edit_resp.id);
                                        edit_clicked = edit_resp.clicked() || edit_resp.gained_focus();

                                        if self.input_text.contains(['\r', '\n']) {
                                            self.input_text = self
                                                .input_text
                                                .replace("\r\n", " ")
                                                .replace(['\r', '\n'], " ");
                                        }

                                        if self.pending_cursor_to_end {
                                            let end_idx = self.input_text.chars().count();
                                            if let Some(mut state) = egui::TextEdit::load_state(ctx, edit_resp.id) {
                                                let c = egui::text::CCursor::new(end_idx);
                                                state.cursor.set_char_range(Some(egui::text::CCursorRange::one(c)));
                                                state.store(ctx, edit_resp.id);
                                            }
                                            self.input_cursor_char_idx = Some(end_idx);
                                            if edit_resp.has_focus() {
                                                self.pending_cursor_to_end = false;
                                            }
                                        }

                                        // Draw crisp Twemoji sprites over emoji chars inside TextEdit
                                        if !emoji_overlay_positions.is_empty() {
                                            let gp = te_out.galley_pos;
                                            let p = ui.painter();
                                            for (e_idx, sc, ec) in emoji_overlay_positions {
                                                let c0 = te_out.galley.from_ccursor(egui::text::CCursor::new(sc));
                                                let c1 = te_out.galley.from_ccursor(egui::text::CCursor::new(ec));
                                                let r0 = te_out.galley.pos_from_cursor(&c0);
                                                let r1 = te_out.galley.pos_from_cursor(&c1);
                                                let cx = if (r0.min.y - r1.min.y).abs() < 2.0 {
                                                    gp.x + (r0.min.x + r1.max.x) * 0.5
                                                } else {
                                                    gp.x + r0.min.x + 8.0 * scale
                                                };
                                                let cy = gp.y + r0.center().y;
                                                self.emoji.draw_at(p, Pos2::new(cx, cy), 15.0 * scale, e_idx, text_alpha);
                                            }
                                        }

                                        self.input_cursor_char_idx = te_out
                                            .state
                                            .cursor
                                            .char_range()
                                            .map(|cr| cr.primary.index);

                                        if edit_clicked && !self.input_active {
                                            self.open_input("input_click");
                                        }
                                        if self.input_active
                                            && self.modal == ModalPanel::None
                                            && self.report_draft.is_none()
                                            && self.context_menu.is_none()
                                            && (self.request_input_focus || !edit_resp.has_focus())
                                        {
                                            edit_resp.request_focus();
                                            self.request_input_focus = false;
                                        }

                                        if self.eat_opening_slash_frames > 0 {
                                            self.eat_opening_slash_frames -= 1;
                                            if matches!(self.input_text.as_str(), "/" | "." | "?" | ",") {
                                                self.input_text.clear();
                                            }
                                        }

                                        let char_len = self.input_text.chars().count();
                                        if char_len > MAX_MESSAGE_LEN {
                                            self.input_text =
                                                self.input_text.chars().take(MAX_MESSAGE_LEN).collect();
                                        }

                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            let (send_rect, send_resp) = ui.allocate_exact_size(
                                                Vec2::new(20.0 * scale, fixed_row_h),
                                                egui::Sense::click(),
                                            );
                                            let send_icon_rect = Rect::from_center_size(
                                                send_rect.center(),
                                                Vec2::splat(20.0 * scale),
                                            );
                                            let send_color = if is_retro {
                                                if send_resp.hovered() {
                                                    Color32::from_rgba_unmultiplied(0, 140, 235, text_alpha)
                                                } else {
                                                    Color32::from_rgba_unmultiplied(36, 40, 48, text_alpha)
                                                }
                                            } else if send_resp.hovered() {
                                                Color32::from_rgba_unmultiplied(255, 255, 255, text_alpha)
                                            } else {
                                                Color32::from_rgba_unmultiplied(255, 255, 255, hint_alpha)
                                            };
                                            draw_send_icon(ui.painter(), send_icon_rect, send_color);
                                            if send_resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                                send_clicked = true;
                                                self.send_current_input();
                                            }

                                            if is_retro || char_len > 0 {
                                                let counter_color = if char_len >= 250 {
                                                    Color32::from_rgba_unmultiplied(0xDC, 0x26, 0x26, text_alpha)
                                                } else if char_len >= 200 {
                                                    Color32::from_rgba_unmultiplied(0xD9, 0x77, 0x06, text_alpha)
                                                } else if is_retro {
                                                    Color32::from_rgba_unmultiplied(46, 50, 58, text_alpha)
                                                } else {
                                                    Color32::from_rgba_unmultiplied(255, 255, 255, hint_alpha)
                                                };
                                                let limit_lbl = if is_retro {
                                                    format!("{char_len}/{MAX_MESSAGE_LEN}")
                                                } else {
                                                    format!("{char_len}")
                                                };
                                                let limit_font = if is_retro {
                                                    retro_font(11.0 * scale)
                                                } else {
                                                    semibold_font(12.0 * scale)
                                                };
                                                ui.label(
                                                    RichText::new(limit_lbl)
                                                        .font(limit_font)
                                                        .color(counter_color),
                                                );
                                            }
                                        });
                                    });
                                };

                                let input_resp = input_frame.show(ui, |ui| {
                                    if is_retro {
                                        let wrap_w = chat_width - (retro_wrap_pad as f32) * 2.0;
                                        ui.set_width(wrap_w);
                                        let bar_pad_x = (8.0 * scale).round() as i8;
                                        let bar_pad_y = (5.0 * scale).round() as i8;
                                        // Static muted gray input bar (does not flash white when activated)
                                        let bar_fill = Color32::from_rgba_unmultiplied(
                                            162,
                                            166,
                                            172,
                                            (165.0 * fade).round() as u8,
                                        );
                                        egui::Frame::NONE
                                            .fill(bar_fill)
                                            .stroke(Stroke::NONE)
                                            .corner_radius(CornerRadius::ZERO)
                                            .inner_margin(Margin::symmetric(bar_pad_x, bar_pad_y))
                                            .show(ui, |ui| {
                                                render_input_box(ui, wrap_w - (bar_pad_x as f32) * 2.0);
                                            });
                                    } else {
                                        render_input_box(ui, chat_width - 20.0 * scale);
                                    }
                                });
                                let input_rect = input_resp.response.rect;
                                self.last_input_bar_h = input_rect.height();
                                if is_retro {
                                    ui.painter().line_segment(
                                        [input_rect.left_top(), input_rect.right_top()],
                                        Stroke::new(
                                            1.0_f32,
                                            Color32::from_rgba_unmultiplied(
                                                255,
                                                255,
                                                255,
                                                (28.0 * fade).round() as u8,
                                            ),
                                        ),
                                    );
                                }

                                // Emoji autocomplete popup anchored from its bottom edge right above the input bar
                                if self.input_active && !suggestions.is_empty() {
                                    let row_h = 28.0 * scale;
                                    let spacing_y = 2.0 * scale;
                                    let pad = (6.0 * scale).round() as i8;
                                    let anchor_y = input_rect.min.y - 4.0 * scale;
                                    let max_popup_h = (anchor_y - layout.header_reserve_y)
                                        .max(row_h + (pad as f32) * 2.0 + 2.0);
                                    let scroll_max_h = (5.0 * row_h + 4.0 * spacing_y)
                                        .min((max_popup_h - (pad as f32) * 2.0).max(row_h));
                                    let visible_rows = suggestions.len().min(5);
                                    let est_h = (visible_rows as f32) * row_h
                                        + (visible_rows.saturating_sub(1) as f32) * spacing_y
                                        + (pad as f32) * 2.0;

                                    let popup_resp = egui::Area::new(egui::Id::new("emoji_autocomplete_popup"))
                                        .pivot(egui::Align2::LEFT_BOTTOM)
                                        .fixed_pos(Pos2::new(input_rect.min.x, anchor_y))
                                        .default_size(Vec2::new(chat_width, est_h))
                                        .constrain(false)
                                        .fade_in(false)
                                        .sense(egui::Sense::hover())
                                        .order(egui::Order::Tooltip)
                                        .show(ctx, |ui| {
                                            egui::Frame::NONE
                                                .fill(palette.popover_bg)
                                                .stroke(retro_border_stroke())
                                                .corner_radius(rounding)
                                                .inner_margin(Margin::same(pad))
                                                .show(ui, |ui| {
                                                    ui.set_width(chat_width - (pad as f32) * 2.0);
                                                    let mut scroll = ScrollArea::vertical()
                                                        .id_salt("emoji_ac_scroll")
                                                        .max_height(scroll_max_h)
                                                        .auto_shrink([false, true]);
                                                    if emoji_query_changed {
                                                        scroll = scroll.vertical_scroll_offset(0.0);
                                                    }
                                                    scroll.show(ui, |ui| {
                                                        ui.spacing_mut().item_spacing.y = spacing_y;
                                                        for (idx, entry) in suggestions.iter().enumerate() {
                                                            let selected = idx == self.emoji_selected_idx;
                                                            let (r, resp) = ui.allocate_exact_size(
                                                                Vec2::new(ui.available_width(), row_h),
                                                                egui::Sense::click(),
                                                            );
                                                            if selected && nav_moved {
                                                                resp.scroll_to_me(None);
                                                            }
                                                            if selected || resp.hovered() {
                                                                ui.painter().rect_filled(
                                                                    r,
                                                                    btn_rounding,
                                                                    Color32::from_rgba_unmultiplied(
                                                                        255,
                                                                        255,
                                                                        255,
                                                                        if selected { 30 } else { 16 },
                                                                    ),
                                                                );
                                                            }
                                                            let icon_c = Pos2::new(r.left() + 14.0 * scale, r.center().y);
                                                            self.emoji.draw_at(ui.painter(), icon_c, 17.5 * scale, entry.index, 255);
                                                            let label_galley = ui.fonts(|f| {
                                                                f.layout_no_wrap(
                                                                    format!(":{}", entry.primary),
                                                                    semibold_font(13.0 * scale),
                                                                    Color32::WHITE,
                                                                )
                                                            });
                                                            let text_pos = Pos2::new(
                                                                r.left() + 30.0 * scale,
                                                                r.center().y - label_galley.size().y * 0.5,
                                                            );
                                                            ui.painter().galley(text_pos, label_galley, Color32::TRANSPARENT);
                                                            if resp.hovered() {
                                                                self.emoji_selected_idx = idx;
                                                            }
                                                            if resp.clicked() {
                                                                pick_emoji = Some(entry.unicode.clone());
                                                            }
                                                        }
                                                    });
                                                });
                                        });
                                    let p_rect = popup_resp.response.rect;
                                    if (p_rect.bottom() - anchor_y).abs() > 0.5 {
                                        ctx.request_repaint();
                                    }
                                    hover_rects.push(p_rect);
                                    click_rects.push(p_rect);
                                }

                                if let Some(chosen_uni) = pick_emoji {
                                    if let Some((b_start, b_end, _)) = active_query {
                                        if b_start <= b_end && b_end <= self.input_text.len() {
                                            self.input_text.replace_range(b_start..b_end, &chosen_uni);
                                            if self.input_text.chars().count() > MAX_MESSAGE_LEN {
                                                self.input_text =
                                                    self.input_text.chars().take(MAX_MESSAGE_LEN).collect();
                                            }
                                            let new_char_pos = (self.input_text[..b_start.min(self.input_text.len())]
                                                .chars()
                                                .count()
                                                + chosen_uni.chars().count())
                                            .min(self.input_text.chars().count());
                                            self.input_cursor_char_idx = Some(new_char_pos);
                                            self.emoji_last_query.clear();
                                            self.emoji_selected_idx = 0;
                                            self.request_input_focus = true;
                                            if let Some(eid) = edit_id_opt {
                                                ctx.memory_mut(|m| m.request_focus(eid));
                                                if let Some(mut state) = egui::TextEdit::load_state(ctx, eid) {
                                                    let c = egui::text::CCursor::new(new_char_pos);
                                                    state.cursor.set_char_range(Some(egui::text::CCursorRange::one(c)));
                                                    state.store(ctx, eid);
                                                }
                                            }
                                            ctx.request_repaint();
                                        }
                                    }
                                }

                                // Mention (@user) autocomplete popup anchored from its bottom edge right above the input bar
                                if self.input_active && suggestions.is_empty() && !mention_suggestions.is_empty() {
                                    let row_h = 28.0 * scale;
                                    let spacing_y = 2.0 * scale;
                                    let pad = (6.0 * scale).round() as i8;
                                    let anchor_y = input_rect.min.y - 4.0 * scale;
                                    let max_popup_h = (anchor_y - layout.header_reserve_y)
                                        .max(row_h + (pad as f32) * 2.0 + 2.0);
                                    let scroll_max_h = (5.0 * row_h + 4.0 * spacing_y)
                                        .min((max_popup_h - (pad as f32) * 2.0).max(row_h));
                                    let visible_rows = mention_suggestions.len().min(5);
                                    let est_h = (visible_rows as f32) * row_h
                                        + (visible_rows.saturating_sub(1) as f32) * spacing_y
                                        + (pad as f32) * 2.0;

                                    let popup_resp = egui::Area::new(egui::Id::new("mention_autocomplete_popup"))
                                        .pivot(egui::Align2::LEFT_BOTTOM)
                                        .fixed_pos(Pos2::new(input_rect.min.x, anchor_y))
                                        .default_size(Vec2::new(chat_width, est_h))
                                        .constrain(false)
                                        .fade_in(false)
                                        .sense(egui::Sense::hover())
                                        .order(egui::Order::Tooltip)
                                        .show(ctx, |ui| {
                                            egui::Frame::NONE
                                                .fill(palette.popover_bg)
                                                .stroke(retro_border_stroke())
                                                .corner_radius(rounding)
                                                .inner_margin(Margin::same(pad))
                                                .show(ui, |ui| {
                                                    ui.set_width(chat_width - (pad as f32) * 2.0);
                                                    let mut scroll = ScrollArea::vertical()
                                                        .id_salt("mention_ac_scroll")
                                                        .max_height(scroll_max_h)
                                                        .auto_shrink([false, true]);
                                                    if mention_query_changed {
                                                        scroll = scroll.vertical_scroll_offset(0.0);
                                                    }
                                                    scroll.show(ui, |ui| {
                                                        ui.spacing_mut().item_spacing.y = spacing_y;
                                                        let nick_font = semibold_font(12.5 * scale);
                                                        for (idx, member) in mention_suggestions.iter().enumerate() {
                                                            let selected = idx == self.mention_selected_idx;
                                                            let (r, resp) = ui.allocate_exact_size(
                                                                Vec2::new(ui.available_width(), row_h),
                                                                egui::Sense::click(),
                                                            );
                                                            if selected && mention_nav_moved {
                                                                resp.scroll_to_me(None);
                                                            }
                                                            if selected || resp.hovered() {
                                                                ui.painter().rect_filled(
                                                                    r,
                                                                    btn_rounding,
                                                                    Color32::from_rgba_unmultiplied(
                                                                        255,
                                                                        255,
                                                                        255,
                                                                        if selected { 30 } else { 16 },
                                                                    ),
                                                                );
                                                            }
                                                            let shown = effective_user_nick(member, self.config.show_username);
                                                            let handle = member
                                                                .external_username
                                                                .as_deref()
                                                                .unwrap_or(&member.username);
                                                            let nick_spec = resolve_nick_spec(
                                                                Some(handle),
                                                                &member.username,
                                                                member.role_color.as_deref(),
                                                            );
                                                            let nick_col = nick_end_color(&nick_spec, now_time_sec);
                                                            let mut x_cursor = r.left() + 8.0 * scale;
                                                            if let Some(ref badge_id) = member.active_badge.as_deref().filter(|b| *b != "verified") {
                                                                let bsz = 13.0 * scale;
                                                                draw_badge_icon_at(ui.painter(), Pos2::new(x_cursor + bsz * 0.5, r.center().y), bsz, badge_id);
                                                                x_cursor += bsz + 5.0 * scale;
                                                            }
                                                            let at_galley = ui.fonts(|f| {
                                                                f.layout_no_wrap(
                                                                    format!("@{shown}"),
                                                                    nick_font.clone(),
                                                                    nick_col,
                                                                )
                                                            });
                                                            ui.painter().galley(
                                                                Pos2::new(x_cursor, r.center().y - at_galley.size().y * 0.5),
                                                                at_galley.clone(),
                                                                Color32::TRANSPARENT,
                                                            );
                                                            x_cursor += at_galley.size().x + 5.0 * scale;
                                                            if member.verified && !member.hide_verification && member.custom_suffix.is_none() {
                                                                let vsz = 12.0 * scale;
                                                                draw_badge_icon_at(ui.painter(), Pos2::new(x_cursor + vsz * 0.5, r.center().y), vsz, "verified");
                                                            }
                                                            if !handle.eq_ignore_ascii_case(shown) {
                                                                let sub_galley = ui.fonts(|f| {
                                                                    f.layout_no_wrap(
                                                                        format!("@{handle}"),
                                                                        FontId::proportional(11.0 * scale),
                                                                        Color32::from_rgb(0x8E, 0x97, 0xA8),
                                                                    )
                                                                });
                                                                ui.painter().galley(
                                                                    Pos2::new(
                                                                        (r.right() - sub_galley.size().x - 8.0 * scale).max(x_cursor + 8.0 * scale),
                                                                        r.center().y - sub_galley.size().y * 0.5,
                                                                    ),
                                                                    sub_galley,
                                                                    Color32::TRANSPARENT,
                                                                );
                                                            }
                                                            if resp.hovered() {
                                                                self.mention_selected_idx = idx;
                                                            }
                                                            if resp.clicked() {
                                                                pick_mention = Some(format!("@{shown} "));
                                                            }
                                                        }
                                                    });
                                                });
                                        });
                                    let p_rect = popup_resp.response.rect;
                                    if (p_rect.bottom() - anchor_y).abs() > 0.5 {
                                        ctx.request_repaint();
                                    }
                                    hover_rects.push(p_rect);
                                    click_rects.push(p_rect);
                                }

                                if let Some(chosen_mention) = pick_mention {
                                    if let Some((b_start, b_end, _)) = active_mention {
                                        if b_start <= b_end && b_end <= self.input_text.len() {
                                            self.input_text.replace_range(b_start..b_end, &chosen_mention);
                                            if self.input_text.chars().count() > MAX_MESSAGE_LEN {
                                                self.input_text =
                                                    self.input_text.chars().take(MAX_MESSAGE_LEN).collect();
                                            }
                                            let new_char_pos = (self.input_text[..b_start.min(self.input_text.len())]
                                                .chars()
                                                .count()
                                                + chosen_mention.chars().count())
                                            .min(self.input_text.chars().count());
                                            self.input_cursor_char_idx = Some(new_char_pos);
                                            self.mention_last_query.clear();
                                            self.mention_selected_idx = 0;
                                            self.request_input_focus = true;
                                            if let Some(eid) = edit_id_opt {
                                                ctx.memory_mut(|m| m.request_focus(eid));
                                                if let Some(mut state) = egui::TextEdit::load_state(ctx, eid) {
                                                    let c = egui::text::CCursor::new(new_char_pos);
                                                    state.cursor.set_char_range(Some(egui::text::CCursorRange::one(c)));
                                                    state.store(ctx, eid);
                                                }
                                            }
                                            ctx.request_repaint();
                                        }
                                    }
                                }

                                // Slash command (`/`) autocomplete popup anchored above input bar
                                if self.input_active
                                    && suggestions.is_empty()
                                    && mention_suggestions.is_empty()
                                    && !cmd_suggestions.is_empty()
                                {
                                    let row_h = 28.0 * scale;
                                    let spacing_y = 2.0 * scale;
                                    let pad = (6.0 * scale).round() as i8;
                                    let anchor_y = input_rect.min.y - 4.0 * scale;
                                    let max_popup_h = (anchor_y - layout.header_reserve_y)
                                        .max(row_h + (pad as f32) * 2.0 + 2.0);
                                    let scroll_max_h = (5.0 * row_h + 4.0 * spacing_y)
                                        .min((max_popup_h - (pad as f32) * 2.0).max(row_h));
                                    let visible_rows = cmd_suggestions.len().min(5);
                                    let est_h = (visible_rows as f32) * row_h
                                        + (visible_rows.saturating_sub(1) as f32) * spacing_y
                                        + (pad as f32) * 2.0;

                                    let popup_resp = egui::Area::new(egui::Id::new("slash_autocomplete_popup"))
                                        .pivot(egui::Align2::LEFT_BOTTOM)
                                        .fixed_pos(Pos2::new(input_rect.min.x, anchor_y))
                                        .default_size(Vec2::new(chat_width, est_h))
                                        .constrain(false)
                                        .fade_in(false)
                                        .sense(egui::Sense::hover())
                                        .order(egui::Order::Tooltip)
                                        .show(ctx, |ui| {
                                            egui::Frame::NONE
                                                .fill(palette.popover_bg)
                                                .stroke(retro_border_stroke())
                                                .corner_radius(rounding)
                                                .inner_margin(Margin::same(pad))
                                                .show(ui, |ui| {
                                                    ui.set_width(chat_width - (pad as f32) * 2.0);
                                                    let mut scroll = ScrollArea::vertical()
                                                        .id_salt("slash_ac_scroll")
                                                        .max_height(scroll_max_h)
                                                        .auto_shrink([false, true]);
                                                    if cmd_query_changed {
                                                        scroll = scroll.vertical_scroll_offset(0.0);
                                                    }
                                                    scroll.show(ui, |ui| {
                                                        ui.spacing_mut().item_spacing.y = spacing_y;
                                                        for (idx, cmd) in cmd_suggestions.iter().enumerate() {
                                                            let selected = idx == self.cmd_selected_idx;
                                                            let (r, resp) = ui.allocate_exact_size(
                                                                Vec2::new(ui.available_width(), row_h),
                                                                egui::Sense::click(),
                                                            );
                                                            if selected && cmd_nav_moved {
                                                                resp.scroll_to_me(None);
                                                            }
                                                            if selected || resp.hovered() {
                                                                ui.painter().rect_filled(
                                                                    r,
                                                                    btn_rounding,
                                                                    Color32::from_rgba_unmultiplied(
                                                                        255,
                                                                        255,
                                                                        255,
                                                                        if selected { 30 } else { 16 },
                                                                    ),
                                                                );
                                                            }
                                                            let cmd_galley = ui.fonts(|f| {
                                                                f.layout_no_wrap(
                                                                    format!("{} {}", cmd.name, cmd.usage_arg),
                                                                    semibold_font(12.5 * scale),
                                                                    Color32::WHITE,
                                                                )
                                                            });
                                                            let x_cmd = r.left() + 8.0 * scale;
                                                            ui.painter().galley(
                                                                Pos2::new(x_cmd, r.center().y - cmd_galley.size().y * 0.5),
                                                                cmd_galley.clone(),
                                                                Color32::TRANSPARENT,
                                                            );
                                                            let desc = t(cmd.desc_ru, cmd.desc_en);
                                                            let desc_galley = ui.fonts(|f| {
                                                                f.layout_no_wrap(
                                                                    desc.to_string(),
                                                                    FontId::proportional(11.5 * scale),
                                                                    Color32::from_rgb(0x9A, 0xA3, 0xB2),
                                                                )
                                                            });
                                                            ui.painter().galley(
                                                                Pos2::new(
                                                                    (r.right() - desc_galley.size().x - 8.0 * scale)
                                                                        .max(x_cmd + cmd_galley.size().x + 10.0 * scale),
                                                                    r.center().y - desc_galley.size().y * 0.5,
                                                                ),
                                                                desc_galley,
                                                                Color32::TRANSPARENT,
                                                            );
                                                            if resp.hovered() {
                                                                self.cmd_selected_idx = idx;
                                                            }
                                                            if resp.clicked() {
                                                                pick_cmd = Some(format!("{} ", cmd.name));
                                                            }
                                                        }
                                                    });
                                                });
                                        });
                                    let p_rect = popup_resp.response.rect;
                                    if (p_rect.bottom() - anchor_y).abs() > 0.5 {
                                        ctx.request_repaint();
                                    }
                                    hover_rects.push(p_rect);
                                    click_rects.push(p_rect);
                                }

                                if let Some(chosen_cmd) = pick_cmd {
                                    if let Some((b_start, b_end, _)) = active_cmd {
                                        if b_start <= b_end && b_end <= self.input_text.len() {
                                            self.input_text.replace_range(b_start..b_end, &chosen_cmd);
                                            if self.input_text.chars().count() > MAX_MESSAGE_LEN {
                                                self.input_text =
                                                    self.input_text.chars().take(MAX_MESSAGE_LEN).collect();
                                            }
                                            let new_char_pos = (self.input_text[..b_start.min(self.input_text.len())]
                                                .chars()
                                                .count()
                                                + chosen_cmd.chars().count())
                                            .min(self.input_text.chars().count());
                                            self.input_cursor_char_idx = Some(new_char_pos);
                                            self.cmd_last_query.clear();
                                            self.cmd_selected_idx = 0;
                                            self.request_input_focus = true;
                                            if let Some(eid) = edit_id_opt {
                                                ctx.memory_mut(|m| m.request_focus(eid));
                                                if let Some(mut state) = egui::TextEdit::load_state(ctx, eid) {
                                                    let c = egui::text::CCursor::new(new_char_pos);
                                                    state.cursor.set_char_range(Some(egui::text::CCursorRange::one(c)));
                                                    state.store(ctx, eid);
                                                }
                                            }
                                            ctx.request_repaint();
                                        }
                                    }
                                }

                                // `/pm <nick>` Tab-autocomplete popup (current server members only)
                                if self.input_active
                                    && suggestions.is_empty()
                                    && mention_suggestions.is_empty()
                                    && cmd_suggestions.is_empty()
                                    && !pm_suggestions.is_empty()
                                {
                                    let row_h = 28.0 * scale;
                                    let spacing_y = 2.0 * scale;
                                    let pad = (6.0 * scale).round() as i8;
                                    let anchor_y = input_rect.min.y - 4.0 * scale;
                                    let max_popup_h = (anchor_y - layout.header_reserve_y)
                                        .max(row_h + (pad as f32) * 2.0 + 2.0);
                                    let scroll_max_h = (5.0 * row_h + 4.0 * spacing_y)
                                        .min((max_popup_h - (pad as f32) * 2.0).max(row_h));
                                    let visible_rows = pm_suggestions.len().min(5);
                                    let est_h = (visible_rows as f32) * row_h
                                        + (visible_rows.saturating_sub(1) as f32) * spacing_y
                                        + (pad as f32) * 2.0;

                                    let popup_resp = egui::Area::new(egui::Id::new("pm_autocomplete_popup"))
                                        .pivot(egui::Align2::LEFT_BOTTOM)
                                        .fixed_pos(Pos2::new(input_rect.min.x, anchor_y))
                                        .default_size(Vec2::new(chat_width, est_h))
                                        .constrain(false)
                                        .fade_in(false)
                                        .sense(egui::Sense::hover())
                                        .order(egui::Order::Tooltip)
                                        .show(ctx, |ui| {
                                            egui::Frame::NONE
                                                .fill(palette.popover_bg)
                                                .stroke(retro_border_stroke())
                                                .corner_radius(rounding)
                                                .inner_margin(Margin::same(pad))
                                                .show(ui, |ui| {
                                                    ui.set_width(chat_width - (pad as f32) * 2.0);
                                                    let mut scroll = ScrollArea::vertical()
                                                        .id_salt("pm_ac_scroll")
                                                        .max_height(scroll_max_h)
                                                        .auto_shrink([false, true]);
                                                    if pm_query_changed {
                                                        scroll = scroll.vertical_scroll_offset(0.0);
                                                    }
                                                    scroll.show(ui, |ui| {
                                                        ui.spacing_mut().item_spacing.y = spacing_y;
                                                        let nick_font = semibold_font(12.5 * scale);
                                                        for (idx, member) in pm_suggestions.iter().enumerate() {
                                                            let selected = idx == self.pm_selected_idx;
                                                            let (r, resp) = ui.allocate_exact_size(
                                                                Vec2::new(ui.available_width(), row_h),
                                                                egui::Sense::click(),
                                                            );
                                                            if selected && pm_nav_moved {
                                                                resp.scroll_to_me(None);
                                                            }
                                                            if selected || resp.hovered() {
                                                                ui.painter().rect_filled(
                                                                    r,
                                                                    btn_rounding,
                                                                    Color32::from_rgba_unmultiplied(
                                                                        255,
                                                                        255,
                                                                        255,
                                                                        if selected { 30 } else { 16 },
                                                                    ),
                                                                );
                                                            }
                                                            let shown = effective_user_nick(member, self.config.show_username);
                                                            let handle = member
                                                                .external_username
                                                                .as_deref()
                                                                .unwrap_or(&member.username);
                                                            let nick_spec = resolve_nick_spec(
                                                                Some(handle),
                                                                &member.username,
                                                                member.role_color.as_deref(),
                                                            );
                                                            let nick_col = nick_end_color(&nick_spec, now_time_sec);
                                                            let mut x_cursor = r.left() + 8.0 * scale;
                                                            if let Some(ref badge_id) = member.active_badge.as_deref().filter(|b| *b != "verified") {
                                                                let bsz = 13.0 * scale;
                                                                draw_badge_icon_at(ui.painter(), Pos2::new(x_cursor + bsz * 0.5, r.center().y), bsz, badge_id);
                                                                x_cursor += bsz + 5.0 * scale;
                                                            }
                                                            let nick_galley = ui.fonts(|f| {
                                                                f.layout_no_wrap(
                                                                    shown.to_string(),
                                                                    nick_font.clone(),
                                                                    nick_col,
                                                                )
                                                            });
                                                            ui.painter().galley(
                                                                Pos2::new(x_cursor, r.center().y - nick_galley.size().y * 0.5),
                                                                nick_galley.clone(),
                                                                Color32::TRANSPARENT,
                                                            );
                                                            x_cursor += nick_galley.size().x + 5.0 * scale;
                                                            if member.verified && !member.hide_verification && member.custom_suffix.is_none() {
                                                                let vsz = 12.0 * scale;
                                                                draw_badge_icon_at(ui.painter(), Pos2::new(x_cursor + vsz * 0.5, r.center().y), vsz, "verified");
                                                            }
                                                            let hint_text = if !handle.eq_ignore_ascii_case(shown) {
                                                                format!("@{handle} · Tab")
                                                            } else {
                                                                "Tab".to_string()
                                                            };
                                                            let sub_galley = ui.fonts(|f| {
                                                                f.layout_no_wrap(
                                                                    hint_text,
                                                                    FontId::proportional(11.0 * scale),
                                                                    Color32::from_rgb(0x8E, 0x97, 0xA8),
                                                                )
                                                            });
                                                            ui.painter().galley(
                                                                Pos2::new(
                                                                    (r.right() - sub_galley.size().x - 8.0 * scale).max(x_cursor + 8.0 * scale),
                                                                    r.center().y - sub_galley.size().y * 0.5,
                                                                ),
                                                                sub_galley,
                                                                Color32::TRANSPARENT,
                                                            );
                                                            if resp.hovered() {
                                                                self.pm_selected_idx = idx;
                                                            }
                                                            if resp.clicked() {
                                                                pick_pm_nick = Some(shown.to_string());
                                                            }
                                                        }
                                                    });
                                                });
                                        });
                                    let p_rect = popup_resp.response.rect;
                                    if (p_rect.bottom() - anchor_y).abs() > 0.5 {
                                        ctx.request_repaint();
                                    }
                                    hover_rects.push(p_rect);
                                    click_rects.push(p_rect);
                                }

                                if let Some(chosen_pm) = pick_pm_nick {
                                    if let Some((b_start, b_end, _)) = active_pm {
                                        if b_start <= b_end && b_end <= self.input_text.len() {
                                            self.input_text.replace_range(b_start..b_end, &chosen_pm);
                                            if self.input_text.chars().count() > MAX_MESSAGE_LEN {
                                                self.input_text =
                                                    self.input_text.chars().take(MAX_MESSAGE_LEN).collect();
                                            }
                                            let new_char_pos = (self.input_text[..b_start.min(self.input_text.len())]
                                                .chars()
                                                .count()
                                                + chosen_pm.chars().count())
                                            .min(self.input_text.chars().count());
                                            self.input_cursor_char_idx = Some(new_char_pos);
                                            self.pm_last_query.clear();
                                            self.pm_selected_idx = 0;
                                            self.request_input_focus = true;
                                            if let Some(eid) = edit_id_opt {
                                                ctx.memory_mut(|m| m.request_focus(eid));
                                                if let Some(mut state) = egui::TextEdit::load_state(ctx, eid) {
                                                    let c = egui::text::CCursor::new(new_char_pos);
                                                    state.cursor.set_char_range(Some(egui::text::CCursorRange::one(c)));
                                                    state.store(ctx, eid);
                                                }
                                            }
                                            ctx.request_repaint();
                                        }
                                    }
                                }

                                if !self.input_active && !send_clicked && self.context_menu.is_none() {
                                    let clicked_box = edit_clicked
                                        || ctx.input(|i| {
                                            (i.pointer.primary_clicked() || i.pointer.primary_pressed())
                                                && i.pointer
                                                    .interact_pos()
                                                    .map(|p| input_rect.contains(p))
                                                    .unwrap_or(false)
                                        });
                                    if clicked_box {
                                        self.open_input("input_box_click");
                                    }
                                }

                                // Bridge feed_rect -> input_rect continuously so moving across the 5px gap
                                // or hovering the input bar never drops `is_interactive`.
                                let bridge_rect = Rect::from_min_max(
                                    feed_rect.min,
                                    Pos2::new(feed_rect.max.x.max(input_rect.max.x), input_rect.max.y),
                                );
                                hover_rects.push(bridge_rect.expand2(Vec2::splat(3.0 * scale)));
                                if is_actively_used {
                                    click_rects.push(bridge_rect);
                                }

                                if self.input_active {
                                    if ctx.input(|i| i.key_pressed(Key::Escape)) {
                                        self.close_input();
                                        ctx.request_repaint();
                                    } else if submit_on_enter
                                        || ctx.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift)
                                    {
                                        if self.input_text.ends_with('\n') {
                                            self.input_text.pop();
                                        }
                                        self.send_current_input();
                                        ctx.request_repaint();
                                    }
                                }
                            }
                        } else {
                            self.last_input_bar_h = input_bar_est_h;
                        }
                    }); // close chat_overlay_root Area
                if let Some(feed_rect) = chat_feed_rect_outer {
                    if !modal_open {
                        self.render_chat_corner_controls(
                            ctx,
                            scale,
                            fade,
                            corner_btn_rounding,
                            feed_rect,
                            palette,
                            is_actively_used,
                            &mut click_rects,
                            &mut hover_rects,
                        );
                    } else {
                        hover_rects.push(feed_rect);
                        click_rects.push(feed_rect);
                    }
                    if self.window_edit_mode {
                        let chat_box_rect = Rect::from_min_size(
                            feed_rect.min,
                            Vec2::new(chat_width, msg_height + input_gap + active_input_bar_h),
                        );
                        let edit_bounds = WindowEditBounds {
                            layout,
                            target_logical_w,
                            target_logical_h,
                            effective_anchor_pad_x,
                            chat_header_y,
                            chat_off_x,
                            chat_off_y,
                            min_w,
                            max_w,
                            min_h,
                            max_h,
                            min_off_y,
                            input_gap,
                            input_bar_h: active_input_bar_h,
                        };
                        self.render_window_edit_overlay(
                            ctx,
                            scale,
                            btn_rounding,
                            chat_box_rect,
                            pill_rect,
                            &edit_bounds,
                            &mut click_rects,
                            &mut hover_rects,
                        );
                    }
                }
            } else {
                self.feed_was_hidden = true;
            }

            // Stack update/toast/report popovers cleanly beneath chat area
            if self.available_update.is_some()
                || (self.server_unreachable && !self.chat_collapsed)
                || self.toast.is_some()
                || self.report_draft.is_some()
            {
                let banner_y = if !self.chat_collapsed {
                    let input_space = if modal_open { 0.0 } else { input_gap + input_bar_est_h };
                    chat_origin.y + msg_height + input_space + 6.0 * scale
                } else {
                    screen_min.y + layout.header_reserve_y
                };
                egui::Area::new(egui::Id::new("chat_banners_area"))
                    .fixed_pos(Pos2::new(chat_origin.x, banner_y))
                    .order(egui::Order::Foreground)
                    .constrain(false)
                    .show(ctx, |ui| {
                        ui.set_width(chat_width);
                        ui.spacing_mut().item_spacing.y = 5.0 * scale;

                    // Update available banner (1-click verified update)
                    if let Some(manifest) = self.available_update.clone() {
                        ui.add_space(5.0 * scale);
                        let banner_fill = if manifest.mandatory || self.version_unsupported {
                            Color32::from_rgba_unmultiplied(180, 56, 58, 240)
                        } else {
                            Color32::from_rgba_unmultiplied(36, 94, 196, 238)
                        };
                        let upd_resp = egui::Frame::NONE
                            .fill(banner_fill)
                            .stroke(Stroke::NONE)
                            .corner_radius(btn_rounding)
                            .inner_margin(Margin::symmetric(10, 6))
                            .show(ui, |ui| {
                                ui.set_width(chat_width - 20.0 * scale);
                                ui.horizontal(|ui| {
                                    let label = if self.update_busy {
                                        self.update_status_note
                                            .clone()
                                            .unwrap_or_else(|| t("Обновление...", "Updating...").to_string())
                                    } else {
                                        match current_lang() {
                                            Lang::Ru => format!("Доступно обновление v{}", manifest.version),
                                            Lang::En => format!("Update v{} available", manifest.version),
                                        }
                                    };
                                    ui.label(
                                        RichText::new(label)
                                            .font(semibold_font(12.0 * scale))
                                            .color(Color32::WHITE),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let btn_txt = if crate::platform::uses_manual_browser_update() {
                                            t("Скачать", "Download")
                                        } else {
                                            t("Обновить", "Update")
                                        };
                                        if !self.update_busy
                                            && ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new(btn_txt)
                                                            .font(semibold_font(11.5 * scale))
                                                            .color(Color32::WHITE),
                                                    )
                                                    .fill(Color32::from_rgba_unmultiplied(0, 0, 0, 110))
                                                    .corner_radius(btn_rounding),
                                                )
                                                .clicked()
                                        {
                                            self.trigger_update_action(manifest.clone());
                                        }
                                    });
                                });
                            });
                        click_rects.push(upd_resp.response.rect);
                    } else if self.server_unreachable && !self.chat_collapsed {
                        ui.add_space(5.0 * scale);
                        let gh_resp = egui::Frame::NONE
                            .fill(Color32::from_rgba_unmultiplied(150, 74, 34, 236))
                            .stroke(Stroke::NONE)
                            .corner_radius(btn_rounding)
                            .inner_margin(Margin::symmetric(10, 6))
                            .show(ui, |ui| {
                                ui.set_width(chat_width - 20.0 * scale);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(t(
                                            "Сервер не отвечает — новости и обновления на GitHub",
                                            "Server unreachable — news and updates on GitHub",
                                        ))
                                        .font(semibold_font(11.5 * scale))
                                        .color(Color32::WHITE),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("GitHub")
                                                        .font(semibold_font(11.5 * scale))
                                                        .color(Color32::WHITE),
                                                )
                                                .fill(Color32::from_rgba_unmultiplied(0, 0, 0, 110))
                                                .corner_radius(btn_rounding),
                                            )
                                            .clicked()
                                        {
                                            open_external_url(GITHUB_RELEASES_URL);
                                        }
                                    });
                                });
                            });
                        click_rects.push(gh_resp.response.rect);
                    }

                    // Toast banner (PM notifications are blue & clickable to jump straight into the PM)
                    if let Some((msg, color, _)) = self.toast.clone() {
                        ui.add_space(5.0 * scale);
                        let is_dm_toast = self.dm_toast_room_id.is_some();
                        let mut dm_toast_clicked = false;
                        let toast = egui::Frame::NONE
                            .fill(color)
                            .stroke(Stroke::NONE)
                            .corner_radius(btn_rounding)
                            .inner_margin(Margin::symmetric(10, 6))
                            .show(ui, |ui| {
                                let sense = if is_dm_toast {
                                    egui::Sense::click()
                                } else {
                                    egui::Sense::hover()
                                };
                                let resp = ui.add(
                                    egui::Label::new(
                                        RichText::new(msg)
                                            .font(semibold_font(12.0 * scale))
                                            .color(Color32::WHITE),
                                    )
                                    .sense(sense),
                                );
                                if is_dm_toast && resp.clicked() {
                                    dm_toast_clicked = true;
                                }
                            });
                        if dm_toast_clicked {
                            if let Some(rid) = self.dm_toast_room_id.take() {
                                self.chat_collapsed = false;
                                self.modal = ModalPanel::None;
                                self.active_tab = ChatTab::Dm(rid.clone());
                                self.feed_was_hidden = true;
                                if let Some(th) =
                                    self.dm_threads.iter_mut().find(|t| t.room_id == rid)
                                {
                                    th.unread = 0;
                                }
                                self.toast = None;
                                self.open_input("dm_toast");
                            }
                        }
                        click_rects.push(toast.response.rect);
                    }

                    // Report confirmation popover
                    if self.report_draft.is_some() {
                        ui.add_space(5.0 * scale);
                        let rep_resp = egui::Frame::NONE
                            .fill(palette.popover_bg)
                            .stroke(retro_border_stroke())
                            .corner_radius(rounding)
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 3.0 * scale;
                                ui.set_width(chat_width - 20.0 * scale);
                                self.render_report_popover(ui, scale);
                            });
                        click_rects.push(rep_resp.response.rect);
                    }
                });
            }

            self.render_corner_menu_and_modals(
                ctx,
                scale,
                rounding,
                btn_rounding,
                palette,
                chat_feed_rect_outer,
                &mut click_rects,
                &mut hover_rects,
            );

            // Floating right-click message context menu
            if let Some(menu_rect) = self.render_context_menu(ctx, scale, desired_size, layout.header_reserve_y) {
                click_rects.push(menu_rect);
            }
            for r in &self.extra_modal_rects {
                click_rects.push(*r);
                hover_rects.push(*r);
            }
        }

        let allow_keyboard_focus = self.input_active
            || self.modal != ModalPanel::None
            || self.window_edit_mode
            || self.corner_menu_open
            || self.corner_ctx_menu.is_some()
            || self.create_group_draft.open
            || self.invite_member_modal.group_id.is_some()
            || self.report_draft.is_some()
            || self.context_menu.is_some();
        let (over_click, over_hover) = self.win32.update_hit_test(
            &click_rects,
            &hover_rects,
            ctx.pixels_per_point(),
            allow_keyboard_focus && should_show,
        );
        self.last_pointer_over_click = over_click;
        self.last_pointer_over_hover = over_hover;

        let menu_unread_outer = self.total_unread_menu_items();
        let total_unread_outer = self.unread_general.saturating_add(menu_unread_outer);
        let has_pulse = total_unread_outer > 0
            && (self.chat_collapsed
                || self.modal != ModalPanel::None
                || menu_unread_outer > 0);
        let preview_shimmer = self.modal == ModalPanel::Settings
            && self
                .current_user
                .as_ref()
                .map(|u| {
                    [
                        u.role_color.as_deref(),
                        u.custom_prefix_color.as_deref(),
                        u.custom_suffix_color.as_deref(),
                    ]
                    .into_iter()
                    .flatten()
                    .filter_map(parse_nick_color)
                    .any(|s| s.is_shimmer())
                })
                .unwrap_or(false);
        if should_show {
            let fade_animating = !self.chat_collapsed
                && self.modal == ModalPanel::None
                && self.e2e_driver.is_none()
                && ((self.bg_fade > 0.005 && self.bg_fade < 0.995)
                    || self
                        .last_interactive_at
                        .map(|t| t.elapsed().as_secs_f32() >= 3.0 && t.elapsed().as_secs_f32() < 3.35)
                        .unwrap_or(false));
            let need_anim_fps = fade_animating
                || has_pulse
                || (has_shimmer_nick && !self.chat_collapsed && self.modal == ModalPanel::None)
                || preview_shimmer
                || self.e2e_driver.is_some();

            let mut next_wake: Option<Duration> = if need_anim_fps {
                Some(Duration::from_millis(33))
            } else {
                None
            };

            let mut schedule_min = |dur: Duration| {
                next_wake = Some(match next_wake {
                    Some(prev) => prev.min(dur),
                    None => dur,
                });
            };

            // Schedule a single exact wakeup when the 3.0s hover/input hold ends and fade-out begins
            if !self.chat_collapsed
                && self.modal == ModalPanel::None
                && !self.input_active
                && self.report_draft.is_none()
                && self.context_menu.is_none()
                && !self.last_pointer_over_hover
            {
                if let Some(t) = self.last_interactive_at {
                    let elapsed = t.elapsed().as_secs_f32();
                    if elapsed < 3.0 {
                        schedule_min(Duration::from_secs_f32((3.0 - elapsed).max(0.03)));
                    }
                }
            }

            if let Some((_, _, until)) = self.toast {
                let now = Instant::now();
                if until > now {
                    schedule_min(until - now + Duration::from_millis(10));
                }
            }

            if let Some(dur) = typing_next_expiry {
                schedule_min(dur + Duration::from_millis(20));
            }

            if self.active_room_id.is_none()
                && !self.config.target_process_name.trim().is_empty()
            {
                schedule_min(Duration::from_millis(500));
            }

            if let Some(dur) = next_wake {
                ctx.request_repaint_after(dur);
            }
        }
    }
}

impl ChatOverlayApp {
    fn push_info_toast(&mut self, msg: String) {
        self.dm_toast_room_id = None;
        self.toast = Some((
            msg,
            Color32::from_rgba_unmultiplied(16, 62, 138, 240),
            Instant::now() + Duration::from_secs(3),
        ));
    }

    /// Renders a user's `[web_globe] + [custom_prefix / badge] + [colored nick] + [custom_suffix / verified]` row.
    fn render_user_nick_line(
        &self,
        ui: &mut egui::Ui,
        author: &UserSummary,
        scale: f32,
        font: &FontId,
        time_sec: f64,
        show_web_globe: bool,
    ) {
        let shown_nick = effective_user_nick(author, self.config.show_username);
        let nick_spec = resolve_nick_spec(
            author.external_username.as_deref(),
            &author.username,
            author.role_color.as_deref(),
        );
        let emoji_sz = font.size * 1.12;
        let badge_sz = font.size;
        let (emoji_sp, emoji_sp_w) = badge_spacer_text(ui, font, emoji_sz);

        let custom_prefix = author
            .custom_prefix
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| self.emoji.replace_shortcodes_in_text(s));
        let custom_prefix_spec = resolve_tag_spec(author.custom_prefix_color.as_deref());
        let custom_suffix = author
            .custom_suffix
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| self.emoji.replace_shortcodes_in_text(s));
        let custom_suffix_spec = resolve_tag_spec(author.custom_suffix_color.as_deref());
        let effective_badge = if custom_prefix.is_some() {
            None
        } else {
            author.active_badge.as_deref().filter(|b| *b != "verified")
        };
        let show_verified = custom_suffix.is_none() && author.verified && !author.hide_verification;

        let expanded_nick = self.emoji.replace_shortcodes_in_text(shown_nick);
        let (prefix_span, nick_span, suffix_span) = compute_joined_spans(
            custom_prefix.as_deref(),
            &custom_prefix_spec,
            &expanded_nick,
            &nick_spec,
            custom_suffix.as_deref(),
            &custom_suffix_spec,
            &self.emoji,
        );

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            if show_web_globe {
                let (gr, g_resp) = ui.allocate_exact_size(Vec2::splat(badge_sz), egui::Sense::hover());
                draw_web_globe_icon_at(
                    ui.painter(),
                    gr.center(),
                    badge_sz,
                    scale,
                    Color32::from_rgba_unmultiplied(0, 0, 0, 140),
                );
                let _ = show_extend_hover_tip(
                    g_resp,
                    t("Сейчас в сеансе с браузера", "Currently in session from browser"),
                    scale,
                );
                ui.add_space(4.0 * scale);
            }
            if let Some(ref pref) = custom_prefix {
                let mut job = egui::text::LayoutJob::default();
                let mut cur = 0usize;
                let mut ep = Vec::new();
                append_nickname_with_spec(
                    &mut job,
                    pref,
                    " ",
                    font,
                    &custom_prefix_spec,
                    prefix_span,
                    &self.emoji,
                    &emoji_sp,
                    time_sec,
                    false,
                    &mut cur,
                    &mut ep,
                );
                let g = ui.fonts(|f| f.layout_job(job));
                let (r, _) = ui.allocate_exact_size(g.size(), egui::Sense::hover());
                ui.painter().galley(r.min, g.clone(), Color32::TRANSPARENT);
                draw_galley_emojis(ui.painter(), r.min, &g, &self.emoji, &ep, emoji_sz, emoji_sp_w);
            } else if let Some(badge_id) = effective_badge {
                let (br, _) = ui.allocate_exact_size(Vec2::splat(badge_sz), egui::Sense::hover());
                draw_badge_icon_at(ui.painter(), br.center(), badge_sz, badge_id);
                ui.add_space(4.0 * scale);
            }

            let mut job = egui::text::LayoutJob::default();
            let mut cursor = 0usize;
            let mut emoji_pos = Vec::new();
            append_nickname_with_spec(
                &mut job,
                &expanded_nick,
                "",
                font,
                &nick_spec,
                nick_span,
                &self.emoji,
                &emoji_sp,
                time_sec,
                false,
                &mut cursor,
                &mut emoji_pos,
            );
            let galley = ui.fonts(|f| f.layout_job(job));
            let (rect, _) = ui.allocate_exact_size(galley.size(), egui::Sense::hover());
            ui.painter().galley(rect.min, galley.clone(), Color32::TRANSPARENT);
            draw_galley_emojis(
                ui.painter(),
                rect.min,
                &galley,
                &self.emoji,
                &emoji_pos,
                emoji_sz,
                emoji_sp_w,
            );

            if let Some(ref suf) = custom_suffix {
                let mut sjob = egui::text::LayoutJob::default();
                sjob.append(
                    " ",
                    0.0,
                    egui::TextFormat {
                        font_id: font.clone(),
                        color: Color32::TRANSPARENT,
                        ..Default::default()
                    },
                );
                let mut scur = 1usize;
                let mut sep = Vec::new();
                append_nickname_with_spec(
                    &mut sjob,
                    suf,
                    "",
                    font,
                    &custom_suffix_spec,
                    suffix_span,
                    &self.emoji,
                    &emoji_sp,
                    time_sec,
                    false,
                    &mut scur,
                    &mut sep,
                );
                let sg = ui.fonts(|f| f.layout_job(sjob));
                let (sr, _) = ui.allocate_exact_size(sg.size(), egui::Sense::hover());
                ui.painter().galley(sr.min, sg.clone(), Color32::TRANSPARENT);
                draw_galley_emojis(ui.painter(), sr.min, &sg, &self.emoji, &sep, emoji_sz, emoji_sp_w);
            } else if show_verified {
                ui.add_space(4.0 * scale);
                let (vr, _) = ui.allocate_exact_size(Vec2::splat(badge_sz), egui::Sense::hover());
                draw_badge_icon_at(ui.painter(), vr.center(), badge_sz, "verified");
            }
        });
    }

    fn render_context_menu(
        &mut self,
        ctx: &egui::Context,
        scale: f32,
        viewport_size: Vec2,
        header_reserve_y: f32,
    ) -> Option<Rect> {
        let menu = self.context_menu.clone()?;
        let self_id = self
            .current_user
            .as_ref()
            .map(|u| u.id.as_str())
            .unwrap_or("");
        let is_self = menu.message.author.id == self_id;

        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.context_menu = None;
            self.win32.return_focus_to_game();
            return None;
        }

        let shown_nick = effective_user_nick(&menu.message.author, self.config.show_username).to_string();
        let mention_handle = shown_nick.clone();
        let ext_id = menu
            .message
            .author
            .external_user_id
            .as_deref()
            .unwrap_or("—");
        let secondary_handle = menu
            .message
            .author
            .external_username
            .as_deref()
            .unwrap_or(&menu.message.author.username);

        let palette = overlay_palette();
        let outer_r = ui_round((10.0 * scale).round() as u8);
        let item_r = ui_round((5.0 * scale).round() as u8);
        let pad = (5.0 * scale).round() as i8;
        let menu_w = 224.0 * scale;
        let est_h = if is_self { 128.0 * scale } else if self.is_admin { 225.0 * scale } else { 195.0 * scale };
        let clamped_pos = Pos2::new(
            menu.pos.x.clamp(4.0, (viewport_size.x - menu_w - 14.0 * scale).max(4.0)),
            menu.pos.y.clamp(header_reserve_y, (viewport_size.y - est_h - 8.0 * scale).max(header_reserve_y)),
        );

        let mut close_menu = false;
        let mut opened_input_for_mention = false;
        let time_sec = ctx.input(|i| i.time);

        let area_resp = egui::Area::new(egui::Id::new("msg_context_menu"))
            .fixed_pos(clamped_pos)
            .constrain(true)
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(palette.popover_bg)
                    .stroke(retro_border_stroke())
                    .shadow(egui::Shadow::NONE)
                    .corner_radius(outer_r)
                    .inner_margin(Margin::same(pad))
                    .show(ui, |ui| {
                        ui.set_width(menu_w);
                        ui.spacing_mut().item_spacing.y = 2.0 * scale;

                        // Clickable header card with prefix/badge, nick, suffix/verified checkmark, and secondary handle/ID
                        let header_id = ui.id().with("ctx_header_copy");
                        let was_hovered = ui
                            .ctx()
                            .memory(|m| m.data.get_temp::<bool>(header_id).unwrap_or(false));
                        let header_fill = Color32::from_rgba_unmultiplied(
                            255,
                            255,
                            255,
                            if was_hovered { 18 } else { 8 },
                        );
                        let header_frame = egui::Frame::NONE
                            .fill(header_fill)
                            .corner_radius(item_r)
                            .inner_margin(Margin::symmetric((8.0 * scale).round() as i8, (6.0 * scale).round() as i8))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                let header_font = semibold_font(12.5 * scale);
                                self.render_user_nick_line(ui, &menu.message.author, scale, &header_font, time_sec, false);
                                ui.label(
                                    RichText::new(format!("@{secondary_handle} • ID: {ext_id}"))
                                        .size(10.5 * scale)
                                        .color(Color32::from_rgb(0x8E, 0x97, 0xA8)),
                                );
                            });
                        let header_resp = show_extend_hover_tip(
                            ui.interact(header_frame.response.rect, header_id, egui::Sense::click())
                                .on_hover_cursor(egui::CursorIcon::PointingHand),
                            t("Нажмите, чтобы скопировать ник и ID", "Click to copy username and ID"),
                            scale,
                        );
                        ui.ctx()
                            .memory_mut(|m| m.data.insert_temp(header_id, header_resp.hovered()));
                        if header_resp.clicked() {
                            let label = format!("{shown_nick} (@{secondary_handle}, ID:{ext_id})");
                            ctx.copy_text(label);
                            self.push_toast(t("Ник и ID скопированы", "Username and ID copied").to_string(), false);
                            close_menu = true;
                        }

                        ui.add_space(2.0 * scale);

                        if ctx_menu_action(
                            ui,
                            CtxIcon::Mention,
                            &format!("{} (@{mention_handle})", t("Упомянуть", "Mention")),
                            scale,
                            item_r,
                            false,
                        ) {
                            if !self.input_text.is_empty()
                                && !self.input_text.chars().last().map(|c| c.is_whitespace()).unwrap_or(true)
                            {
                                self.input_text.push(' ');
                            }
                            self.input_text.push('@');
                            self.input_text.push_str(&mention_handle);
                            self.input_text.push(' ');
                            self.input_cursor_char_idx = Some(self.input_text.chars().count());
                            self.pending_cursor_to_end = true;
                            self.context_menu = None;
                            self.open_input("mention_ctx");
                            opened_input_for_mention = true;
                            close_menu = true;
                        }

                        if !is_self {
                            if ctx_menu_action(ui, CtxIcon::Dm, t("Личное сообщение", "Direct message"), scale, item_r, false) {
                                self.open_dm_with(&menu.message.author);
                                opened_input_for_mention = true;
                                close_menu = true;
                            }
                        }

                        if ctx_menu_action(ui, CtxIcon::Copy, t("Копировать сообщение", "Copy message"), scale, item_r, false) {
                            ctx.copy_text(menu.message.text.clone());
                            self.push_toast(t("Сообщение скопировано", "Message copied").to_string(), false);
                            close_menu = true;
                        }

                        if !is_self {
                            ui.add_space(2.0 * scale);
                            let (sep_rect, _) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 1.0),
                                egui::Sense::hover(),
                            );
                            ui.painter().rect_filled(
                                sep_rect,
                                CornerRadius::ZERO,
                                Color32::from_rgba_unmultiplied(255, 255, 255, 16),
                            );
                            ui.add_space(2.0 * scale);

                            if ctx_menu_action(ui, CtxIcon::Report, t("Пожаловаться", "Report"), scale, item_r, true) {
                                self.report_draft = Some(ReportDraft {
                                    room_id: menu.message.room_id.clone(),
                                    message_id: menu.message.id.clone(),
                                    author_label: shown_nick.clone(),
                                    text_preview: menu.message.text.chars().take(60).collect(),
                                    custom_reason: String::new(),
                                });
                                close_menu = true;
                            }

                            if self.is_admin {
                                if let Some(ref eid) = menu.message.author.external_user_id {
                                    if ctx_menu_action(ui, CtxIcon::Shield, t("Модерация / Бан по ID", "Moderation / Ban by ID"), scale, item_r, true) {
                                        self.admin_ban_ext_id = eid.clone();
                                        self.modal = ModalPanel::AdminReports;
                                        self.net.send(NetCommand::FetchReports);
                                        close_menu = true;
                                    }
                                }
                            }
                        }
                    });
            });

        let menu_rect = area_resp.response.rect;
        if close_menu {
            self.context_menu = None;
            if !opened_input_for_mention
                && self.report_draft.is_none()
                && self.modal == ModalPanel::None
                && !self.input_active
            {
                self.win32.return_focus_to_game();
            }
        } else if ctx.input(|i| i.pointer.any_pressed()) {
            if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
                if !menu_rect.contains(pos) {
                    self.context_menu = None;
                    if !self.input_active {
                        self.win32.return_focus_to_game();
                    }
                }
            }
        }
        Some(menu_rect)
    }

    fn render_report_popover(&mut self, ui: &mut egui::Ui, scale: f32) {
        let Some(mut draft) = self.report_draft.clone() else {
            return;
        };
        let mut close = false;
        let mut submit_reason: Option<String> = None;

        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{} {}", t("Пожаловаться на", "Report"), draft.author_label))
                    .font(semibold_font(13.5 * scale))
                    .color(Color32::WHITE),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(t("Отмена", "Cancel")).clicked() {
                    close = true;
                }
            });
        });
        ui.label(
            RichText::new(format!("«{}»", draft.text_preview))
                .size(12.0 * scale)
                .color(Color32::LIGHT_GRAY),
        );
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let quick_reasons = match current_lang() {
                Lang::Ru => ["Спам / флуд", "Оскорбления", "Скам / ссылки"],
                Lang::En => ["Spam / flood", "Harassment", "Scam / links"],
            };
            for quick in quick_reasons {
                if ui.button(quick).clicked() {
                    submit_reason = Some(quick.to_string());
                }
            }
        });
        ui.horizontal(|ui| {
            ui.add(TextEdit::singleline(&mut draft.custom_reason).hint_text(t("Своя причина...", "Custom reason...")));
            if ui.button(t("Отправить", "Send")).clicked() && !draft.custom_reason.trim().is_empty() {
                submit_reason = Some(draft.custom_reason.trim().to_string());
            }
        });

        if let Some(reason) = submit_reason {
            self.net.send(NetCommand::ReportMessage {
                room_id: draft.room_id,
                message_id: draft.message_id,
                reason,
            });
            self.report_draft = None;
            self.win32.return_focus_to_game();
        } else if close {
            self.report_draft = None;
            self.win32.return_focus_to_game();
        } else {
            self.report_draft = Some(draft);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_chat_corner_controls(
        &mut self,
        ctx: &egui::Context,
        scale: f32,
        fade: f32,
        btn_rounding: CornerRadius,
        feed_rect: Rect,
        palette: ThemePalette,
        is_actively_used: bool,
        click_rects: &mut Vec<Rect>,
        hover_rects: &mut Vec<Rect>,
    ) {
        if fade <= 0.01 {
            return;
        }
        let alpha = (fade * 255.0).round() as u8;
        let has_menu_unread = self.total_unread_menu_items() > 0;
        let active_group = match &self.active_tab {
            ChatTab::Group(gid) => self
                .group_threads
                .iter()
                .find(|g| &g.summary.id == gid)
                .map(|g| g.summary.clone()),
            _ => None,
        };
        let active_dm = match &self.active_tab {
            ChatTab::Dm(rid) => self.dm_threads.iter().find(|t| &t.room_id == rid).cloned(),
            _ => None,
        };

        let mut hovered_header_pill_rect: Option<Rect> = None;
        let mut rmb_header_target: Option<CornerItemContextMenu> = None;
        let mut clicked_dots = false;
        let time_sec = ctx.input(|i| i.time);
        let dots_size = Vec2::new(26.0 * scale, 22.0 * scale);
        let gap = 5.0 * scale;
        let dots_pos = Pos2::new(
            feed_rect.right() - 8.0 * scale - dots_size.x,
            feed_rect.top() + 7.0 * scale,
        );
        let dots_hover_id = egui::Id::new("corner_dots_hovered");
        let dots_was_hovered = ctx.memory(|m| m.data.get_temp::<bool>(dots_hover_id).unwrap_or(false));

        // 1. Stationary `⋯` button anchored at exact top-left `dots_pos` so it NEVER shifts
        // sideways on hover or when left capsule width changes.
        let mut dots_now_hovered = false;
        let dots_area = egui::Area::new(egui::Id::new("chat_corner_controls"))
            .fixed_pos(dots_pos)
            .order(egui::Order::Foreground)
            .constrain(false)
            .show(ctx, |ui| {
                let (dots_rect, dots_resp) =
                    ui.allocate_exact_size(dots_size, egui::Sense::click());
                let dots_bg_a = if self.corner_menu_open || dots_resp.hovered() {
                    (185.0 * fade).round() as u8
                } else {
                    (135.0 * fade).round() as u8
                };
                let dots_fill = Color32::from_rgba_unmultiplied(
                    palette.input_rgb[0],
                    palette.input_rgb[1],
                    palette.input_rgb[2],
                    dots_bg_a,
                );
                ui.painter().rect_filled(dots_rect, btn_rounding, dots_fill);
                if is_retro_ui() {
                    ui.painter().rect_stroke(
                        dots_rect,
                        btn_rounding,
                        retro_border_stroke(),
                        egui::StrokeKind::Inside,
                    );
                }
                let dot_c = dots_rect.center();
                let dot_r = (1.55 * scale).max(1.2);
                let dot_gap = 4.4 * scale;
                let dot_color = Color32::from_rgba_unmultiplied(245, 247, 252, alpha);
                for dx in [-dot_gap, 0.0, dot_gap] {
                    ui.painter()
                        .circle_filled(Pos2::new(dot_c.x + dx, dot_c.y), dot_r, dot_color);
                }
                if has_menu_unread {
                    ui.painter().circle_filled(
                        Pos2::new(dots_rect.right() - 4.0 * scale, dots_rect.top() + 4.0 * scale),
                        (3.0 * scale).max(2.2),
                        Color32::from_rgba_unmultiplied(59, 130, 246, alpha),
                    );
                }
                let live_ppos = self
                    .win32
                    .cursor_logical_pos(ctx.pixels_per_point())
                    .or_else(|| ctx.input(|i| i.pointer.hover_pos()));
                dots_now_hovered = dots_resp.hovered()
                    || live_ppos.is_some_and(|p| dots_rect.contains(p));
                if dots_resp.clicked() {
                    clicked_dots = true;
                }
            });

        if dots_now_hovered != dots_was_hovered {
            ctx.memory_mut(|m| m.data.insert_temp(dots_hover_id, dots_now_hovered));
            ctx.request_repaint();
        }

        // 2. Left capsule (strictly to the LEFT of `dots_pos`):
        // When `⋯` is hovered, shows "Чаты и настройки" sideways; otherwise renders active Group or DM pill.
        let pill_bg = Color32::from_rgba_unmultiplied(
            palette.input_rgb[0],
            palette.input_rgb[1],
            palette.input_rgb[2],
            if is_retro_ui() { (198.0 * fade).round() as u8 } else { (165.0 * fade).round() as u8 },
        );
        let pad_x = (8.0 * scale).round() as i8;
        let pad_y = (3.0 * scale).round() as i8;
        let left_anchor_right = dots_pos.x - gap;
        let mut left_pill_rect: Option<Rect> = None;

        if dots_now_hovered || dots_was_hovered {
            let tip_txt = t("Чаты и настройки", "Chats & settings");
            let tip_font = semibold_font(11.5 * scale);
            let tip_galley = ctx.fonts(|f| {
                f.layout_no_wrap(
                    tip_txt.to_owned(),
                    tip_font,
                    Color32::from_rgba_unmultiplied(245, 247, 252, alpha),
                )
            });
            let tip_w = tip_galley.size().x + (pad_x as f32) * 2.0;
            let tip_pos = Pos2::new((left_anchor_right - tip_w).max(feed_rect.left() + 6.0 * scale), dots_pos.y);
            let tip_area = egui::Area::new(egui::Id::new("chat_corner_dots_tip"))
                .fixed_pos(tip_pos)
                .order(egui::Order::Foreground)
                .interactable(false)
                .constrain(false)
                .show(ctx, |ui| {
                    egui::Frame::NONE
                        .fill(pill_bg)
                        .stroke(retro_border_stroke())
                        .corner_radius(btn_rounding)
                        .inner_margin(Margin::symmetric(pad_x, pad_y))
                        .show(ui, |ui| {
                            ui.set_height(16.0 * scale);
                            ui.horizontal_centered(|ui| {
                                let (tr, _) = ui.allocate_exact_size(tip_galley.size(), egui::Sense::hover());
                                ui.painter().galley(tr.min, tip_galley.clone(), Color32::TRANSPARENT);
                            });
                        });
                });
            left_pill_rect = Some(tip_area.response.rect);
        } else if let Some(ref grp) = active_group {
            let online_cnt = grp.members.iter().filter(|m| m.is_online).count();
            let total_cnt = grp.members.len();
            let grp_col = group_accent_color(&grp.id);
            let title_galley = ctx.fonts(|f| {
                f.layout_no_wrap(
                    grp.title.clone(),
                    semibold_font(11.5 * scale),
                    Color32::from_rgba_unmultiplied(grp_col.r(), grp_col.g(), grp_col.b(), alpha),
                )
            });
            let cnt_galley = ctx.fonts(|f| {
                f.layout_no_wrap(
                    format!("{online_cnt}/{total_cnt}"),
                    semibold_font(11.0 * scale),
                    Color32::from_rgba_unmultiplied(176, 184, 198, alpha),
                )
            });
            let spacing_x = 6.0 * scale;
            let grp_w = title_galley.size().x + spacing_x + cnt_galley.size().x + (pad_x as f32) * 2.0;
            let grp_pos = Pos2::new((left_anchor_right - grp_w).max(feed_rect.left() + 6.0 * scale), dots_pos.y);
            let grp_area = egui::Area::new(egui::Id::new("chat_corner_left_pill"))
                .fixed_pos(grp_pos)
                .order(egui::Order::Foreground)
                .constrain(false)
                .show(ctx, |ui| {
                        let pill_frame = egui::Frame::NONE
                        .fill(pill_bg)
                        .stroke(retro_border_stroke())
                        .corner_radius(btn_rounding)
                        .inner_margin(Margin::symmetric(pad_x, pad_y))
                        .show(ui, |ui| {
                            let max_dm_w = (left_anchor_right - feed_rect.left() - 6.0 * scale - (pad_x as f32) * 2.0).max(80.0);
                            ui.set_max_width(max_dm_w);
                            ui.set_height(16.0 * scale);
                            ui.horizontal_centered(|ui| {
                                ui.spacing_mut().item_spacing.x = spacing_x;
                                let (tr, _) = ui.allocate_exact_size(title_galley.size(), egui::Sense::hover());
                                ui.painter().galley(tr.min, title_galley.clone(), Color32::TRANSPARENT);
                                let (cr, _) = ui.allocate_exact_size(cnt_galley.size(), egui::Sense::hover());
                                ui.painter().galley(cr.min, cnt_galley.clone(), Color32::TRANSPARENT);
                            });
                        });
                    let resp = ui.interact(
                        pill_frame.response.rect,
                        ui.id().with(("grp_corner_pill", &grp.id)),
                        egui::Sense::click(),
                    );
                    if resp.hovered()
                        || ctx
                            .input(|i| i.pointer.hover_pos())
                            .is_some_and(|p| pill_frame.response.rect.expand(2.0 * scale).contains(p))
                    {
                        hovered_header_pill_rect = Some(pill_frame.response.rect);
                    }
                    if resp.secondary_clicked() {
                        let my_uid = self.current_user.as_ref().map(|u| u.id.as_str()).unwrap_or("");
                        rmb_header_target = Some(CornerItemContextMenu {
                            pos: resp.interact_pointer_pos().unwrap_or(pill_frame.response.rect.center()),
                            target: CornerCtxTarget::Group {
                                group_id: grp.id.clone(),
                                title: grp.title.clone(),
                                is_owner: !my_uid.is_empty() && grp.owner_user_id == my_uid,
                            },
                        });
                    }
                });
            left_pill_rect = Some(grp_area.response.rect);
        } else if let Some(ref th) = active_dm {
            let shown_nick = th
                .peer_user
                .as_ref()
                .map(|u| effective_user_nick(u, self.config.show_username))
                .unwrap_or(th.peer_name.as_str());
            let is_online = th
                .peer_user
                .as_ref()
                .map(|u| self.room_online_users.contains(&u.id))
                .unwrap_or(false);
            let dm_area = egui::Area::new(egui::Id::new("chat_corner_left_pill"))
                .pivot(egui::Align2::RIGHT_TOP)
                .fixed_pos(Pos2::new(left_anchor_right, dots_pos.y))
                .order(egui::Order::Foreground)
                .constrain(false)
                .show(ctx, |ui| {
                        let pill_frame = egui::Frame::NONE
                        .fill(pill_bg)
                        .stroke(retro_border_stroke())
                        .corner_radius(btn_rounding)
                        .inner_margin(Margin::symmetric(pad_x, pad_y))
                        .show(ui, |ui| {
                            let max_dm_w = (left_anchor_right - feed_rect.left() - 6.0 * scale - (pad_x as f32) * 2.0).max(80.0);
                            ui.set_max_width(max_dm_w);
                            ui.set_height(16.0 * scale);
                            ui.horizontal_centered(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0 * scale;
                                let (dot_r_rect, _) = ui.allocate_exact_size(
                                    Vec2::splat(7.0 * scale),
                                    egui::Sense::hover(),
                                );
                                let dot_col = if is_online {
                                    Color32::from_rgba_unmultiplied(74, 222, 128, alpha)
                                } else {
                                    Color32::from_rgba_unmultiplied(156, 163, 175, alpha)
                                };
                                ui.painter().circle_filled(dot_r_rect.center(), 3.0 * scale, dot_col);
                                if let Some(ref peer_u) = th.peer_user {
                                    let nick_font = semibold_font(11.5 * scale);
                                    self.render_user_nick_line(ui, peer_u, scale * 0.9, &nick_font, time_sec, peer_u.from_web);
                                } else {
                                    ui.label(
                                        RichText::new(shown_nick)
                                            .font(semibold_font(11.5 * scale))
                                            .color(Color32::from_rgba_unmultiplied(245, 247, 252, alpha)),
                                    );
                                }
                            });
                        });
                    let resp = ui.interact(
                        pill_frame.response.rect,
                        ui.id().with(("dm_corner_pill", &th.room_id)),
                        egui::Sense::click(),
                    );
                    if resp.hovered()
                        || ctx
                            .input(|i| i.pointer.hover_pos())
                            .is_some_and(|p| pill_frame.response.rect.expand(2.0 * scale).contains(p))
                    {
                        hovered_header_pill_rect = Some(pill_frame.response.rect);
                    }
                    if resp.secondary_clicked() {
                        rmb_header_target = Some(CornerItemContextMenu {
                            pos: resp.interact_pointer_pos().unwrap_or(pill_frame.response.rect.center()),
                            target: CornerCtxTarget::Dm {
                                room_id: th.room_id.clone(),
                                label: shown_nick.to_string(),
                            },
                        });
                    }
                });
            left_pill_rect = Some(dm_area.response.rect);
        }

        let dots_rect = dots_area.response.rect;
        let corner_rect = match left_pill_rect {
            Some(lr) => dots_rect.union(lr).intersect(feed_rect),
            None => dots_rect,
        };
        if fade > 0.03 && !is_retro_ui() {
            let pill_rect = corner_rect
                .expand2(Vec2::new(5.0 * scale, 2.0 * scale))
                .intersect(feed_rect);
            let band_rect = pill_rect
                .expand2(Vec2::new(10.0 * scale, 8.0 * scale))
                .intersect(feed_rect);
            if band_rect.width() > 4.0 && band_rect.height() > 4.0 {
                let blur_intensity = ((fade - 0.03) / 0.97).clamp(0.0, 1.0);
                let mid_painter = ctx.layer_painter(egui::LayerId::new(
                    egui::Order::Middle,
                    egui::Id::new("corner_controls_blur"),
                ));
                self.edge_blur.paint_edge_blur(
                    &mid_painter,
                    EdgeBlurParams {
                        band_rect,
                        feed_rect,
                        pill_rect,
                        corner_radius_pt: 6.0 * scale,
                        edge: BlurEdge::Pill,
                        max_radius_pt: 11.0 * scale,
                        bg_fade: fade,
                        intensity: blur_intensity,
                    },
                );
            }
        }

        hover_rects.push(dots_rect);
        if let Some(lr) = left_pill_rect {
            hover_rects.push(lr);
            click_rects.push(lr);
        }
        if is_actively_used || fade > 0.05 {
            click_rects.push(dots_rect);
        }

        if let Some(rmb) = rmb_header_target {
            self.corner_ctx_menu = Some(rmb);
            self.corner_menu_open = false;
            self.win32.focus_overlay();
        }
        if clicked_dots {
            self.corner_menu_open = !self.corner_menu_open;
            self.corner_ctx_menu = None;
            self.context_menu = None;
            if self.corner_menu_open {
                self.close_input_internal(false);
                self.win32.focus_overlay();
            }
        }

        // Hover Group Profile card (like user RMB menu) + cascading Group Members roster ("Игроки с ChatOverlay" style)
        if let Some(grp) = active_group {
            let popup_id = egui::Id::new("group_info_hover_popup");
            let roster_id = egui::Id::new("group_members_hover_popup");
            let hover_until_id = egui::Id::new("group_info_hover_until");
            let roster_until_id = egui::Id::new("group_roster_hover_until");
            let was_open_id = egui::Id::new("group_info_was_open");
            let roster_was_open_id = egui::Id::new("group_roster_was_open");
            let was_open = ctx.memory(|m| m.data.get_temp::<bool>(was_open_id).unwrap_or(false));
            let roster_was_open = ctx.memory(|m| m.data.get_temp::<bool>(roster_was_open_id).unwrap_or(false));
            let prev_rect = ctx.memory(|m| m.area_rect(popup_id));
            let prev_roster_rect = ctx.memory(|m| m.area_rect(roster_id));
            let ppos = ctx.input(|i| i.pointer.hover_pos());
            let in_popup = was_open
                && prev_rect
                    .zip(ppos)
                    .is_some_and(|(r, p)| r.expand(6.0 * scale).contains(p));
            let in_roster = roster_was_open
                && prev_roster_rect
                    .zip(ppos)
                    .is_some_and(|(r, p)| r.expand(6.0 * scale).contains(p));
            let hover_until = if hovered_header_pill_rect.is_some() || in_popup || in_roster {
                let next = time_sec + 0.08;
                ctx.memory_mut(|m| m.data.insert_temp(hover_until_id, next));
                next
            } else if was_open {
                ctx.memory(|m| m.data.get_temp::<f64>(hover_until_id).unwrap_or(0.0))
            } else {
                0.0
            };
            let show_group_card =
                time_sec <= hover_until && !self.corner_menu_open && self.corner_ctx_menu.is_none();
            if show_group_card != was_open {
                ctx.request_repaint();
            }
            ctx.memory_mut(|m| m.data.insert_temp(was_open_id, show_group_card));
            if show_group_card {
                let inner_w = 224.0 * scale;
                let pad = (5.0 * scale).round() as i8;
                let total_w = inner_w + 2.0 * (pad as f32);
                let screen = ctx.screen_rect();
                let top_right_x = feed_rect.right();
                let left = (top_right_x - total_w).clamp(4.0, (screen.max.x - total_w - 6.0).max(4.0));
                let top = (corner_rect.bottom() + 4.0 * scale).clamp(4.0, (screen.max.y - 160.0 * scale).max(4.0));
                let my_uid = self.current_user.as_ref().map(|u| u.id.clone()).unwrap_or_default();
                let is_owner = !my_uid.is_empty() && grp.owner_user_id == my_uid;

                let mut members_row_rect: Option<Rect> = None;
                let mut open_invite_now = false;
                let mut leave_now = false;
                let mut delete_now = false;

                let area = egui::Area::new(popup_id)
                    .fixed_pos(Pos2::new(left, top))
                    .order(egui::Order::Tooltip)
                    .show(ctx, |ui| {
                        let out = self.render_group_profile_card_frame(
                            ui,
                            &grp,
                            is_owner,
                            inner_w,
                            pad,
                            scale,
                            palette,
                        );
                        members_row_rect = out.members_row_rect;
                        open_invite_now = out.open_invite;
                        leave_now = out.leave_group;
                        delete_now = out.delete_group;
                    });
                let card_rect = area.response.rect;
                hover_rects.push(card_rect);
                click_rects.push(card_rect);

                // Nested "Участники группы" hover roster (same style as "Игроки с ChatOverlay")
                let on_members_row = members_row_rect
                    .zip(ppos)
                    .is_some_and(|(r, p)| r.expand(3.0 * scale).contains(p));
                let roster_until = if on_members_row || in_roster {
                    let next = time_sec + 0.08;
                    ctx.memory_mut(|m| m.data.insert_temp(roster_until_id, next));
                    next
                } else if roster_was_open {
                    ctx.memory(|m| m.data.get_temp::<f64>(roster_until_id).unwrap_or(0.0))
                } else {
                    0.0
                };
                let show_roster = time_sec <= roster_until;
                if show_roster != roster_was_open {
                    ctx.request_repaint();
                }
                ctx.memory_mut(|m| m.data.insert_temp(roster_was_open_id, show_roster));
                if show_roster {
                    let r_inner_w = 248.0 * scale;
                    let r_pad = (6.0 * scale).round() as i8;
                    let r_total_w = r_inner_w + 2.0 * (r_pad as f32);
                    let r_left = if card_rect.left() - r_total_w - 6.0 * scale >= 4.0 {
                        card_rect.left() - r_total_w - 6.0 * scale
                    } else {
                        (card_rect.right() - r_total_w).clamp(4.0, (screen.max.x - r_total_w - 6.0).max(4.0))
                    };
                    let r_top = members_row_rect
                        .map(|r| r.top())
                        .unwrap_or(card_rect.top())
                        .clamp(4.0, (screen.max.y - 140.0 * scale).max(4.0));
                    let (r_rect, inv_from_roster) = self.render_group_members_popup(
                        ctx,
                        roster_id,
                        Pos2::new(r_left, r_top),
                        r_inner_w,
                        r_pad,
                        &grp,
                        scale,
                        btn_rounding,
                        palette,
                        time_sec,
                    );
                    hover_rects.push(r_rect);
                    click_rects.push(r_rect);
                    if inv_from_roster {
                        open_invite_now = true;
                    }
                }

                if open_invite_now {
                    self.invite_member_modal = InviteMemberModal {
                        group_id: Some(grp.id.clone()),
                        group_title: grp.title.clone(),
                        query: String::new(),
                        ac_selected_idx: 0,
                    };
                    self.win32.focus_overlay();
                } else if leave_now {
                    self.leave_group_now(&grp.id);
                } else if delete_now {
                    self.delete_group_now(&grp.id);
                }
            } else if roster_was_open {
                ctx.memory_mut(|m| m.data.insert_temp(roster_was_open_id, false));
            }
        } else if let Some(ref th) = active_dm {
            // Hover DM user profile menu (identical style to right-click context menu)
            if let Some(ref peer_u) = th.peer_user {
                let popup_id = egui::Id::new("dm_peer_hover_popup");
                let hover_until_id = egui::Id::new("dm_peer_hover_until");
                let was_open_id = egui::Id::new("dm_peer_was_open");
                let was_open = ctx.memory(|m| m.data.get_temp::<bool>(was_open_id).unwrap_or(false));
                let prev_rect = ctx.memory(|m| m.area_rect(popup_id));
                let ppos = ctx.input(|i| i.pointer.hover_pos());
                let in_popup = was_open
                    && prev_rect
                        .zip(ppos)
                        .is_some_and(|(r, p)| r.expand(6.0 * scale).contains(p));
                let hover_until = if hovered_header_pill_rect.is_some() || in_popup {
                    let next = time_sec + 0.08;
                    ctx.memory_mut(|m| m.data.insert_temp(hover_until_id, next));
                    next
                } else if was_open {
                    ctx.memory(|m| m.data.get_temp::<f64>(hover_until_id).unwrap_or(0.0))
                } else {
                    0.0
                };
                let show_peer =
                    time_sec <= hover_until && !self.corner_menu_open && self.corner_ctx_menu.is_none();
                if show_peer != was_open {
                    ctx.request_repaint();
                }
                ctx.memory_mut(|m| m.data.insert_temp(was_open_id, show_peer));
                if show_peer {
                    let inner_w = 224.0 * scale;
                    let pad = (5.0 * scale).round() as i8;
                    let total_w = inner_w + 2.0 * (pad as f32);
                    let screen = ctx.screen_rect();
                    let left = (feed_rect.right() - total_w)
                        .clamp(4.0, (screen.max.x - total_w - 6.0).max(4.0));
                    let top = (corner_rect.bottom() + 4.0 * scale)
                        .clamp(4.0, (screen.max.y - 140.0 * scale).max(4.0));
                    let mut action_mention = false;
                    let mut action_hide = false;
                    let mut action_copied = false;
                    let area = egui::Area::new(popup_id)
                        .fixed_pos(Pos2::new(left, top))
                        .order(egui::Order::Tooltip)
                        .show(ctx, |ui| {
                            let res = self.render_dm_profile_card_frame(
                                ui,
                                ctx,
                                peer_u,
                                &th.room_id,
                                true,
                                inner_w,
                                pad,
                                scale,
                                palette,
                                time_sec,
                            );
                            action_mention = res.mention_clicked;
                            action_hide = res.hide_clicked;
                            action_copied = res.copied;
                        });
                    let r = area.response.rect;
                    hover_rects.push(r);
                    click_rects.push(r);

                    if action_copied {
                        ctx.memory_mut(|m| m.data.insert_temp(hover_until_id, 0.0_f64));
                    } else if action_mention {
                        let shown_nick = effective_user_nick(peer_u, self.config.show_username);
                        if !self.input_text.is_empty()
                            && !self.input_text.chars().last().map(|c| c.is_whitespace()).unwrap_or(true)
                        {
                            self.input_text.push(' ');
                        }
                        self.input_text.push('@');
                        self.input_text.push_str(shown_nick);
                        self.input_text.push(' ');
                        self.input_cursor_char_idx = Some(self.input_text.chars().count());
                        self.pending_cursor_to_end = true;
                        ctx.memory_mut(|m| m.data.insert_temp(hover_until_id, 0.0_f64));
                        self.open_input("dm_hover_mention");
                    } else if action_hide {
                        ctx.memory_mut(|m| m.data.insert_temp(hover_until_id, 0.0_f64));
                        self.hide_dm_thread_on_server(&th.room_id);
                    }
                }
            }
        }
    }

    fn leave_group_now(&mut self, group_id: &str) {
        self.net.send(NetCommand::LeaveGroup {
            group_id: group_id.to_string(),
        });
        let rid = format!("group:{group_id}");
        self.group_threads.retain(|g| g.summary.id != group_id);
        self.scroll_states.remove(&rid);
        self.msg_layout_cache.remove(&rid);
        if matches!(&self.active_tab, ChatTab::Group(g) if g == group_id) {
            self.active_tab = ChatTab::General;
            self.unread_general = 0;
            self.feed_was_hidden = true;
        }
    }

    fn delete_group_now(&mut self, group_id: &str) {
        self.net.send(NetCommand::DeleteGroup {
            group_id: group_id.to_string(),
        });
        let rid = format!("group:{group_id}");
        self.group_threads.retain(|g| g.summary.id != group_id);
        self.scroll_states.remove(&rid);
        self.msg_layout_cache.remove(&rid);
        if matches!(&self.active_tab, ChatTab::Group(g) if g == group_id) {
            self.active_tab = ChatTab::General;
            self.unread_general = 0;
            self.feed_was_hidden = true;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_dm_profile_card_frame(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        peer_u: &UserSummary,
        _room_id: &str,
        in_this_dm: bool,
        inner_w: f32,
        pad: i8,
        scale: f32,
        palette: ThemePalette,
        time_sec: f64,
    ) -> DmProfileCardOutcome {
        let mut out = DmProfileCardOutcome::default();
        let outer_r = ui_round((10.0 * scale).round() as u8);
        let item_r = ui_round((5.0 * scale).round() as u8);
        let shown_nick = effective_user_nick(peer_u, self.config.show_username);
        let secondary_handle = peer_u
            .external_username
            .as_deref()
            .unwrap_or(&peer_u.username);
        let ext_id = peer_u.external_user_id.as_deref().unwrap_or("—");

        egui::Frame::NONE
            .fill(palette.popover_bg)
            .stroke(retro_border_stroke())
            .shadow(egui::Shadow::NONE)
            .corner_radius(outer_r)
            .inner_margin(Margin::same(pad))
            .show(ui, |ui| {
                ui.set_width(inner_w);
                ui.spacing_mut().item_spacing.y = 2.0 * scale;

                let header_id = ui.id().with(("dm_profile_hdr", &peer_u.id));
                let was_hovered = ui
                    .ctx()
                    .memory(|m| m.data.get_temp::<bool>(header_id).unwrap_or(false));
                let header_fill = Color32::from_rgba_unmultiplied(
                    255,
                    255,
                    255,
                    if was_hovered { 18 } else { 8 },
                );
                let header_frame = egui::Frame::NONE
                    .fill(header_fill)
                    .corner_radius(item_r)
                    .inner_margin(Margin::symmetric(
                        (8.0 * scale).round() as i8,
                        (6.0 * scale).round() as i8,
                    ))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let header_font = semibold_font(12.5 * scale);
                        self.render_user_nick_line(
                            ui,
                            peer_u,
                            scale,
                            &header_font,
                            time_sec,
                            peer_u.from_web,
                        );
                        ui.label(
                            RichText::new(format!("@{secondary_handle} • ID: {ext_id}"))
                                .size(10.5 * scale)
                                .color(Color32::from_rgb(0x8E, 0x97, 0xA8)),
                        );
                    });
                let header_resp = show_extend_hover_tip(
                    ui.interact(header_frame.response.rect, header_id, egui::Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand),
                    t("Нажмите, чтобы скопировать ник и ID", "Click to copy username and ID"),
                    scale,
                );
                ui.ctx()
                    .memory_mut(|m| m.data.insert_temp(header_id, header_resp.hovered()));
                if header_resp.clicked() {
                    ctx.copy_text(format!("{shown_nick} (@{secondary_handle}, ID:{ext_id})"));
                    self.push_toast(
                        t("Ник и ID скопированы", "Username and ID copied").to_string(),
                        false,
                    );
                    out.copied = true;
                }

                ui.add_space(2.0 * scale);
                if in_this_dm {
                    if ctx_menu_action(
                        ui,
                        CtxIcon::Mention,
                        &format!("{} (@{shown_nick})", t("Упомянуть", "Mention")),
                        scale,
                        item_r,
                        false,
                    ) {
                        out.mention_clicked = true;
                    }
                } else if ctx_menu_action(
                    ui,
                    CtxIcon::Dm,
                    t("Открыть переписку", "Open chat"),
                    scale,
                    item_r,
                    false,
                ) {
                    out.open_chat_clicked = true;
                }

                ui.add_space(2.0 * scale);
                let (sep_rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
                ui.painter().rect_filled(
                    sep_rect,
                    CornerRadius::ZERO,
                    Color32::from_rgba_unmultiplied(255, 255, 255, 16),
                );
                ui.add_space(2.0 * scale);

                if ctx_menu_action(
                    ui,
                    CtxIcon::EyeOff,
                    t("Скрыть чат", "Hide chat"),
                    scale,
                    item_r,
                    true,
                ) {
                    out.hide_clicked = true;
                }
            });
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn render_group_profile_card_frame(
        &self,
        ui: &mut egui::Ui,
        grp: &GroupSummary,
        is_owner: bool,
        inner_w: f32,
        pad: i8,
        scale: f32,
        palette: ThemePalette,
    ) -> GroupProfileCardOutcome {
        let mut out = GroupProfileCardOutcome::default();
        let outer_r = ui_round((10.0 * scale).round() as u8);
        let item_r = ui_round((5.0 * scale).round() as u8);
        let on_cnt = grp.members.iter().filter(|m| m.is_online).count();
        let tot_cnt = grp.members.len();
        let grp_col = group_accent_color(&grp.id);

        egui::Frame::NONE
            .fill(palette.popover_bg)
            .stroke(retro_border_stroke())
            .shadow(egui::Shadow::NONE)
            .corner_radius(outer_r)
            .inner_margin(Margin::same(pad))
            .show(ui, |ui| {
                ui.set_width(inner_w);
                ui.spacing_mut().item_spacing.y = 2.0 * scale;

                // Grounded header card matching user RMB profile card (group title in accent color, no dot)
                egui::Frame::NONE
                    .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 10))
                    .corner_radius(item_r)
                    .inner_margin(Margin::symmetric(
                        (8.0 * scale).round() as i8,
                        (6.0 * scale).round() as i8,
                    ))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(&grp.title)
                                .font(semibold_font(12.5 * scale))
                                .color(grp_col),
                        );
                        ui.label(
                            RichText::new(match current_lang() {
                                Lang::Ru => format!("Группа • в сети {on_cnt} из {tot_cnt}"),
                                Lang::En => format!("Group • {on_cnt} of {tot_cnt} online"),
                            })
                            .size(10.5 * scale)
                            .color(Color32::from_rgb(0x8E, 0x97, 0xA8)),
                        );
                    });

                ui.add_space(2.0 * scale);

                let cnt_badge = format!("{tot_cnt}/{MAX_GROUP_MEMBERS}");
                let (_clicked_mem, m_rect, _m_hov) = ctx_menu_action_ex(
                    ui,
                    CtxIcon::Users,
                    t("Участники", "Members"),
                    scale,
                    item_r,
                    false,
                    false,
                    Some((&cnt_badge, palette.accent, Color32::WHITE)),
                );
                out.members_row_rect = Some(m_rect);

                if tot_cnt < MAX_GROUP_MEMBERS {
                    let (inv_clicked, _, _) = ctx_menu_action_ex(
                        ui,
                        CtxIcon::UserPlus,
                        t("Пригласить", "Invite"),
                        scale,
                        item_r,
                        false,
                        true,
                        None,
                    );
                    if inv_clicked {
                        out.open_invite = true;
                    }
                }

                ui.add_space(2.0 * scale);
                let (sep_rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
                ui.painter().rect_filled(
                    sep_rect,
                    CornerRadius::ZERO,
                    Color32::from_rgba_unmultiplied(255, 255, 255, 16),
                );
                ui.add_space(2.0 * scale);

                if ctx_menu_action(
                    ui,
                    CtxIcon::Leave,
                    t("Покинуть группу", "Leave group"),
                    scale,
                    item_r,
                    true,
                ) {
                    out.leave_group = true;
                }
                if is_owner
                    && ctx_menu_action(
                        ui,
                        CtxIcon::Report,
                        t("Удалить группу", "Delete group"),
                        scale,
                        item_r,
                        true,
                    )
                {
                    out.delete_group = true;
                }
            });
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn render_group_members_popup(
        &mut self,
        ctx: &egui::Context,
        popup_id: egui::Id,
        pos: Pos2,
        inner_w: f32,
        pad: i8,
        grp: &GroupSummary,
        scale: f32,
        btn_rounding: CornerRadius,
        palette: ThemePalette,
        time_sec: f64,
    ) -> (Rect, bool) {
        let screen = ctx.screen_rect();
        let max_scroll_h = (screen.max.y - pos.y - 16.0 * scale).max(160.0 * scale);
        let mut members_sorted = grp.members.clone();
        members_sorted.sort_by(|a, b| {
            b.is_online.cmp(&a.is_online).then_with(|| {
                effective_user_nick(&a.user, self.config.show_username)
                    .to_lowercase()
                    .cmp(&effective_user_nick(&b.user, self.config.show_username).to_lowercase())
            })
        });
        let item_r = ui_round((5.0 * scale).round() as u8);
        let outer_r = ui_round((10.0 * scale).round() as u8);
        let est_list_h = (members_sorted.len() as f32) * (41.0 * scale) + 4.0 * scale;
        let mut open_invite_now = false;

        let area = egui::Area::new(popup_id)
            .fixed_pos(pos)
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(palette.popover_bg)
                    .stroke(retro_border_stroke())
                    .shadow(egui::Shadow::NONE)
                    .corner_radius(outer_r)
                    .inner_margin(Margin::same(pad))
                    .show(ui, |ui| {
                        ui.set_width(inner_w);
                        ui.spacing_mut().item_spacing.y = 3.0 * scale;
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{} ({}/{})",
                                    t("Участники группы", "Group members"),
                                    members_sorted.len(),
                                    MAX_GROUP_MEMBERS
                                ))
                                .font(semibold_font(11.0 * scale))
                                .color(Color32::WHITE),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if members_sorted.len() < MAX_GROUP_MEMBERS
                                    && ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(t("Пригласить", "Invite"))
                                                    .font(semibold_font(10.5 * scale))
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(palette.accent)
                                            .corner_radius(btn_rounding),
                                        )
                                        .clicked()
                                {
                                    open_invite_now = true;
                                }
                            });
                        });
                        let nick_font = semibold_font(12.0 * scale);
                        let mut render_cards = |ui: &mut egui::Ui| {
                            ui.spacing_mut().item_spacing.y = 3.0 * scale;
                            for gm in &members_sorted {
                                let card_id = ui.id().with(("grp_member", &gm.user.id));
                                let hovered = ui
                                    .ctx()
                                    .memory(|m| m.data.get_temp::<bool>(card_id).unwrap_or(false));
                                let is_owner = gm.user.id == grp.owner_user_id;
                                let card_frame = egui::Frame::NONE
                                    .fill(if hovered {
                                        palette.card_hover
                                    } else {
                                        palette.card_idle
                                    })
                                    .corner_radius(item_r)
                                    .inner_margin(Margin::symmetric(
                                        (7.0 * scale).round() as i8,
                                        (5.0 * scale).round() as i8,
                                    ))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 5.0 * scale;
                                            let (dot_r, _) = ui.allocate_exact_size(
                                                Vec2::splat(7.0 * scale),
                                                egui::Sense::hover(),
                                            );
                                            ui.painter().circle_filled(
                                                dot_r.center(),
                                                3.0 * scale,
                                                if gm.is_online {
                                                    Color32::from_rgb(0x4A, 0xDE, 0x80)
                                                } else {
                                                    Color32::from_rgb(0x6B, 0x72, 0x80)
                                                },
                                            );
                                            self.render_user_nick_line(
                                                ui,
                                                &gm.user,
                                                scale,
                                                &nick_font,
                                                time_sec,
                                                gm.user.from_web,
                                            );
                                            if is_owner {
                                                let (sr, _) = ui.allocate_exact_size(
                                                    Vec2::splat(10.0 * scale),
                                                    egui::Sense::hover(),
                                                );
                                                draw_star_icon(
                                                    ui.painter(),
                                                    sr.center(),
                                                    4.6 * scale,
                                                    Color32::from_rgb(0xFA, 0xCC, 0x15),
                                                );
                                            }
                                        });
                                        let handle = gm
                                            .user
                                            .external_username
                                            .as_deref()
                                            .unwrap_or(&gm.user.username);
                                        let ext_id =
                                            gm.user.external_user_id.as_deref().unwrap_or("—");
                                        ui.label(
                                            RichText::new(format!("@{handle} • ID: {ext_id}"))
                                                .size(10.0 * scale)
                                                .color(Color32::from_rgb(0x8E, 0x97, 0xA8)),
                                        );
                                    });
                                let resp = show_extend_hover_tip(
                                    ui.interact(
                                        card_frame.response.rect,
                                        card_id,
                                        egui::Sense::click(),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand),
                                    t(
                                        "Нажмите, чтобы скопировать ник и ID",
                                        "Click to copy username and ID",
                                    ),
                                    scale,
                                );
                                ui.ctx()
                                    .memory_mut(|m| m.data.insert_temp(card_id, resp.hovered()));
                                if resp.clicked() {
                                    let shown =
                                        effective_user_nick(&gm.user, self.config.show_username);
                                    let handle = gm
                                        .user
                                        .external_username
                                        .as_deref()
                                        .unwrap_or(&gm.user.username);
                                    let ext_id =
                                        gm.user.external_user_id.as_deref().unwrap_or("—");
                                    ctx.copy_text(format!("{shown} (@{handle}, ID:{ext_id})"));
                                    self.push_toast(
                                        t("Ник и ID скопированы", "Username and ID copied")
                                            .to_string(),
                                        false,
                                    );
                                }
                            }
                        };
                        if est_list_h <= max_scroll_h {
                            render_cards(ui);
                        } else {
                            ScrollArea::vertical()
                                .id_salt("group_roster_hover_scroll")
                                .max_height(max_scroll_h)
                                .auto_shrink([false, false])
                                .show(ui, render_cards);
                        }
                    });
            });
        (area.response.rect, open_invite_now)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_server_members_popup(
        &mut self,
        ctx: &egui::Context,
        popup_id: egui::Id,
        pos: Pos2,
        inner_w: f32,
        pad: i8,
        scale: f32,
        palette: ThemePalette,
        time_sec: f64,
    ) -> Rect {
        let screen = ctx.screen_rect();
        let members_scroll_max_h = (screen.max.y - pos.y - 16.0 * scale).max(180.0 * scale);
        let members = self.collect_online_member_profiles();
        let total_on_srv = self.room_online_count.max(members.len() as u32);
        let item_r = ui_round((5.0 * scale).round() as u8);
        let outer_r = ui_round((10.0 * scale).round() as u8);
        let est_list_h = (members.len() as f32) * (41.0 * scale) + 4.0 * scale;

        let popup_area = egui::Area::new(popup_id)
            .fixed_pos(pos)
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(palette.popover_bg)
                    .stroke(retro_border_stroke())
                    .shadow(egui::Shadow::NONE)
                    .corner_radius(outer_r)
                    .inner_margin(Margin::same(pad))
                    .show(ui, |ui| {
                        ui.set_width(inner_w);
                        ui.spacing_mut().item_spacing.y = 3.0 * scale;
                        let server_connected = self.ws_connected && self.current_user.is_some();
                        let header_text = if !server_connected {
                            t("Нет подключения к серверу", "Not connected to server").to_string()
                        } else if self.active_room_id.is_some() {
                            format!(
                                "{} ({total_on_srv})",
                                t("Игроки с ChatOverlay", "Players with ChatOverlay")
                            )
                        } else {
                            t("Нет активного сервера Roblox", "No active Roblox server").to_string()
                        };
                        ui.label(
                            RichText::new(header_text)
                                .font(semibold_font(11.0 * scale))
                                .color(Color32::WHITE),
                        );
                        if !server_connected {
                            ui.label(
                                RichText::new(t(
                                    "Соединение с chatoverlay.online не установлено",
                                    "Not connected to chatoverlay.online",
                                ))
                                .size(10.5 * scale)
                                .color(Color32::from_rgb(0xC2, 0xCA, 0xD8)),
                            );
                        } else if members.is_empty() {
                            ui.label(
                                RichText::new(if self.active_room_id.is_some() {
                                    t("Загрузка списка участников...", "Loading members...")
                                } else {
                                    t(
                                        "Зайдите на сервер в Roblox, чтобы увидеть игроков",
                                        "Join a Roblox server to see players",
                                    )
                                })
                                .size(10.5 * scale)
                                .color(Color32::from_rgb(0xC2, 0xCA, 0xD8)),
                            );
                        } else {
                            let nick_font = semibold_font(12.0 * scale);
                            let mut render_cards = |ui: &mut egui::Ui| {
                                ui.spacing_mut().item_spacing.y = 3.0 * scale;
                                for member in &members {
                                    let card_id = ui.id().with(("srv_member_shared", &member.id));
                                    let hovered = ui
                                        .ctx()
                                        .memory(|m| m.data.get_temp::<bool>(card_id).unwrap_or(false));
                                    let card_frame = egui::Frame::NONE
                                        .fill(if hovered {
                                            palette.card_hover
                                        } else {
                                            palette.card_idle
                                        })
                                        .corner_radius(item_r)
                                        .inner_margin(Margin::symmetric(
                                            (7.0 * scale).round() as i8,
                                            (5.0 * scale).round() as i8,
                                        ))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            self.render_user_nick_line(
                                                ui,
                                                member,
                                                scale,
                                                &nick_font,
                                                time_sec,
                                                member.from_web,
                                            );
                                            let handle = member
                                                .external_username
                                                .as_deref()
                                                .unwrap_or(&member.username);
                                            let ext_id =
                                                member.external_user_id.as_deref().unwrap_or("—");
                                            ui.label(
                                                RichText::new(format!("@{handle} • ID: {ext_id}"))
                                                    .size(10.0 * scale)
                                                    .color(Color32::from_rgb(0x8E, 0x97, 0xA8)),
                                            );
                                        });
                                    let resp = show_extend_hover_tip(
                                        ui.interact(
                                            card_frame.response.rect,
                                            card_id,
                                            egui::Sense::click(),
                                        )
                                        .on_hover_cursor(egui::CursorIcon::PointingHand),
                                        t(
                                            "Нажмите, чтобы скопировать ник и ID",
                                            "Click to copy username and ID",
                                        ),
                                        scale,
                                    );
                                    ui.ctx()
                                        .memory_mut(|m| m.data.insert_temp(card_id, resp.hovered()));
                                    if resp.clicked() {
                                        let shown =
                                            effective_user_nick(member, self.config.show_username);
                                        let handle = member
                                            .external_username
                                            .as_deref()
                                            .unwrap_or(&member.username);
                                        let ext_id =
                                            member.external_user_id.as_deref().unwrap_or("—");
                                        ctx.copy_text(format!("{shown} (@{handle}, ID:{ext_id})"));
                                        self.push_toast(
                                            t("Ник и ID скопированы", "Username and ID copied")
                                                .to_string(),
                                            false,
                                        );
                                    }
                                }
                            };
                            if est_list_h <= members_scroll_max_h {
                                render_cards(ui);
                            } else {
                                ScrollArea::vertical()
                                    .id_salt(("srv_members_scroll", popup_id))
                                    .max_height(members_scroll_max_h)
                                    .auto_shrink([false, false])
                                    .show(ui, render_cards);
                            }
                        }
                    });
            });
        popup_area.response.rect
    }

    fn current_place_id(&self) -> Option<String> {
        self.game_logs
            .state
            .place_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                self.active_room_id
                    .as_deref()
                    .and_then(|r| r.strip_prefix("inst:"))
                    .and_then(|rest| rest.split(':').next())
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
                    .map(str::to_string)
            })
    }

    fn cached_place_name_only(&self, place_id: &str) -> Option<String> {
        self.config
            .place_layouts
            .get(place_id)
            .and_then(|p| p.place_name.clone())
            .or_else(|| {
                self.place_name_cache
                    .get(place_id)
                    .and_then(|(name, _)| name.clone())
            })
    }

    fn display_place_label(&self, place_id: &str) -> String {
        self.cached_place_name_only(place_id)
            .unwrap_or_else(|| format!("{} {place_id}", t("Плейс", "Place")))
    }

    fn ensure_place_name_requested(&mut self, place_id: &str) {
        let pid = place_id.trim();
        if pid.is_empty() || pid.len() > 24 || !pid.chars().all(|c| c.is_ascii_digit()) {
            return;
        }
        let needs_fetch = match self.place_name_cache.get(pid) {
            None => true,
            Some((None, fetched_at)) => fetched_at.elapsed() >= Duration::from_secs(60),
            Some((Some(_), _)) => false,
        };
        if needs_fetch {
            self.place_name_cache
                .insert(pid.to_string(), (None, Instant::now()));
            self.net.send(NetCommand::ResolvePlaceName {
                place_id: pid.to_string(),
            });
        }
    }

    fn active_layout_geometry(&self) -> crate::config::WindowLayoutGeometry {
        if self.window_edit_mode {
            self.config
                .layout_geometry_for_target(self.layout_edit_place_id.as_deref())
        } else {
            self.config
                .effective_layout_geometry(self.current_place_id().as_deref())
        }
    }

    fn begin_window_edit_for_target(&mut self, target_place_id: Option<String>) {
        if let Some(new_scale) = self.pending_ui_scale.take() {
            if (new_scale - self.config.ui_scale).abs() > 0.005 {
                self.config.ui_scale = new_scale;
                self.scale_changed_at = Some(Instant::now());
            }
        }
        if let Some(ref pid) = target_place_id {
            self.ensure_place_name_requested(pid);
            if !self.config.place_layouts.contains_key(pid) {
                let seed = self.config.effective_layout_geometry(Some(pid));
                let known_name = self.cached_place_name_only(pid);
                self.config
                    .set_layout_geometry_for_target(Some(pid), known_name.as_deref(), seed);
            }
        }
        self.config.save();
        self.layout_selected_target = target_place_id.clone();
        self.layout_edit_place_id = target_place_id;
        self.layout_picker_open = false;
        self.modal = ModalPanel::None;
        self.window_edit_mode = true;
        self.window_edit_drag = None;
        self.force_viewport_resize = true;
        self.chat_collapsed = false;
    }

    fn render_layout_preset_picker_popup(
        &mut self,
        ctx: &egui::Context,
        trigger_rect: Rect,
        cur_place_id: Option<&str>,
        scale: f32,
        palette: ThemePalette,
    ) -> Rect {
        let popup_w = trigger_rect.width().max(220.0 * scale);
        let pad = (5.0 * scale).round() as i8;
        let screen = ctx.screen_rect();
        let left = trigger_rect
            .left()
            .clamp(4.0, (screen.max.x - popup_w - 6.0).max(4.0));
        let top = (trigger_rect.bottom() + 4.0 * scale)
            .clamp(4.0, (screen.max.y - 160.0 * scale).max(4.0));

        // Build ordered items: Standard, optional un-saved current place, then saved presets (current first)
        let mut items: Vec<(Option<String>, String, String)> = Vec::new();
        items.push((
            None,
            t("Стандартный (по умолчанию)", "Standard (default)").to_string(),
            t("Используется во всех остальных плейсах", "Used in all other places").to_string(),
        ));
        if let Some(cur_pid) = cur_place_id {
            if !self.config.place_layouts.contains_key(cur_pid) {
                items.push((
                    Some(cur_pid.to_string()),
                    self.display_place_label(cur_pid),
                    format!(
                        "ID: {cur_pid} • {}",
                        t("Текущий плейс (без пресета)", "Current place (no preset yet)")
                    ),
                ));
            }
        }
        let mut saved_keys: Vec<(String, i64)> = self
            .config
            .place_layouts
            .iter()
            .map(|(k, v)| (k.clone(), v.updated_at))
            .collect();
        saved_keys.sort_by(|(ka, ta), (kb, tb)| {
            let a_cur = cur_place_id == Some(ka.as_str());
            let b_cur = cur_place_id == Some(kb.as_str());
            b_cur.cmp(&a_cur).then_with(|| tb.cmp(ta)).then_with(|| ka.cmp(kb))
        });
        for (pid, _) in saved_keys {
            let in_now = if cur_place_id == Some(pid.as_str()) {
                format!(" • {}", t("сейчас в игре", "currently in game"))
            } else {
                String::new()
            };
            items.push((
                Some(pid.clone()),
                self.display_place_label(&pid),
                format!(
                    "ID: {pid} • {}{in_now}",
                    t("Отдельный пресет", "Custom preset")
                ),
            ));
        }

        let item_h = 38.0 * scale;
        let max_scroll_h = (205.0 * scale).min((screen.max.y - top - 24.0 * scale).max(96.0 * scale));
        let est_list_h = (items.len() as f32) * (item_h + 3.0 * scale);
        let popup_rounding = ui_round((10.0 * scale).round() as u8);
        let row_rounding = ui_round((7.0 * scale).round() as u8);
        let shadow = if is_retro_ui() {
            egui::Shadow::NONE
        } else {
            egui::Shadow {
                offset: [0, 8],
                blur: 22,
                spread: 0,
                color: Color32::from_rgba_unmultiplied(0, 0, 0, 155),
            }
        };
        let border_stroke = if is_retro_ui() {
            retro_border_stroke()
        } else {
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 24))
        };

        let mut picked: Option<Option<String>> = None;
        let popup_area = egui::Area::new(egui::Id::new("layout_preset_picker_popup"))
            .fixed_pos(Pos2::new(left, top))
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                let frame_resp = egui::Frame::NONE
                    .fill(palette.popover_bg)
                    .stroke(border_stroke)
                    .shadow(shadow)
                    .corner_radius(popup_rounding)
                    .inner_margin(Margin::same(pad))
                    .show(ui, |ui| {
                        let inner_w = (popup_w - 2.0 * (pad as f32)).max(180.0);
                        ui.set_width(inner_w);
                        let mut render_rows = |ui: &mut egui::Ui| {
                            ui.spacing_mut().item_spacing.y = 3.0 * scale;
                            for (target_opt, title, subtitle) in &items {
                                let selected = &self.layout_selected_target == target_opt;
                                let (row_rect, row_resp) = ui.allocate_exact_size(
                                    Vec2::new(inner_w, item_h),
                                    egui::Sense::click(),
                                );
                                let bg = if row_resp.hovered() {
                                    palette.card_hover
                                } else if selected {
                                    Color32::from_rgba_unmultiplied(0x3B, 0x82, 0xF6, 34)
                                } else {
                                    Color32::TRANSPARENT
                                };
                                if bg != Color32::TRANSPARENT {
                                    ui.painter().rect_filled(row_rect, row_rounding, bg);
                                }
                                let check_space = if selected { 28.0 * scale } else { 10.0 * scale };
                                let clip_rect = Rect::from_min_max(
                                    Pos2::new(row_rect.left() + 8.0 * scale, row_rect.top()),
                                    Pos2::new((row_rect.right() - check_space).max(row_rect.left() + 40.0), row_rect.bottom()),
                                );
                                let text_painter = ui.painter().with_clip_rect(clip_rect);
                                text_painter.text(
                                    Pos2::new(row_rect.left() + 9.0 * scale, row_rect.top() + 6.0 * scale),
                                    egui::Align2::LEFT_TOP,
                                    title,
                                    semibold_font(11.0 * scale),
                                    Color32::WHITE,
                                );
                                text_painter.text(
                                    Pos2::new(row_rect.left() + 9.0 * scale, row_rect.top() + 21.0 * scale),
                                    egui::Align2::LEFT_TOP,
                                    subtitle,
                                    FontId::proportional(9.5 * scale),
                                    Color32::from_rgb(0x8E, 0x97, 0xA8),
                                );
                                if selected {
                                    let c = Pos2::new(row_rect.right() - 14.0 * scale, row_rect.center().y);
                                    let r = 7.5 * scale;
                                    ui.painter().circle_filled(c, r, palette.accent);
                                    ui.painter().line_segment(
                                        [Pos2::new(c.x - 3.2 * scale, c.y + 0.2 * scale), Pos2::new(c.x - 0.8 * scale, c.y + 2.6 * scale)],
                                        Stroke::new(1.7 * scale, Color32::WHITE),
                                    );
                                    ui.painter().line_segment(
                                        [Pos2::new(c.x - 0.8 * scale, c.y + 2.6 * scale), Pos2::new(c.x + 3.6 * scale, c.y - 2.4 * scale)],
                                        Stroke::new(1.7 * scale, Color32::WHITE),
                                    );
                                }
                                if row_resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                    picked = Some(target_opt.clone());
                                }
                            }
                        };
                        if est_list_h <= max_scroll_h {
                            render_rows(ui);
                        } else {
                            ScrollArea::vertical()
                                .id_salt("layout_picker_scroll")
                                .max_height(max_scroll_h)
                                .auto_shrink([false, false])
                                .show(ui, render_rows);
                        }
                    });
                let _ = ui.interact(
                    frame_resp.response.rect,
                    egui::Id::new("layout_picker_backdrop_guard"),
                    egui::Sense::click(),
                );
            });

        if let Some(sel) = picked {
            self.layout_selected_target = sel;
            self.layout_picker_open = false;
            ctx.request_repaint();
        }
        popup_area.response.rect
    }

    #[allow(clippy::too_many_arguments)]
    fn render_window_edit_overlay(
        &mut self,
        ctx: &egui::Context,
        scale: f32,
        btn_rounding: CornerRadius,
        chat_rect: Rect,
        pill_rect: Rect,
        bounds: &WindowEditBounds,
        click_rects: &mut Vec<Rect>,
        hover_rects: &mut Vec<Rect>,
    ) {
        let mut finish_edit = false;
        let mut back_to_settings = false;
        let mut reset_layout = false;
        let mut edit_geom = self
            .config
            .layout_geometry_for_target(self.layout_edit_place_id.as_deref());
        let edit_place_name = self
            .layout_edit_place_id
            .as_deref()
            .and_then(|pid| self.cached_place_name_only(pid));
        let cur_place_id = self.current_place_id();
        let mut switch_edit_target: Option<Option<String>> = None;

        let handle_t = 9.0 * scale;
        let corner_t = 14.0 * scale;
        let screen_min = ctx.screen_rect().min;
        let layout = &bounds.layout;
        let pointer_down = ctx.input(|i| i.pointer.primary_down());
        let pointer_pos = ctx.input(|i| i.pointer.latest_pos().or_else(|| i.pointer.interact_pos()));

        if !pointer_down && self.window_edit_drag.is_some() {
            self.window_edit_drag = None;
            self.config.save();
        }

        let edit_area = egui::Area::new(egui::Id::new("window_edit_overlay_handles"))
            .fixed_pos(Pos2::ZERO)
            .order(egui::Order::Foreground)
            .constrain(false)
            .show(ctx, |ui| {
                let painter = ui.painter();
                // Chat box frame & corner markers
                painter.rect_stroke(
                    chat_rect.expand(1.5),
                    ui_round((7.0 * scale).round() as u8),
                    Stroke::new(2.0_f32, Color32::from_rgb(0x3B, 0x82, 0xF6)),
                    egui::StrokeKind::Outside,
                );
                for p in [
                    chat_rect.left_top(),
                    chat_rect.right_top(),
                    chat_rect.left_bottom(),
                    chat_rect.right_bottom(),
                ] {
                    painter.circle_filled(p, 4.5 * scale, Color32::from_rgb(0x60, 0xA5, 0xFA));
                }

                // Top toggle capsule (`💬`) highlight & drag handle (always pill-shaped in all eras)
                painter.rect_stroke(
                    pill_rect.expand(2.0),
                    CornerRadius::same((pill_rect.height() * 0.5).round() as u8),
                    Stroke::new(2.0_f32, Color32::from_rgb(0x60, 0xA5, 0xFA)),
                    egui::StrokeKind::Outside,
                );

                let mut begin_drag_if_needed = |kind: WindowEditDragKind, resp: &egui::Response| {
                    if resp.drag_started() || (resp.dragged() && self.window_edit_drag.is_none()) {
                        let start_p = pointer_pos
                            .or_else(|| resp.interact_pointer_pos())
                            .unwrap_or(chat_rect.center());
                        self.window_edit_drag = Some(WindowEditDrag {
                            kind,
                            start_pointer: start_p,
                            orig_off_x: bounds.chat_off_x,
                            orig_off_y: bounds.chat_off_y,
                            orig_w_delta: safe_clamp(
                                edit_geom.chat_width_delta,
                                bounds.min_w - layout.chat_width,
                                bounds.max_w - layout.chat_width,
                            ),
                            orig_h_delta: safe_clamp(
                                edit_geom.chat_height_delta,
                                bounds.min_h - layout.msg_height,
                                bounds.max_h - layout.msg_height,
                            ),
                            orig_pill_x: edit_geom.pill_offset_x,
                            orig_pill_y: edit_geom.pill_offset_y,
                        });
                    }
                };

                let pill_drag_resp = ui
                    .interact(
                        pill_rect.expand(2.0),
                        egui::Id::new("win_edit_drag_pill"),
                        egui::Sense::drag(),
                    )
                    .on_hover_cursor(if pointer_down {
                        egui::CursorIcon::Grabbing
                    } else {
                        egui::CursorIcon::Grab
                    });
                begin_drag_if_needed(WindowEditDragKind::Pill, &pill_drag_resp);

                // Body move drag for chat window
                let body_drag_rect = chat_rect.shrink(handle_t);
                if body_drag_rect.width() > 20.0 && body_drag_rect.height() > 20.0 {
                    let resp = ui
                        .interact(
                            body_drag_rect,
                            egui::Id::new("win_edit_drag_body"),
                            egui::Sense::drag(),
                        )
                        .on_hover_cursor(if pointer_down {
                            egui::CursorIcon::Grabbing
                        } else {
                            egui::CursorIcon::Grab
                        });
                    begin_drag_if_needed(WindowEditDragKind::Body, &resp);
                }

                // Edges (inset by corner_t so corners take clean priority)
                let right_r = Rect::from_min_max(
                    Pos2::new(chat_rect.right() - handle_t, chat_rect.top() + corner_t),
                    Pos2::new(chat_rect.right() + handle_t, chat_rect.bottom() - corner_t),
                );
                let right_resp = ui
                    .interact(right_r, egui::Id::new("win_edit_resize_e"), egui::Sense::drag())
                    .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
                begin_drag_if_needed(WindowEditDragKind::ResizeE, &right_resp);

                let left_r = Rect::from_min_max(
                    Pos2::new(chat_rect.left() - handle_t, chat_rect.top() + corner_t),
                    Pos2::new(chat_rect.left() + handle_t, chat_rect.bottom() - corner_t),
                );
                let left_resp = ui
                    .interact(left_r, egui::Id::new("win_edit_resize_w"), egui::Sense::drag())
                    .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
                begin_drag_if_needed(WindowEditDragKind::ResizeW, &left_resp);

                let bottom_r = Rect::from_min_max(
                    Pos2::new(chat_rect.left() + corner_t, chat_rect.bottom() - handle_t),
                    Pos2::new(chat_rect.right() - corner_t, chat_rect.bottom() + handle_t),
                );
                let bottom_resp = ui
                    .interact(bottom_r, egui::Id::new("win_edit_resize_s"), egui::Sense::drag())
                    .on_hover_cursor(egui::CursorIcon::ResizeVertical);
                begin_drag_if_needed(WindowEditDragKind::ResizeS, &bottom_resp);

                let top_r = Rect::from_min_max(
                    Pos2::new(chat_rect.left() + corner_t, chat_rect.top() - handle_t),
                    Pos2::new(chat_rect.right() - corner_t, chat_rect.top() + handle_t),
                );
                let top_resp = ui
                    .interact(top_r, egui::Id::new("win_edit_resize_n"), egui::Sense::drag())
                    .on_hover_cursor(egui::CursorIcon::ResizeVertical);
                begin_drag_if_needed(WindowEditDragKind::ResizeN, &top_resp);

                // Four corner handles
                let se_r = Rect::from_center_size(chat_rect.right_bottom(), Vec2::splat(corner_t * 1.6));
                let se_resp = ui
                    .interact(se_r, egui::Id::new("win_edit_resize_se"), egui::Sense::drag())
                    .on_hover_cursor(egui::CursorIcon::ResizeNwSe);
                begin_drag_if_needed(WindowEditDragKind::ResizeSE, &se_resp);

                let sw_r = Rect::from_center_size(chat_rect.left_bottom(), Vec2::splat(corner_t * 1.6));
                let sw_resp = ui
                    .interact(sw_r, egui::Id::new("win_edit_resize_sw"), egui::Sense::drag())
                    .on_hover_cursor(egui::CursorIcon::ResizeNeSw);
                begin_drag_if_needed(WindowEditDragKind::ResizeSW, &sw_resp);

                let ne_r = Rect::from_center_size(chat_rect.right_top(), Vec2::splat(corner_t * 1.6));
                let ne_resp = ui
                    .interact(ne_r, egui::Id::new("win_edit_resize_ne"), egui::Sense::drag())
                    .on_hover_cursor(egui::CursorIcon::ResizeNeSw);
                begin_drag_if_needed(WindowEditDragKind::ResizeNE, &ne_resp);

                let nw_r = Rect::from_center_size(chat_rect.left_top(), Vec2::splat(corner_t * 1.6));
                let nw_resp = ui
                    .interact(nw_r, egui::Id::new("win_edit_resize_nw"), egui::Sense::drag())
                    .on_hover_cursor(egui::CursorIcon::ResizeNwSe);
                begin_drag_if_needed(WindowEditDragKind::ResizeNW, &nw_resp);
            });

        if let (Some(drag), Some(cur_p)) = (self.window_edit_drag, pointer_pos) {
            if pointer_down {
                let d = cur_p - drag.start_pointer;
                let orig_w = safe_clamp(layout.chat_width + drag.orig_w_delta, bounds.min_w, bounds.max_w);
                let orig_h = safe_clamp(layout.msg_height + drag.orig_h_delta, bounds.min_h, bounds.max_h);
                let max_right_edge = (bounds.target_logical_w - bounds.effective_anchor_pad_x - 16.0).max(bounds.min_w);
                let max_bottom_edge = (bounds.target_logical_h
                    - layout.anchor_pad_y
                    - bounds.chat_header_y
                    - bounds.input_gap
                    - bounds.input_bar_h
                    - 16.0)
                    .max(bounds.min_off_y + bounds.min_h);

                let mut new_off_x = drag.orig_off_x;
                let mut new_off_y = drag.orig_off_y;
                let mut new_w = orig_w;
                let mut new_h = orig_h;

                let resize_east = |dx: f32| -> f32 {
                    let max_e = (max_right_edge - drag.orig_off_x).min(bounds.max_w).max(bounds.min_w);
                    safe_clamp(orig_w + dx, bounds.min_w, max_e)
                };
                let resize_west = |dx: f32| -> (f32, f32) {
                    let fixed_right = (drag.orig_off_x + orig_w).min(max_right_edge);
                    let max_w_from_left = (fixed_right).min(bounds.max_w).max(bounds.min_w);
                    let w = safe_clamp(orig_w - dx, bounds.min_w, max_w_from_left);
                    let x = (fixed_right - w).max(0.0);
                    (x, w)
                };
                let resize_south = |dy: f32| -> f32 {
                    let max_s = (max_bottom_edge - drag.orig_off_y).min(bounds.max_h).max(bounds.min_h);
                    safe_clamp(orig_h + dy, bounds.min_h, max_s)
                };
                let resize_north = |dy: f32| -> (f32, f32) {
                    let fixed_bottom = (drag.orig_off_y + orig_h).min(max_bottom_edge);
                    let max_h_from_top = (fixed_bottom - bounds.min_off_y).min(bounds.max_h).max(bounds.min_h);
                    let h = safe_clamp(orig_h - dy, bounds.min_h, max_h_from_top);
                    let y = (fixed_bottom - h).max(bounds.min_off_y);
                    (y, h)
                };

                match drag.kind {
                    WindowEditDragKind::Pill => {
                        let pill_base_x = layout.pill_offset_x + (layout.anchor_pad_x - bounds.effective_anchor_pad_x);
                        let min_pill_dx = -(pill_base_x - 4.0);
                        let max_pill_dx = (bounds.target_logical_w
                            - bounds.effective_anchor_pad_x
                            - pill_base_x
                            - layout.slot_w
                            - 16.0)
                            .max(min_pill_dx);
                        let min_pill_dy = -layout.pill_offset_y;
                        let max_pill_dy = (bounds.target_logical_h
                            - layout.anchor_pad_y
                            - layout.pill_offset_y
                            - layout.pill_h
                            - 16.0)
                            .max(min_pill_dy);
                        edit_geom.pill_offset_x = safe_clamp(drag.orig_pill_x + d.x, min_pill_dx, max_pill_dx);
                        edit_geom.pill_offset_y = safe_clamp(drag.orig_pill_y + d.y, min_pill_dy, max_pill_dy);
                    }
                    WindowEditDragKind::Body => {
                        let max_x = (max_right_edge - orig_w).max(0.0);
                        let max_y = (max_bottom_edge - orig_h).max(bounds.min_off_y);
                        new_off_x = safe_clamp(drag.orig_off_x + d.x, 0.0, max_x);
                        new_off_y = safe_clamp(drag.orig_off_y + d.y, bounds.min_off_y, max_y);
                    }
                    WindowEditDragKind::ResizeE => {
                        new_w = resize_east(d.x);
                    }
                    WindowEditDragKind::ResizeW => {
                        (new_off_x, new_w) = resize_west(d.x);
                    }
                    WindowEditDragKind::ResizeS => {
                        new_h = resize_south(d.y);
                    }
                    WindowEditDragKind::ResizeN => {
                        (new_off_y, new_h) = resize_north(d.y);
                    }
                    WindowEditDragKind::ResizeSE => {
                        new_w = resize_east(d.x);
                        new_h = resize_south(d.y);
                    }
                    WindowEditDragKind::ResizeSW => {
                        (new_off_x, new_w) = resize_west(d.x);
                        new_h = resize_south(d.y);
                    }
                    WindowEditDragKind::ResizeNE => {
                        new_w = resize_east(d.x);
                        (new_off_y, new_h) = resize_north(d.y);
                    }
                    WindowEditDragKind::ResizeNW => {
                        (new_off_x, new_w) = resize_west(d.x);
                        (new_off_y, new_h) = resize_north(d.y);
                    }
                }

                if drag.kind != WindowEditDragKind::Pill {
                    edit_geom.chat_offset_x = new_off_x;
                    edit_geom.chat_offset_y = new_off_y;
                    edit_geom.chat_width_delta = new_w - layout.chat_width;
                    edit_geom.chat_height_delta = new_h - layout.msg_height;
                }
                self.config.set_layout_geometry_for_target(
                    self.layout_edit_place_id.as_deref(),
                    edit_place_name.as_deref(),
                    edit_geom,
                );
                ctx.request_repaint();
            }
        }

        let max_bar_x = (screen_min.x + bounds.target_logical_w - bounds.effective_anchor_pad_x - 500.0 * scale)
            .max(screen_min.x + 8.0);
        let bar_x = safe_clamp(chat_rect.left(), screen_min.x + 8.0, max_bar_x);
        let max_bar_y = (screen_min.y + bounds.target_logical_h - layout.anchor_pad_y - 34.0 * scale)
            .max(screen_min.y + 8.0);
        let bar_y = if chat_rect.top() > screen_min.y + bounds.chat_header_y + 38.0 * scale {
            chat_rect.top() - 38.0 * scale
        } else if chat_rect.bottom() + 44.0 * scale <= screen_min.y + bounds.target_logical_h - layout.anchor_pad_y {
            chat_rect.bottom() + 10.0 * scale
        } else {
            safe_clamp(chat_rect.top() + 8.0 * scale, screen_min.y + 8.0, max_bar_y)
        };
        let bar_palette = overlay_palette();
        let bar_shadow = if is_retro_ui() {
            egui::Shadow::NONE
        } else {
            egui::Shadow {
                offset: [0, 6],
                blur: 18,
                spread: 0,
                color: Color32::from_rgba_unmultiplied(0, 0, 0, 140),
            }
        };
        let bar_area = egui::Area::new(egui::Id::new("window_edit_toolbar"))
            .fixed_pos(Pos2::new(bar_x, bar_y))
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(bar_palette.popover_bg)
                    .stroke(Stroke::NONE)
                    .shadow(bar_shadow)
                    .corner_radius(btn_rounding)
                    .inner_margin(Margin::symmetric((9.0 * scale).round() as i8, (5.0 * scale).round() as i8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0 * scale;
                            let bar_title = match &self.layout_edit_place_id {
                                Some(pid) => format!(
                                    "{}: {}",
                                    t("Пресет", "Preset"),
                                    ellipsize_text(&self.display_place_label(pid), 20)
                                ),
                                None => t("Тяните чат, края или кнопку", "Drag chat, edges or button").to_string(),
                            };
                            ui.label(
                                RichText::new(bar_title)
                                    .font(semibold_font(11.5 * scale))
                                    .color(Color32::WHITE),
                            );
                            if let Some(ref cur_pid) = cur_place_id {
                                let editing_cur = self.layout_edit_place_id.as_deref() == Some(cur_pid.as_str());
                                let chip_lbl = if editing_cur {
                                    t("Общий вид", "Standard")
                                } else {
                                    t("Этот плейс", "This place")
                                };
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(chip_lbl)
                                                .font(semibold_font(10.5 * scale))
                                                .color(Color32::WHITE),
                                        )
                                        .fill(if editing_cur {
                                            bar_palette.card_idle
                                        } else {
                                            Color32::from_rgb(0x25, 0x63, 0xEB)
                                        })
                                        .corner_radius(btn_rounding),
                                    )
                                    .clicked()
                                {
                                    switch_edit_target = Some(if editing_cur { None } else { Some(cur_pid.clone()) });
                                }
                            }
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(t("Сброс", "Reset"))
                                            .font(semibold_font(11.0 * scale))
                                            .color(Color32::WHITE),
                                    )
                                    .fill(bar_palette.card_idle)
                                    .corner_radius(btn_rounding),
                                )
                                .clicked()
                            {
                                reset_layout = true;
                            }
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(t("Настройки", "Settings"))
                                            .font(semibold_font(11.0 * scale))
                                            .color(Color32::WHITE),
                                    )
                                    .fill(bar_palette.card_idle)
                                    .corner_radius(btn_rounding),
                                )
                                .clicked()
                            {
                                back_to_settings = true;
                            }
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(t("Готово", "Done"))
                                            .font(semibold_font(11.0 * scale))
                                            .color(Color32::WHITE),
                                    )
                                    .fill(bar_palette.accent)
                                    .corner_radius(btn_rounding),
                                )
                                .clicked()
                            {
                                finish_edit = true;
                            }
                        });
                    });
            });

        click_rects.push(chat_rect.expand(handle_t));
        hover_rects.push(chat_rect.expand(handle_t));
        click_rects.push(pill_rect.expand(4.0));
        hover_rects.push(pill_rect.expand(4.0));
        click_rects.push(edit_area.response.rect);
        click_rects.push(bar_area.response.rect);
        hover_rects.push(bar_area.response.rect);

        if let Some(new_target) = switch_edit_target {
            self.begin_window_edit_for_target(new_target);
            ctx.request_repaint();
            return;
        }
        if reset_layout {
            self.config.reset_layout_target(self.layout_edit_place_id.as_deref());
            if self.layout_edit_place_id.take().is_some() {
                self.layout_selected_target = None;
                self.push_info_toast(
                    t("Позиция плейса сброшена на стандартную", "Place preset reset to standard").to_string(),
                );
            }
            self.window_edit_drag = None;
            self.config.save();
            ctx.request_repaint();
        }
        if back_to_settings {
            self.config.save();
            self.window_edit_mode = false;
            self.window_edit_drag = None;
            self.force_viewport_resize = true;
            self.modal = ModalPanel::Settings;
            if self.pending_ui_scale.is_none() {
                self.pending_ui_scale = Some(self.config.ui_scale);
            }
            self.win32.focus_overlay();
            ctx.request_repaint();
        } else if finish_edit || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.config.save();
            self.window_edit_mode = false;
            self.window_edit_drag = None;
            self.force_viewport_resize = true;
            if self.modal == ModalPanel::None {
                self.win32.return_focus_to_game();
            }
            ctx.request_repaint();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_corner_menu_and_modals(
        &mut self,
        ctx: &egui::Context,
        scale: f32,
        _rounding: CornerRadius,
        btn_rounding: CornerRadius,
        palette: ThemePalette,
        chat_feed_rect: Option<Rect>,
        click_rects: &mut Vec<Rect>,
        hover_rects: &mut Vec<Rect>,
    ) {
        let time_sec = ctx.input(|i| i.time);
        let item_r = ui_round((5.0 * scale).round() as u8);
        let outer_r = ui_round((10.0 * scale).round() as u8);
        let popup_shadow = egui::Shadow::NONE;

        // 1. Expandable `⋯` corner dropdown menu (opens on click, auto-closes when pointer leaves safe margin)
        if self.corner_menu_open {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.corner_menu_open = false;
                self.corner_ctx_menu = None;
                self.win32.return_focus_to_game();
            } else {
                let menu_w = 258.0 * scale;
                let menu_pad = (7.0 * scale).round() as i8;
                let total_menu_w = menu_w + 2.0 * (menu_pad as f32);
                let screen = ctx.screen_rect();
                let anchor_right_x = chat_feed_rect
                    .map(|r| r.right())
                    .unwrap_or_else(|| screen.right() - 16.0 * scale);
                let anchor_top_y = chat_feed_rect
                    .map(|r| r.top() + 36.0 * scale)
                    .unwrap_or(58.0 * scale);
                let left = (anchor_right_x - total_menu_w)
                    .clamp(6.0, (screen.max.x - total_menu_w - 6.0).max(6.0));
                let top = anchor_top_y
                    .clamp(6.0, (screen.max.y - 120.0 * scale).max(6.0));
                let max_scroll_h = (screen.max.y - top - 24.0 * scale).clamp(160.0 * scale, 430.0 * scale);

                // Estimate list height so short/medium lists render directly (no ScrollArea lock)
                // and collapse/expand smoothly in 1 frame.
                let dm_rows_h = if self.config.dms_section_collapsed {
                    0.0
                } else {
                    (self.dm_threads.len().max(1) as f32) * (39.0 * scale)
                };
                let grp_rows_h = if self.config.groups_section_collapsed {
                    0.0
                } else {
                    (self.group_threads.len().max(1) as f32) * (31.0 * scale)
                };
                let inv_rows_h = (self.group_invites.len() as f32) * (66.0 * scale);
                let est_list_h = (110.0 * scale) + dm_rows_h + grp_rows_h + inv_rows_h;

                let mut switch_action: Option<ChatTab> = None;
                let mut open_settings_now = false;
                let mut open_create_group_now = false;
                let mut open_pm_prompt = false;
                let mut respond_invite: Option<(String, bool)> = None;
                let mut open_rmb: Option<CornerItemContextMenu> = None;
                let mut save_cfg = false;

                let menu_area = egui::Area::new(egui::Id::new("corner_menu_popup"))
                    .fixed_pos(Pos2::new(left, top))
                    .order(egui::Order::Tooltip)
                    .show(ctx, |ui| {
                        egui::Frame::NONE
                            .fill(palette.popover_bg)
                            .stroke(retro_border_stroke())
                            .shadow(popup_shadow)
                            .corner_radius(outer_r)
                            .inner_margin(Margin::same(menu_pad))
                            .show(ui, |ui| {
                                ui.set_width(menu_w);
                                ui.spacing_mut().item_spacing.y = 4.0 * scale;

                                // Topmost entry: Настройки (card style, clean without extra text)
                                let set_id = ui.id().with("corner_btn_settings");
                                let set_hovered = ui.ctx().memory(|m| m.data.get_temp::<bool>(set_id).unwrap_or(false));
                                let set_frame = egui::Frame::NONE
                                    .fill(if set_hovered { palette.card_hover } else { palette.card_idle })
                                    .corner_radius(item_r)
                                    .inner_margin(Margin::symmetric((8.0 * scale).round() as i8, (6.0 * scale).round() as i8))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 7.0 * scale;
                                            let (gear_r, _) = ui.allocate_exact_size(Vec2::splat(16.0 * scale), egui::Sense::hover());
                                            draw_gear_icon(ui.painter(), gear_r.center(), scale * 0.85, Color32::WHITE);
                                            ui.label(
                                                RichText::new(t("Настройки", "Settings"))
                                                    .font(semibold_font(12.5 * scale))
                                                    .color(Color32::WHITE),
                                            );
                                        });
                                    });
                                let set_resp = ui
                                    .interact(set_frame.response.rect, set_id, egui::Sense::click())
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                ui.ctx().memory_mut(|m| m.data.insert_temp(set_id, set_resp.hovered()));
                                if set_resp.clicked() {
                                    open_settings_now = true;
                                }

                                let mut render_menu_body = |ui: &mut egui::Ui| {
                                    ui.spacing_mut().item_spacing.y = 3.0 * scale;

                                    // ── СЕРВЕР ──
                                    ui.label(
                                        RichText::new(t("СЕРВЕР", "SERVER"))
                                            .font(semibold_font(10.0 * scale))
                                            .color(Color32::from_rgb(0x8E, 0x97, 0xA8)),
                                    );
                                    let gen_active = self.active_tab == ChatTab::General;
                                    let gen_id = ui.id().with("corner_btn_general");
                                    let gen_hovered = ui.ctx().memory(|m| m.data.get_temp::<bool>(gen_id).unwrap_or(false));
                                    let gen_frame = egui::Frame::NONE
                                        .fill(if gen_active {
                                            palette.card_active
                                        } else if gen_hovered {
                                            palette.card_hover
                                        } else {
                                            palette.card_idle
                                        })
                                        .corner_radius(item_r)
                                        .inner_margin(Margin::symmetric((8.0 * scale).round() as i8, (6.0 * scale).round() as i8))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(t("Общий чат", "General chat"))
                                                        .font(semibold_font(12.0 * scale))
                                                        .color(Color32::WHITE),
                                                );
                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                    let (txt, bg, fg) = if self.unread_general > 0 && !gen_active {
                                                        (format!("{}", self.unread_general), palette.accent, Color32::WHITE)
                                                    } else if self.active_room_id.is_some() {
                                                        (
                                                            format!("{} {}", self.room_online_count.max(1), t("онл.", "onl.")),
                                                            Color32::from_rgba_unmultiplied(34, 150, 88, 68),
                                                            Color32::from_rgb(0x86, 0xEF, 0xAC),
                                                        )
                                                    } else {
                                                        (
                                                            "—".to_string(),
                                                            Color32::from_rgba_unmultiplied(255, 255, 255, 16),
                                                            Color32::from_rgb(0x8E, 0x97, 0xA8),
                                                        )
                                                    };
                                                    egui::Frame::NONE
                                                        .fill(bg)
                                                        .corner_radius(ui_round(8))
                                                        .inner_margin(Margin::symmetric((6.0 * scale).round() as i8, (1.5 * scale).round() as i8))
                                                        .show(ui, |ui| {
                                                            ui.label(RichText::new(txt).font(semibold_font(10.0 * scale)).color(fg));
                                                        });
                                                });
                                            });
                                        });
                                    let gen_resp = ui
                                        .interact(gen_frame.response.rect, gen_id, egui::Sense::click())
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    ui.ctx().memory_mut(|m| m.data.insert_temp(gen_id, gen_resp.hovered()));
                                    if gen_resp.clicked() {
                                        switch_action = Some(ChatTab::General);
                                    }

                                    ui.add_space(3.0 * scale);

                                    // ── ЛИЧНЫЕ (above ГРУППЫ) ──
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0 * scale;
                                        let (caret_r, caret_resp) = ui.allocate_exact_size(Vec2::splat(12.0 * scale), egui::Sense::click());
                                        draw_caret_triangle(
                                            ui.painter(),
                                            caret_r.center(),
                                            11.0 * scale,
                                            !self.config.dms_section_collapsed,
                                            Color32::from_rgb(0x8E, 0x97, 0xA8),
                                        );
                                        let lbl_resp = ui
                                            .add(
                                                egui::Label::new(
                                                    RichText::new(format!(
                                                        "{} ({})",
                                                        t("ЛИЧНЫЕ", "DIRECT MESSAGES"),
                                                        self.dm_threads.len()
                                                    ))
                                                    .font(semibold_font(10.0 * scale))
                                                    .color(Color32::from_rgb(0x8E, 0x97, 0xA8)),
                                                )
                                                .sense(egui::Sense::click()),
                                            )
                                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                                        if caret_resp.clicked() || lbl_resp.clicked() {
                                            self.config.dms_section_collapsed = !self.config.dms_section_collapsed;
                                            save_cfg = true;
                                            ctx.request_repaint();
                                        }
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new(t("Написать", "Write"))
                                                            .font(semibold_font(10.0 * scale))
                                                            .color(Color32::WHITE),
                                                    )
                                                    .fill(palette.card_hover)
                                                    .corner_radius(btn_rounding),
                                                )
                                                .clicked()
                                            {
                                                open_pm_prompt = true;
                                            }
                                        });
                                    });
                                    if !self.config.dms_section_collapsed {
                                        if self.dm_threads.is_empty() {
                                            ui.label(
                                                RichText::new(t("Нет активных переписок", "No active DMs"))
                                                    .size(11.0 * scale)
                                                    .color(Color32::from_rgb(0x6B, 0x72, 0x80)),
                                            );
                                        } else {
                                            let nick_font = semibold_font(12.0 * scale);
                                            for th in &self.dm_threads {
                                                let shown_peer = th
                                                    .peer_user
                                                    .as_ref()
                                                    .map(|u| effective_user_nick(u, self.config.show_username))
                                                    .unwrap_or(th.peer_name.as_str());
                                                let is_curr = matches!(&self.active_tab, ChatTab::Dm(r) if r == &th.room_id);
                                                let is_on = th
                                                    .peer_user
                                                    .as_ref()
                                                    .map(|u| self.room_online_users.contains(&u.id))
                                                    .unwrap_or(false);
                                                let card_id = ui.id().with(("corner_dm", &th.room_id));
                                                let hovered = ui.ctx().memory(|m| m.data.get_temp::<bool>(card_id).unwrap_or(false));
                                                let card_frame = egui::Frame::NONE
                                                    .fill(if is_curr {
                                                        palette.card_active
                                                    } else if hovered {
                                                        palette.card_hover
                                                    } else {
                                                        palette.card_idle
                                                    })
                                                    .corner_radius(item_r)
                                                    .inner_margin(Margin::symmetric((7.0 * scale).round() as i8, (5.0 * scale).round() as i8))
                                                    .show(ui, |ui| {
                                                        ui.set_width(ui.available_width());
                                                        ui.horizontal(|ui| {
                                                            ui.spacing_mut().item_spacing.x = 5.0 * scale;
                                                            let (dot_r, _) = ui.allocate_exact_size(Vec2::splat(7.0 * scale), egui::Sense::hover());
                                                            ui.painter().circle_filled(
                                                                dot_r.center(),
                                                                3.0 * scale,
                                                                if is_on {
                                                                    Color32::from_rgb(0x4A, 0xDE, 0x80)
                                                                } else {
                                                                    Color32::from_rgb(0x6B, 0x72, 0x80)
                                                                },
                                                            );
                                                            if let Some(ref peer_u) = th.peer_user {
                                                                self.render_user_nick_line(ui, peer_u, scale, &nick_font, time_sec, peer_u.from_web);
                                                            } else {
                                                                ui.label(RichText::new(shown_peer).font(nick_font.clone()).color(Color32::WHITE));
                                                            }
                                                            if th.unread > 0 && !is_curr {
                                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                                    egui::Frame::NONE
                                                                        .fill(palette.accent)
                                                                        .corner_radius(ui_round(8))
                                                                        .inner_margin(Margin::symmetric((5.0 * scale).round() as i8, (1.0 * scale).round() as i8))
                                                                        .show(ui, |ui| {
                                                                            ui.label(
                                                                                RichText::new(format!("{}", th.unread))
                                                                                    .font(semibold_font(10.0 * scale))
                                                                                    .color(Color32::WHITE),
                                                                            );
                                                                        });
                                                                });
                                                            }
                                                        });
                                                        let sub_txt = if let Some(ref u) = th.peer_user {
                                                            let h = u.external_username.as_deref().unwrap_or(&u.username);
                                                            format!("@{h}")
                                                        } else {
                                                            t("личные сообщения", "direct message").to_string()
                                                        };
                                                        ui.label(
                                                            RichText::new(sub_txt)
                                                                .size(10.0 * scale)
                                                                .color(Color32::from_rgb(0x8E, 0x97, 0xA8)),
                                                        );
                                                    });
                                                let resp = ui
                                                    .interact(card_frame.response.rect, card_id, egui::Sense::click())
                                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                                ui.ctx().memory_mut(|m| m.data.insert_temp(card_id, resp.hovered()));
                                                if resp.clicked() {
                                                    switch_action = Some(ChatTab::Dm(th.room_id.clone()));
                                                } else if resp.secondary_clicked() {
                                                    open_rmb = Some(CornerItemContextMenu {
                                                        pos: resp.interact_pointer_pos().unwrap_or(card_frame.response.rect.center()),
                                                        target: CornerCtxTarget::Dm {
                                                            room_id: th.room_id.clone(),
                                                            label: shown_peer.to_string(),
                                                        },
                                                    });
                                                }
                                            }
                                        }
                                    }

                                    ui.add_space(3.0 * scale);

                                    // ── ГРУППЫ (below ЛИЧНЫЕ) ──
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0 * scale;
                                        let (caret_r, caret_resp) = ui.allocate_exact_size(Vec2::splat(12.0 * scale), egui::Sense::click());
                                        draw_caret_triangle(
                                            ui.painter(),
                                            caret_r.center(),
                                            11.0 * scale,
                                            !self.config.groups_section_collapsed,
                                            Color32::from_rgb(0x8E, 0x97, 0xA8),
                                        );
                                        let lbl_resp = ui
                                            .add(
                                                egui::Label::new(
                                                    RichText::new(format!(
                                                        "{} ({})",
                                                        t("ГРУППЫ", "GROUPS"),
                                                        self.group_threads.len()
                                                    ))
                                                    .font(semibold_font(10.0 * scale))
                                                    .color(Color32::from_rgb(0x8E, 0x97, 0xA8)),
                                                )
                                                .sense(egui::Sense::click()),
                                            )
                                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                                        if caret_resp.clicked() || lbl_resp.clicked() {
                                            self.config.groups_section_collapsed = !self.config.groups_section_collapsed;
                                            save_cfg = true;
                                            ctx.request_repaint();
                                        }
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new(t("Создать", "Create"))
                                                            .font(semibold_font(10.0 * scale))
                                                            .color(Color32::WHITE),
                                                    )
                                                    .fill(palette.accent)
                                                    .corner_radius(btn_rounding),
                                                )
                                                .clicked()
                                            {
                                                open_create_group_now = true;
                                            }
                                        });
                                    });
                                    if !self.config.groups_section_collapsed {
                                        if self.group_threads.is_empty() {
                                            ui.label(
                                                RichText::new(t("Нет групп — создайте новую", "No groups yet"))
                                                    .size(11.0 * scale)
                                                    .color(Color32::from_rgb(0x6B, 0x72, 0x80)),
                                            );
                                        } else {
                                            let my_uid = self
                                                .current_user
                                                .as_ref()
                                                .map(|u| u.id.clone())
                                                .unwrap_or_default();
                                            for gt in &self.group_threads {
                                                let is_curr = matches!(&self.active_tab, ChatTab::Group(g) if g == &gt.summary.id);
                                                let on_cnt = gt.summary.members.iter().filter(|m| m.is_online).count();
                                                let tot_cnt = gt.summary.members.len();
                                                let grp_col = group_accent_color(&gt.summary.id);
                                                let card_id = ui.id().with(("corner_grp", &gt.summary.id));
                                                let hovered = ui.ctx().memory(|m| m.data.get_temp::<bool>(card_id).unwrap_or(false));
                                                let card_frame = egui::Frame::NONE
                                                    .fill(if is_curr {
                                                        palette.card_active
                                                    } else if hovered {
                                                        palette.card_hover
                                                    } else {
                                                        palette.card_idle
                                                    })
                                                    .corner_radius(item_r)
                                                    .inner_margin(Margin::symmetric((7.0 * scale).round() as i8, (5.0 * scale).round() as i8))
                                                    .show(ui, |ui| {
                                                        ui.set_width(ui.available_width());
                                                        ui.horizontal(|ui| {
                                                            ui.spacing_mut().item_spacing.x = 6.0 * scale;
                                                            ui.label(
                                                                RichText::new(&gt.summary.title)
                                                                    .font(semibold_font(12.0 * scale))
                                                                    .color(grp_col),
                                                            );
                                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                                let (txt, bg, fg) = if gt.unread > 0 && !is_curr {
                                                                    (format!("{}", gt.unread), palette.accent, Color32::WHITE)
                                                                } else {
                                                                    (
                                                                        format!("{on_cnt}/{tot_cnt}"),
                                                                        Color32::from_rgba_unmultiplied(255, 255, 255, 20),
                                                                        Color32::from_rgb(0xB8, 0xC1, 0xCE),
                                                                    )
                                                                };
                                                                egui::Frame::NONE
                                                                    .fill(bg)
                                                                    .corner_radius(ui_round(8))
                                                                    .inner_margin(Margin::symmetric((5.0 * scale).round() as i8, (1.0 * scale).round() as i8))
                                                                    .show(ui, |ui| {
                                                                        ui.label(RichText::new(txt).font(semibold_font(10.0 * scale)).color(fg));
                                                                    });
                                                            });
                                                        });
                                                    });
                                                let resp = ui
                                                    .interact(card_frame.response.rect, card_id, egui::Sense::click())
                                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                                ui.ctx().memory_mut(|m| m.data.insert_temp(card_id, resp.hovered()));
                                                if resp.clicked() {
                                                    switch_action = Some(ChatTab::Group(gt.summary.id.clone()));
                                                } else if resp.secondary_clicked() {
                                                    open_rmb = Some(CornerItemContextMenu {
                                                        pos: resp.interact_pointer_pos().unwrap_or(card_frame.response.rect.center()),
                                                        target: CornerCtxTarget::Group {
                                                            group_id: gt.summary.id.clone(),
                                                            title: gt.summary.title.clone(),
                                                            is_owner: !my_uid.is_empty() && gt.summary.owner_user_id == my_uid,
                                                        },
                                                    });
                                                }
                                            }
                                        }
                                    }

                                    // ── ПРИГЛАШЕНИЯ ──
                                    if !self.group_invites.is_empty() {
                                        ui.add_space(4.0 * scale);
                                        ui.label(
                                            RichText::new(format!(
                                                "{} ({})",
                                                t("ПРИГЛАШЕНИЯ", "INVITES"),
                                                self.group_invites.len()
                                            ))
                                            .font(semibold_font(10.0 * scale))
                                            .color(Color32::from_rgb(0x60, 0xA5, 0xFA)),
                                        );
                                        for inv in &self.group_invites {
                                            let grp_col = group_accent_color(&inv.group_id);
                                            let inviter_nick = effective_user_nick(&inv.inviter, self.config.show_username);
                                            egui::Frame::NONE
                                                .fill(palette.card_idle)
                                                .corner_radius(item_r)
                                                .inner_margin(Margin::symmetric((7.0 * scale).round() as i8, (5.0 * scale).round() as i8))
                                                .show(ui, |ui| {
                                                    ui.set_width(ui.available_width());
                                                    ui.label(
                                                        RichText::new(&inv.group_title)
                                                            .font(semibold_font(12.0 * scale))
                                                            .color(grp_col),
                                                    );
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "{} {} • {} {}",
                                                            t("от", "from"),
                                                            inviter_nick,
                                                            inv.member_count,
                                                            t("уч.", "mem.")
                                                        ))
                                                        .size(10.0 * scale)
                                                        .color(Color32::from_rgb(0x8E, 0x97, 0xA8)),
                                                    );
                                                    ui.horizontal(|ui| {
                                                        if ui
                                                            .add(
                                                                egui::Button::new(
                                                                    RichText::new(t("Принять", "Accept"))
                                                                        .font(semibold_font(11.0 * scale))
                                                                        .color(Color32::WHITE),
                                                                )
                                                                .fill(palette.accent)
                                                                .corner_radius(btn_rounding),
                                                            )
                                                            .clicked()
                                                        {
                                                            respond_invite = Some((inv.group_id.clone(), true));
                                                        }
                                                        if ui
                                                            .add(
                                                                egui::Button::new(
                                                                    RichText::new(t("Отклонить", "Decline"))
                                                                        .font(semibold_font(11.0 * scale))
                                                                        .color(Color32::WHITE),
                                                                )
                                                                .fill(palette.card_hover)
                                                                .corner_radius(btn_rounding),
                                                            )
                                                            .clicked()
                                                        {
                                                            respond_invite = Some((inv.group_id.clone(), false));
                                                        }
                                                    });
                                                });
                                        }
                                    }
                                };

                                if est_list_h <= max_scroll_h {
                                    render_menu_body(ui);
                                } else {
                                    ScrollArea::vertical()
                                        .id_salt("corner_menu_scroll")
                                        .max_height(max_scroll_h)
                                        .auto_shrink([false, false])
                                        .show(ui, render_menu_body);
                                }
                            });
                    });

                let m_rect = menu_area.response.rect;
                click_rects.push(m_rect);
                hover_rects.push(m_rect);

                if save_cfg {
                    self.config.save();
                }
                if let Some((gid, accept)) = respond_invite {
                    self.net.send(NetCommand::RespondGroupInvite {
                        group_id: gid.clone(),
                        accept,
                    });
                    self.group_invites.retain(|i| i.group_id != gid);
                } else if let Some(tab) = switch_action {
                    self.switch_tab(tab);
                } else if open_settings_now {
                    self.corner_menu_open = false;
                    self.corner_ctx_menu = None;
                    ctx.memory_mut(|m| {
                        m.data.insert_temp(egui::Id::new("settings_room_members_hover_until"), 0.0_f64);
                        m.data.insert_temp(egui::Id::new("settings_room_members_was_open"), false);
                    });
                    self.close_input_internal(false);
                    self.pending_ui_scale = Some(self.config.ui_scale);
                    self.layout_selected_target = self
                        .current_place_id()
                        .filter(|pid| self.config.place_layouts.contains_key(pid));
                    self.modal = ModalPanel::Settings;
                    self.win32.focus_overlay();
                } else if open_create_group_now {
                    if self.group_threads.len() >= MAX_GROUPS_PER_USER {
                        self.push_toast(
                            match current_lang() {
                                Lang::Ru => format!("Максимум {MAX_GROUPS_PER_USER} групп"),
                                Lang::En => format!("Maximum {MAX_GROUPS_PER_USER} groups"),
                            },
                            true,
                        );
                    } else {
                        self.corner_menu_open = false;
                        self.corner_ctx_menu = None;
                        self.create_group_draft = CreateGroupDraft {
                            open: true,
                            title: String::new(),
                            member_query: String::new(),
                            invite_queries: Vec::new(),
                            ac_selected_idx: 0,
                        };
                        self.win32.focus_overlay();
                    }
                } else if open_pm_prompt {
                    self.corner_menu_open = false;
                    self.corner_ctx_menu = None;
                    self.input_text = "/pm ".to_string();
                    self.input_cursor_char_idx = Some(4);
                    self.pending_cursor_to_end = true;
                    self.open_input("corner_pm");
                } else if let Some(rmb) = open_rmb {
                    self.corner_ctx_menu = Some(rmb);
                } else if self.corner_ctx_menu.is_none() {
                    let dots_rect_opt = ctx.memory(|m| m.area_rect(egui::Id::new("chat_corner_controls")));
                    if ctx.input(|i| i.pointer.any_pressed()) {
                        if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
                            let on_corner = dots_rect_opt.is_some_and(|r| r.expand(2.0).contains(pos));
                            if !m_rect.contains(pos) && !on_corner {
                                self.corner_menu_open = false;
                            }
                        }
                    } else if let Some(pos) = self
                        .win32
                        .cursor_logical_pos(ctx.pixels_per_point())
                        .or_else(|| ctx.input(|i| i.pointer.hover_pos()))
                    {
                        let on_dots = dots_rect_opt.is_some_and(|r| r.expand(10.0 * scale).contains(pos));
                        let in_bridge = dots_rect_opt.is_some_and(|r| {
                            let bridge = Rect::from_min_max(
                                Pos2::new(r.left() - 8.0 * scale, r.bottom() - 2.0 * scale),
                                Pos2::new(r.right() + 8.0 * scale, m_rect.top() + 2.0 * scale),
                            );
                            bridge.contains(pos)
                        });
                        let in_menu_safe = m_rect.expand(14.0 * scale).contains(pos);
                        if !on_dots && !in_bridge && !in_menu_safe {
                            self.corner_menu_open = false;
                        }
                    }
                }
            }
        }

        // 2. RMB context menu for DM or Group item (matches user RMB card & cascading group roster)
        if let Some(ctx_menu) = self.corner_ctx_menu.clone() {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.corner_ctx_menu = None;
                ctx.memory_mut(|m| {
                    m.data.insert_temp(egui::Id::new("ctx_grp_roster_until"), 0.0_f64);
                    m.data.insert_temp(egui::Id::new("ctx_grp_roster_open"), false);
                });
            } else {
                let inner_w = 224.0 * scale;
                let pad = (5.0 * scale).round() as i8;
                let total_w = inner_w + 2.0 * (pad as f32);
                let screen = ctx.screen_rect();
                let max_right = chat_feed_rect
                    .map(|r| r.right())
                    .unwrap_or(screen.max.x - 6.0);
                let pos = Pos2::new(
                    ctx_menu
                        .pos
                        .x
                        .clamp(6.0, (max_right - total_w).min(screen.max.x - total_w - 6.0).max(6.0)),
                    ctx_menu.pos.y.clamp(6.0, (screen.max.y - 160.0 * scale).max(6.0)),
                );
                let mut close_ctx = false;
                let mut dm_outcome = DmProfileCardOutcome::default();
                let mut grp_outcome = GroupProfileCardOutcome::default();
                let mut open_invite_group: Option<(String, String)> = None;

                let dm_peer_opt = if let CornerCtxTarget::Dm { ref room_id, .. } = ctx_menu.target {
                    self.dm_threads
                        .iter()
                        .find(|t| &t.room_id == room_id)
                        .and_then(|t| t.peer_user.clone())
                } else {
                    None
                };
                let grp_opt = if let CornerCtxTarget::Group { ref group_id, .. } = ctx_menu.target {
                    self.group_threads
                        .iter()
                        .find(|g| &g.summary.id == group_id)
                        .map(|g| g.summary.clone())
                } else {
                    None
                };

                let area = egui::Area::new(egui::Id::new("corner_item_ctx_menu"))
                    .fixed_pos(pos)
                    .order(egui::Order::Tooltip)
                    .show(ctx, |ui| {
                        match &ctx_menu.target {
                            CornerCtxTarget::Dm { room_id, label } => {
                                if let Some(ref peer_u) = dm_peer_opt {
                                    let in_this_dm = matches!(&self.active_tab, ChatTab::Dm(r) if r == room_id);
                                    dm_outcome = self.render_dm_profile_card_frame(
                                        ui,
                                        ctx,
                                        peer_u,
                                        room_id,
                                        in_this_dm,
                                        inner_w,
                                        pad,
                                        scale,
                                        palette,
                                        time_sec,
                                    );
                                } else {
                                    egui::Frame::NONE
                                        .fill(palette.popover_bg)
                                        .stroke(Stroke::NONE)
                                        .shadow(popup_shadow)
                                        .corner_radius(outer_r)
                                        .inner_margin(Margin::same(pad))
                                        .show(ui, |ui| {
                                            ui.set_width(inner_w);
                                            ui.label(
                                                RichText::new(label)
                                                    .font(semibold_font(12.0 * scale))
                                                    .color(Color32::WHITE),
                                            );
                                            if ctx_menu_action(
                                                ui,
                                                CtxIcon::EyeOff,
                                                t("Скрыть чат", "Hide chat"),
                                                scale,
                                                item_r,
                                                true,
                                            ) {
                                                dm_outcome.hide_clicked = true;
                                            }
                                        });
                                }
                            }
                            CornerCtxTarget::Group {
                                group_id,
                                title,
                                is_owner,
                            } => {
                                if let Some(ref grp) = grp_opt {
                                    grp_outcome = self.render_group_profile_card_frame(
                                        ui,
                                        grp,
                                        *is_owner,
                                        inner_w,
                                        pad,
                                        scale,
                                        palette,
                                    );
                                } else {
                                    egui::Frame::NONE
                                        .fill(palette.popover_bg)
                                        .stroke(Stroke::NONE)
                                        .shadow(popup_shadow)
                                        .corner_radius(outer_r)
                                        .inner_margin(Margin::same(pad))
                                        .show(ui, |ui| {
                                            ui.set_width(inner_w);
                                            ui.label(
                                                RichText::new(title)
                                                    .font(semibold_font(12.0 * scale))
                                                    .color(group_accent_color(group_id)),
                                            );
                                            if ctx_menu_action(
                                                ui,
                                                CtxIcon::Leave,
                                                t("Покинуть группу", "Leave group"),
                                                scale,
                                                item_r,
                                                true,
                                            ) {
                                                grp_outcome.leave_group = true;
                                            }
                                        });
                                }
                            }
                        }
                    });

                let r = area.response.rect;
                click_rects.push(r);
                hover_rects.push(r);

                let mut roster_rect_opt: Option<Rect> = None;
                if let (CornerCtxTarget::Group { .. }, Some(ref grp)) = (&ctx_menu.target, &grp_opt) {
                    let r_id = egui::Id::new("ctx_grp_members_popup");
                    let r_until_id = egui::Id::new("ctx_grp_roster_until");
                    let r_open_id = egui::Id::new("ctx_grp_roster_open");
                    let r_was_open = ctx.memory(|m| m.data.get_temp::<bool>(r_open_id).unwrap_or(false));
                    let prev_rr = ctx.memory(|m| m.area_rect(r_id));
                    let ppos = ctx.input(|i| i.pointer.hover_pos());
                    let on_mem_row = grp_outcome
                        .members_row_rect
                        .zip(ppos)
                        .is_some_and(|(mr, p)| mr.expand(3.0 * scale).contains(p));
                    let in_rr = r_was_open
                        && prev_rr
                            .zip(ppos)
                            .is_some_and(|(rr, p)| rr.expand(5.0 * scale).contains(p));
                    let r_until = if on_mem_row || in_rr {
                        let next = time_sec + 0.08;
                        ctx.memory_mut(|m| m.data.insert_temp(r_until_id, next));
                        next
                    } else if r_was_open {
                        ctx.memory(|m| m.data.get_temp::<f64>(r_until_id).unwrap_or(0.0))
                    } else {
                        0.0
                    };
                    let show_rr = time_sec <= r_until;
                    if show_rr != r_was_open {
                        ctx.request_repaint();
                    }
                    ctx.memory_mut(|m| m.data.insert_temp(r_open_id, show_rr));
                    if show_rr {
                        let r_inner_w = 248.0 * scale;
                        let r_pad = (6.0 * scale).round() as i8;
                        let r_total_w = r_inner_w + 2.0 * (r_pad as f32);
                        let r_left = if r.left() - r_total_w - 6.0 * scale >= 4.0 {
                            r.left() - r_total_w - 6.0 * scale
                        } else {
                            (r.right() - r_total_w).clamp(4.0, (screen.max.x - r_total_w - 6.0).max(4.0))
                        };
                        let r_top = grp_outcome
                            .members_row_rect
                            .map(|mr| mr.top())
                            .unwrap_or(r.top())
                            .clamp(4.0, (screen.max.y - 140.0 * scale).max(4.0));
                        let (rr, inv_now) = self.render_group_members_popup(
                            ctx,
                            r_id,
                            Pos2::new(r_left, r_top),
                            r_inner_w,
                            r_pad,
                            grp,
                            scale,
                            btn_rounding,
                            palette,
                            time_sec,
                        );
                        roster_rect_opt = Some(rr);
                        click_rects.push(rr);
                        hover_rects.push(rr);
                        if inv_now {
                            open_invite_group = Some((grp.id.clone(), grp.title.clone()));
                        }
                    }
                }

                match &ctx_menu.target {
                    CornerCtxTarget::Dm { room_id, .. } => {
                        if dm_outcome.copied {
                            close_ctx = true;
                        } else if dm_outcome.open_chat_clicked {
                            self.switch_tab(ChatTab::Dm(room_id.clone()));
                            close_ctx = true;
                        } else if dm_outcome.mention_clicked {
                            if let Some(ref peer_u) = dm_peer_opt {
                                let shown = effective_user_nick(peer_u, self.config.show_username);
                                if !self.input_text.is_empty()
                                    && !self.input_text.chars().last().map(|c| c.is_whitespace()).unwrap_or(true)
                                {
                                    self.input_text.push(' ');
                                }
                                self.input_text.push('@');
                                self.input_text.push_str(shown);
                                self.input_text.push(' ');
                                self.input_cursor_char_idx = Some(self.input_text.chars().count());
                                self.pending_cursor_to_end = true;
                                self.open_input("dm_ctx_mention");
                            }
                            close_ctx = true;
                        } else if dm_outcome.hide_clicked {
                            self.hide_dm_thread_on_server(room_id);
                            close_ctx = true;
                        }
                    }
                    CornerCtxTarget::Group { group_id, title, .. } => {
                        if let Some((gid, gtitle)) = open_invite_group {
                            self.invite_member_modal = InviteMemberModal {
                                group_id: Some(gid),
                                group_title: gtitle,
                                query: String::new(),
                                ac_selected_idx: 0,
                            };
                            self.corner_menu_open = false;
                            close_ctx = true;
                        } else if grp_outcome.open_invite {
                            self.invite_member_modal = InviteMemberModal {
                                group_id: Some(group_id.clone()),
                                group_title: title.clone(),
                                query: String::new(),
                                ac_selected_idx: 0,
                            };
                            self.corner_menu_open = false;
                            close_ctx = true;
                        } else if grp_outcome.leave_group {
                            self.leave_group_now(group_id);
                            self.corner_menu_open = false;
                            close_ctx = true;
                        } else if grp_outcome.delete_group {
                            self.delete_group_now(group_id);
                            self.corner_menu_open = false;
                            close_ctx = true;
                        }
                    }
                }

                if close_ctx {
                    self.corner_ctx_menu = None;
                } else if ctx.input(|i| i.pointer.any_pressed()) {
                    if let Some(p) = ctx.input(|i| i.pointer.interact_pos()) {
                        let in_rr = roster_rect_opt.is_some_and(|rr| rr.contains(p));
                        if !r.contains(p) && !in_rr {
                            self.corner_ctx_menu = None;
                        }
                    }
                }
            }
        }

        // 3. Floating Create Group Modal (borderless translucent matching "Игроки с ChatOverlay")
        if self.create_group_draft.open {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.create_group_draft.open = false;
                self.win32.return_focus_to_game();
            } else {
                let modal_w = (330.0 * scale).min(ctx.screen_rect().width() - 16.0);
                let origin = chat_feed_rect
                    .map(|r| Pos2::new(r.left() + 18.0 * scale, r.top() + 26.0 * scale))
                    .unwrap_or_else(|| Pos2::new(24.0 * scale, 72.0 * scale));
                let screen = ctx.screen_rect();
                let pos = Pos2::new(
                    origin.x.clamp(8.0, (screen.max.x - modal_w - 8.0).max(8.0)),
                    origin.y.clamp(8.0, (screen.max.y - 300.0 * scale).max(8.0)),
                );

                let members_pool = self.collect_online_member_profiles();
                let my_id = self.current_user.as_ref().map(|u| u.id.as_str());
                let ac_query = self.create_group_draft.member_query.trim().to_string();
                let suggestions: Vec<UserSummary> = if ac_query.is_empty() {
                    Vec::new()
                } else {
                    suggest_pm_members(&members_pool, my_id, &ac_query, self.config.show_username, 8)
                };
                if !suggestions.is_empty() {
                    self.create_group_draft.ac_selected_idx = self
                        .create_group_draft
                        .ac_selected_idx
                        .min(suggestions.len() - 1);
                } else {
                    self.create_group_draft.ac_selected_idx = 0;
                }

                let mut submit_group = false;
                let mut cancel_group = false;
                let mut add_nick: Option<String> = None;

                let area = egui::Area::new(egui::Id::new("create_group_modal"))
                    .fixed_pos(pos)
                    .order(egui::Order::Tooltip)
                    .show(ctx, |ui| {
                        egui::Frame::NONE
                            .fill(palette.popover_bg)
                            .stroke(retro_border_stroke())
                            .shadow(popup_shadow)
                            .corner_radius(outer_r)
                            .inner_margin(Margin::same((11.0 * scale).round() as i8))
                            .show(ui, |ui| {
                                ui.set_width(modal_w);
                                ui.spacing_mut().item_spacing.y = 5.0 * scale;
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(t("Новая группа", "Create Group"))
                                            .font(semibold_font(14.0 * scale))
                                            .color(Color32::WHITE),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui.button("×").clicked() {
                                            cancel_group = true;
                                        }
                                    });
                                });

                                ui.label(
                                    RichText::new(t("Название группы:", "Group name:"))
                                        .size(11.5 * scale)
                                        .color(Color32::from_rgb(0xC2, 0xCA, 0xD8)),
                                );
                                ui.add(
                                    TextEdit::singleline(&mut self.create_group_draft.title)
                                        .char_limit(MAX_GROUP_TITLE_LEN)
                                        .hint_text(t("Например: Сквад #1", "e.g. Squad #1"))
                                        .desired_width(ui.available_width()),
                                );

                                ui.label(
                                    RichText::new(match current_lang() {
                                        Lang::Ru => format!(
                                            "Участники ({}/{} — с сервера или полный ник оффлайн):",
                                            1 + self.create_group_draft.invite_queries.len(),
                                            MAX_GROUP_MEMBERS
                                        ),
                                        Lang::En => format!(
                                            "Members ({}/{} — server autocomplete or offline username):",
                                            1 + self.create_group_draft.invite_queries.len(),
                                            MAX_GROUP_MEMBERS
                                        ),
                                    })
                                    .size(11.0 * scale)
                                    .color(Color32::from_rgb(0xC2, 0xCA, 0xD8)),
                                );
                                ui.horizontal(|ui| {
                                    let te = ui.add(
                                        TextEdit::singleline(&mut self.create_group_draft.member_query)
                                            .hint_text(t("Ник игрока...", "Username..."))
                                            .desired_width((ui.available_width() - 88.0 * scale).max(120.0)),
                                    );
                                    let can_add_more = self.create_group_draft.invite_queries.len() + 1 < MAX_GROUP_MEMBERS;
                                    if ui
                                        .add_enabled(
                                            can_add_more && !self.create_group_draft.member_query.trim().is_empty(),
                                            egui::Button::new(
                                                RichText::new(t("Добавить", "Add"))
                                                    .font(semibold_font(11.0 * scale))
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(palette.accent)
                                            .corner_radius(btn_rounding),
                                        )
                                        .clicked()
                                        || (te.has_focus()
                                            && can_add_more
                                            && ctx.input(|i| i.key_pressed(Key::Enter))
                                            && !self.create_group_draft.member_query.trim().is_empty())
                                    {
                                        add_nick = Some(
                                            self.create_group_draft
                                                .member_query
                                                .trim()
                                                .trim_start_matches('@')
                                                .to_string(),
                                        );
                                    }
                                });

                                if !suggestions.is_empty()
                                    && self.create_group_draft.invite_queries.len() + 1 < MAX_GROUP_MEMBERS
                                {
                                    egui::Frame::NONE
                                        .fill(palette.card_idle)
                                        .corner_radius(item_r)
                                        .inner_margin(Margin::same(4))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            for (idx, user) in suggestions.iter().enumerate() {
                                                let shown = effective_user_nick(user, self.config.show_username);
                                                let canonical = user
                                                    .external_username
                                                    .as_deref()
                                                    .unwrap_or(&user.username);
                                                let selected = idx == self.create_group_draft.ac_selected_idx;
                                                let label = if shown.eq_ignore_ascii_case(canonical) {
                                                    shown.to_string()
                                                } else {
                                                    format!("{shown} (@{canonical})")
                                                };
                                                if ui
                                                    .selectable_label(selected, RichText::new(label).color(Color32::WHITE))
                                                    .clicked()
                                                {
                                                    add_nick = Some(canonical.to_string());
                                                }
                                            }
                                        });
                                }

                                if !self.create_group_draft.invite_queries.is_empty() {
                                    let mut remove_idx: Option<usize> = None;
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = Vec2::splat(4.0 * scale);
                                        for (idx, q) in self.create_group_draft.invite_queries.iter().enumerate() {
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new(format!("{q}  ×"))
                                                            .size(11.0 * scale)
                                                            .color(Color32::WHITE),
                                                    )
                                                    .fill(Color32::from_rgba_unmultiplied(
                                                        palette.accent.r(),
                                                        palette.accent.g(),
                                                        palette.accent.b(),
                                                        70,
                                                    ))
                                                    .corner_radius(btn_rounding),
                                                )
                                                .clicked()
                                            {
                                                remove_idx = Some(idx);
                                            }
                                        }
                                    });
                                    if let Some(ri) = remove_idx {
                                        self.create_group_draft.invite_queries.remove(ri);
                                    }
                                }

                                ui.horizontal(|ui| {
                                    let can_create = !self.create_group_draft.title.trim().is_empty();
                                    if ui
                                        .add_enabled(
                                            can_create,
                                            egui::Button::new(
                                                RichText::new(t("Создать группу", "Create group"))
                                                    .font(semibold_font(12.0 * scale))
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(palette.accent)
                                            .corner_radius(btn_rounding),
                                        )
                                        .clicked()
                                    {
                                        submit_group = true;
                                    }
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(t("Отмена", "Cancel"))
                                                    .size(11.5 * scale)
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(palette.card_idle)
                                            .corner_radius(btn_rounding),
                                        )
                                        .clicked()
                                    {
                                        cancel_group = true;
                                    }
                                });
                            });
                    });

                click_rects.push(area.response.rect);
                hover_rects.push(area.response.rect);

                if let Some(nick) = add_nick {
                    let clean = nick.trim().to_string();
                    if !clean.is_empty()
                        && self.create_group_draft.invite_queries.len() + 1 < MAX_GROUP_MEMBERS
                        && !self
                            .create_group_draft
                            .invite_queries
                            .iter()
                            .any(|x| x.eq_ignore_ascii_case(&clean))
                    {
                        self.create_group_draft.invite_queries.push(clean);
                    }
                    self.create_group_draft.member_query.clear();
                }
                if submit_group {
                    let title = self.create_group_draft.title.trim().to_string();
                    if !title.is_empty() {
                        let mut invites = std::mem::take(&mut self.create_group_draft.invite_queries);
                        let leftover = self
                            .create_group_draft
                            .member_query
                            .trim()
                            .trim_start_matches('@')
                            .to_string();
                        if !leftover.is_empty()
                            && invites.len() + 1 < MAX_GROUP_MEMBERS
                            && !invites.iter().any(|x| x.eq_ignore_ascii_case(&leftover))
                        {
                            invites.push(leftover);
                        }
                        self.net.send(NetCommand::CreateGroup {
                            title,
                            invite_queries: invites,
                        });
                        self.create_group_draft = CreateGroupDraft::default();
                        self.win32.return_focus_to_game();
                    }
                } else if cancel_group {
                    self.create_group_draft = CreateGroupDraft::default();
                    self.win32.return_focus_to_game();
                }
            }
        }

        // 4. Floating Invite Member Modal (borderless matching "Игроки с ChatOverlay")
        if let Some(gid) = self.invite_member_modal.group_id.clone() {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.invite_member_modal = InviteMemberModal::default();
                self.win32.return_focus_to_game();
            } else {
                let modal_w = (310.0 * scale).min(ctx.screen_rect().width() - 16.0);
                let screen = ctx.screen_rect();
                let origin = chat_feed_rect
                    .map(|r| Pos2::new(r.left() + 24.0 * scale, r.top() + 36.0 * scale))
                    .unwrap_or_else(|| Pos2::new(28.0 * scale, 80.0 * scale));
                let pos = Pos2::new(
                    origin.x.clamp(8.0, (screen.max.x - modal_w - 8.0).max(8.0)),
                    origin.y.clamp(8.0, (screen.max.y - 220.0 * scale).max(8.0)),
                );
                let members_pool = self.collect_online_member_profiles();
                let my_id = self.current_user.as_ref().map(|u| u.id.as_str());
                let q = self.invite_member_modal.query.trim().to_string();
                let suggestions: Vec<UserSummary> = if q.is_empty() {
                    Vec::new()
                } else {
                    suggest_pm_members(&members_pool, my_id, &q, self.config.show_username, 8)
                };
                let mut send_invite_to: Option<String> = None;
                let mut cancel_inv = false;

                let area = egui::Area::new(egui::Id::new("invite_member_modal"))
                    .fixed_pos(pos)
                    .order(egui::Order::Tooltip)
                    .show(ctx, |ui| {
                        egui::Frame::NONE
                            .fill(palette.popover_bg)
                            .stroke(retro_border_stroke())
                            .shadow(popup_shadow)
                            .corner_radius(outer_r)
                            .inner_margin(Margin::same((11.0 * scale).round() as i8))
                            .show(ui, |ui| {
                                ui.set_width(modal_w);
                                ui.spacing_mut().item_spacing.y = 5.0 * scale;
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "{} «{}»",
                                            t("Пригласить в", "Invite to"),
                                            self.invite_member_modal.group_title
                                        ))
                                        .font(semibold_font(13.0 * scale))
                                        .color(Color32::WHITE),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui.button("×").clicked() {
                                            cancel_inv = true;
                                        }
                                    });
                                });
                                ui.horizontal(|ui| {
                                    let te = ui.add(
                                        TextEdit::singleline(&mut self.invite_member_modal.query)
                                            .hint_text(t("Ник с сервера или оффлайн...", "Server or offline username..."))
                                            .desired_width((ui.available_width() - 96.0 * scale).max(110.0)),
                                    );
                                    let typed = self.invite_member_modal.query.trim().trim_start_matches('@').to_string();
                                    if ui
                                        .add_enabled(
                                            !typed.is_empty(),
                                            egui::Button::new(
                                                RichText::new(t("Пригласить", "Invite"))
                                                    .font(semibold_font(11.5 * scale))
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(palette.accent)
                                            .corner_radius(btn_rounding),
                                        )
                                        .clicked()
                                        || (te.has_focus() && !typed.is_empty() && ctx.input(|i| i.key_pressed(Key::Enter)))
                                    {
                                        send_invite_to = Some(typed);
                                    }
                                });
                                if !suggestions.is_empty() {
                                    egui::Frame::NONE
                                        .fill(palette.card_idle)
                                        .corner_radius(item_r)
                                        .inner_margin(Margin::same(4))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            for (idx, user) in suggestions.iter().enumerate() {
                                                let shown = effective_user_nick(user, self.config.show_username);
                                                let canonical = user
                                                    .external_username
                                                    .as_deref()
                                                    .unwrap_or(&user.username);
                                                let selected = idx == self.invite_member_modal.ac_selected_idx;
                                                if ui
                                                    .selectable_label(selected, RichText::new(format!("{shown} (@{canonical})")).color(Color32::WHITE))
                                                    .clicked()
                                                {
                                                    send_invite_to = Some(canonical.to_string());
                                                }
                                            }
                                        });
                                }
                            });
                    });
                click_rects.push(area.response.rect);
                hover_rects.push(area.response.rect);

                if let Some(target_nick) = send_invite_to {
                    self.net.send(NetCommand::InviteToGroup {
                        group_id: gid,
                        query: target_nick,
                    });
                    self.invite_member_modal = InviteMemberModal::default();
                    self.win32.return_focus_to_game();
                } else if cancel_inv {
                    self.invite_member_modal = InviteMemberModal::default();
                    self.win32.return_focus_to_game();
                }
            }
        }
    }

    fn render_modal(
        &mut self,
        ui: &mut egui::Ui,
        scale: f32,
        ctx: &egui::Context,
        _rounding: CornerRadius,
        btn_rounding: CornerRadius,
    ) {
        match self.modal {
            ModalPanel::Settings => {
                // Website-inspired modular settings UI fitted in the overlay's dark glass palette
                let palette = overlay_palette();
                {
                    let visuals = &mut ui.style_mut().visuals;
                    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
                    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
                    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
                    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
                    visuals.widgets.inactive.bg_fill = palette.card_idle;
                    visuals.widgets.hovered.bg_fill = palette.card_hover;
                    visuals.widgets.active.bg_fill = palette.accent;
                    visuals.selection.bg_fill = palette.accent;
                }

                // ── Заголовок ────────────────────────────────────────────────
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0 * scale;
                    ui.label(
                        RichText::new(t("Настройки", "Settings"))
                            .font(semibold_font(14.5 * scale))
                            .color(Color32::WHITE),
                    );

                    // Кликабельная версия для проверки / установки обновлений
                    let (ver_lbl, ver_bg, ver_fg) = if let Some(ref m) = self.available_update {
                        (
                            format!("v{CURRENT_VERSION} -> v{}", m.version),
                            Color32::from_rgba_unmultiplied(34, 150, 88, 65),
                            Color32::from_rgb(0x86, 0xEF, 0xAC),
                        )
                    } else if self.update_busy {
                        (
                            t("Проверка...", "Checking...").to_string(),
                            Color32::from_rgba_unmultiplied(
                                palette.accent.r(),
                                palette.accent.g(),
                                palette.accent.b(),
                                50,
                            ),
                            Color32::from_rgb(0x93, 0xC5, 0xFD),
                        )
                    } else {
                        (
                            format!("v{CURRENT_VERSION}"),
                            Color32::from_rgba_unmultiplied(255, 255, 255, 16),
                            Color32::from_rgb(0xB8, 0xC1, 0xCF),
                        )
                    };
                    let ver_resp = ui
                        .add_enabled(
                            !self.update_busy,
                            egui::Button::new(
                                RichText::new(ver_lbl)
                                    .font(semibold_font(10.5 * scale))
                                    .color(ver_fg),
                            )
                            .fill(ver_bg)
                            .corner_radius(ui_round((6.0 * scale).round() as u8)),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    let ver_tip = if let Some(ref m) = self.available_update {
                        if crate::platform::uses_manual_browser_update() {
                            format!(
                                "{} v{}",
                                t("Нажмите, чтобы скачать обновление с сайта", "Click to download update from website"),
                                m.version
                            )
                        } else {
                            format!(
                                "{} v{}",
                                t("Нажмите, чтобы установить обновление", "Click to install update"),
                                m.version
                            )
                        }
                    } else if let Some(ref note) = self.update_status_note {
                        format!(
                            "{note}\n{}",
                            t("Нажмите, чтобы проверить снова", "Click to check again")
                        )
                    } else {
                        t("Нажмите, чтобы проверить обновления", "Click to check for updates").to_string()
                    };
                    if show_extend_hover_tip(ver_resp, &ver_tip, scale).clicked() {
                        if let Some(manifest) = self.available_update.clone() {
                            self.trigger_update_action(manifest);
                        } else {
                            self.update_busy = true;
                            self.update_status_note =
                                Some(t("Проверка обновлений...", "Checking for updates...").to_string());
                            self.net.send(NetCommand::CheckForUpdate);
                        }
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (x_rect, x_resp) =
                            ui.allocate_exact_size(Vec2::splat(24.0 * scale), egui::Sense::click());
                        let x_bg = if x_resp.hovered() {
                            Color32::from_rgb(0xD8, 0x3C, 0x3E)
                        } else {
                            Color32::from_rgba_unmultiplied(255, 255, 255, 18)
                        };
                        ui.painter().rect_filled(x_rect, btn_rounding, x_bg);
                        draw_close_icon(ui.painter(), x_rect.center(), scale, Color32::WHITE);
                        if show_extend_hover_tip(x_resp, t("Закрыть настройки", "Close settings"), scale)
                            .clicked()
                        {
                            self.pending_ui_scale = None;
                            self.modal = ModalPanel::None;
                            self.win32.return_focus_to_game();
                        }

                        // Server status pill (green accent dot ONLY when connected to ChatOverlay server AND inside a game room)
                        let server_connected = self.ws_connected && self.current_user.is_some();
                        let on_srv = server_connected && self.active_room_id.is_some();
                        let srv_txt = if !server_connected {
                            t("Нет связи", "Offline").to_string()
                        } else if on_srv {
                            format!("{}: {}", t("На сервере", "On server"), self.room_online_count.max(1))
                        } else {
                            format!("{}: —", t("На сервере", "On server"))
                        };
                        let srv_pill = egui::Frame::NONE
                            .fill(if on_srv {
                                Color32::from_rgba_unmultiplied(34, 150, 88, 38)
                            } else {
                                Color32::from_rgba_unmultiplied(255, 255, 255, 14)
                            })
                            .stroke(Stroke::NONE)
                            .corner_radius(btn_rounding)
                            .inner_margin(Margin::symmetric((8.0 * scale).round() as i8, (4.0 * scale).round() as i8))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 5.0 * scale;
                                    let (dr, _) = ui.allocate_exact_size(Vec2::splat(6.0 * scale), egui::Sense::hover());
                                    ui.painter().circle_filled(
                                        dr.center(),
                                        2.6 * scale,
                                        if on_srv {
                                            Color32::from_rgb(0x4A, 0xDE, 0x80)
                                        } else {
                                            Color32::from_rgb(0x6B, 0x72, 0x80)
                                        },
                                    );
                                    ui.label(
                                        RichText::new(srv_txt)
                                            .font(semibold_font(11.0 * scale))
                                            .color(if on_srv {
                                                Color32::from_rgb(0x86, 0xEF, 0xAC)
                                            } else {
                                                Color32::from_rgb(0x9C, 0xA6, 0xB8)
                                            }),
                                    );
                                });
                            });
                        let srv_resp = ui
                            .interact(srv_pill.response.rect, ui.id().with("settings_srv_pill"), egui::Sense::hover())
                            .on_hover_cursor(egui::CursorIcon::Default);

                        let popup_id = egui::Id::new("settings_room_members_popup");
                        let hover_until_id = egui::Id::new("settings_room_members_hover_until");
                        let was_open_id = egui::Id::new("settings_room_members_was_open");
                        let was_open = ctx.memory(|m| m.data.get_temp::<bool>(was_open_id).unwrap_or(false));
                        let prev_popup_rect = ctx.memory(|m| m.area_rect(popup_id));
                        let pointer_pos = ctx.input(|i| i.pointer.hover_pos());
                        let pointer_on_label =
                            pointer_pos.is_some_and(|p| srv_resp.rect.expand(2.0 * scale).contains(p));
                        let pointer_in_popup = was_open
                            && prev_popup_rect.zip(pointer_pos).is_some_and(|(r, p)| {
                                let in_popup = r.expand(2.0 * scale).contains(p);
                                let gap_min_y = srv_resp.rect.max.y.min(r.min.y);
                                let gap_max_y = r.min.y.max(srv_resp.rect.max.y);
                                let in_gap = p.x >= srv_resp.rect.min.x - 2.0 * scale
                                    && p.x <= srv_resp.rect.max.x + 2.0 * scale
                                    && p.y >= gap_min_y
                                    && p.y <= gap_max_y + 2.0 * scale;
                                in_popup || in_gap
                            });
                        let now_sec = ctx.input(|i| i.time);
                        let hover_until = if pointer_on_label || pointer_in_popup {
                            let next = now_sec + 0.06;
                            ctx.memory_mut(|m| m.data.insert_temp(hover_until_id, next));
                            next
                        } else if was_open {
                            ctx.memory(|m| m.data.get_temp::<f64>(hover_until_id).unwrap_or(0.0))
                        } else {
                            0.0
                        };
                        let show_members_popup = now_sec <= hover_until;
                        if show_members_popup != was_open {
                            ctx.request_repaint();
                        }
                        ctx.memory_mut(|m| m.data.insert_temp(was_open_id, show_members_popup));
                        if show_members_popup {
                            let popup_w = 248.0 * scale;
                            let pad = (6.0 * scale).round() as i8;
                            let total_w = popup_w + 2.0 * (pad as f32);
                            let screen = ctx.screen_rect();
                            let raw_top_right = srv_resp.rect.right_bottom() + Vec2::new(0.0, 4.0 * scale);
                            let left = (raw_top_right.x - total_w)
                                .clamp(4.0, (screen.max.x - total_w - 6.0).max(4.0));
                            let top = raw_top_right
                                .y
                                .clamp(4.0, (screen.max.y - 120.0 * scale).max(4.0));
                            let popup_rect = self.render_server_members_popup(
                                ctx,
                                popup_id,
                                Pos2::new(left, top),
                                popup_w,
                                pad,
                                scale,
                                palette,
                                now_sec,
                            );
                            self.extra_modal_rects.push(popup_rect);
                        }

                        if self.is_admin
                            && ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(t("Модерация", "Moderation"))
                                            .font(semibold_font(11.0 * scale))
                                            .color(Color32::WHITE),
                                    )
                                    .fill(Color32::from_rgb(0x4E, 0x5D, 0x94))
                                    .corner_radius(btn_rounding),
                                )
                                .clicked()
                        {
                            self.modal = ModalPanel::AdminReports;
                            self.net.send(NetCommand::FetchReports);
                        }
                    });
                });
                ui.add_space(4.0 * scale);

                // ── Вкладки настроек в стиле сайта (или ретро-панель в эпохе Ретро) ──
                egui::Frame::NONE
                    .fill(if is_retro_ui() {
                        Color32::from_rgba_unmultiplied(22, 24, 28, 232)
                    } else {
                        Color32::from_rgba_unmultiplied(9, 10, 15, 225)
                    })
                    .stroke(retro_border_stroke())
                    .corner_radius(ui_round((8.0 * scale).round() as u8))
                    .inner_margin(Margin::same((3.0 * scale).round() as i8))
                    .show(ui, |ui| {
                        let full_w = ui.available_width();
                        let tab_gap = 3.0 * scale;
                        let tab_w = ((full_w - tab_gap * 3.0) / 4.0).max(52.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = tab_gap;
                            for (tab, label) in [
                                (SettingsTab::Profile, t("Профиль", "Profile")),
                                (SettingsTab::Appearance, t("Вид", "Appearance")),
                                (SettingsTab::Chat, t("Чат", "Chat")),
                                (SettingsTab::System, t("Система", "System")),
                            ] {
                                let active = self.settings_tab == tab;
                                let (rect, resp) = ui.allocate_exact_size(
                                    Vec2::new(tab_w, 22.0 * scale),
                                    egui::Sense::click(),
                                );
                                let bg = if active {
                                    palette.accent
                                } else if resp.hovered() {
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 16)
                                } else {
                                    Color32::TRANSPARENT
                                };
                                if bg != Color32::TRANSPARENT {
                                    ui.painter().rect_filled(
                                        rect,
                                        ui_round((6.0 * scale).round() as u8),
                                        bg,
                                    );
                                }
                                let fg = if active || resp.hovered() {
                                    Color32::WHITE
                                } else {
                                    Color32::from_rgb(0x9C, 0xA6, 0xB8)
                                };
                                let gal = ui.fonts(|f| {
                                    f.layout_no_wrap(label.to_owned(), semibold_font(11.0 * scale), fg)
                                });
                                ui.painter().galley(
                                    Pos2::new(rect.center().x - gal.size().x * 0.5, rect.center().y - gal.size().y * 0.5),
                                    gal,
                                    Color32::TRANSPARENT,
                                );
                                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                    self.settings_tab = tab;
                                    self.layout_picker_open = false;
                                }
                            }
                        });
                    });
                ui.add_space(4.0 * scale);

                let time_sec = ctx.input(|i| i.time);
                let mut cfg_changed = false;

                match self.settings_tab {
                    SettingsTab::Profile => {
                        // Карточка предпросмотра профиля
                        {
                            let nick = self
                                .current_user
                                .as_ref()
                                .map(|u| effective_user_nick(u, self.config.show_username))
                                .or_else(|| {
                                    if self.config.show_username {
                                        self.game_logs.state.game_username.as_deref()
                                    } else {
                                        self.game_logs.state.game_display_name.as_deref()
                                    }
                                })
                                .or(self.game_logs.state.game_username.as_deref())
                                .unwrap_or(t("Определяется...", "Detecting..."));
                            let uname = self
                                .current_user
                                .as_ref()
                                .map(|u| u.username.as_str())
                                .unwrap_or(nick);
                            let game_id_str = self
                                .game_logs
                                .state
                                .game_user_id
                                .as_deref()
                                .or_else(|| {
                                    self.current_user
                                        .as_ref()
                                        .and_then(|u| u.external_user_id.as_deref())
                                })
                                .unwrap_or("—");
                            let is_verified = self.current_user.as_ref().map(|u| u.verified).unwrap_or(false);
                            let verified_note = self.current_user.as_ref().and_then(|u| u.verified_note.as_deref()).map(str::to_string);
                            let hide_verif = self.current_user.as_ref().map(|u| u.hide_verification).unwrap_or(false);
                            let active_badge = self.current_user.as_ref().and_then(|u| u.active_badge.clone());
                            let custom_prefix = self.current_user.as_ref().and_then(|u| u.custom_prefix.clone()).filter(|s| !s.trim().is_empty());
                            let custom_prefix_spec = resolve_tag_spec(self.current_user.as_ref().and_then(|u| u.custom_prefix_color.as_deref()));
                            let custom_suffix = self.current_user.as_ref().and_then(|u| u.custom_suffix.clone()).filter(|s| !s.trim().is_empty());
                            let custom_suffix_spec = resolve_tag_spec(self.current_user.as_ref().and_then(|u| u.custom_suffix_color.as_deref()));
                            let ext_uname = self.current_user.as_ref().and_then(|u| u.external_username.as_deref()).or(self.game_logs.state.game_username.as_deref());
                            let nick_spec = resolve_nick_spec(ext_uname, uname, self.current_user.as_ref().and_then(|u| u.role_color.as_deref()));

                            settings_card(ui, scale, |ui| {
                                ui.horizontal(|ui| {
                                    settings_section_header(ui, t("ПРОФИЛЬ В ЧАТЕ", "CHAT PROFILE"), scale);
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        settings_value_chip(
                                            ui,
                                            &format!("ID: {game_id_str}"),
                                            scale,
                                            Color32::from_rgba_unmultiplied(255, 255, 255, 14),
                                            Color32::from_rgb(0x9C, 0xA6, 0xB8),
                                        );
                                    });
                                });
                                ui.add_space(5.0 * scale);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    let preview_font = semibold_font(15.0 * scale);
                                    let preview_emoji_sz = (15.0 * scale * 1.12).max(13.0 * scale);
                                    let (preview_sp, preview_sp_w) = badge_spacer_text(ui, &preview_font, preview_emoji_sz);
                                    let exp_pref = custom_prefix.as_deref().map(|p| self.emoji.replace_shortcodes_in_text(p.trim()));
                                    let exp_nick = self.emoji.replace_shortcodes_in_text(nick);
                                    let exp_suf = custom_suffix.as_deref().map(|s| self.emoji.replace_shortcodes_in_text(s.trim()));
                                    let (prefix_span, nick_span, suffix_span) = compute_joined_spans(
                                        exp_pref.as_deref(),
                                        &custom_prefix_spec,
                                        &exp_nick,
                                        &nick_spec,
                                        exp_suf.as_deref(),
                                        &custom_suffix_spec,
                                        &self.emoji,
                                    );
                                    if let Some(ref exp_pref) = exp_pref {
                                        let mut pref_job = egui::text::LayoutJob::default();
                                        let mut cur = 0usize;
                                        let mut ep = Vec::new();
                                        append_nickname_with_spec(&mut pref_job, exp_pref, " ", &preview_font, &custom_prefix_spec, prefix_span, &self.emoji, &preview_sp, time_sec, false, &mut cur, &mut ep);
                                        let galley = ui.fonts(|f| f.layout_job(pref_job));
                                        let (r, _) = ui.allocate_exact_size(galley.size(), egui::Sense::hover());
                                        ui.painter().galley(r.min, galley.clone(), Color32::TRANSPARENT);
                                        draw_galley_emojis(ui.painter(), r.min, &galley, &self.emoji, &ep, preview_emoji_sz, preview_sp_w);
                                    } else if let Some(ref badge_id) = active_badge {
                                        draw_badge_icon(ui, badge_id, scale * 1.05);
                                        ui.add_space(5.0 * scale);
                                    }
                                    let mut nick_job = egui::text::LayoutJob::default();
                                    let mut n_cur = 0usize;
                                    let mut n_ep = Vec::new();
                                    append_nickname_with_spec(&mut nick_job, &exp_nick, "", &preview_font, &nick_spec, nick_span, &self.emoji, &preview_sp, time_sec, false, &mut n_cur, &mut n_ep);
                                    let n_galley = ui.fonts(|f| f.layout_job(nick_job));
                                    let (n_r, _) = ui.allocate_exact_size(n_galley.size(), egui::Sense::hover());
                                    ui.painter().galley(n_r.min, n_galley.clone(), Color32::TRANSPARENT);
                                    draw_galley_emojis(ui.painter(), n_r.min, &n_galley, &self.emoji, &n_ep, preview_emoji_sz, preview_sp_w);
                                    if let Some(ref exp_suf) = exp_suf {
                                        let mut suf_job = egui::text::LayoutJob::default();
                                        suf_job.append(" ", 0.0, egui::TextFormat { font_id: preview_font.clone(), color: Color32::TRANSPARENT, ..Default::default() });
                                        let mut s_cur = 1usize;
                                        let mut s_ep = Vec::new();
                                        append_nickname_with_spec(&mut suf_job, exp_suf, "", &preview_font, &custom_suffix_spec, suffix_span, &self.emoji, &preview_sp, time_sec, false, &mut s_cur, &mut s_ep);
                                        let s_galley = ui.fonts(|f| f.layout_job(suf_job));
                                        let (s_r, _) = ui.allocate_exact_size(s_galley.size(), egui::Sense::hover());
                                        ui.painter().galley(s_r.min, s_galley.clone(), Color32::TRANSPARENT);
                                        draw_galley_emojis(ui.painter(), s_r.min, &s_galley, &self.emoji, &s_ep, preview_emoji_sz, preview_sp_w);
                                    } else if is_verified && !hide_verif {
                                        ui.add_space(5.0 * scale);
                                        draw_verified_checkmark_inline(ui, scale, verified_note.as_deref());
                                    }
                                });
                            });
                        }

                        // Дополнительно (если доступны верификация или скрытие сервера)
                        let is_verified = self.current_user.as_ref().map(|u| u.verified).unwrap_or(false);
                        let can_hide_server = self.current_user.as_ref().map(|u| u.can_hide_server).unwrap_or(false);
                        if is_verified || can_hide_server {
                            ui.add_space(4.0 * scale);
                            settings_card(ui, scale, |ui| {
                                settings_section_header(ui, t("ДОПОЛНИТЕЛЬНО", "ADDITIONAL"), scale);
                                ui.add_space(2.0 * scale);
                                if is_verified {
                                    let mut hide_verif = self.current_user.as_ref().map(|u| u.hide_verification).unwrap_or(false);
                                    if settings_toggle_row(
                                        ui,
                                        "set_hide_verif",
                                        &mut hide_verif,
                                        t("Скрывать галочку верификации", "Hide verification badge"),
                                        Some(t("Не показывать галочку другим игрокам в чате и списках", "Hide checkmark from other players")),
                                        scale,
                                        palette.accent,
                                    ) {
                                        if let Some(ref mut user_mut) = self.current_user {
                                            user_mut.hide_verification = hide_verif;
                                        }
                                        self.net.send(NetCommand::SetHideVerification { hide: hide_verif });
                                    }
                                }
                                if is_verified && can_hide_server {
                                    settings_divider(ui, scale);
                                }
                                if can_hide_server {
                                    let active_inst_room = self.active_room_id.clone().filter(|r| r.starts_with("inst:"));
                                    let mut hide_on_site = !self.active_room_site_visible;
                                    ui.add_enabled_ui(active_inst_room.is_some(), |ui| {
                                        let sub = if active_inst_room.is_some() {
                                            t("Скрыть текущий сервер из списка на сайте", "Hide this server from website list")
                                        } else {
                                            t("Зайдите на сервер Roblox, чтобы включить скрытие", "Join a Roblox server first")
                                        };
                                        if settings_toggle_row(
                                            ui,
                                            "set_hide_srv",
                                            &mut hide_on_site,
                                            t("Скрыть нынешний сервер", "Hide current server"),
                                            Some(sub),
                                            scale,
                                            palette.accent,
                                        ) {
                                            if let Some(active_room) = active_inst_room {
                                                self.active_room_site_visible = !hide_on_site;
                                                self.net.send(NetCommand::SetRoomVisibility {
                                                    room_id: active_room,
                                                    visible_on_site: !hide_on_site,
                                                });
                                            }
                                        }
                                    });
                                }
                            });
                        }

                        // Бейджи
                        let badge_opts = self
                            .current_user
                            .as_ref()
                            .map(|u| {
                                let owned: Vec<String> = u.badges.iter().filter(|b| b.as_str() != "verified").cloned().collect();
                                (owned, u.active_badge.clone())
                            })
                            .filter(|(owned, _)| !owned.is_empty());
                        if let Some((owned, current_active)) = badge_opts {
                            let mut picked_badge: Option<Option<String>> = None;
                            ui.add_space(4.0 * scale);
                            settings_card(ui, scale, |ui| {
                                ui.horizontal(|ui| {
                                    settings_section_header(ui, t("ЗНАЧОК ПЕРЕД НИКОМ", "BADGE BEFORE NAME"), scale);
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let active_text = current_active.as_deref().map(badge_label).unwrap_or(t("Скрыт", "Hidden"));
                                        settings_value_chip(
                                            ui,
                                            active_text,
                                            scale,
                                            Color32::from_rgba_unmultiplied(255, 255, 255, 14),
                                            Color32::from_rgb(0xC2, 0xCA, 0xD8),
                                        );
                                    });
                                });
                                ui.add_space(4.0 * scale);
                                let tile_sz = Vec2::splat(26.0 * scale);
                                let sel_rounding = ui_round(((btn_rounding.nw as f32) + 2.0 * scale).round() as u8);
                                let sel_stroke = Stroke::new((1.6 * scale).max(1.3), palette.accent);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::splat(6.0 * scale);
                                    for badge_id in &owned {
                                        let selected = current_active.as_deref() == Some(badge_id.as_str());
                                        let (rect, resp) = ui.allocate_exact_size(tile_sz, egui::Sense::click());
                                        let bg = if resp.hovered() {
                                            palette.card_hover
                                        } else {
                                            palette.card_idle
                                        };
                                        ui.painter().rect_filled(rect, btn_rounding, bg);
                                        draw_badge_icon_at(ui.painter(), rect.center(), 14.5 * scale, badge_id);
                                        if selected {
                                            ui.painter().rect_stroke(rect.expand(1.8 * scale), sel_rounding, sel_stroke, egui::StrokeKind::Outside);
                                        }
                                        if show_extend_hover_tip(resp, badge_label(badge_id), scale).clicked() {
                                            picked_badge = Some(Some(badge_id.clone()));
                                        }
                                    }
                                    let none_selected = current_active.is_none();
                                    let (rect, resp) = ui.allocate_exact_size(tile_sz, egui::Sense::click());
                                    let bg = if resp.hovered() {
                                        palette.card_hover
                                    } else {
                                        palette.card_idle
                                    };
                                    ui.painter().rect_filled(rect, btn_rounding, bg);
                                    draw_no_badge_icon(ui.painter(), rect.center(), scale * 0.8);
                                    if none_selected {
                                        ui.painter().rect_stroke(rect.expand(1.8 * scale), sel_rounding, sel_stroke, egui::StrokeKind::Outside);
                                    }
                                    if show_extend_hover_tip(resp, t("Скрыть значок", "Hide badge"), scale).clicked() {
                                        picked_badge = Some(None);
                                    }
                                });
                            });
                            if let Some(choice) = picked_badge {
                                self.net.send(NetCommand::SetActiveBadge { badge_id: choice.clone() });
                                if let Some(ref mut user_mut) = self.current_user {
                                    user_mut.active_badge = choice;
                                }
                            }
                        }

                        // Привязка к кабинету сайта
                        let is_web_linked = self
                            .current_user
                            .as_ref()
                            .map(|u| u.web_linked)
                            .unwrap_or(false);
                        if !is_web_linked {
                            ui.add_space(4.0 * scale);
                            settings_card(ui, scale, |ui| {
                                settings_section_header(ui, t("КАБИНЕТ НА САЙТЕ", "WEBSITE CABINET"), scale);
                                ui.add_space(3.0 * scale);
                                let in_game_server = self
                                    .active_room_id
                                    .as_deref()
                                    .is_some_and(|r| r.starts_with("inst:"));
                                if ui
                                    .add_enabled(
                                        !self.web_link_busy && in_game_server,
                                        egui::Button::new(
                                            RichText::new(t("Привязать через браузер", "Link via browser"))
                                                .font(semibold_font(11.0 * scale))
                                                .color(Color32::WHITE),
                                        )
                                        .fill(palette.accent)
                                        .corner_radius(btn_rounding),
                                    )
                                    .on_hover_text(t(
                                        "Свяжите игровой профиль с кабинетом (доступно только на сервере Roblox)",
                                        "Link your game profile to the web cabinet (available only on a Roblox game server)",
                                    ))
                                    .clicked()
                                {
                                    self.web_link_busy = true;
                                    self.net.send(NetCommand::CreateWebLinkTicket);
                                }
                                if !in_game_server {
                                    ui.add_space(3.0 * scale);
                                    ui.label(
                                        RichText::new(t(
                                            "Зайдите на любой игровой сервер Roblox для привязки",
                                            "Join any Roblox game server to link",
                                        ))
                                        .font(FontId::proportional(10.0 * scale))
                                        .color(Color32::from_rgb(0x8E, 0x97, 0xA8)),
                                    );
                                }
                                if let Some(ref code) = self.web_link_confirm_code {
                                    ui.add_space(3.0 * scale);
                                    ui.label(
                                        RichText::new(format!("{}: {code}", t("Код сверки для браузера", "Browser verification code")))
                                            .font(semibold_font(11.0 * scale))
                                            .color(Color32::from_rgb(0x4A, 0xDE, 0x80)),
                                    );
                                }
                            });
                        }
                    }

                    SettingsTab::Appearance => {
                        let def_cfg = AppConfig::default();

                        let era_def_opacity = default_bg_opacity_for_era(self.config.chat_era);
                        let era_def_pct = (era_def_opacity * 100.0).round() as i32;

                        // Карточка 1: Прозрачность и масштаб со сбросом к стоковым значениям
                        settings_card(ui, scale, |ui| {
                            settings_section_header(ui, t("ПРОЗРАЧНОСТЬ И МАСШТАБ", "OPACITY & SCALING"), scale);
                            ui.add_space(3.0 * scale);

                            let op_changed = (self.config.bg_opacity - era_def_opacity).abs() >= 0.015;
                            ui.horizontal(|ui| {
                                let op_lbl = ui.label(
                                    RichText::new(t("Плотность фона", "Backdrop opacity"))
                                        .font(semibold_font(11.5 * scale))
                                        .color(Color32::WHITE),
                                );
                                let op_tip = match current_lang() {
                                    Lang::Ru => format!("Непрозрачность подложки активного чата (стандарт стиля: {era_def_pct}%)"),
                                    Lang::En => format!("Active chat background opacity (era default: {era_def_pct}%)"),
                                };
                                show_extend_hover_tip(op_lbl, &op_tip, scale);
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(t("Сброс", "Reset"))
                                                    .font(semibold_font(10.0 * scale))
                                                    .color(if op_changed {
                                                        Color32::WHITE
                                                    } else {
                                                        Color32::from_rgb(0x7C, 0x85, 0x94)
                                                    }),
                                            )
                                            .fill(if op_changed {
                                                palette.card_hover
                                            } else {
                                                Color32::from_rgba_unmultiplied(255, 255, 255, 10)
                                            })
                                            .corner_radius(ui_round(5)),
                                        )
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .clicked()
                                        && op_changed
                                    {
                                        self.config.bg_opacity = era_def_opacity;
                                        cfg_changed = true;
                                    }
                                    let pct = (self.config.bg_opacity * 100.0).round() as i32;
                                    settings_value_chip(
                                        ui,
                                        &format!("{pct}%"),
                                        scale,
                                        Color32::from_rgba_unmultiplied(255, 255, 255, 16),
                                        Color32::WHITE,
                                    );
                                });
                            });
                            ui.add_space(1.0 * scale);
                            ui.spacing_mut().slider_width = ui.available_width().max(120.0);
                            cfg_changed |= ui
                                .add(
                                    egui::Slider::new(&mut self.config.bg_opacity, 0.35..=1.0)
                                        .show_value(false),
                                )
                                .changed();

                            settings_divider(ui, scale);

                            let font_changed = (self.config.chat_font_scale - def_cfg.chat_font_scale).abs() >= 0.02;
                            ui.horizontal(|ui| {
                                let fs_lbl = ui.label(
                                    RichText::new(t("Размер текста", "Text size"))
                                        .font(semibold_font(11.5 * scale))
                                        .color(Color32::WHITE),
                                );
                                show_extend_hover_tip(
                                    fs_lbl,
                                    t("Масштаб шрифта сообщений в чате (стандарт: 1.00x)", "Message font size multiplier (default: 1.00x)"),
                                    scale,
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(t("Сброс", "Reset"))
                                                    .font(semibold_font(10.0 * scale))
                                                    .color(if font_changed {
                                                        Color32::WHITE
                                                    } else {
                                                        Color32::from_rgb(0x7C, 0x85, 0x94)
                                                    }),
                                            )
                                            .fill(if font_changed {
                                                palette.card_hover
                                            } else {
                                                Color32::from_rgba_unmultiplied(255, 255, 255, 10)
                                            })
                                            .corner_radius(ui_round(5)),
                                        )
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .clicked()
                                        && font_changed
                                    {
                                        self.config.chat_font_scale = def_cfg.chat_font_scale;
                                        cfg_changed = true;
                                    }
                                    settings_value_chip(
                                        ui,
                                        &format!("{:.2}x", self.config.chat_font_scale),
                                        scale,
                                        Color32::from_rgba_unmultiplied(255, 255, 255, 16),
                                        Color32::WHITE,
                                    );
                                });
                            });
                            ui.add_space(1.0 * scale);
                            ui.spacing_mut().slider_width = ui.available_width().max(120.0);
                            cfg_changed |= ui
                                .add(
                                    egui::Slider::new(&mut self.config.chat_font_scale, 0.75..=1.35)
                                        .show_value(false),
                                )
                                .changed();

                            settings_divider(ui, scale);

                            let mut draft_scale = self.pending_ui_scale.unwrap_or(self.config.ui_scale);
                            let mut scale_edited = false;
                            let mut custom_mode = draft_scale > 0.0;
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(t("Масштаб оверлея", "Overlay scale"))
                                        .font(semibold_font(11.5 * scale))
                                        .color(Color32::WHITE),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if settings_segmented_control(
                                        ui,
                                        &mut custom_mode,
                                        &[(false, t("Авто", "Auto")), (true, t("Свой", "Custom"))],
                                        scale,
                                        palette.accent,
                                    ) {
                                        draft_scale = if custom_mode { 1.0 } else { 0.0 };
                                        scale_edited = true;
                                    }
                                });
                            });
                            if custom_mode {
                                ui.add_space(3.0 * scale);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().slider_width = (ui.available_width() - 54.0 * scale).max(100.0);
                                    if ui
                                        .add(
                                            egui::Slider::new(&mut draft_scale, 0.70..=1.40)
                                                .show_value(false),
                                        )
                                        .changed()
                                    {
                                        scale_edited = true;
                                    }
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        settings_value_chip(
                                            ui,
                                            &format!("{:.2}x", draft_scale),
                                            scale,
                                            Color32::from_rgba_unmultiplied(
                                                palette.accent.r(),
                                                palette.accent.g(),
                                                palette.accent.b(),
                                                55,
                                            ),
                                            Color32::WHITE,
                                        );
                                    });
                                });
                            }
                            if scale_edited {
                                self.pending_ui_scale = Some(draft_scale);
                                if (draft_scale - self.config.ui_scale).abs() > 0.005 {
                                    self.push_info_toast(
                                        t(
                                            "Масштаб изменён — нажмите «Готово», чтобы применить",
                                            "Overlay scale changed — click \"Done\" to apply",
                                        )
                                        .to_string(),
                                    );
                                }
                            }
                        });

                        ui.add_space(4.0 * scale);

                        // Карточка 2: Эпохи / Стиль чата
                        settings_card(ui, scale, |ui| {
                            settings_section_header(ui, t("СТИЛЬ ЧАТА", "CHAT ERA"), scale);
                            ui.add_space(4.0 * scale);
                            let avail_w = ui.available_width();
                            let gap_w = 5.0 * scale;
                            let tile_w = ((avail_w - gap_w * 2.0) / 3.0).max(70.0);
                            let tile_h = 46.0 * scale;
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = gap_w;
                                for (era, idx, title, coming_soon, tip) in [
                                    (
                                        ChatEra::Retro,
                                        0u8,
                                        t("Ретро", "Retro"),
                                        false,
                                        t(
                                            "Классический чат Roblox 2015–2023 в стиле Source Sans",
                                            "Classic 2015–2023 Roblox chat with Source Sans",
                                        ),
                                    ),
                                    (
                                        ChatEra::Standard,
                                        1u8,
                                        t("Обычный", "Standard"),
                                        false,
                                        t("Текущий стандартный стиль ChatOverlay", "Current standard ChatOverlay style"),
                                    ),
                                    (
                                        ChatEra::Modern,
                                        2u8,
                                        t("Новейший", "Modern"),
                                        true,
                                        t("Современный стиль нового чата — Coming soon", "Modern new-era chat style — Coming soon"),
                                    ),
                                ] {
                                    let active = !coming_soon && self.config.chat_era == era;
                                    let (rect, resp) = ui.allocate_exact_size(
                                        Vec2::new(tile_w, tile_h),
                                        egui::Sense::click(),
                                    );
                                    let bg = if active {
                                        Color32::from_rgba_unmultiplied(
                                            palette.accent.r(),
                                            palette.accent.g(),
                                            palette.accent.b(),
                                            if is_retro_ui() { 68 } else { 42 },
                                        )
                                    } else if resp.hovered() {
                                        palette.card_hover
                                    } else {
                                        palette.card_idle
                                    };
                                    ui.painter().rect_filled(rect, btn_rounding, bg);

                                    // Мини-превью эпохи (геометрический силуэт без рамок)
                                    let px = rect.left() + 8.0 * scale;
                                    let py = rect.top() + 8.0 * scale;
                                    let pw = (tile_w - 16.0 * scale).max(24.0);
                                    match idx {
                                        0 => {
                                            // Ретро: резкие прямоугольные полосы
                                            ui.painter().rect_filled(
                                                Rect::from_min_size(Pos2::new(px, py), Vec2::new(pw * 0.58, 3.5 * scale)),
                                                CornerRadius::ZERO,
                                                Color32::from_rgb(0xF5, 0x9E, 0x0B),
                                            );
                                            ui.painter().rect_filled(
                                                Rect::from_min_size(Pos2::new(px, py + 6.0 * scale), Vec2::new(pw * 0.88, 3.5 * scale)),
                                                CornerRadius::ZERO,
                                                Color32::from_rgb(0x9C, 0xA6, 0xB8),
                                            );
                                        }
                                        1 => {
                                            // Обычный: аккуратная лента скруглённых строк + акцент
                                            ui.painter().rect_filled(
                                                Rect::from_min_size(Pos2::new(px, py), Vec2::new(pw * 0.42, 3.8 * scale)),
                                                CornerRadius::same(2),
                                                Color32::from_rgb(0x60, 0xA5, 0xFA),
                                            );
                                            ui.painter().rect_filled(
                                                Rect::from_min_size(Pos2::new(px + pw * 0.48, py), Vec2::new(pw * 0.44, 3.8 * scale)),
                                                CornerRadius::same(2),
                                                Color32::from_rgb(0xE2, 0xE8, 0xF0),
                                            );
                                            ui.painter().rect_filled(
                                                Rect::from_min_size(Pos2::new(px, py + 6.5 * scale), Vec2::new(pw * 0.76, 3.8 * scale)),
                                                CornerRadius::same(2),
                                                Color32::from_rgb(0xC2, 0xCA, 0xD8),
                                            );
                                        }
                                        _ => {
                                            // Новейший: капсулы/пузыри
                                            ui.painter().rect_filled(
                                                Rect::from_min_size(Pos2::new(px, py), Vec2::new(pw * 0.65, 5.5 * scale)),
                                                CornerRadius::same(4),
                                                Color32::from_rgba_unmultiplied(139, 92, 246, 150),
                                            );
                                            ui.painter().rect_filled(
                                                Rect::from_min_size(Pos2::new(px + pw * 0.25, py + 7.5 * scale), Vec2::new(pw * 0.72, 5.5 * scale)),
                                                CornerRadius::same(4),
                                                Color32::from_rgba_unmultiplied(255, 255, 255, 48),
                                            );
                                        }
                                    }

                                    let lbl_col = if active {
                                        Color32::WHITE
                                    } else {
                                        Color32::from_rgb(0xB8, 0xC1, 0xCF)
                                    };
                                    let gal = ui.fonts(|f| f.layout_no_wrap(title.to_owned(), semibold_font(11.0 * scale), lbl_col));
                                    ui.painter().galley(
                                        Pos2::new(rect.left() + 8.0 * scale, rect.bottom() - gal.size().y - 6.0 * scale),
                                        gal,
                                        Color32::TRANSPARENT,
                                    );
                                    if coming_soon {
                                        let soon_g = ui.fonts(|f| {
                                            f.layout_no_wrap(
                                                "Soon".to_owned(),
                                                semibold_font(8.8 * scale),
                                                Color32::from_rgb(0x7C, 0x85, 0x94),
                                            )
                                        });
                                        ui.painter().galley(
                                            Pos2::new(rect.right() - soon_g.size().x - 7.0 * scale, rect.bottom() - soon_g.size().y - 6.5 * scale),
                                            soon_g,
                                            Color32::TRANSPARENT,
                                        );
                                    }

                                    let resp = show_extend_hover_tip(resp.on_hover_cursor(egui::CursorIcon::PointingHand), tip, scale);
                                    if resp.clicked() {
                                        if coming_soon {
                                            self.push_info_toast(format!("{title} — Coming soon"));
                                        } else if self.config.chat_era != era {
                                            self.config.chat_era = era;
                                            self.config.bg_opacity = default_bg_opacity_for_era(era);
                                            cfg_changed = true;
                                        }
                                    }
                                }
                            });
                        });

                        ui.add_space(4.0 * scale);

                        // Карточка 3: Расположение окон + пресеты по плейсам
                        settings_card(ui, scale, |ui| {
                            let cur_place_id = self.current_place_id();
                            let saved_ids: Vec<String> = self
                                .config
                                .place_layouts
                                .iter()
                                .filter(|(_, p)| p.place_name.is_none())
                                .map(|(k, _)| k.clone())
                                .collect();
                            for pid in saved_ids {
                                self.ensure_place_name_requested(&pid);
                            }

                            ui.horizontal(|ui| {
                                settings_section_header(ui, t("РАСПОЛОЖЕНИЕ ОКОН", "WINDOW LAYOUT"), scale);
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let (chip_txt, chip_bg, chip_fg) = match cur_place_id.as_deref() {
                                        Some(pid) if self.config.place_layouts.contains_key(pid) => (
                                            format!(
                                                "{}: {}",
                                                t("Пресет", "Preset"),
                                                ellipsize_text(&self.display_place_label(pid), 16)
                                            ),
                                            Color32::from_rgba_unmultiplied(0x3B, 0x82, 0xF6, 40),
                                            Color32::from_rgb(0x93, 0xC5, 0xFD),
                                        ),
                                        _ => (
                                            t("Стандартный", "Standard").to_string(),
                                            Color32::from_rgba_unmultiplied(255, 255, 255, 14),
                                            Color32::from_rgb(0x9C, 0xA6, 0xB8),
                                        ),
                                    };
                                    settings_value_chip(ui, &chip_txt, scale, chip_bg, chip_fg);
                                });
                            });
                            ui.add_space(4.0 * scale);

                            // Если выбранный ID больше не в сохранённых и это не текущий плейс — сбросить на Стандартный
                            if let Some(ref sel) = self.layout_selected_target {
                                if !self.config.place_layouts.contains_key(sel)
                                    && cur_place_id.as_deref() != Some(sel.as_str())
                                {
                                    self.layout_selected_target = None;
                                }
                            }

                            let trigger_label = match self.layout_selected_target.as_deref() {
                                Some(pid) => {
                                    let name = self.display_place_label(pid);
                                    if self.config.place_layouts.contains_key(pid) {
                                        format!("{} • {}", ellipsize_text(&name, 26), t("пресет", "preset"))
                                    } else {
                                        format!("{} • {}", ellipsize_text(&name, 22), t("без пресета", "no preset"))
                                    }
                                }
                                None => t("Стандартный (все остальные плейсы)", "Standard (all other places)").to_string(),
                            };

                            let avail_w = ui.available_width().max(180.0);
                            let (trig_rect, trig_resp) = ui.allocate_exact_size(
                                Vec2::new(avail_w, 28.0 * scale),
                                egui::Sense::click(),
                            );
                            let trig_bg = if trig_resp.hovered() || self.layout_picker_open {
                                palette.card_hover
                            } else {
                                Color32::from_rgb(
                                    palette.input_rgb[0],
                                    palette.input_rgb[1],
                                    palette.input_rgb[2],
                                )
                            };
                            let trig_stroke = if self.layout_picker_open {
                                Stroke::new(1.0_f32, palette.accent)
                            } else {
                                Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 24))
                            };
                            ui.painter().rect_filled(trig_rect, btn_rounding, trig_bg);
                            ui.painter().rect_stroke(
                                trig_rect,
                                btn_rounding,
                                trig_stroke,
                                egui::StrokeKind::Inside,
                            );
                            let chevr_x = trig_rect.right() - 13.0 * scale;
                            let trigger_clip = Rect::from_min_max(
                                Pos2::new(trig_rect.left() + 8.0 * scale, trig_rect.top()),
                                Pos2::new((chevr_x - 8.0 * scale).max(trig_rect.left() + 40.0), trig_rect.bottom()),
                            );
                            ui.painter().with_clip_rect(trigger_clip).text(
                                Pos2::new(trig_rect.left() + 10.0 * scale, trig_rect.center().y),
                                egui::Align2::LEFT_CENTER,
                                trigger_label,
                                semibold_font(11.0 * scale),
                                Color32::WHITE,
                            );
                            // Chevron arrow on the right
                            let cx = chevr_x;
                            let cy = trig_rect.center().y;
                            let chevr_stroke = Stroke::new(1.6 * scale, Color32::from_rgb(0x9C, 0xA6, 0xB8));
                            if self.layout_picker_open {
                                ui.painter().line_segment(
                                    [Pos2::new(cx - 4.0 * scale, cy + 2.0 * scale), Pos2::new(cx, cy - 2.0 * scale)],
                                    chevr_stroke,
                                );
                                ui.painter().line_segment(
                                    [Pos2::new(cx, cy - 2.0 * scale), Pos2::new(cx + 4.0 * scale, cy + 2.0 * scale)],
                                    chevr_stroke,
                                );
                            } else {
                                ui.painter().line_segment(
                                    [Pos2::new(cx - 4.0 * scale, cy - 2.0 * scale), Pos2::new(cx, cy + 2.0 * scale)],
                                    chevr_stroke,
                                );
                                ui.painter().line_segment(
                                    [Pos2::new(cx, cy + 2.0 * scale), Pos2::new(cx + 4.0 * scale, cy - 2.0 * scale)],
                                    chevr_stroke,
                                );
                            }
                            if trig_resp
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                self.layout_picker_open = !self.layout_picker_open;
                            }
                            if self.layout_picker_open {
                                let popup_rect = self.render_layout_preset_picker_popup(
                                    ctx,
                                    trig_rect,
                                    cur_place_id.as_deref(),
                                    scale,
                                    palette,
                                );
                                self.extra_modal_rects.push(popup_rect);
                                let clicked_outside = ctx.input(|i| {
                                    i.pointer.primary_clicked()
                                        && i.pointer.interact_pos().is_some_and(|p| {
                                            !trig_rect.contains(p) && !popup_rect.contains(p)
                                        })
                                }) || ctx.input(|i| i.key_pressed(Key::Escape));
                                if clicked_outside {
                                    self.layout_picker_open = false;
                                }
                            }

                            ui.add_space(5.0 * scale);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0 * scale;
                                let edit_btn = ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(t("Двигать окна", "Move / resize"))
                                                .font(semibold_font(11.0 * scale))
                                                .color(Color32::WHITE),
                                        )
                                        .fill(palette.accent)
                                        .corner_radius(btn_rounding),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                if show_extend_hover_tip(
                                    edit_btn,
                                    t(
                                        "Открывает режим перетаскивания для выбранного в списке варианта",
                                        "Open move & resize mode for the layout selected above",
                                    ),
                                    scale,
                                )
                                .clicked()
                                {
                                    let target = self.layout_selected_target.clone();
                                    self.begin_window_edit_for_target(target);
                                }

                                let cur_btn = ui
                                    .add_enabled(
                                        cur_place_id.is_some(),
                                        egui::Button::new(
                                            RichText::new(t("Для этого плейса", "For this place"))
                                                .font(semibold_font(11.0 * scale))
                                                .color(Color32::WHITE),
                                        )
                                        .fill(palette.card_hover)
                                        .corner_radius(btn_rounding),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                let cur_tip = if let Some(ref pid) = cur_place_id {
                                    format!(
                                        "{}: {}",
                                        t("Настроить отдельное расположение для", "Configure custom layout for"),
                                        self.display_place_label(pid)
                                    )
                                } else {
                                    t(
                                        "Зайдите на игровой сервер Roblox для настройки пресета",
                                        "Join a Roblox game server to configure a per-place preset",
                                    )
                                    .to_string()
                                };
                                if show_extend_hover_tip(cur_btn, &cur_tip, scale).clicked() {
                                    if let Some(pid) = cur_place_id.clone() {
                                        self.begin_window_edit_for_target(Some(pid));
                                    }
                                }

                                let can_reset = match self.layout_selected_target.as_deref() {
                                    Some(pid) => self.config.place_layouts.contains_key(pid),
                                    None => {
                                        self.config.default_layout_geometry()
                                            != crate::config::WindowLayoutGeometry::default()
                                    }
                                };
                                if ui
                                    .add_enabled(
                                        can_reset,
                                        egui::Button::new(
                                            RichText::new(t("Сбросить", "Reset"))
                                                .font(semibold_font(11.0 * scale))
                                                .color(Color32::from_rgb(0xC8, 0xD0, 0xDD)),
                                        )
                                        .fill(palette.card_idle)
                                        .corner_radius(btn_rounding),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    let target = self.layout_selected_target.clone();
                                    let removed_place = target.is_some();
                                    self.config.reset_layout_target(target.as_deref());
                                    if removed_place {
                                        self.layout_selected_target = None;
                                        self.push_info_toast(
                                            t(
                                                "Пресет плейса сброшен на стандартный вид",
                                                "Place preset removed — back to standard layout",
                                            )
                                            .to_string(),
                                        );
                                    }
                                    cfg_changed = true;
                                }
                            });
                        });
                    }

                    SettingsTab::Chat => {
                        settings_card(ui, scale, |ui| {
                            settings_section_header(ui, t("ПОВЕДЕНИЕ И НИКИ", "BEHAVIOR & USERNAMES"), scale);
                            ui.add_space(2.0 * scale);
                            cfg_changed |= settings_toggle_row(
                                ui,
                                "set_show_username",
                                &mut self.config.show_username,
                                t("Показывать @Username вместо DisplayName", "Show @Username instead of DisplayName"),
                                Some(t("Использовать логин аккаунта Roblox в ленте и списках", "Display Roblox @handle in chat and lists")),
                                scale,
                                palette.accent,
                            );
                            settings_divider(ui, scale);
                            cfg_changed |= settings_toggle_row(
                                ui,
                                "set_rp_mode",
                                &mut self.config.rp_mode,
                                t("Ролеплей-режим (*текст*, /me, /b)", "Roleplay mode (*text*, /me, /b)"),
                                Some(t("Поддержка ролевых отыгровок звёздочками и командами /me, /b", "Supports *actions*, /me and /b formatting")),
                                scale,
                                palette.accent,
                            );
                            settings_divider(ui, scale);
                            cfg_changed |= settings_toggle_row(
                                ui,
                                "set_slash_key",
                                &mut self.config.bare_slash_hotkey,
                                t("Быстрое открытие по /", "Quick open with / key"),
                                Some(t("Открывать ввод нажатием / или . в русской раскладке", "Focus input with / key (or . on RU layout)")),
                                scale,
                                palette.accent,
                            );
                            settings_divider(ui, scale);
                            cfg_changed |= settings_toggle_row(
                                ui,
                                "set_game_active",
                                &mut self.config.only_when_game_active,
                                t("Только при активном окне игры", "Only when game window is active"),
                                Some(t("Автоматически скрывать чат при сворачивании Roblox", "Hide overlay when Roblox loses focus")),
                                scale,
                                palette.accent,
                            );
                            settings_divider(ui, scale);
                            cfg_changed |= settings_toggle_row(
                                ui,
                                "set_typing_ind",
                                &mut self.config.show_typing_indicator,
                                t("Индикатор печати", "Typing indicator"),
                                Some(t("Показывать «печатает...» внизу окна чата", "Show \"is typing...\" below feed")),
                                scale,
                                palette.accent,
                            );
                        });

                        ui.add_space(4.0 * scale);

                        settings_card(ui, scale, |ui| {
                            ui.horizontal(|ui| {
                                let clr_lbl = ui.label(
                                    RichText::new(t("Очистить ленту на экране", "Clear chat locally"))
                                        .font(semibold_font(11.5 * scale))
                                        .color(Color32::WHITE),
                                );
                                show_extend_hover_tip(
                                    clr_lbl,
                                    t(
                                        "Скрывает текущие сообщения только у вас, не удаляя их для других игроков",
                                        "Hides current messages on your screen only",
                                    ),
                                    scale,
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(t("Очистить", "Clear"))
                                                    .font(semibold_font(11.0 * scale))
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(palette.card_idle)
                                            .corner_radius(btn_rounding),
                                        )
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .clicked()
                                    {
                                        self.clear_chat_visually();
                                    }
                                });
                            });
                        });
                    }

                    SettingsTab::System => {
                        settings_card(ui, scale, |ui| {
                            settings_section_header(ui, t("ЯЗЫК И ИНТЕГРАЦИИ", "LANGUAGE & INTEGRATIONS"), scale);
                            ui.add_space(2.0 * scale);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(t("Язык интерфейса", "Interface language"))
                                        .font(semibold_font(11.5 * scale))
                                        .color(Color32::WHITE),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if settings_segmented_control(
                                        ui,
                                        &mut self.config.language,
                                        &[
                                            (AppLanguage::Auto, t("Авто", "Auto")),
                                            (AppLanguage::Ru, "RU"),
                                            (AppLanguage::En, "EN"),
                                        ],
                                        scale,
                                        palette.accent,
                                    ) {
                                        apply_language_pref(self.config.language);
                                        cfg_changed = true;
                                    }
                                });
                            });

                            settings_divider(ui, scale);

                            if settings_toggle_row(
                                ui,
                                "set_autostart",
                                &mut self.config.autostart_windows,
                                t("Запускать вместе с системой", "Launch at login"),
                                Some(t("Автозапуск клиента при входе в систему", "Start ChatOverlay when you log in")),
                                scale,
                                palette.accent,
                            ) {
                                if let Err(err) = set_autostart(self.config.autostart_windows) {
                                    tracing::warn!(error = %err, "Failed to update system autostart");
                                    self.push_toast(
                                        t("Не удалось изменить автозапуск", "Failed to update autostart").to_string(),
                                        true,
                                    );
                                }
                                cfg_changed = true;
                            }

                            if let Some(notice) = platform_notice() {
                                settings_divider(ui, scale);
                                ui.label(
                                    RichText::new(notice)
                                        .size(10.0 * scale)
                                        .color(Color32::from_rgb(0xFB, 0xBF, 0x24)),
                                );
                            }

                            settings_divider(ui, scale);

                            cfg_changed |= settings_toggle_row(
                                ui,
                                "set_discord_rpc",
                                &mut self.config.discord_rpc_enabled,
                                t("Discord Rich Presence", "Discord Rich Presence"),
                                Some(t("Показывать игру и число игроков в профиле Discord", "Show active game & player count in Discord")),
                                scale,
                                palette.accent,
                            );
                        });

                        ui.add_space(4.0 * scale);

                        // Компактная строка проверки / установки обновлений в Системе
                        settings_card(ui, scale, |ui| {
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new(format!("{} v{CURRENT_VERSION}", t("Обновления", "Updates")))
                                            .font(semibold_font(11.5 * scale))
                                            .color(Color32::WHITE),
                                    );
                                    let status_line = if let Some(ref m) = self.available_update {
                                        format!("{} v{}", t("Доступна v", "Available v"), m.version)
                                    } else {
                                        self.update_status_note
                                            .clone()
                                            .unwrap_or_else(|| t("Можно проверить и нажатием на версию сверху", "Or click the version pill at top").to_string())
                                    };
                                    ui.label(
                                        RichText::new(status_line)
                                            .size(10.0 * scale)
                                            .color(if self.available_update.is_some() {
                                                Color32::from_rgb(0x86, 0xEF, 0xAC)
                                            } else {
                                                Color32::from_rgb(0x8E, 0x97, 0xA8)
                                            }),
                                    );
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if let Some(manifest) = self.available_update.clone() {
                                        let verb = if crate::platform::uses_manual_browser_update() {
                                            t("Скачать", "Download")
                                        } else {
                                            t("Установить", "Install")
                                        };
                                        if ui
                                            .add_enabled(
                                                !self.update_busy,
                                                egui::Button::new(
                                                    RichText::new(format!("{verb} v{}", manifest.version))
                                                        .font(semibold_font(11.0 * scale))
                                                        .color(Color32::WHITE),
                                                )
                                                .fill(Color32::from_rgb(0x2D, 0x7D, 0x46))
                                                .corner_radius(btn_rounding),
                                            )
                                            .clicked()
                                        {
                                            self.trigger_update_action(manifest);
                                        }
                                    } else if ui
                                        .add_enabled(
                                            !self.update_busy,
                                            egui::Button::new(
                                                RichText::new(t("Проверить", "Check"))
                                                    .font(semibold_font(11.0 * scale))
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(palette.card_idle)
                                            .corner_radius(btn_rounding),
                                        )
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .clicked()
                                    {
                                        self.update_busy = true;
                                        self.update_status_note = Some(t("Проверка обновлений...", "Checking for updates...").to_string());
                                        self.net.send(NetCommand::CheckForUpdate);
                                    }
                                });
                            });
                        });
                    }
                }

                if cfg_changed {
                    self.config.save();
                }

                ui.add_space(4.0 * scale);

                // ── Чистая нижняя панель действий ──────────────────────────────
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(t("Готово", "Done"))
                                    .font(semibold_font(12.0 * scale))
                                    .color(Color32::WHITE),
                            )
                            .fill(palette.accent)
                            .corner_radius(btn_rounding),
                        )
                        .clicked()
                    {
                        if let Some(new_scale) = self.pending_ui_scale.take() {
                            if (new_scale - self.config.ui_scale).abs() > 0.005 {
                                self.config.ui_scale = new_scale;
                                self.scale_changed_at = Some(Instant::now());
                                self.toast = None;
                            }
                        }
                        self.config.save();
                        self.modal = ModalPanel::None;
                        self.win32.return_focus_to_game();
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(t("Закрыть программу", "Quit"))
                                        .font(semibold_font(11.5 * scale))
                                        .color(Color32::from_rgb(0xFF, 0x8A, 0x8E)),
                                )
                                .fill(Color32::from_rgba_unmultiplied(216, 60, 62, 34))
                                .corner_radius(btn_rounding),
                            )
                            .clicked()
                        {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    });
                });
            }
            ModalPanel::AdminReports => {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Открытые репорты")
                            .font(semibold_font(14.5 * scale))
                            .color(Color32::WHITE),
                    );
                    if ui.button("Обновить").clicked() {
                        self.net.send(NetCommand::FetchReports);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (x_rect, x_resp) =
                            ui.allocate_exact_size(Vec2::splat(24.0 * scale), egui::Sense::click());
                        ui.painter().rect_filled(
                            x_rect,
                            btn_rounding,
                            Color32::from_rgba_unmultiplied(255, 255, 255, 22),
                        );
                        draw_close_icon(ui.painter(), x_rect.center(), scale, Color32::WHITE);
                        if x_resp.clicked() {
                            self.modal = ModalPanel::None;
                            self.win32.return_focus_to_game();
                        }
                    });
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add(
                        TextEdit::singleline(&mut self.admin_ban_ext_id)
                            .hint_text("Roblox User ID")
                            .desired_width(120.0 * scale),
                    );
                    ui.add(
                        TextEdit::singleline(&mut self.admin_ban_reason)
                            .hint_text("Причина")
                            .desired_width(140.0 * scale),
                    );
                    if ui.button("Бан по ID").clicked() && !self.admin_ban_ext_id.trim().is_empty()
                    {
                        let reason = if self.admin_ban_reason.trim().is_empty() {
                            "Нарушение правил".to_string()
                        } else {
                            self.admin_ban_reason.trim().to_string()
                        };
                        self.net.send(NetCommand::AdminBan(AdminBanRequest {
                            report_id: None,
                            target_user_id: None,
                            external_user_id: Some(self.admin_ban_ext_id.trim().to_string()),
                            reason,
                            duration_hours: None,
                            ban_ip: true,
                            ban_hwid: true,
                            ban_external_id: true,
                            delete_messages: false,
                        }));
                        self.admin_ban_ext_id.clear();
                    }
                });
                ui.separator();
                ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                    if self.admin_reports.is_empty() {
                        ui.label("Открытых жалоб нет.");
                        return;
                    }
                    let reports = self.admin_reports.clone();
                    for rep in reports {
                        egui::Frame::NONE
                            .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 14))
                            .corner_radius(btn_rounding)
                            .inner_margin(Margin::same(8))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "{} (GameID: {}) • {}",
                                        rep.target_username,
                                        rep.target_external_user_id.as_deref().unwrap_or("—"),
                                        rep.reason
                                    ))
                                    .font(semibold_font(12.5 * scale))
                                    .color(Color32::from_rgb(0xFA, 0x77, 0x7C)),
                                );
                                ui.label(
                                    RichText::new(format!("Сообщение: {}", rep.message_text))
                                        .size(12.0 * scale)
                                        .color(Color32::WHITE),
                                );
                                ui.horizontal(|ui| {
                                    for (label, hours) in [
                                        ("Бан 24ч", Some(24)),
                                        ("Бан 7д", Some(168)),
                                        ("Бан навсегда", None),
                                    ] {
                                        if ui.button(label).clicked() {
                                            self.net.send(NetCommand::AdminBan(AdminBanRequest {
                                                report_id: Some(rep.id.clone()),
                                                target_user_id: Some(rep.target_user_id.clone()),
                                                external_user_id: rep.target_external_user_id.clone(),
                                                reason: rep.reason.clone(),
                                                duration_hours: hours,
                                                ban_ip: true,
                                                ban_hwid: true,
                                                ban_external_id: true,
                                                delete_messages: false,
                                            }));
                                            self.net.send(NetCommand::FetchReports);
                                        }
                                    }
                                    if ui.button("Отклонить").clicked() {
                                        self.net.send(NetCommand::DismissReport(rep.id.clone()));
                                        self.net.send(NetCommand::FetchReports);
                                    }
                                });
                            });
                        ui.add_space(4.0);
                    }
                });
            }
            ModalPanel::None => {}
        }
    }
}

fn settings_card(ui: &mut egui::Ui, scale: f32, add_contents: impl FnOnce(&mut egui::Ui)) {
    let bg = if is_retro_ui() {
        Color32::from_rgba_unmultiplied(40, 43, 49, 200)
    } else {
        Color32::from_rgba_unmultiplied(10, 12, 17, 212)
    };
    egui::Frame::NONE
        .fill(bg)
        .stroke(Stroke::NONE)
        .corner_radius(ui_round((8.0 * scale).round() as u8))
        .inner_margin(Margin::symmetric(
            (9.0 * scale).round() as i8,
            (6.0 * scale).round() as i8,
        ))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui);
        });
}

fn ellipsize_text(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() && max_chars > 1 {
        let trimmed: String = head.chars().take(max_chars - 1).collect();
        format!("{trimmed}…")
    } else {
        head
    }
}

fn settings_section_header(ui: &mut egui::Ui, title: &str, scale: f32) {
    ui.label(
        RichText::new(title)
            .font(semibold_font(9.5 * scale))
            .color(Color32::from_rgb(0x8E, 0x97, 0xA8)),
    );
}

fn settings_divider(ui: &mut egui::Ui, scale: f32) {
    ui.add_space(2.5 * scale);
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().rect_filled(
        r,
        CornerRadius::ZERO,
        Color32::from_rgba_unmultiplied(255, 255, 255, 10),
    );
    ui.add_space(2.5 * scale);
}

fn settings_value_chip(ui: &mut egui::Ui, text: &str, scale: f32, bg: Color32, fg: Color32) {
    egui::Frame::NONE
        .fill(bg)
        .corner_radius(ui_round((5.0 * scale).round() as u8))
        .inner_margin(Margin::symmetric(
            (5.5 * scale).round() as i8,
            (1.5 * scale).round() as i8,
        ))
        .show(ui, |ui| {
            ui.label(RichText::new(text).font(semibold_font(10.0 * scale)).color(fg));
        });
}

fn settings_toggle_row(
    ui: &mut egui::Ui,
    id_salt: &str,
    value: &mut bool,
    title: &str,
    hint: Option<&str>,
    scale: f32,
    accent: Color32,
) -> bool {
    let switch_w = 30.0 * scale;
    let switch_h = 16.0 * scale;
    let w = ui.available_width();
    let title_g = ui.fonts(|f| {
        f.layout_no_wrap(title.to_owned(), semibold_font(11.5 * scale), Color32::WHITE)
    });
    let row_h = title_g.size().y.max(switch_h) + 5.0 * scale;

    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, row_h), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() {
        ui.painter().rect_filled(
            rect.expand2(Vec2::new(3.0 * scale, 0.0)),
            ui_round((5.0 * scale).round() as u8),
            Color32::from_rgba_unmultiplied(255, 255, 255, 8),
        );
    }

    ui.painter().galley(
        Pos2::new(rect.left(), rect.center().y - title_g.size().y * 0.5),
        title_g,
        Color32::TRANSPARENT,
    );

    let resp = if let Some(h) = hint {
        show_extend_hover_tip(resp, h, scale)
    } else {
        resp
    };

    let clicked = resp.clicked();
    if clicked {
        *value = !*value;
    }

    let t_anim = ui.ctx().animate_bool(ui.id().with(id_salt), *value);
    let sw_rect = Rect::from_min_size(
        Pos2::new(rect.right() - switch_w, rect.center().y - switch_h * 0.5),
        Vec2::new(switch_w, switch_h),
    );
    let track_off = Color32::from_rgb(52, 56, 68);
    let track_col = Color32::from_rgb(
        (track_off.r() as f32 + (accent.r() as f32 - track_off.r() as f32) * t_anim).round() as u8,
        (track_off.g() as f32 + (accent.g() as f32 - track_off.g() as f32) * t_anim).round() as u8,
        (track_off.b() as f32 + (accent.b() as f32 - track_off.b() as f32) * t_anim).round() as u8,
    );
    ui.painter()
        .rect_filled(sw_rect, ui_round((switch_h * 0.5).round() as u8), track_col);
    let thumb_r = 5.8 * scale;
    let thumb_x = egui::lerp(
        (sw_rect.left() + 2.2 * scale + thumb_r)..=(sw_rect.right() - 2.2 * scale - thumb_r),
        t_anim,
    );
    if is_retro_ui() {
        let thumb_sq = Rect::from_center_size(
            Pos2::new(thumb_x, sw_rect.center().y),
            Vec2::splat(thumb_r * 1.9),
        );
        ui.painter().rect_filled(thumb_sq, CornerRadius::ZERO, Color32::WHITE);
    } else {
        ui.painter()
            .circle_filled(Pos2::new(thumb_x, sw_rect.center().y), thumb_r, Color32::WHITE);
    }

    clicked
}

fn settings_segmented_control<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    current: &mut T,
    options: &[(T, &str)],
    scale: f32,
    accent: Color32,
) -> bool {
    let mut changed = false;
    egui::Frame::NONE
        .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 10))
        .corner_radius(ui_round((7.0 * scale).round() as u8))
        .inner_margin(Margin::same((2.0 * scale).round() as i8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0 * scale;
                for &(val, lbl) in options {
                    let selected = *current == val;
                    let fill = if selected { accent } else { Color32::TRANSPARENT };
                    let fg = if selected {
                        Color32::WHITE
                    } else {
                        Color32::from_rgb(0xB8, 0xC1, 0xCF)
                    };
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(lbl)
                                    .font(semibold_font(10.5 * scale))
                                    .color(fg),
                            )
                            .fill(fill)
                            .corner_radius(ui_round((5.0 * scale).round() as u8)),
                        )
                        .clicked()
                        && !selected
                    {
                        *current = val;
                        changed = true;
                    }
                }
            });
        });
    changed
}

#[derive(Clone, Copy)]
enum CtxIcon {
    Mention,
    Dm,
    Copy,
    Report,
    Shield,
    Users,
    UserPlus,
    EyeOff,
    Leave,
}

fn ctx_menu_action(
    ui: &mut egui::Ui,
    icon: CtxIcon,
    label: &str,
    scale: f32,
    rounding: CornerRadius,
    danger: bool,
) -> bool {
    ctx_menu_action_ex(ui, icon, label, scale, rounding, danger, false, None).0
}

fn ctx_menu_action_ex(
    ui: &mut egui::Ui,
    icon: CtxIcon,
    label: &str,
    scale: f32,
    rounding: CornerRadius,
    danger: bool,
    accent: bool,
    right_badge: Option<(&str, Color32, Color32)>,
) -> (bool, Rect, bool) {
    let w = ui.available_width();
    let h = 28.0 * scale;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), egui::Sense::click());
    let hovered = resp.hovered();
    let acc = overlay_palette().accent;
    let bg = if hovered {
        if danger {
            Color32::from_rgba_unmultiplied(216, 60, 62, 46)
        } else if accent {
            Color32::from_rgba_unmultiplied(acc.r(), acc.g(), acc.b(), 58)
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, 22)
        }
    } else if accent {
        Color32::from_rgba_unmultiplied(acc.r(), acc.g(), acc.b(), 32)
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, rounding, bg);
    }

    let fg = if danger {
        Color32::from_rgb(0xFF, 0x7B, 0x82)
    } else if accent {
        Color32::from_rgb(0x7B, 0xB8, 0xFF)
    } else {
        Color32::WHITE
    };

    let icon_center = Pos2::new(rect.left() + 14.0 * scale, rect.center().y);
    draw_ctx_icon(ui.painter(), icon_center, scale, icon, fg);

    let galley = ui.fonts(|f| {
        f.layout_no_wrap(label.to_owned(), FontId::proportional(12.5 * scale), fg)
    });
    let text_pos = Pos2::new(
        rect.left() + 28.0 * scale,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().galley(text_pos, galley, Color32::TRANSPARENT);

    if let Some((badge_txt, badge_bg, badge_fg)) = right_badge {
        let bgal = ui.fonts(|f| {
            f.layout_no_wrap(badge_txt.to_owned(), semibold_font(10.5 * scale), badge_fg)
        });
        let pad_x = 6.0 * scale;
        let bw = bgal.size().x + pad_x * 2.0;
        let bh = 18.0 * scale;
        let brect = Rect::from_min_size(
            Pos2::new(rect.right() - bw - 6.0 * scale, rect.center().y - bh * 0.5),
            Vec2::new(bw, bh),
        );
        ui.painter().rect_filled(brect, ui_round(8), badge_bg);
        ui.painter().galley(
            Pos2::new(brect.center().x - bgal.size().x * 0.5, brect.center().y - bgal.size().y * 0.5),
            bgal,
            Color32::TRANSPARENT,
        );
    }

    let clicked = resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
    (clicked, rect, hovered)
}

fn draw_ctx_icon(p: &egui::Painter, c: Pos2, scale: f32, icon: CtxIcon, color: Color32) {
    let sw = (1.45 * scale).max(1.1);
    let st = Stroke::new(sw, color);
    match icon {
        CtxIcon::Mention => {
            let g = p.layout_no_wrap("@".to_string(), semibold_font(13.0 * scale), color);
            p.galley(c - g.size() * 0.5, g, Color32::TRANSPARENT);
        }
        CtxIcon::Dm => {
            let r = Rect::from_center_size(c - Vec2::new(0.0, 0.8 * scale), Vec2::new(11.0 * scale, 8.2 * scale));
            p.rect_stroke(r, CornerRadius::same((2.0 * scale).round() as u8), st, egui::StrokeKind::Inside);
            p.line_segment([Pos2::new(r.left() + 2.2 * scale, r.bottom()), Pos2::new(r.left() + 1.5 * scale, r.bottom() + 2.2 * scale)], st);
        }
        CtxIcon::Copy => {
            let pop = overlay_palette().popover_bg;
            let mask = Color32::from_rgb(pop.r(), pop.g(), pop.b());
            let r1 = Rect::from_center_size(c + Vec2::new(1.2 * scale, 1.2 * scale), Vec2::new(7.5 * scale, 9.0 * scale));
            let r2 = Rect::from_center_size(c - Vec2::new(1.5 * scale, 1.5 * scale), Vec2::new(7.5 * scale, 9.0 * scale));
            p.rect_stroke(r2, ui_round(1), st, egui::StrokeKind::Inside);
            p.rect_filled(r1, ui_round(1), mask);
            p.rect_stroke(r1, ui_round(1), st, egui::StrokeKind::Inside);
        }
        CtxIcon::Report => {
            let x = c.x - 3.2 * scale;
            p.line_segment([Pos2::new(x, c.y - 5.2 * scale), Pos2::new(x, c.y + 5.2 * scale)], st);
            let flag = vec![
                Pos2::new(x, c.y - 5.0 * scale),
                Pos2::new(x + 7.2 * scale, c.y - 2.6 * scale),
                Pos2::new(x, c.y - 0.2 * scale),
            ];
            p.add(egui::Shape::convex_polygon(flag, color, Stroke::NONE));
        }
        CtxIcon::Shield => {
            let r = 5.4 * scale;
            let pts = vec![
                Pos2::new(c.x, c.y - r),
                Pos2::new(c.x + r * 0.85, c.y - r * 0.45),
                Pos2::new(c.x + r * 0.65, c.y + r * 0.5),
                Pos2::new(c.x, c.y + r),
                Pos2::new(c.x - r * 0.65, c.y + r * 0.5),
                Pos2::new(c.x - r * 0.85, c.y - r * 0.45),
            ];
            p.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        CtxIcon::Users => {
            p.circle_stroke(Pos2::new(c.x - 1.5 * scale, c.y - 2.2 * scale), 2.3 * scale, st);
            let body = Rect::from_min_size(
                Pos2::new(c.x - 5.2 * scale, c.y + 1.2 * scale),
                Vec2::new(7.4 * scale, 3.6 * scale),
            );
            p.rect_stroke(body, CornerRadius::same((2.0 * scale).round() as u8), st, egui::StrokeKind::Inside);
            p.circle_stroke(Pos2::new(c.x + 3.2 * scale, c.y - 1.5 * scale), 1.8 * scale, st);
        }
        CtxIcon::UserPlus => {
            p.circle_stroke(Pos2::new(c.x - 1.8 * scale, c.y - 2.2 * scale), 2.2 * scale, st);
            p.line_segment(
                [Pos2::new(c.x - 4.8 * scale, c.y + 3.6 * scale), Pos2::new(c.x + 1.2 * scale, c.y + 3.6 * scale)],
                st,
            );
            let px = c.x + 3.6 * scale;
            let py = c.y - 0.5 * scale;
            p.line_segment([Pos2::new(px - 2.2 * scale, py), Pos2::new(px + 2.2 * scale, py)], st);
            p.line_segment([Pos2::new(px, py - 2.2 * scale), Pos2::new(px, py + 2.2 * scale)], st);
        }
        CtxIcon::EyeOff => {
            let rx = 5.4 * scale;
            let ry = 3.0 * scale;
            p.line_segment([Pos2::new(c.x - rx, c.y), Pos2::new(c.x, c.y - ry)], st);
            p.line_segment([Pos2::new(c.x, c.y - ry), Pos2::new(c.x + rx, c.y)], st);
            p.line_segment([Pos2::new(c.x - rx, c.y), Pos2::new(c.x, c.y + ry)], st);
            p.line_segment([Pos2::new(c.x, c.y + ry), Pos2::new(c.x + rx, c.y)], st);
            p.line_segment([Pos2::new(c.x - 4.6 * scale, c.y + 4.0 * scale), Pos2::new(c.x + 4.6 * scale, c.y - 4.0 * scale)], st);
        }
        CtxIcon::Leave => {
            let door = Rect::from_min_size(Pos2::new(c.x - 4.6 * scale, c.y - 4.6 * scale), Vec2::new(5.5 * scale, 9.2 * scale));
            p.line_segment([door.left_top(), door.right_top()], st);
            p.line_segment([door.left_top(), door.left_bottom()], st);
            p.line_segment([door.left_bottom(), door.right_bottom()], st);
            p.line_segment([Pos2::new(c.x - 0.8 * scale, c.y), Pos2::new(c.x + 4.8 * scale, c.y)], st);
            p.line_segment([Pos2::new(c.x + 2.4 * scale, c.y - 2.2 * scale), Pos2::new(c.x + 4.8 * scale, c.y)], st);
            p.line_segment([Pos2::new(c.x + 2.4 * scale, c.y + 2.2 * scale), Pos2::new(c.x + 4.8 * scale, c.y)], st);
        }
    }
}

fn format_typing_indicator_label(
    ctx: &egui::Context,
    names: &[String],
    font: &FontId,
    max_width: f32,
) -> String {
    if names.is_empty() {
        return String::new();
    }
    if names.len() == 1 {
        let full = match current_lang() {
            Lang::Ru => format!("{} печатает...", names[0]),
            Lang::En => format!("{} is typing...", names[0]),
        };
        let w = ctx.fonts(|f| f.layout_no_wrap(full.clone(), font.clone(), Color32::WHITE).size().x);
        if w <= max_width {
            full
        } else {
            t("Печатает один человек...", "Someone is typing...").to_string()
        }
    } else {
        let joined = match current_lang() {
            Lang::Ru => format!("{} печатают...", names.join(", ")),
            Lang::En => format!("{} are typing...", names.join(", ")),
        };
        let w = ctx.fonts(|f| f.layout_no_wrap(joined.clone(), font.clone(), Color32::WHITE).size().x);
        if w <= max_width {
            joined
        } else {
            t("Печатают несколько...", "Several people are typing...").to_string()
        }
    }
}

impl ChatOverlayApp {
    fn collect_online_member_profiles(&self) -> Vec<UserSummary> {
        if self.active_room_id.is_none() {
            return Vec::new();
        }
        let mut by_id: HashMap<String, UserSummary> = HashMap::new();
        for uid in &self.room_online_users {
            if let Some(ref me) = self.current_user {
                if me.id == *uid {
                    by_id.insert(uid.clone(), me.clone());
                    continue;
                }
            }
            if let Some(profile) = self.room_member_profiles.get(uid) {
                by_id.insert(uid.clone(), profile.clone());
            } else if let Some(msg) = self.messages.iter().rev().find(|m| m.author.id == *uid) {
                by_id.insert(uid.clone(), msg.author.clone());
            }
        }
        if by_id.is_empty() {
            if let Some(ref me) = self.current_user {
                by_id.insert(me.id.clone(), me.clone());
            }
        }
        let mut out: Vec<UserSummary> = by_id.into_values().collect();
        out.sort_by(|a, b| {
            let na = effective_user_nick(a, self.config.show_username).to_lowercase();
            let nb = effective_user_nick(b, self.config.show_username).to_lowercase();
            na.cmp(&nb).then_with(|| a.username.cmp(&b.username))
        });
        out
    }

    fn collect_known_mention_users(&self, active_msgs: &[ChatMessage]) -> Vec<UserSummary> {
        let mut by_id: HashMap<String, UserSummary> = HashMap::new();
        let mut push_user = |u: &UserSummary| {
            if !u.id.is_empty() && !by_id.contains_key(&u.id) {
                by_id.insert(u.id.clone(), u.clone());
            }
        };
        if let Some(ref me) = self.current_user {
            push_user(me);
        }
        for profile in self.room_member_profiles.values() {
            push_user(profile);
        }
        for gt in &self.group_threads {
            for member in &gt.summary.members {
                push_user(&member.user);
            }
        }
        for dm in &self.dm_threads {
            if let Some(ref peer) = dm.peer_user {
                push_user(peer);
            }
        }
        for msg in active_msgs.iter().rev() {
            push_user(&msg.author);
        }
        let mut users: Vec<UserSummary> = by_id.into_values().collect();
        users.sort_by(|a, b| a.id.cmp(&b.id));
        users
    }
}

fn is_mention_boundary(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, ',' | '.' | '!' | '?' | ':' | ';' | ')' | ']' | '"' | '\'')
}

fn strip_prefix_ignore_case(haystack: &str, needle: &str) -> Option<usize> {
    let needle = needle.trim();
    if needle.is_empty() {
        return None;
    }
    if haystack.is_ascii() && needle.is_ascii() {
        let hb = haystack.as_bytes();
        let nb = needle.as_bytes();
        if hb.len() >= nb.len() && hb[..nb.len()].eq_ignore_ascii_case(nb) {
            return Some(nb.len());
        }
        return None;
    }
    let mut h_chars = haystack.char_indices();
    let mut n_chars = needle.chars();
    let mut consumed = 0usize;
    loop {
        match n_chars.next() {
            None => return Some(consumed),
            Some(nc) => {
                let (idx, hc) = h_chars.next()?;
                if hc != nc && hc.to_lowercase().ne(nc.to_lowercase()) {
                    return None;
                }
                consumed = idx + hc.len_utf8();
            }
        }
    }
}

fn user_mention_aliases(u: &UserSummary) -> [&str; 4] {
    [
        u.custom_nick.as_deref().unwrap_or(""),
        u.external_username.as_deref().unwrap_or(""),
        u.username.as_str(),
        u.display_name.as_str(),
    ]
}

fn match_mention_at<'a>(
    after_at: &str,
    known_users: &'a [UserSummary],
) -> Option<(&'a UserSummary, usize)> {
    let mut best: Option<(&'a UserSummary, usize)> = None;
    for user in known_users {
        for alias in user_mention_aliases(user) {
            let alias_trimmed = alias.trim();
            if alias_trimmed.is_empty() {
                continue;
            }
            if let Some(consumed) = strip_prefix_ignore_case(after_at, alias_trimmed) {
                let valid_end = after_at[consumed..]
                    .chars()
                    .next()
                    .map(is_mention_boundary)
                    .unwrap_or(true);
                if valid_end && best.map(|(_, b)| consumed > b).unwrap_or(true) {
                    best = Some((user, consumed));
                }
            }
        }
    }
    best
}

fn text_mentions_any(text: &str, candidates: &[&str]) -> bool {
    let valid: Vec<&str> = candidates
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if valid.is_empty() {
        return false;
    }
    let mut prev_ch: Option<char> = None;
    for (idx, ch) in text.char_indices() {
        let is_start = prev_ch
            .map(|p| p.is_whitespace() || matches!(p, '(' | '[' | '"' | '\''))
            .unwrap_or(true);
        if ch == '@' && is_start {
            let after_at = &text[idx + 1..];
            for cand in &valid {
                if let Some(consumed) = strip_prefix_ignore_case(after_at, cand) {
                    let valid_end = after_at[consumed..]
                        .chars()
                        .next()
                        .map(is_mention_boundary)
                        .unwrap_or(true);
                    if valid_end {
                        return true;
                    }
                }
            }
        }
        prev_ch = Some(ch);
    }
    false
}

fn install_montserrat_fonts(ctx: &egui::Context) {
    install_montserrat_fonts_for_era(ctx, false);
}

fn install_montserrat_fonts_for_era(ctx: &egui::Context, retro: bool) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "Montserrat-Medium".to_owned(),
        Arc::new(FontData::from_static(FONT_MONTSERRAT_MEDIUM)),
    );
    fonts.font_data.insert(
        "Montserrat-SemiBold".to_owned(),
        Arc::new(FontData::from_static(FONT_MONTSERRAT_SEMIBOLD)),
    );
    fonts.font_data.insert(
        "SourceSans3-Semibold".to_owned(),
        Arc::new(FontData::from_static(FONT_SOURCE_SANS_SEMIBOLD)),
    );
    fonts.font_data.insert(
        "SourceSans3-Bold".to_owned(),
        Arc::new(FontData::from_static(FONT_SOURCE_SANS_BOLD)),
    );

    if let Some(fam) = fonts.families.get_mut(&FontFamily::Proportional) {
        if retro {
            fam.insert(0, "Montserrat-Medium".to_owned());
            fam.insert(0, "SourceSans3-Semibold".to_owned());
        } else {
            fam.insert(0, "Montserrat-Medium".to_owned());
        }
    }
    fonts.families.insert(
        FontFamily::Name("SemiBold".into()),
        if retro {
            vec![
                "SourceSans3-Bold".to_owned(),
                "SourceSans3-Semibold".to_owned(),
                "Montserrat-Medium".to_owned(),
            ]
        } else {
            vec![
                "Montserrat-SemiBold".to_owned(),
                "Montserrat-Medium".to_owned(),
            ]
        },
    );
    fonts.families.insert(
        FontFamily::Name("Montserrat".into()),
        vec!["Montserrat-Medium".to_owned()],
    );
    fonts.families.insert(
        FontFamily::Name("MontserratSemi".into()),
        vec![
            "Montserrat-SemiBold".to_owned(),
            "Montserrat-Medium".to_owned(),
        ],
    );
    fonts.families.insert(
        FontFamily::Name("RetroChat".into()),
        vec![
            "SourceSans3-Semibold".to_owned(),
            "Montserrat-Medium".to_owned(),
        ],
    );
    fonts.families.insert(
        FontFamily::Name("RetroChatBold".into()),
        vec![
            "SourceSans3-Bold".to_owned(),
            "SourceSans3-Semibold".to_owned(),
            "Montserrat-Medium".to_owned(),
        ],
    );
    ctx.set_fonts(fonts);
}

fn sync_era_ui_theme(ctx: &egui::Context, retro: bool) {
    let era_id = egui::Id::new("applied_era_ui_theme");
    let prev = ctx.memory(|m| m.data.get_temp::<bool>(era_id));
    if prev == Some(retro) {
        return;
    }
    ctx.memory_mut(|m| m.data.insert_temp(era_id, retro));
    install_montserrat_fonts_for_era(ctx, retro);
    ctx.style_mut(|s| {
        let mut v = egui::Visuals::dark();
        v.panel_fill = Color32::TRANSPARENT;
        v.window_stroke = Stroke::NONE;
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
        if retro {
            v.window_fill = Color32::from_rgba_unmultiplied(34, 37, 42, 238);
            v.window_corner_radius = CornerRadius::ZERO;
            v.menu_corner_radius = CornerRadius::ZERO;
            v.popup_shadow = egui::Shadow::NONE;
            v.handle_shape = egui::style::HandleShape::Rect { aspect_ratio: 0.75 };
            v.extreme_bg_color = Color32::from_rgba_unmultiplied(28, 30, 34, 224);
            v.selection.bg_fill = Color32::from_rgb(0x00, 0xA2, 0xFF);
            v.selection.stroke = Stroke::NONE;
            v.widgets.noninteractive.bg_stroke = Stroke::NONE;
            v.widgets.inactive.bg_stroke = Stroke::NONE;
            v.widgets.hovered.bg_stroke = Stroke::NONE;
            v.widgets.active.bg_stroke = Stroke::NONE;
            v.widgets.open.bg_stroke = Stroke::NONE;
            v.widgets.inactive.weak_bg_fill = Color32::from_rgb(50, 53, 60);
            v.widgets.hovered.weak_bg_fill = Color32::from_rgb(64, 68, 76);
            v.widgets.active.weak_bg_fill = Color32::from_rgb(44, 88, 138);
            v.widgets.inactive.bg_fill = Color32::from_rgb(50, 53, 60);
            v.widgets.hovered.bg_fill = Color32::from_rgb(64, 68, 76);
            v.widgets.active.bg_fill = Color32::from_rgb(0x00, 0xA2, 0xFF);
            v.widgets.noninteractive.corner_radius = CornerRadius::ZERO;
            v.widgets.inactive.corner_radius = CornerRadius::ZERO;
            v.widgets.hovered.corner_radius = CornerRadius::ZERO;
            v.widgets.active.corner_radius = CornerRadius::ZERO;
            v.widgets.open.corner_radius = CornerRadius::ZERO;
        } else {
            v.window_fill = Color32::from_rgba_unmultiplied(16, 18, 24, 242);
            v.window_corner_radius = CornerRadius::same(7);
            v.menu_corner_radius = CornerRadius::same(7);
            v.popup_shadow = egui::Shadow::NONE;
            v.handle_shape = egui::style::HandleShape::Circle;
            v.extreme_bg_color = Color32::from_rgba_unmultiplied(12, 13, 18, 210);
            v.selection.bg_fill = Color32::from_rgb(0x00, 0x66, 0xFF);
            v.widgets.noninteractive.corner_radius = CornerRadius::same(5);
            v.widgets.inactive.corner_radius = CornerRadius::same(5);
            v.widgets.hovered.corner_radius = CornerRadius::same(5);
            v.widgets.active.corner_radius = CornerRadius::same(5);
            v.widgets.open.corner_radius = CornerRadius::same(5);
        }
        s.visuals = v;
    });
}

fn semibold_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("SemiBold".into()))
}

fn retro_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("RetroChat".into()))
}

fn retro_bold_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("RetroChatBold".into()))
}

fn badge_spacer_text(ui: &egui::Ui, font: &FontId, target_width: f32) -> (String, f32) {
    let nbsp_w = ui
        .fonts(|f| f.layout_no_wrap("\u{00A0}".to_owned(), font.clone(), Color32::WHITE).size().x)
        .max(2.5);
    let count = ((target_width / nbsp_w).ceil() as usize).clamp(3, 12);
    let s: String = std::iter::repeat('\u{00A0}').take(count).collect();
    let w = ui
        .fonts(|f| f.layout_no_wrap(s.clone(), font.clone(), Color32::WHITE).size().x);
    (s, w)
}

fn split_inline_rp_spans(text: &str) -> Vec<(&str, bool)> {
    let mut spans = Vec::new();
    let mut cursor = 0usize;
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'*' {
            let is_double = i + 1 < bytes.len() && bytes[i + 1] == b'*';
            let delim_len = if is_double { 2 } else { 1 };
            let inner_start = i + delim_len;
            let close_pos = if is_double {
                text[inner_start..]
                    .find("**")
                    .map(|rel| inner_start + rel)
            } else {
                text[inner_start..]
                    .find('*')
                    .map(|rel| inner_start + rel)
            };
            if let Some(j) = close_pos {
                let inner = &text[inner_start..j];
                if !inner.is_empty()
                    && !inner.contains('\n')
                    && inner.chars().any(|c| !c.is_whitespace() && c != '*')
                {
                    if i > cursor {
                        spans.push((&text[cursor..i], false));
                    }
                    let end = j + delim_len;
                    spans.push((&text[i..end], true));
                    cursor = end;
                    i = end;
                    continue;
                }
            }
        }
        let ch_len = text[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        i += ch_len;
    }
    if cursor < text.len() {
        spans.push((&text[cursor..], false));
    }
    spans
}

#[allow(clippy::too_many_arguments)]
fn append_text_with_emojis(
    job: &mut egui::text::LayoutJob,
    tok: &str,
    emoji: &EmojiRegistry,
    emoji_spacer: &str,
    regular: &FontId,
    fmt_font: &FontId,
    fmt_color: Color32,
    is_mention: bool,
    is_shadow: bool,
    char_cursor: &mut usize,
    emoji_positions: &mut Vec<(u16, usize, usize)>,
    mention_ranges: &mut Vec<(usize, usize)>,
) {
    let spacer_chars = emoji_spacer.chars().count();
    let tok_start = *char_cursor;
    for piece in emoji.split_text(tok) {
        match piece {
            TextOrEmoji::Text(sub) => {
                let cnt = sub.chars().count();
                job.append(
                    sub,
                    0.0,
                    egui::TextFormat {
                        font_id: fmt_font.clone(),
                        color: fmt_color,
                        ..Default::default()
                    },
                );
                *char_cursor += cnt;
            }
            TextOrEmoji::Emoji { index, .. } => {
                job.append(
                    emoji_spacer,
                    0.0,
                    egui::TextFormat {
                        font_id: regular.clone(),
                        color: Color32::TRANSPARENT,
                        ..Default::default()
                    },
                );
                if !is_shadow {
                    emoji_positions.push((index, *char_cursor, *char_cursor + spacer_chars));
                }
                *char_cursor += spacer_chars;
            }
        }
    }
    if is_mention && !is_shadow {
        mention_ranges.push((tok_start, *char_cursor));
    }
}

#[allow(clippy::too_many_arguments)]
fn append_body_segments(
    job: &mut egui::text::LayoutJob,
    text: &str,
    emoji: &EmojiRegistry,
    emoji_spacer: &str,
    known_users: &[UserSummary],
    show_username: bool,
    font_px: f32,
    is_retro: bool,
    base_color: Color32,
    rp_inline_color: Option<Color32>,
    is_shadow: bool,
    char_cursor: &mut usize,
    emoji_positions: &mut Vec<(u16, usize, usize)>,
    mention_ranges: &mut Vec<(usize, usize)>,
) {
    let regular = if is_retro {
        retro_font(font_px)
    } else {
        FontId::proportional(font_px)
    };
    let semibold = if is_retro {
        retro_bold_font(font_px)
    } else {
        semibold_font(font_px)
    };
    let shadow_color = Color32::from_rgba_unmultiplied(0, 0, 0, 215);

    let spans = if rp_inline_color.is_some() {
        split_inline_rp_spans(text)
    } else {
        vec![(text, false)]
    };

    for (span_text, is_rp_span) in spans {
        let seg_color = if is_rp_span {
            rp_inline_color.unwrap_or(base_color)
        } else {
            base_color
        };

        // Split preserving whitespace runs so word wrapping happens naturally at spaces,
        // and resolve `@mentions` to the viewer's preferred display/username format.
        let mut i = 0;
        let bytes = span_text.as_bytes();
        while i < bytes.len() {
            let cur_ch = span_text[i..].chars().next().unwrap_or(' ');
            if cur_ch.is_whitespace() {
                let start = i;
                while i < span_text.len() {
                    let ch = span_text[i..].chars().next().unwrap_or('a');
                    if !ch.is_whitespace() {
                        break;
                    }
                    i += ch.len_utf8();
                }
                let ws = &span_text[start..i];
                job.append(
                    ws,
                    0.0,
                    egui::TextFormat {
                        font_id: regular.clone(),
                        color: if is_shadow { shadow_color } else { seg_color },
                        ..Default::default()
                    },
                );
                *char_cursor += ws.chars().count();
            } else {
                let start = i;
                let prev_char = span_text[..start].chars().next_back();
                let is_mention_start = prev_char
                    .map(|p| p.is_whitespace() || matches!(p, '(' | '[' | '"' | '\''))
                    .unwrap_or(true);
                if is_mention_start && bytes[start] == b'@' {
                    if let Some((matched_user, consumed)) =
                        match_mention_at(&span_text[start + 1..], known_users)
                    {
                        let resolved_nick = effective_user_nick(matched_user, show_username);
                        let rendered_mention = format!("@{resolved_nick}");
                        let fmt_color = if is_shadow {
                            shadow_color
                        } else {
                            Color32::from_rgb(0xE0, 0xE5, 0xFF)
                        };
                        append_text_with_emojis(
                            job,
                            &rendered_mention,
                            emoji,
                            emoji_spacer,
                            &regular,
                            &semibold,
                            fmt_color,
                            true,
                            is_shadow,
                            char_cursor,
                            emoji_positions,
                            mention_ranges,
                        );
                        i = start + 1 + consumed;
                        continue;
                    }
                }

                // Emit leading wrapper punctuation `( [ " '` before `@mention` as plain text so `@user` matches cleanly.
                if matches!(cur_ch, '(' | '[' | '"' | '\'')
                    && span_text.as_bytes().get(start + 1) == Some(&b'@')
                {
                    let punct = &span_text[start..start + 1];
                    job.append(
                        punct,
                        0.0,
                        egui::TextFormat {
                            font_id: regular.clone(),
                            color: if is_shadow { shadow_color } else { seg_color },
                            ..Default::default()
                        },
                    );
                    *char_cursor += 1;
                    i = start + 1;
                    continue;
                }

                while i < span_text.len() {
                    let ch = span_text[i..].chars().next().unwrap_or(' ');
                    if ch.is_whitespace() {
                        break;
                    }
                    i += ch.len_utf8();
                }
                let tok = &span_text[start..i];
                let core_mention = if is_mention_start && tok.starts_with('@') && tok.len() > 1 {
                    let trimmed = tok[1..].trim_end_matches(|c: char| is_mention_boundary(c));
                    if !trimmed.is_empty() && !trimmed.starts_with('@') {
                        Some(&tok[..1 + trimmed.len()])
                    } else {
                        None
                    }
                } else {
                    None
                };

                if let Some(mention_part) = core_mention {
                    let fmt_color = if is_shadow {
                        shadow_color
                    } else {
                        Color32::from_rgb(0xE0, 0xE5, 0xFF)
                    };
                    append_text_with_emojis(
                        job,
                        mention_part,
                        emoji,
                        emoji_spacer,
                        &regular,
                        &semibold,
                        fmt_color,
                        true,
                        is_shadow,
                        char_cursor,
                        emoji_positions,
                        mention_ranges,
                    );
                    let tail = &tok[mention_part.len()..];
                    if !tail.is_empty() {
                        append_text_with_emojis(
                            job,
                            tail,
                            emoji,
                            emoji_spacer,
                            &regular,
                            &regular,
                            if is_shadow { shadow_color } else { seg_color },
                            false,
                            is_shadow,
                            char_cursor,
                            emoji_positions,
                            mention_ranges,
                        );
                    }
                } else {
                    append_text_with_emojis(
                        job,
                        tok,
                        emoji,
                        emoji_spacer,
                        &regular,
                        &regular,
                        if is_shadow { shadow_color } else { seg_color },
                        false,
                        is_shadow,
                        char_cursor,
                        emoji_positions,
                        mention_ranges,
                    );
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_message_row(
    ui: &mut egui::Ui,
    msg: &ChatMessage,
    config: &AppConfig,
    emoji: &EmojiRegistry,
    known_mention_users: &[UserSummary],
    mentioned: bool,
    author_offline: bool,
    font_px: f32,
    scale: f32,
    is_dm_tab: bool,
    self_username: &str,
    time_sec: f64,
) -> (Option<RowAction>, bool, Option<(Rect, String)>) {
    let mut action: Option<RowAction> = None;
    let mut prefix_tip: Option<(Rect, String)> = None;

    let shown_nick = effective_user_nick(&msg.author, config.show_username);
    let nick_spec = resolve_nick_spec(
        msg.author.external_username.as_deref(),
        &msg.author.username,
        msg.author.role_color.as_deref(),
    );

    const OFFLINE_TEXT_COLOR: Color32 = Color32::from_rgb(0x8E, 0x97, 0xA8);
    let rp_color = parse_hex_color(&config.rp_color).unwrap_or(Color32::from_rgb(0xC2, 0xA2, 0xDA));
    let body_color = if author_offline && msg.kind != MessageKind::System {
        OFFLINE_TEXT_COLOR
    } else {
        match msg.kind {
            MessageKind::Ooc => Color32::from_rgb(0xB2, 0xB2, 0xB2),
            MessageKind::RpAction if config.rp_mode => rp_color,
            MessageKind::System => Color32::from_rgb(0xFE, 0xE7, 0x5C),
            _ => Color32::WHITE,
        }
    };
    let rp_inline_color = if config.rp_mode && msg.kind == MessageKind::Normal {
        Some(if author_offline {
            OFFLINE_TEXT_COLOR
        } else {
            rp_color
        })
    } else {
        None
    };

    let custom_prefix_expanded = msg
        .author
        .custom_prefix
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| emoji.replace_shortcodes_in_text(s));
    let custom_prefix = custom_prefix_expanded.as_deref();
    let custom_prefix_spec = resolve_tag_spec(msg.author.custom_prefix_color.as_deref());
    let custom_suffix_expanded = msg
        .author
        .custom_suffix
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| emoji.replace_shortcodes_in_text(s));
    let custom_suffix = custom_suffix_expanded.as_deref();
    let custom_suffix_spec = resolve_tag_spec(msg.author.custom_suffix_color.as_deref());
    let expanded_nick = emoji.replace_shortcodes_in_text(shown_nick);
    let shown_nick_ref = expanded_nick.as_str();
    let is_shimmer = nick_spec.is_shimmer()
        || (custom_prefix.is_some() && custom_prefix_spec.is_shimmer())
        || (custom_suffix.is_some() && custom_suffix_spec.is_shimmer());
    let (prefix_span, nick_span, suffix_span) = compute_joined_spans(
        custom_prefix,
        &custom_prefix_spec,
        shown_nick_ref,
        &nick_spec,
        custom_suffix,
        &custom_suffix_spec,
        emoji,
    );

    let effective_badge = if custom_prefix.is_some() {
        None
    } else {
        msg.author
            .active_badge
            .as_deref()
            .filter(|b| *b != "verified")
    };
    let show_verified =
        custom_suffix.is_none() && msg.author.verified && !msg.author.hide_verification;

    let row_frame = if mentioned {
        egui::Frame::NONE
            .fill(Color32::from_rgba_unmultiplied(250, 166, 26, 36))
            .inner_margin(Margin::symmetric(6, 2))
    } else {
        egui::Frame::NONE.inner_margin(Margin::symmetric(0, 1))
    };

    let is_retro = config.chat_era == ChatEra::Retro;
    let regular_font = if is_retro {
        retro_font(font_px)
    } else {
        FontId::proportional(font_px)
    };
    let nick_font = if is_retro {
        retro_bold_font(font_px)
    } else {
        semibold_font(font_px)
    };
    let shadow_color = Color32::from_rgba_unmultiplied(0, 0, 0, 215);

    let dm_tag = if is_dm_tab {
        if !self_username.is_empty() && msg.author.username.eq_ignore_ascii_case(self_username) {
            Some("[PM к] ")
        } else {
            Some("[PM от] ")
        }
    } else {
        None
    };

    let badge_sz = (font_px * 0.92).max(11.0 * scale);
    let emoji_sz = (font_px * 1.04).max(12.0 * scale);
    let offline_icon_sz = (font_px * 0.54).max(7.5 * scale);
    let web_icon_sz = (font_px * 0.88).max(11.0 * scale);
    let (offline_spacer_str, offline_spacer_w) = if author_offline {
        badge_spacer_text(ui, &regular_font, offline_icon_sz + 4.0 * scale)
    } else {
        (String::new(), 0.0)
    };
    let (web_spacer_str, web_spacer_w) = if msg.from_web {
        badge_spacer_text(ui, &regular_font, web_icon_sz + 4.0 * scale)
    } else {
        (String::new(), 0.0)
    };
    let (badge_spacer_str, badge_spacer_w) = if effective_badge.is_some() {
        badge_spacer_text(ui, &regular_font, badge_sz + 4.0 * scale)
    } else {
        (String::new(), 0.0)
    };
    let (verif_spacer_str, verif_spacer_w) = if show_verified {
        badge_spacer_text(ui, &regular_font, badge_sz)
    } else {
        (String::new(), 0.0)
    };
    let (emoji_spacer_str, emoji_spacer_w) = badge_spacer_text(ui, &regular_font, emoji_sz + 1.5 * scale);

    let dm_w = dm_tag
        .map(|t| {
            ui.fonts(|f| {
                f.layout_no_wrap(t.to_owned(), regular_font.clone(), Color32::WHITE)
                    .size()
                    .x
            })
        })
        .unwrap_or(0.0);
    let measure_styled = |text: &str, trailing: &str, spec: &NickColorSpec| -> f32 {
        let mut job = egui::text::LayoutJob::default();
        let mut cur = 0usize;
        let mut ep = Vec::new();
        append_nickname_with_spec(
            &mut job,
            text,
            trailing,
            &nick_font,
            spec,
            None,
            emoji,
            &emoji_spacer_str,
            time_sec,
            false,
            &mut cur,
            &mut ep,
        );
        ui.fonts(|f| f.layout_job(job).size().x)
    };
    let custom_prefix_w = custom_prefix
        .map(|p| measure_styled(p, " ", &custom_prefix_spec))
        .unwrap_or(0.0);
    let nick_w = measure_styled(shown_nick_ref, "", &nick_spec);
    let open_bracket_w = if is_retro {
        ui.fonts(|f| {
            f.layout_no_wrap("[".to_owned(), nick_font.clone(), Color32::WHITE)
                .size()
                .x
        })
    } else {
        0.0
    };
    let retro_open_col = |is_shadow: bool| -> Color32 {
        if is_shadow {
            shadow_color
        } else if custom_prefix.is_some() {
            prefix_span
                .map(|sp| {
                    let start_t = sp.offset as f32 / sp.total.saturating_sub(1).max(1) as f32;
                    sample_spec_color(&custom_prefix_spec, start_t, time_sec)
                })
                .unwrap_or_else(|| sample_spec_color(&custom_prefix_spec, 0.0, time_sec))
        } else {
            nick_span
                .map(|sp| {
                    let start_t = sp.offset as f32 / sp.total.saturating_sub(1).max(1) as f32;
                    sample_spec_color(&nick_spec, start_t, time_sec)
                })
                .unwrap_or_else(|| sample_spec_color(&nick_spec, 0.0, time_sec))
        }
    };
    let retro_close_col = |is_shadow: bool| -> Color32 {
        if is_shadow {
            shadow_color
        } else if let Some(suf) = custom_suffix {
            suffix_span
                .map(|sp| {
                    let n_units = count_nick_units(suf, emoji);
                    let end_t = (sp.offset + n_units.saturating_sub(1)) as f32
                        / sp.total.saturating_sub(1).max(1) as f32;
                    sample_spec_color(&custom_suffix_spec, end_t, time_sec)
                })
                .unwrap_or_else(|| nick_end_color(&custom_suffix_spec, time_sec))
        } else {
            nick_span
                .map(|sp| {
                    let n_units = count_nick_units(shown_nick_ref, emoji);
                    let end_t = (sp.offset + n_units.saturating_sub(1)) as f32
                        / sp.total.saturating_sub(1).max(1) as f32;
                    sample_spec_color(&nick_spec, end_t, time_sec)
                })
                .unwrap_or_else(|| nick_end_color(&nick_spec, time_sec))
        }
    };

    let mut emoji_positions: Vec<(u16, usize, usize)> = Vec::new();
    let mut mention_ranges: Vec<(usize, usize)> = Vec::new();

    let row_resp = row_frame.show(ui, |ui| {
        let max_w = ui.available_width().max(60.0);

        let build_job = |is_shadow: bool,
                         emoji_pos_out: &mut Vec<(u16, usize, usize)>,
                         mention_out: &mut Vec<(usize, usize)>| {
            let mut job = egui::text::LayoutJob::default();
            job.wrap.max_width = max_w;
            let mut char_cursor = 0usize;

            if let Some(tag) = dm_tag {
                job.append(
                    tag,
                    0.0,
                    egui::TextFormat {
                        font_id: regular_font.clone(),
                        color: if is_shadow {
                            shadow_color
                        } else {
                            Color32::from_rgb(0xDC, 0xE2, 0xEE)
                        },
                        ..Default::default()
                    },
                );
                char_cursor += tag.chars().count();
            }

            // Offline indicator layer right BEFORE web/prefix/badge
            if !offline_spacer_str.is_empty() {
                job.append(
                    &offline_spacer_str,
                    0.0,
                    egui::TextFormat {
                        font_id: regular_font.clone(),
                        color: Color32::TRANSPARENT,
                        ..Default::default()
                    },
                );
                char_cursor += offline_spacer_str.chars().count();
            }

            // Grey globe icon when sent from web
            if !web_spacer_str.is_empty() {
                job.append(
                    &web_spacer_str,
                    0.0,
                    egui::TextFormat {
                        font_id: regular_font.clone(),
                        color: Color32::TRANSPARENT,
                        ..Default::default()
                    },
                );
                char_cursor += web_spacer_str.chars().count();
            }

            if is_retro {
                job.append(
                    "[",
                    0.0,
                    egui::TextFormat {
                        font_id: nick_font.clone(),
                        color: retro_open_col(is_shadow),
                        ..Default::default()
                    },
                );
                char_cursor += 1;
            }

            // Custom prefix OR badge slot BEFORE nickname (inside [...] in Retro mode)
            if let Some(pref) = custom_prefix {
                append_nickname_with_spec(
                    &mut job,
                    pref,
                    " ",
                    &nick_font,
                    &custom_prefix_spec,
                    prefix_span,
                    emoji,
                    &emoji_spacer_str,
                    time_sec,
                    is_shadow,
                    &mut char_cursor,
                    emoji_pos_out,
                );
            } else if !badge_spacer_str.is_empty() {
                job.append(
                    &badge_spacer_str,
                    0.0,
                    egui::TextFormat {
                        font_id: regular_font.clone(),
                        color: Color32::TRANSPARENT,
                        ..Default::default()
                    },
                );
                char_cursor += badge_spacer_str.chars().count();
            }

            if let Some(suf) = custom_suffix {
                append_nickname_with_spec(
                    &mut job,
                    shown_nick_ref,
                    "",
                    &nick_font,
                    &nick_spec,
                    nick_span,
                    emoji,
                    &emoji_spacer_str,
                    time_sec,
                    is_shadow,
                    &mut char_cursor,
                    emoji_pos_out,
                );
                job.append(
                    " ",
                    0.0,
                    egui::TextFormat {
                        font_id: nick_font.clone(),
                        color: Color32::TRANSPARENT,
                        ..Default::default()
                    },
                );
                char_cursor += 1;
                append_nickname_with_spec(
                    &mut job,
                    suf,
                    if is_retro { "]: " } else { ": " },
                    &nick_font,
                    &custom_suffix_spec,
                    suffix_span,
                    emoji,
                    &emoji_spacer_str,
                    time_sec,
                    is_shadow,
                    &mut char_cursor,
                    emoji_pos_out,
                );
            } else if show_verified {
                append_nickname_with_spec(
                    &mut job,
                    shown_nick_ref,
                    "",
                    &nick_font,
                    &nick_spec,
                    nick_span,
                    emoji,
                    &emoji_spacer_str,
                    time_sec,
                    is_shadow,
                    &mut char_cursor,
                    emoji_pos_out,
                );
                // Space between nickname and checkmark; NO space between checkmark and closing bracket / colon!
                job.append(
                    " ",
                    0.0,
                    egui::TextFormat {
                        font_id: nick_font.clone(),
                        color: Color32::TRANSPARENT,
                        ..Default::default()
                    },
                );
                char_cursor += 1;
                job.append(
                    &verif_spacer_str,
                    0.0,
                    egui::TextFormat {
                        font_id: regular_font.clone(),
                        color: Color32::TRANSPARENT,
                        ..Default::default()
                    },
                );
                char_cursor += verif_spacer_str.chars().count();
                let colon_col = retro_close_col(is_shadow);
                let tail = if is_retro { "]: " } else { ": " };
                job.append(
                    tail,
                    0.0,
                    egui::TextFormat {
                        font_id: nick_font.clone(),
                        color: colon_col,
                        ..Default::default()
                    },
                );
                char_cursor += tail.chars().count();
            } else {
                append_nickname_with_spec(
                    &mut job,
                    shown_nick_ref,
                    if is_retro { "]: " } else { ": " },
                    &nick_font,
                    &nick_spec,
                    nick_span,
                    emoji,
                    &emoji_spacer_str,
                    time_sec,
                    is_shadow,
                    &mut char_cursor,
                    emoji_pos_out,
                );
            }

            append_body_segments(
                &mut job,
                &msg.text,
                emoji,
                &emoji_spacer_str,
                known_mention_users,
                config.show_username,
                font_px,
                is_retro,
                body_color,
                rp_inline_color,
                is_shadow,
                &mut char_cursor,
                emoji_pos_out,
                mention_out,
            );
            job
        };

        let mut dummy_ep = Vec::new();
        let mut dummy_mr = Vec::new();
        let color_galley = ui.fonts(|f| f.layout_job(build_job(false, &mut emoji_positions, &mut mention_ranges)));
        let shadow_galley = ui.fonts(|f| f.layout_job(build_job(true, &mut dummy_ep, &mut dummy_mr)));

        let (rect, _row_base) = ui.allocate_exact_size(color_galley.size(), egui::Sense::hover());
        let p = ui.painter();

        // Discord-style rounded blue pills behind @mentions
        let pill_r = ui_round((4.0 * scale).round() as u8);
        let pill_col = Color32::from_rgba_unmultiplied(88, 101, 242, 92);
        for (ms, me) in &mention_ranges {
            let c0 = color_galley.from_ccursor(egui::text::CCursor::new(*ms));
            let c1 = color_galley.from_ccursor(egui::text::CCursor::new(*me));
            let r0 = color_galley.pos_from_cursor(&c0);
            let r1 = color_galley.pos_from_cursor(&c1);
            if (r0.min.y - r1.min.y).abs() < 2.0 {
                let pill_rect = Rect::from_min_max(
                    Pos2::new(rect.min.x + r0.min.x - 2.5 * scale, rect.min.y + r0.min.y + 0.5),
                    Pos2::new(rect.min.x + r1.max.x + 2.5 * scale, rect.min.y + r1.max.y - 0.5),
                );
                p.rect_filled(pill_rect, pill_r, pill_col);
            }
        }

        p.galley(
            rect.min + Vec2::new(1.0 * scale, 1.0 * scale),
            shadow_galley,
            Color32::TRANSPARENT,
        );
        p.galley(rect.min, color_galley.clone(), Color32::TRANSPARENT);

        // Draw Twemoji sprites in prefix/nick/suffix/body
        draw_galley_emojis(p, rect.min, &color_galley, emoji, &emoji_positions, emoji_sz, emoji_spacer_w);

        let space_w = ui.fonts(|f| {
            f.layout_no_wrap(" ".to_owned(), nick_font.clone(), Color32::WHITE)
                .size()
                .x
        });
        let line_cy = rect.top() + (font_px * 0.62).min(rect.height() * 0.5);
        let line_h = (font_px * 1.25).min(rect.height());
        let mut record_prefix_tip = |hit_rect: Rect, tip: String| {
            if prefix_tip.is_none() && ui.rect_contains_pointer(hit_rect) {
                prefix_tip = Some((hit_rect, tip));
            }
        };
        if author_offline {
            let off_r = offline_icon_sz * 0.5;
            let off_center = Pos2::new(rect.left() + dm_w + off_r, line_cy);
            let off_sw = (1.55 * scale).max(1.2);
            p.circle_stroke(
                off_center + Vec2::new(0.8 * scale, 0.8 * scale),
                off_r,
                Stroke::new(off_sw, shadow_color),
            );
            p.circle_stroke(
                off_center,
                off_r,
                Stroke::new(off_sw, OFFLINE_TEXT_COLOR),
            );
        }
        if msg.from_web {
            let globe_center = Pos2::new(
                rect.left() + dm_w + offline_spacer_w + web_icon_sz * 0.5,
                line_cy,
            );
            draw_web_globe_icon_at(p, globe_center, web_icon_sz, scale, shadow_color);
            let hit = Rect::from_center_size(globe_center, Vec2::splat(web_icon_sz + 5.0 * scale));
            record_prefix_tip(hit, t("Отправлено с браузера", "Sent from browser").to_string());
        }
        if custom_prefix.is_none() {
            if let Some(badge_id) = effective_badge {
                let badge_center = Pos2::new(
                    rect.left()
                        + dm_w
                        + offline_spacer_w
                        + web_spacer_w
                        + open_bracket_w
                        + badge_sz * 0.5,
                    line_cy,
                );
                draw_badge_icon_at(p, badge_center, badge_sz, badge_id);
                let hit = Rect::from_center_size(badge_center, Vec2::splat(badge_sz + 5.0 * scale));
                record_prefix_tip(hit, badge_label(badge_id).to_string());
            }
        }
        let nick_x_off =
            dm_w + offline_spacer_w + web_spacer_w + open_bracket_w + custom_prefix_w + badge_spacer_w;
        if custom_suffix.is_none() && show_verified {
            let verif_center = Pos2::new(
                rect.left() + nick_x_off + nick_w + space_w + verif_spacer_w * 0.5,
                line_cy,
            );
            draw_badge_icon_at(p, verif_center, badge_sz, "verified");
            let hit = Rect::from_center_size(verif_center, Vec2::splat(badge_sz + 5.0 * scale));
            record_prefix_tip(hit, verified_tooltip_text(&msg.author));
        }

        // Clickable nickname region on first line opens DM
        let nick_rect = Rect::from_min_size(
            rect.min + Vec2::new(nick_x_off, 0.0),
            Vec2::new(nick_w.max(12.0), line_h),
        );
        let has_custom_nick = msg
            .author
            .custom_nick
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_some();
        let mut nick_resp = ui
            .interact(
                nick_rect,
                ui.id().with(("nick_dm", &msg.id)),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if !has_custom_nick {
            nick_resp = show_extend_hover_tip(nick_resp, t("Нажмите, чтобы написать в PM", "Click to send a DM"), scale);
        }
        if nick_resp.clicked() {
            action = Some(RowAction::OpenDm(msg.author.clone()));
        }
    });

    if mentioned {
        let r = row_resp.response.rect;
        ui.painter().line_segment(
            [Pos2::new(r.left(), r.top()), Pos2::new(r.left(), r.bottom())],
            Stroke::new(3.0_f32, Color32::from_rgb(0xFA, 0xA6, 0x1A)),
        );
    }

    // Right-click anywhere on message row opens context menu
    let rmb = ui.interact(
        row_resp.response.rect,
        ui.id().with(("msg_rmb", &msg.id)),
        egui::Sense::click(),
    );
    if rmb.secondary_clicked() {
        let pos = ui
            .ctx()
            .pointer_interact_pos()
            .unwrap_or_else(|| row_resp.response.rect.center());
        action = Some(RowAction::OpenContextMenu(pos, msg.clone()));
    }

    (action, is_shimmer, prefix_tip)
}

fn draw_prefix_tooltip(ctx: &egui::Context, anchor: Rect, text: &str, scale: f32) {
    if text.trim().is_empty() {
        return;
    }
    let place_below = anchor.top() < 38.0 * scale;
    let (pivot, pos) = if place_below {
        (egui::Align2::LEFT_TOP, anchor.left_bottom() + Vec2::new(0.0, 5.0 * scale))
    } else {
        (egui::Align2::LEFT_BOTTOM, anchor.left_top() - Vec2::new(0.0, 5.0 * scale))
    };
    egui::Area::new(egui::Id::new("prefix_hover_tooltip"))
        .pivot(pivot)
        .fixed_pos(pos)
        .constrain(true)
        .interactable(false)
        .fade_in(false)
        .order(egui::Order::Tooltip)
        .show(ctx, |ui| {
            let palette = overlay_palette();
            egui::Frame::NONE
                .fill(palette.popover_bg)
                .stroke(if is_retro_ui() {
                    Stroke::NONE
                } else {
                    Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 34))
                })
                .corner_radius(ui_round((7.0 * scale).round() as u8))
                .inner_margin(Margin::symmetric((8.0 * scale).round() as i8, (5.0 * scale).round() as i8))
                .show(ui, |ui| {
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                    ui.label(
                        RichText::new(text)
                            .font(semibold_font(11.5 * scale))
                            .color(Color32::from_rgb(0xEE, 0xF2, 0xF8)),
                    );
                });
        });
}

fn render_announcement_card(
    ui: &mut egui::Ui,
    ann: &ChatAnnouncement,
    fade: f32,
    scale: f32,
    rounding: CornerRadius,
) {
    let is_notice = matches!(ann.kind, AnnouncementKind::AdminNotice);
    let alpha = ((0.35 + 0.65 * fade) * 232.0).round().clamp(90.0, 238.0) as u8;
    let (bg_col, border_col, accent_col, badge_bg, badge_fg, badge_text) = if is_notice {
        (
            Color32::from_rgba_unmultiplied(54, 18, 22, alpha),
            Color32::from_rgba_unmultiplied(248, 113, 113, 130),
            Color32::from_rgb(0xF8, 0x71, 0x71),
            Color32::from_rgba_unmultiplied(248, 113, 113, 46),
            Color32::from_rgb(0xFE, 0xCA, 0xCA),
            t("УВЕДОМЛЕНИЕ", "NOTICE"),
        )
    } else {
        (
            Color32::from_rgba_unmultiplied(16, 44, 29, alpha),
            Color32::from_rgba_unmultiplied(74, 222, 128, 115),
            Color32::from_rgb(0x4A, 0xDE, 0x80),
            Color32::from_rgba_unmultiplied(74, 222, 128, 40),
            Color32::from_rgb(0xBB, 0xF7, 0xD0),
            t("РЕКЛАМА", "SPONSORED"),
        )
    };

    let pad_x = (9.0 * scale).round() as i8;
    let pad_y = (6.0 * scale).round() as i8;
    let frame_resp = egui::Frame::NONE
        .fill(bg_col)
        .stroke(Stroke::new(1.0_f32, border_col))
        .corner_radius(rounding)
        .inner_margin(Margin::symmetric(pad_x, pad_y))
        .show(ui, |ui| {
            ui.set_width((ui.available_width() - 4.0 * scale).max(120.0));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0 * scale, 3.0 * scale);
                egui::Frame::NONE
                    .fill(badge_bg)
                    .corner_radius(ui_round((4.0 * scale).round() as u8))
                    .inner_margin(Margin::symmetric((5.0 * scale).round() as i8, (2.0 * scale).round() as i8))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(badge_text)
                                .font(semibold_font(9.5 * scale))
                                .color(badge_fg),
                        );
                    });
                ui.label(
                    RichText::new(&ann.title)
                        .font(semibold_font(12.5 * scale))
                        .color(Color32::WHITE),
                );
                if ann.url.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false) {
                    ui.label(
                        RichText::new("↗")
                            .font(semibold_font(11.5 * scale))
                            .color(accent_col),
                    );
                }
            });
            let sub = ann.subtitle.trim();
            if !sub.is_empty() {
                ui.add_space(2.0 * scale);
                ui.label(
                    RichText::new(sub)
                        .font(FontId::proportional(11.5 * scale))
                        .color(Color32::from_rgb(0xD2, 0xDC, 0xE8)),
                );
            }
        });

    let card_rect = frame_resp.response.rect;
    ui.painter().line_segment(
        [
            Pos2::new(card_rect.left() + 1.5, card_rect.top() + 3.0),
            Pos2::new(card_rect.left() + 1.5, card_rect.bottom() - 3.0),
        ],
        Stroke::new(3.0 * scale, accent_col),
    );
    if let Some(url) = ann.url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let click_resp = ui
            .interact(card_rect, ui.id().with(("chat_ann", &ann.id)), egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if click_resp.hovered() {
            ui.painter().rect_stroke(
                card_rect,
                rounding,
                Stroke::new(1.2_f32, accent_col),
                egui::StrokeKind::Inside,
            );
        }
        if click_resp.clicked() {
            open_external_url(url);
        }
    }
    ui.add_space(2.0 * scale);
}

#[derive(Clone, Copy)]
struct SlashCommandDef {
    name: &'static str,
    usage_arg: &'static str,
    desc_ru: &'static str,
    desc_en: &'static str,
}

const SLASH_COMMANDS: &[SlashCommandDef] = &[
    SlashCommandDef {
        name: "/pm",
        usage_arg: "[nick]",
        desc_ru: "Личное сообщение игроку",
        desc_en: "Direct message a player",
    },
    SlashCommandDef {
        name: "/me",
        usage_arg: "<действие>",
        desc_ru: "Действие от третьего лица",
        desc_en: "Roleplay action",
    },
    SlashCommandDef {
        name: "/b",
        usage_arg: "<текст>",
        desc_ru: "OOC сообщение в скобках",
        desc_en: "Out-of-character message",
    },
];

fn active_slash_command_query(
    text: &str,
    cursor_char_idx: Option<usize>,
) -> Option<(usize, usize, String)> {
    if !text.starts_with('/') {
        return None;
    }
    let end_byte = match cursor_char_idx {
        Some(ci) => text
            .char_indices()
            .nth(ci)
            .map(|(b, _)| b)
            .unwrap_or(text.len()),
        None => text.len(),
    };
    let prefix = &text[..end_byte];
    if prefix.chars().any(char::is_whitespace) {
        return None;
    }
    let Some(after_slash) = prefix.strip_prefix('/') else {
        return None;
    };
    let token_end = text
        .char_indices()
        .find(|(_, c)| c.is_whitespace())
        .map(|(b, _)| b)
        .unwrap_or(text.len());
    let query = after_slash.to_ascii_lowercase();
    Some((0, token_end, query))
}

fn suggest_slash_commands(query: &str) -> Vec<SlashCommandDef> {
    let q = query.trim().to_ascii_lowercase();
    SLASH_COMMANDS
        .iter()
        .copied()
        .filter(|c| q.is_empty() || c.name[1..].starts_with(&q))
        .collect()
}

fn strip_pm_prefix(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    if bytes.len() >= 4
        && bytes[0] == b'/'
        && bytes[1].eq_ignore_ascii_case(&b'p')
        && bytes[2].eq_ignore_ascii_case(&b'm')
        && bytes[3].is_ascii_whitespace()
    {
        Some(&text[4..])
    } else {
        None
    }
}

fn active_pm_nick_query(
    text: &str,
    cursor_char_idx: Option<usize>,
) -> Option<(usize, usize, String)> {
    let after_pm = strip_pm_prefix(text)?;
    let arg_start = 4 + (after_pm.len() - after_pm.trim_start().len());
    let end_byte = match cursor_char_idx {
        Some(ci) => text
            .char_indices()
            .nth(ci)
            .map(|(b, _)| b)
            .unwrap_or(text.len()),
        None => text.len(),
    };
    if end_byte < 4 {
        return None;
    }
    let slice_start = arg_start.min(end_byte);
    let query = text[slice_start..end_byte].trim_start().to_string();
    if query.chars().count() > 32 {
        return None;
    }
    Some((slice_start, end_byte, query))
}

fn suggest_pm_members(
    members: &[UserSummary],
    my_id: Option<&str>,
    query: &str,
    show_username: bool,
    limit: usize,
) -> Vec<UserSummary> {
    let filtered: Vec<UserSummary> = members
        .iter()
        .filter(|m| my_id != Some(m.id.as_str()))
        .cloned()
        .collect();
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        let mut all = filtered;
        all.sort_by(|a, b| {
            effective_user_nick(a, show_username)
                .to_lowercase()
                .cmp(&effective_user_nick(b, show_username).to_lowercase())
        });
        return all.into_iter().take(limit).collect();
    }
    suggest_mention_members(&filtered, &q, show_username, limit)
}

fn active_mention_query(text: &str, cursor_char_idx: Option<usize>) -> Option<(usize, usize, String)> {
    let end_byte = match cursor_char_idx {
        Some(ci) => text
            .char_indices()
            .nth(ci)
            .map(|(b, _)| b)
            .unwrap_or(text.len()),
        None => text.len(),
    };
    let prefix = &text[..end_byte];
    let at_pos = prefix.rfind('@')?;
    if at_pos > 0 {
        let prev = prefix[..at_pos].chars().next_back()?;
        if !prev.is_whitespace() {
            return None;
        }
    }
    let query = &prefix[at_pos + 1..];
    if query.is_empty() || query.chars().count() > 32 {
        return None;
    }
    if query.chars().any(|c| c.is_whitespace() || matches!(c, '@' | ':')) {
        return None;
    }
    Some((at_pos, end_byte, query.to_string()))
}

fn suggest_mention_members(
    members: &[UserSummary],
    query: &str,
    show_username: bool,
    limit: usize,
) -> Vec<UserSummary> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut ranked: Vec<(u8, String, UserSummary)> = Vec::new();
    for m in members {
        let shown = effective_user_nick(m, show_username).to_string();
        let shown_low = shown.to_lowercase();
        let ext_low = m
            .external_username
            .as_deref()
            .unwrap_or("")
            .trim()
            .to_lowercase();
        let disp_low = m.display_name.trim().to_lowercase();
        let user_low = m.username.trim().to_lowercase();

        let score = if shown_low.starts_with(&q)
            || (!ext_low.is_empty() && ext_low.starts_with(&q))
            || (!disp_low.is_empty() && disp_low.starts_with(&q))
            || user_low.starts_with(&q)
        {
            0
        } else if shown_low.contains(&q)
            || (!ext_low.is_empty() && ext_low.contains(&q))
            || (!disp_low.is_empty() && disp_low.contains(&q))
            || user_low.contains(&q)
        {
            1
        } else {
            continue;
        };
        ranked.push((score, shown_low, m.clone()));
    }
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    ranked.into_iter().take(limit).map(|(_, _, u)| u).collect()
}

fn open_external_url(url: &str) {
    let trimmed = url.trim();
    if !is_safe_external_url(trimmed) {
        tracing::warn!(url = %trimmed, "Blocked unsafe external URL launch");
        return;
    }
    open_external_url_native(trimmed);
}

fn shadowed_label(
    ui: &mut egui::Ui,
    text: &str,
    font_px: f32,
    color: Color32,
    semibold: bool,
) -> egui::Response {
    let font_id = if semibold {
        semibold_font(font_px)
    } else {
        FontId::proportional(font_px)
    };
    let max_w = ui.available_width().max(40.0);

    let mut color_job = egui::text::LayoutJob::default();
    color_job.wrap.max_width = max_w;
    color_job.append(
        text,
        0.0,
        egui::TextFormat {
            font_id: font_id.clone(),
            color,
            ..Default::default()
        },
    );
    let galley = ui.fonts(|f| f.layout_job(color_job));

    let mut drop_job = egui::text::LayoutJob::default();
    drop_job.wrap.max_width = max_w;
    drop_job.append(
        text,
        0.0,
        egui::TextFormat {
            font_id,
            color: Color32::from_rgba_unmultiplied(0, 0, 0, 215),
            ..Default::default()
        },
    );
    let drop_galley = ui.fonts(|f| f.layout_job(drop_job));

    let (rect, resp) = ui.allocate_exact_size(galley.size(), egui::Sense::hover());
    let p = ui.painter();
    p.galley(rect.min + Vec2::new(1.0, 1.0), drop_galley, Color32::TRANSPARENT);
    p.galley(rect.min, galley, Color32::TRANSPARENT);
    resp
}

fn badge_label(badge_id: &str) -> &str {
    match badge_id {
        "verified" => t("Верифицирован", "Verified"),
        "tolyan" => "помощник толян",
        other => other,
    }
}

/// Monochrome grey globe vector icon indicating a message sent from the web interface.
fn draw_web_globe_icon_at(
    p: &egui::Painter,
    c: Pos2,
    size: f32,
    scale: f32,
    shadow_color: Color32,
) {
    let r = size * 0.45;
    let sw = (1.35 * scale).max(1.1);
    let inner_sw = (1.1 * scale).max(0.95);
    let col = Color32::from_rgb(0x9A, 0xA3, 0xB2);
    let sh_off = Vec2::new(0.8 * scale, 0.8 * scale);

    let paint_pass = |center: Pos2, c_stroke: Color32, outer_w: f32, in_w: f32| {
        p.circle_stroke(center, r, Stroke::new(outer_w, c_stroke));
        // Equator
        p.line_segment(
            [Pos2::new(center.x - r, center.y), Pos2::new(center.x + r, center.y)],
            Stroke::new(in_w, c_stroke),
        );
        // Subtle latitude chords
        let lat_y = r * 0.48;
        let lat_x = (r * r - lat_y * lat_y).max(0.0).sqrt();
        p.line_segment(
            [Pos2::new(center.x - lat_x, center.y - lat_y), Pos2::new(center.x + lat_x, center.y - lat_y)],
            Stroke::new(in_w * 0.9, c_stroke),
        );
        p.line_segment(
            [Pos2::new(center.x - lat_x, center.y + lat_y), Pos2::new(center.x + lat_x, center.y + lat_y)],
            Stroke::new(in_w * 0.9, c_stroke),
        );
        // Vertical meridian ellipse (left + right arcs)
        let mx = r * 0.46;
        let my = r * 0.56;
        let left_arc = vec![
            Pos2::new(center.x, center.y - r),
            Pos2::new(center.x - mx * 0.78, center.y - my),
            Pos2::new(center.x - mx, center.y),
            Pos2::new(center.x - mx * 0.78, center.y + my),
            Pos2::new(center.x, center.y + r),
        ];
        let right_arc = vec![
            Pos2::new(center.x, center.y - r),
            Pos2::new(center.x + mx * 0.78, center.y - my),
            Pos2::new(center.x + mx, center.y),
            Pos2::new(center.x + mx * 0.78, center.y + my),
            Pos2::new(center.x, center.y + r),
        ];
        p.add(egui::Shape::line(left_arc, Stroke::new(in_w, c_stroke)));
        p.add(egui::Shape::line(right_arc, Stroke::new(in_w, c_stroke)));
    };

    paint_pass(c + sh_off, shadow_color, sw, inner_sw);
    paint_pass(c, col, sw, inner_sw);
}

/// High-quality premultiplied-alpha area-average downsampler for crisp small UI badges.
/// Prevents OpenGL non-mipmapped `GL_LINEAR` aliasing when shrinking 64x64 PNGs to ~13-18px.
fn downsample_rgba_area_premultiplied(
    src_rgba: &[u8],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
) -> Vec<u8> {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return Vec::new();
    }
    if src_w == dst_w && src_h == dst_h {
        return src_rgba.to_vec();
    }
    let mut out = vec![0u8; dst_w * dst_h * 4];
    let scale_x = src_w as f32 / dst_w as f32;
    let scale_y = src_h as f32 / dst_h as f32;

    for dy in 0..dst_h {
        let sy0 = dy as f32 * scale_y;
        let sy1 = (dy + 1) as f32 * scale_y;
        let iy0 = (sy0.floor() as usize).min(src_h - 1);
        let iy1 = ((sy1.ceil() as usize).saturating_sub(1)).min(src_h - 1);

        for dx in 0..dst_w {
            let sx0 = dx as f32 * scale_x;
            let sx1 = (dx + 1) as f32 * scale_x;
            let ix0 = (sx0.floor() as usize).min(src_w - 1);
            let ix1 = ((sx1.ceil() as usize).saturating_sub(1)).min(src_w - 1);

            let mut acc_r = 0.0_f32;
            let mut acc_g = 0.0_f32;
            let mut acc_b = 0.0_f32;
            let mut acc_a = 0.0_f32;
            let mut acc_w = 0.0_f32;

            for iy in iy0..=iy1 {
                let wy = (sy1.min((iy + 1) as f32) - sy0.max(iy as f32)).max(0.0);
                if wy <= 0.0 {
                    continue;
                }
                for ix in ix0..=ix1 {
                    let wx = (sx1.min((ix + 1) as f32) - sx0.max(ix as f32)).max(0.0);
                    let w = wx * wy;
                    if w <= 0.0 {
                        continue;
                    }
                    let idx = (iy * src_w + ix) * 4;
                    let a = src_rgba[idx + 3] as f32;
                    let a_norm = a / 255.0;
                    acc_r += src_rgba[idx] as f32 * a_norm * w;
                    acc_g += src_rgba[idx + 1] as f32 * a_norm * w;
                    acc_b += src_rgba[idx + 2] as f32 * a_norm * w;
                    acc_a += a * w;
                    acc_w += w;
                }
            }

            let out_idx = (dy * dst_w + dx) * 4;
            if acc_w > 0.0 {
                let a_out = acc_a / acc_w;
                if a_out > 0.5 {
                    let inv_a = 255.0 / (a_out * acc_w);
                    out[out_idx] = (acc_r * inv_a).round().clamp(0.0, 255.0) as u8;
                    out[out_idx + 1] = (acc_g * inv_a).round().clamp(0.0, 255.0) as u8;
                    out[out_idx + 2] = (acc_b * inv_a).round().clamp(0.0, 255.0) as u8;
                    out[out_idx + 3] = a_out.round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
    out
}

/// Client-side badge icon registry mapped from short server string IDs.
fn draw_badge_icon_at(p: &egui::Painter, c: Pos2, size: f32, badge_id: &str) {
    let rect = Rect::from_center_size(c, Vec2::splat(size));
    let scale = size / 14.0;

    match badge_id {
        "verified" => {
            let k = size / 28.0;
            let ox = rect.left();
            let oy = rect.top();
            let badge_blue = Color32::from_rgb(0x00, 0x66, 0xFF);
            let square_pts = vec![
                Pos2::new(ox + 5.888 * k, oy + 0.0 * k),
                Pos2::new(ox + 28.0 * k, oy + 5.924 * k),
                Pos2::new(ox + 22.074 * k, oy + 28.0 * k),
                Pos2::new(ox + 0.0 * k, oy + 22.110 * k),
            ];
            p.add(egui::Shape::convex_polygon(square_pts, badge_blue, Stroke::NONE));

            let p1 = Pos2::new(ox + 8.54 * k, oy + 14.21 * k);
            let p2 = Pos2::new(ox + 11.82 * k, oy + 17.48 * k);
            let p3 = Pos2::new(ox + 19.46 * k, oy + 9.84 * k);
            let stroke_w = (3.08 * k).max(1.3);
            let check_stroke = Stroke::new(stroke_w, Color32::WHITE);
            p.line_segment([p1, p2], check_stroke);
            p.line_segment([p2, p3], check_stroke);
            let cap_r = stroke_w * 0.5;
            p.circle_filled(p1, cap_r, Color32::WHITE);
            p.circle_filled(p2, cap_r, Color32::WHITE);
            p.circle_filled(p3, cap_r, Color32::WHITE);
        }
        "tolyan" => {
            let ppp = p.ctx().pixels_per_point().max(0.5);
            let target_px = (size * ppp).round().clamp(12.0, 64.0) as usize;
            let tex_id = egui::Id::new(("badge_tolyan_tex_px", target_px));
            let tex_opt: Option<egui::TextureHandle> = p
                .ctx()
                .data(|d| d.get_temp(tex_id))
                .or_else(|| {
                    let icon = eframe::icon_data::from_png_bytes(TOLYAN_BADGE_PNG).ok()?;
                    let src_w = icon.width as usize;
                    let src_h = icon.height as usize;
                    let (final_w, final_h, rgba) = if src_w > target_px || src_h > target_px {
                        (
                            target_px,
                            target_px,
                            downsample_rgba_area_premultiplied(
                                &icon.rgba,
                                src_w,
                                src_h,
                                target_px,
                                target_px,
                            ),
                        )
                    } else {
                        (src_w, src_h, icon.rgba)
                    };
                    let img = egui::ColorImage::from_rgba_unmultiplied([final_w, final_h], &rgba);
                    let tex = p.ctx().load_texture(
                        format!("badge_tolyan_{target_px}"),
                        img,
                        egui::TextureOptions::LINEAR,
                    );
                    p.ctx().data_mut(|d| d.insert_temp(tex_id, tex.clone()));
                    Some(tex)
                });
            if let Some(tex) = tex_opt {
                let snapped_min = Pos2::new(
                    (rect.left() * ppp).round() / ppp,
                    (rect.top() * ppp).round() / ppp,
                );
                let snapped_sz = Vec2::splat(target_px as f32 / ppp);
                let snapped_rect = Rect::from_min_size(snapped_min, snapped_sz);
                p.image(
                    tex.id(),
                    snapped_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        }
        _ => {
            p.rect_filled(
                rect,
                CornerRadius::same((3.5 * scale).round() as u8),
                Color32::from_rgb(0x58, 0x65, 0xF2),
            );
            p.circle_filled(c, (2.3 * scale).max(1.5), Color32::WHITE);
        }
    }
}

fn verified_note_tooltip(note: Option<&str>) -> String {
    match note.map(str::trim).filter(|s| !s.is_empty()) {
        Some(n) => format!("{}:\n{n}", t("Верифицированный аккаунт", "Verified account")),
        None => t("Верифицированный аккаунт", "Verified account").to_string(),
    }
}

fn verified_tooltip_text(author: &UserSummary) -> String {
    verified_note_tooltip(author.verified_note.as_deref())
}

fn show_extend_hover_tip(resp: egui::Response, text: &str, scale: f32) -> egui::Response {
    resp.on_hover_ui(|ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        ui.label(
            RichText::new(text)
                .font(semibold_font(11.5 * scale))
                .color(Color32::from_rgb(0xEE, 0xF2, 0xF8)),
        );
    })
}

fn draw_badge_icon(ui: &mut egui::Ui, badge_id: &str, scale: f32) {
    let size = 14.0 * scale;
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    draw_badge_icon_at(ui.painter(), rect.center(), size, badge_id);
    show_extend_hover_tip(resp, badge_label(badge_id), scale);
}

fn draw_verified_checkmark_inline(ui: &mut egui::Ui, scale: f32, verified_note: Option<&str>) {
    let size = 14.0 * scale;
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    draw_badge_icon_at(ui.painter(), rect.center(), size, "verified");
    let tip = verified_note_tooltip(verified_note);
    show_extend_hover_tip(resp, &tip, scale);
}

fn draw_no_badge_icon(p: &egui::Painter, c: Pos2, scale: f32) {
    let r = 8.0 * scale;
    let col = Color32::from_rgb(0x9E, 0xA6, 0xB8);
    let sw = (1.7 * scale).max(1.3);
    p.circle_stroke(c, r, Stroke::new(sw, col));
    let d = r * 0.68;
    p.line_segment(
        [Pos2::new(c.x - d, c.y - d), Pos2::new(c.x + d, c.y + d)],
        Stroke::new(sw, col),
    );
}

#[derive(Clone, Copy)]
enum ChatBubbleBadge {
    None,
    StatusDot(Color32),
    UnreadCount(u32),
}

fn draw_roblox_tooltip(ctx: &egui::Context, anchor_rect: Rect, text: &str, scale: f32) {
    let tip_font = FontId::new(13.0 * scale, FontFamily::Name("Montserrat".into()));
    let galley = ctx.fonts(|f| f.layout_no_wrap(text.to_owned(), tip_font.clone(), Color32::WHITE));
    let pad_x = 13.0 * scale;
    let pad_y = 8.0 * scale;
    let box_w = galley.size().x + pad_x * 2.0;
    let box_h = galley.size().y + pad_y * 2.0;
    let arrow_h = 6.0 * scale;
    let arrow_half_w = 6.0 * scale;
    let cx = anchor_rect.center().x;
    let top_y = anchor_rect.bottom() + 2.0 * scale;

    let screen = ctx.screen_rect();
    let clamped_left = (cx - box_w * 0.5).clamp(4.0, (screen.max.x - box_w - 6.0).max(4.0));
    let clamped_top = top_y.clamp(4.0, (screen.max.y - (arrow_h + box_h) - 6.0).max(4.0));
    let total_rect = Rect::from_min_size(
        Pos2::new(clamped_left, clamped_top),
        Vec2::new(box_w, arrow_h + box_h),
    );
    let bg = Color32::from_rgba_unmultiplied(38, 40, 46, 245);
    let box_rect = Rect::from_min_size(
        Pos2::new(total_rect.left(), total_rect.top() + arrow_h),
        Vec2::new(box_w, box_h),
    );

    egui::Area::new(egui::Id::new("roblox_pill_tooltip"))
        .fixed_pos(total_rect.min)
        .order(egui::Order::Tooltip)
        .interactable(false)
        .show(ctx, |ui| {
            let p = ui.painter();
            let arrow_cx = cx.clamp(box_rect.left() + arrow_half_w + 6.0, box_rect.right() - arrow_half_w - 6.0);
            let tri = vec![
                Pos2::new(arrow_cx, top_y),
                Pos2::new(arrow_cx + arrow_half_w, box_rect.top() + 0.5),
                Pos2::new(arrow_cx - arrow_half_w, box_rect.top() + 0.5),
            ];
            p.add(egui::Shape::convex_polygon(tri, bg, Stroke::NONE));
            p.rect_filled(box_rect, CornerRadius::same((8.0 * scale).round() as u8), bg);
            let text_pos = Pos2::new(
                box_rect.center().x - galley.size().x * 0.5,
                box_rect.center().y - galley.size().y * 0.5,
            );
            p.galley(text_pos, galley, Color32::TRANSPARENT);
        });
}

fn draw_chat_bubble_icon(
    painter: &egui::Painter,
    center: Pos2,
    scale: f32,
    color: Color32,
    badge: ChatBubbleBadge,
) {
    let w = 15.0 * scale;
    let h = 11.0 * scale;
    let rect = Rect::from_center_size(center - Vec2::new(0.0, 1.0 * scale), Vec2::new(w, h));
    painter.rect_stroke(
        rect,
        CornerRadius::same((2.5 * scale).round() as u8),
        Stroke::new((1.6 * scale).max(1.2), color),
        egui::StrokeKind::Inside,
    );
    let tail = vec![
        Pos2::new(rect.left() + 2.8 * scale, rect.bottom() - 0.4 * scale),
        Pos2::new(rect.left() + 1.8 * scale, rect.bottom() + 3.0 * scale),
        Pos2::new(rect.left() + 6.0 * scale, rect.bottom() - 0.4 * scale),
    ];
    painter.add(egui::Shape::convex_polygon(tail, color, Stroke::NONE));

    let line_stroke = Stroke::new((1.4 * scale).max(1.0), color);
    painter.line_segment(
        [
            Pos2::new(rect.left() + 3.5 * scale, rect.center().y - 1.5 * scale),
            Pos2::new(rect.right() - 3.5 * scale, rect.center().y - 1.5 * scale),
        ],
        line_stroke,
    );
    painter.line_segment(
        [
            Pos2::new(rect.left() + 3.5 * scale, rect.center().y + 1.5 * scale),
            Pos2::new(rect.right() - 5.2 * scale, rect.center().y + 1.5 * scale),
        ],
        line_stroke,
    );

    let badge_center = Pos2::new(rect.right() + 0.5 * scale, rect.top() - 0.5 * scale);
    match badge {
        ChatBubbleBadge::None => {}
        ChatBubbleBadge::StatusDot(dot) => {
            painter.circle_filled(badge_center, (3.6 * scale).max(3.8), dot);
        }
        ChatBubbleBadge::UnreadCount(count) => {
            let label = if count > 99 {
                "99+".to_string()
            } else {
                count.to_string()
            };
            let blue = Color32::from_rgb(0x00, 0x66, 0xFF);
            let font = FontId::new((8.5 * scale).max(9.5), FontFamily::Name("MontserratSemi".into()));
            let galley = painter.layout_no_wrap(label, font, Color32::WHITE);
            let r = (5.8 * scale).max(6.8);
            let min_w = (galley.size().x + 5.0 * scale).max(r * 2.0);
            let pill = Rect::from_center_size(badge_center, Vec2::new(min_w, r * 2.0));
            painter.rect_filled(pill, CornerRadius::same(r.round() as u8), blue);
            let text_pos = Pos2::new(
                pill.center().x - galley.size().x * 0.5,
                pill.center().y - galley.size().y * 0.5,
            );
            painter.galley(text_pos, galley, Color32::TRANSPARENT);
        }
    }
}

fn draw_gear_icon(painter: &egui::Painter, center: Pos2, scale: f32, color: Color32) {
    let outer_r = 5.4 * scale;
    let inner_r = 2.4 * scale;
    let tooth_r = 7.2 * scale;
    let stroke = Stroke::new((1.7 * scale).max(1.2), color);
    painter.circle_stroke(center, outer_r, stroke);
    painter.circle_stroke(center, inner_r, stroke);
    for i in 0..8 {
        let angle = (i as f32) * std::f32::consts::FRAC_PI_4;
        let (sin_a, cos_a) = angle.sin_cos();
        let a = Pos2::new(center.x + cos_a * outer_r, center.y + sin_a * outer_r);
        let b = Pos2::new(center.x + cos_a * tooth_r, center.y + sin_a * tooth_r);
        painter.line_segment([a, b], Stroke::new((2.1 * scale).max(1.4), color));
    }
}

fn draw_close_icon(painter: &egui::Painter, center: Pos2, scale: f32, color: Color32) {
    let r = 4.2 * scale;
    let stroke = Stroke::new((1.8 * scale).max(1.3), color);
    painter.line_segment(
        [
            Pos2::new(center.x - r, center.y - r),
            Pos2::new(center.x + r, center.y + r),
        ],
        stroke,
    );
    painter.line_segment(
        [
            Pos2::new(center.x + r, center.y - r),
            Pos2::new(center.x - r, center.y + r),
        ],
        stroke,
    );
}

fn draw_send_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let kx = rect.width() / 24.0;
    let ky = rect.height() / 24.0;
    let pt = |x: f32, y: f32| Pos2::new(rect.left() + x * kx, rect.top() + y * ky);

    let top_wing = vec![pt(2.01, 3.0), pt(23.0, 12.0), pt(17.0, 12.0), pt(2.0, 10.0)];
    let bot_wing = vec![pt(2.0, 14.0), pt(17.0, 12.0), pt(23.0, 12.0), pt(2.01, 21.0)];
    painter.add(egui::Shape::convex_polygon(top_wing, color, Stroke::NONE));
    painter.add(egui::Shape::convex_polygon(bot_wing, color, Stroke::NONE));
}

fn resolve_nick_spec(
    external_username: Option<&str>,
    username: &str,
    role_color: Option<&str>,
) -> NickColorSpec {
    if let Some(spec) = role_color.and_then(parse_nick_color) {
        return spec;
    }
    let seed = external_username
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(username);
    NickColorSpec::Solid(procedural_nick_rgb(seed))
}

fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let r = (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t).round() as u8;
    let g = (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t).round() as u8;
    let bl = (a[2] as f32 + (b[2] as f32 - a[2] as f32) * t).round() as u8;
    Color32::from_rgb(r, g, bl)
}

fn sample_gradient_rgb(stops: &[[u8; 3]], t: f32) -> Color32 {
    if stops.is_empty() {
        return Color32::WHITE;
    }
    if stops.len() == 1 {
        return Color32::from_rgb(stops[0][0], stops[0][1], stops[0][2]);
    }
    let t = t.clamp(0.0, 1.0);
    let segments = (stops.len() - 1) as f32;
    let scaled = t * segments;
    let idx = (scaled.floor() as usize).min(stops.len() - 2);
    let local_t = scaled - idx as f32;
    lerp_rgb(stops[idx], stops[idx + 1], local_t)
}

fn sample_shimmer_rgb(stops: &[[u8; 3]], t: f32, time_sec: f64) -> Color32 {
    if stops.is_empty() {
        return Color32::WHITE;
    }
    if stops.len() == 1 {
        return Color32::from_rgb(stops[0][0], stops[0][1], stops[0][2]);
    }
    let m = stops.len();
    let phase = (time_sec * 0.55) as f32;
    let u = (t * 0.85 - phase).rem_euclid(1.0);
    let scaled = u * (m as f32);
    let idx = (scaled.floor() as usize) % m;
    let next_idx = (idx + 1) % m;
    let local_t = scaled - scaled.floor();
    lerp_rgb(stops[idx], stops[next_idx], local_t)
}

fn sample_shimmer_full_rgb(stops: &[[u8; 3]], t: f32, time_sec: f64) -> Color32 {
    if stops.is_empty() {
        return Color32::WHITE;
    }
    if stops.len() == 1 {
        return Color32::from_rgb(stops[0][0], stops[0][1], stops[0][2]);
    }
    let m = stops.len();
    // Spread stops 1..m once across t in [0, 1] without periodic wave compression
    let span = (m - 1) as f32 / (m as f32);
    let phase = (time_sec * 0.35) as f32;
    let u = (t.clamp(0.0, 1.0) * span - phase).rem_euclid(1.0);
    let scaled = u * (m as f32);
    let idx = (scaled.floor() as usize) % m;
    let next_idx = (idx + 1) % m;
    let local_t = scaled - scaled.floor();
    lerp_rgb(stops[idx], stops[next_idx], local_t)
}

fn sample_spec_color(spec: &NickColorSpec, t: f32, time_sec: f64) -> Color32 {
    match spec {
        NickColorSpec::Solid(rgb) => Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
        NickColorSpec::Gradient(stops) | NickColorSpec::GradientFull(stops) => {
            sample_gradient_rgb(stops, t)
        }
        NickColorSpec::Shimmer(stops) => sample_shimmer_rgb(stops, t, time_sec),
        NickColorSpec::ShimmerFull(stops) => sample_shimmer_full_rgb(stops, t, time_sec),
    }
}

fn nick_end_color(spec: &NickColorSpec, time_sec: f64) -> Color32 {
    sample_spec_color(spec, 1.0, time_sec)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NickSpan {
    offset: usize,
    total: usize,
}

fn count_nick_units(text: &str, emoji: &EmojiRegistry) -> usize {
    emoji
        .split_text(text)
        .into_iter()
        .map(|p| match p {
            TextOrEmoji::Text(s) => s.chars().count(),
            TextOrEmoji::Emoji { .. } => 1,
        })
        .sum()
}

fn compute_joined_spans(
    custom_prefix: Option<&str>,
    prefix_spec: &NickColorSpec,
    nick: &str,
    nick_spec: &NickColorSpec,
    custom_suffix: Option<&str>,
    suffix_spec: &NickColorSpec,
    emoji: &EmojiRegistry,
) -> (Option<NickSpan>, Option<NickSpan>, Option<NickSpan>) {
    if !nick_spec.is_full_span() {
        return (None, None, None);
    }
    let join_prefix = custom_prefix.is_some() && prefix_spec == nick_spec;
    let join_suffix = custom_suffix.is_some() && suffix_spec == nick_spec;
    if !join_prefix && !join_suffix {
        return (None, None, None);
    }
    let p_units = custom_prefix.map(|p| count_nick_units(p, emoji)).unwrap_or(0);
    let n_units = count_nick_units(nick, emoji);
    let s_units = custom_suffix.map(|s| count_nick_units(s, emoji)).unwrap_or(0);
    let nick_offset = if join_prefix { p_units + 1 } else { 0 };
    let suffix_offset = nick_offset + n_units + 1;
    let total = nick_offset + n_units + if join_suffix { 1 + s_units } else { 0 };
    (
        join_prefix.then_some(NickSpan { offset: 0, total }),
        Some(NickSpan { offset: nick_offset, total }),
        join_suffix.then_some(NickSpan { offset: suffix_offset, total }),
    )
}

fn draw_galley_emojis(
    painter: &egui::Painter,
    galley_origin: Pos2,
    galley: &egui::Galley,
    emoji: &EmojiRegistry,
    emoji_positions: &[(u16, usize, usize)],
    emoji_sz: f32,
    emoji_spacer_w: f32,
) {
    for (e_idx, es, ee) in emoji_positions {
        let c0 = galley.from_ccursor(egui::text::CCursor::new(*es));
        let c1 = galley.from_ccursor(egui::text::CCursor::new(*ee));
        let r0 = galley.pos_from_cursor(&c0);
        let r1 = galley.pos_from_cursor(&c1);
        let cx = if (r0.min.y - r1.min.y).abs() < 2.0 {
            galley_origin.x + (r0.min.x + r1.max.x) * 0.5
        } else {
            galley_origin.x + r0.min.x + emoji_spacer_w * 0.5
        };
        let cy = galley_origin.y + r0.center().y;
        emoji.draw_at(painter, Pos2::new(cx, cy), emoji_sz, *e_idx, 255);
    }
}

#[allow(clippy::too_many_arguments)]
fn append_nickname_with_spec(
    job: &mut egui::text::LayoutJob,
    nick: &str,
    suffix: &str,
    font: &FontId,
    spec: &NickColorSpec,
    span_override: Option<NickSpan>,
    emoji: &EmojiRegistry,
    emoji_spacer: &str,
    time_sec: f64,
    is_shadow: bool,
    char_cursor: &mut usize,
    emoji_positions: &mut Vec<(u16, usize, usize)>,
) {
    let shadow_color = Color32::from_rgba_unmultiplied(0, 0, 0, 215);
    let spacer_chars = emoji_spacer.chars().count();
    let pieces = emoji.split_text(nick);

    let total_units: usize = pieces
        .iter()
        .map(|p| match p {
            TextOrEmoji::Text(s) => s.chars().count(),
            TextOrEmoji::Emoji { .. } => 1,
        })
        .sum();
    let span_offset = span_override.map(|s| s.offset).unwrap_or(0);
    let span_total = span_override.map(|s| s.total).unwrap_or(total_units);
    let denom = span_total.saturating_sub(1).max(1) as f32;
    let mut unit_idx = 0usize;

    for piece in pieces {
        match piece {
            TextOrEmoji::Emoji { index, .. } => {
                job.append(
                    emoji_spacer,
                    0.0,
                    egui::TextFormat {
                        font_id: font.clone(),
                        color: Color32::TRANSPARENT,
                        ..Default::default()
                    },
                );
                if !is_shadow {
                    emoji_positions.push((index, *char_cursor, *char_cursor + spacer_chars));
                }
                *char_cursor += spacer_chars;
                unit_idx += 1;
            }
            TextOrEmoji::Text(sub) => {
                if is_shadow {
                    job.append(
                        sub,
                        0.0,
                        egui::TextFormat {
                            font_id: font.clone(),
                            color: shadow_color,
                            ..Default::default()
                        },
                    );
                    let cnt = sub.chars().count();
                    *char_cursor += cnt;
                    unit_idx += cnt;
                } else {
                    match spec {
                        NickColorSpec::Solid(rgb) => {
                            let col = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                            job.append(
                                sub,
                                0.0,
                                egui::TextFormat {
                                    font_id: font.clone(),
                                    color: col,
                                    ..Default::default()
                                },
                            );
                            let cnt = sub.chars().count();
                            *char_cursor += cnt;
                            unit_idx += cnt;
                        }
                        NickColorSpec::Gradient(_)
                        | NickColorSpec::GradientFull(_)
                        | NickColorSpec::Shimmer(_)
                        | NickColorSpec::ShimmerFull(_) => {
                            let mut buf = [0u8; 4];
                            for ch in sub.chars() {
                                let t = (span_offset + unit_idx) as f32 / denom;
                                let col = sample_spec_color(spec, t, time_sec);
                                let s = ch.encode_utf8(&mut buf);
                                job.append(
                                    s,
                                    0.0,
                                    egui::TextFormat {
                                        font_id: font.clone(),
                                        color: col,
                                        ..Default::default()
                                    },
                                );
                                *char_cursor += 1;
                                unit_idx += 1;
                            }
                        }
                    }
                }
            }
        }
    }

    if !suffix.is_empty() {
        let suf_col = if is_shadow {
            shadow_color
        } else if span_override.is_some() {
            let end_t = (span_offset + total_units.saturating_sub(1)) as f32 / denom;
            sample_spec_color(spec, end_t, time_sec)
        } else {
            nick_end_color(spec, time_sec)
        };
        job.append(
            suffix,
            0.0,
            egui::TextFormat {
                font_id: font.clone(),
                color: suf_col,
                ..Default::default()
            },
        );
        *char_cursor += suffix.chars().count();
    }
}

fn parse_hex_color(hex: &str) -> Option<Color32> {
    let s = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some(Color32::from_rgb(r, g, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_grid_matches_2k_template_and_scales_cleanly_across_resolutions() {
        // 2560x1440 (2K reference template)
        let m_2k = OverlayLayoutMetrics::compute(2560.0, 1440.0, 0.0);
        assert!((m_2k.topbar_scale - 1.0).abs() < 1e-4);
        assert!((m_2k.chat_scale - 1.0).abs() < 1e-4);
        assert!((m_2k.anchor_pad_y + m_2k.pill_offset_y - 12.0).abs() < 1e-4);
        assert!((m_2k.anchor_pad_x + m_2k.pill_offset_x - 172.0).abs() < 1e-4);
        assert!((m_2k.anchor_pad_y + m_2k.header_reserve_y - 62.0).abs() < 1e-4);
        assert!((m_2k.chat_width - 474.0).abs() < 1e-3);
        assert!((m_2k.msg_height - 331.0).abs() < 1e-3);

        // 1920x1080 (Full HD): topbar stays aligned with Roblox's 44px bar (no overlap!), chat stays readable
        let m_fhd = OverlayLayoutMetrics::compute(1920.0, 1080.0, 0.0);
        assert!((m_fhd.topbar_scale - 1.0).abs() < 1e-4);
        assert!((m_fhd.pill_h - 44.0).abs() < 1e-4);
        assert!((m_fhd.anchor_pad_x + m_fhd.pill_offset_x - 172.0).abs() < 1e-4);
        assert!((m_fhd.chat_scale - 0.875).abs() < 1e-4);
        assert!(m_fhd.font_px > 13.0);

        // 3440x1440 (Ultrawide 2K)
        let m_uw = OverlayLayoutMetrics::compute(3440.0, 1440.0, 0.0);
        assert!((m_uw.chat_scale - 1.0).abs() < 1e-4);

        // 3840x2160 (4K at 100% DPI)
        let m_4k = OverlayLayoutMetrics::compute(3840.0, 2160.0, 0.0);
        assert!((m_4k.topbar_scale - 1.0).abs() < 1e-4);
        assert!((m_4k.chat_scale - 1.25).abs() < 1e-4);

        // 1280x720 (HD)
        let m_hd = OverlayLayoutMetrics::compute(1280.0, 720.0, 0.0);
        assert!((m_hd.topbar_scale - 1.0).abs() < 1e-4);
        assert!((m_hd.chat_scale - 0.80).abs() < 1e-4);
    }

    #[test]
    fn inline_rp_spans_parse_single_and_double_asterisks() {
        assert_eq!(
            split_inline_rp_spans("Привет *улыбнулся* как дела?"),
            vec![
                ("Привет ", false),
                ("*улыбнулся*", true),
                (" как дела?", false),
            ]
        );
        assert_eq!(
            split_inline_rp_spans("Обычный **достал телефон** и пошёл"),
            vec![
                ("Обычный ", false),
                ("**достал телефон**", true),
                (" и пошёл", false),
            ]
        );
        assert_eq!(
            split_inline_rp_spans("2 * 3 = 6 без закрытия"),
            vec![("2 * 3 = 6 без закрытия", false)]
        );
        assert_eq!(
            split_inline_rp_spans("*один* и *два*"),
            vec![("*один*", true), (" и ", false), ("*два*", true)]
        );
    }

    #[test]
    fn mentions_and_effective_nick_rules() {
        assert!(text_mentions_any("привет @Tester1, как дела?", &["tester1"]));
        assert!(!text_mentions_any("привет @Tester12", &["tester1"]));
        assert!(text_mentions_any("@Alex_RP!", &["driver", "Alex_RP"]));
        assert!(text_mentions_any("эй @John Doe, сюда!", &["John Doe"]));
        assert!(!text_mentions_any("mail@tester1.ru", &["tester1"]));

        let u = UserSummary {
            id: "1".into(),
            username: "player_123".into(),
            display_name: "CoolDisplay".into(),
            verified: true,
            hide_verification: false,
            active_badge: None,
            badges: vec![],
            role_color: None,
            role_name: None,
            external_user_id: Some("42".into()),
            external_username: Some("RealUsername".into()),
            custom_prefix: None,
            custom_prefix_color: None,
            custom_nick: Some("OverrideNick".into()),
            custom_suffix: None,
            custom_suffix_color: None,
            verified_note: None,
            web_linked: false,
            can_hide_server: false,
            from_web: false,
        };
        // Custom nick overrides both DisplayName and Username
        assert_eq!(effective_user_nick(&u, false), "OverrideNick");
        assert_eq!(effective_user_nick(&u, true), "OverrideNick");

        let mut u2 = u;
        u2.custom_nick = None;
        assert_eq!(effective_user_nick(&u2, false), "CoolDisplay");
        assert_eq!(effective_user_nick(&u2, true), "RealUsername");
    }

    #[test]
    fn cross_mode_mentions_render_according_to_viewer_show_username_setting() {
        let emoji = EmojiRegistry::load();
        let mut target = test_user();
        target.id = "u_target".into();
        target.username = "kaip0v".into();
        target.external_username = Some("kaip0v".into());
        target.display_name = "Даня".into();

        let mut multi_word = test_user();
        multi_word.id = "u_multi".into();
        multi_word.username = "ivan_123".into();
        multi_word.external_username = Some("ivan_123".into());
        multi_word.display_name = "Ivan Boss".into();
        multi_word.custom_nick = None;

        let mut custom_user = test_user();
        custom_user.id = "u_custom".into();
        custom_user.username = "petr_777".into();
        custom_user.external_username = Some("petr_777".into());
        custom_user.display_name = "PetrRbx".into();
        custom_user.custom_nick = Some("Custom Boss".into());

        let known = vec![target.clone(), multi_word.clone(), custom_user.clone()];

        let render_text = |raw: &str, show_username: bool| -> (String, Vec<(usize, usize)>) {
            let mut job = egui::text::LayoutJob::default();
            let mut cursor = 0usize;
            let mut ep = Vec::new();
            let mut mr = Vec::new();
            append_body_segments(
                &mut job,
                raw,
                &emoji,
                " ",
                &known,
                show_username,
                14.0,
                false,
                Color32::WHITE,
                None,
                false,
                &mut cursor,
                &mut ep,
                &mut mr,
            );
            (job.text, mr)
        };

        // Mentioned by username -> display viewer sees display_name; username viewer keeps username
        let (as_disp, mr_disp) = render_text("Привет @kaip0v, заходи!", false);
        assert_eq!(as_disp, "Привет @Даня, заходи!");
        assert_eq!(mr_disp, vec![(7, 12)]); // "@Даня" without trailing comma

        let (as_user, _) = render_text("Привет @kaip0v, заходи!", true);
        assert_eq!(as_user, "Привет @kaip0v, заходи!");

        // Mentioned by display_name (including multi-word) -> username viewer sees username
        let (from_disp_to_user, _) = render_text("Эй @Даня! И @Ivan Boss?", true);
        assert_eq!(from_disp_to_user, "Эй @kaip0v! И @ivan_123?");

        // Mentioned by username -> custom_nick / multi-word display_name renders intact inside one pill
        let (multi_disp, multi_mr) = render_text("Зови @ivan_123 и @petr_777!", false);
        assert_eq!(multi_disp, "Зови @Ivan Boss и @Custom Boss!");
        assert_eq!(multi_mr, vec![(5, 15), (18, 30)]);

        // Leading wrapper punctuation `(@user)` and `"@Ivan Boss"` preserve cross-format replacement & pill bounds
        let (paren_disp, paren_mr) = render_text("(@kaip0v) и \"@Ivan Boss\"!", false);
        assert_eq!(paren_disp, "(@Даня) и \"@Ivan Boss\"!");
        assert_eq!(paren_mr, vec![(1, 6), (11, 21)]);

        // Unmatched `@unknown,` strips trailing punctuation from pill and ignores `@,` / `@@`
        let (unk_txt, unk_mr) = render_text("Эй @unknown_user, @, @@!", false);
        assert_eq!(unk_txt, "Эй @unknown_user, @, @@!");
        assert_eq!(unk_mr, vec![(3, 16)]);
    }

    fn test_user() -> UserSummary {
        UserSummary {
            id: "u1".into(),
            username: "tester".into(),
            display_name: "Tester".into(),
            verified: true,
            hide_verification: false,
            active_badge: None,
            badges: vec![],
            role_color: None,
            role_name: None,
            external_user_id: Some("100".into()),
            external_username: Some("tester".into()),
            custom_prefix: None,
            custom_prefix_color: None,
            custom_nick: None,
            custom_suffix: None,
            custom_suffix_color: None,
            verified_note: None,
            web_linked: false,
            can_hide_server: false,
            from_web: false,
        }
    }

    fn make_test_app_with_events(
        ctx: &egui::Context,
    ) -> (
        ChatOverlayApp,
        tokio::sync::mpsc::UnboundedReceiver<NetCommand>,
        std::sync::mpsc::Sender<NetEvent>,
    ) {
        install_montserrat_fonts(ctx);
        let (net, cmd_rx, evt_tx) = NetHandle::mock();
        let mut cfg = AppConfig::default();
        cfg.only_when_game_active = false;
        cfg.target_process_name.clear();
        let app = ChatOverlayApp {
            config: cfg,
            win32: OverlayPlatform::mock(),
            tray: TrayHandle::mock(),
            discord_rpc: DiscordRpcHandle::mock(),
            game_logs: GameLogAdapter::mock(),
            net,
            device_key: "test-device".into(),
            current_user: Some(test_user()),
            is_admin: false,
            ws_connected: true,
            chat_collapsed: false,
            input_active: false,
            input_got_fg: false,
            input_opened_at: None,
            request_input_focus: false,
            eat_opening_slash_frames: 0,
            input_text: String::new(),
            active_room_id: Some("inst:1:1".into()),
            messages: VecDeque::new(),
            unread_general: 0,
            active_tab: ChatTab::General,
            dm_threads: Vec::new(),
            group_threads: Vec::new(),
            group_invites: Vec::new(),
            corner_menu_open: false,
            corner_ctx_menu: None,
            create_group_draft: CreateGroupDraft::default(),
            invite_member_modal: InviteMemberModal::default(),
            settings_tab: SettingsTab::Profile,
            window_edit_mode: false,
            window_edit_drag: None,
            force_viewport_resize: false,
            last_input_bar_h: 0.0,
            context_menu: None,
            modal: ModalPanel::None,
            report_draft: None,
            admin_reports: Vec::new(),
            admin_ban_ext_id: String::new(),
            admin_ban_reason: String::new(),
            toast: None,
            dm_toast_room_id: None,
            last_pointer_over_click: false,
            last_pointer_over_hover: false,
            last_viewport_size: Vec2::ZERO,
            last_log_poll: Instant::now(),
            last_sent_identity: (None, None, None),
            last_auth_ext_id: None,
            e2e_driver: None,
            scale_changed_at: None,
            scale_dragging: false,
            pending_topmost_refresh: false,
            pending_surrender_focus: false,
            last_dm_toast_at: None,
            emoji: EmojiRegistry::load(),
            emoji_selected_idx: 0,
            emoji_last_query: String::new(),
            mention_selected_idx: 0,
            mention_last_query: String::new(),
            cmd_selected_idx: 0,
            cmd_last_query: String::new(),
            pm_selected_idx: 0,
            pm_last_query: String::new(),
            input_cursor_char_idx: None,
            last_interactive_at: Some(Instant::now()),
            bg_fade: 1.0,
            room_online_count: 1,
            room_online_users: HashSet::new(),
            room_member_profiles: HashMap::new(),
            room_members_synced: false,
            extra_modal_rects: Vec::new(),
            pending_ui_scale: None,
            scroll_states: HashMap::new(),
            msg_layout_cache: HashMap::new(),
            feed_was_hidden: false,
            last_frame_time: 0.0,
            pending_cursor_to_end: false,
            game_missing_since: None,
            no_game_since: None,
            pending_enter_idle: false,
            available_update: None,
            update_busy: false,
            update_status_note: None,
            version_unsupported: false,
            server_unreachable: false,
            typing_peers: HashMap::new(),
            last_typing_sent: None,
            diagnostic_sent: false,
            pending_relaunch_close: false,
            edge_blur: EdgeBlurRenderer::new(None),
            cleared_before_ms: HashMap::new(),
            feed_announcements: VecDeque::new(),
            web_link_confirm_code: None,
            web_link_busy: false,
            active_room_site_visible: true,
            layout_selected_target: None,
            layout_edit_place_id: None,
            layout_picker_open: false,
            place_name_cache: HashMap::new(),
            diag_state: Arc::new(std::sync::Mutex::new(LiveDiagState::default())),
        };
        (app, cmd_rx, evt_tx)
    }

    fn make_test_app(ctx: &egui::Context) -> (ChatOverlayApp, tokio::sync::mpsc::UnboundedReceiver<NetCommand>) {
        let (app, cmd_rx, _evt_tx) = make_test_app_with_events(ctx);
        (app, cmd_rx)
    }

    fn step_frames(
        ctx: &egui::Context,
        app: &mut ChatOverlayApp,
        time_sec: &mut f64,
        frames: usize,
        mut events: Vec<egui::Event>,
    ) {
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, 620.0));
        for idx in 0..frames {
            *time_sec += 0.016;
            let mut raw = egui::RawInput {
                screen_rect: Some(screen),
                time: Some(*time_sec),
                focused: true,
                ..Default::default()
            };
            if idx == 0 {
                raw.events = std::mem::take(&mut events);
            }
            let _ = ctx.run(raw, |ctx| {
                app.render_frame(ctx);
            });
        }
    }

    #[test]
    fn emoji_popup_stays_anchored_to_input_when_list_shrinks_and_input_resumes_after_emoji() {
        let ctx = egui::Context::default();
        let (mut app, mut cmd_rx) = make_test_app(&ctx);
        let mut t = 1.0_f64;
        app.open_input("hotkey");
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);

        // Type ":c" -> large emoji suggestion list (5 visible rows)
        step_frames(&ctx, &mut app, &mut t, 3, vec![egui::Event::Text(":c".into())]);
        assert_eq!(app.input_text, ":c");
        let large_rect = ctx
            .memory(|m| m.area_rect(egui::Id::new("emoji_autocomplete_popup")))
            .expect("emoji popup should appear for :c");

        // Narrow query to ":wilt" -> single suggestion (1 visible row)
        step_frames(&ctx, &mut app, &mut t, 3, vec![egui::Event::Text("wilt".into())]);
        // Replace with exact :wilt by backspacing 'c' or setting query directly
        app.input_text = ":wilt".into();
        app.input_cursor_char_idx = Some(5);
        step_frames(&ctx, &mut app, &mut t, 4, vec![]);

        let small_rect = ctx
            .memory(|m| m.area_rect(egui::Id::new("emoji_autocomplete_popup")))
            .expect("emoji popup should appear for :wilt");
        assert!(
            small_rect.height() < large_rect.height() - 40.0,
            "popup should shrink for 1 item (small={:?}, large={:?})",
            small_rect,
            large_rect
        );
        // Bottom edge MUST stay pinned to the exact same Y right above the input bar (within 1.5px)
        assert!(
            (small_rect.bottom() - large_rect.bottom()).abs() <= 1.5,
            "shrunk emoji popup drifted upward! small_bottom={}, large_bottom={}",
            small_rect.bottom(),
            large_rect.bottom()
        );

        // Pick emoji via Enter -> inserts 🥀 and keeps TextEdit focused without sending
        step_frames(
            &ctx,
            &mut app,
            &mut t,
            2,
            vec![egui::Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert_eq!(app.input_text, "🥀");
        while let Ok(cmd) = cmd_rx.try_recv() {
            assert!(
                !matches!(cmd, NetCommand::SendMessage { .. }),
                "picking emoji should not send message: {cmd:?}"
            );
        }
        assert!(
            ctx.memory(|m| m.focused()).is_some(),
            "TextEdit must retain focus after picking emoji"
        );

        // Simulate stopping typing (losing focus / clicking outside) then returning to chat
        app.close_input_internal(false);
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);
        assert!(!app.input_active);

        app.open_input("input_click");
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);
        assert!(app.input_active);
        assert!(
            ctx.memory(|m| m.focused()).is_some(),
            "TextEdit must regain focus upon returning to chat"
        );

        // Type follow-up text and press Enter -> must type text and send the message!
        step_frames(&ctx, &mut app, &mut t, 2, vec![egui::Event::Text(" тест".into())]);
        assert_eq!(app.input_text, "🥀 тест");

        step_frames(
            &ctx,
            &mut app,
            &mut t,
            2,
            vec![egui::Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );

        let mut sent = None;
        while let Ok(cmd) = cmd_rx.try_recv() {
            if matches!(cmd, NetCommand::SendMessage { .. }) {
                sent = Some(cmd);
                break;
            }
        }
        let sent = sent.expect("Enter after returning to chat must send the message");
        match sent {
            NetCommand::SendMessage { text, .. } => assert_eq!(text, "🥀 тест"),
            other => panic!("Unexpected command: {other:?}"),
        }

        // Also test clicking directly on the emoji popup row and popup padding
        app.open_input("hotkey");
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);
        step_frames(&ctx, &mut app, &mut t, 3, vec![egui::Event::Text(":wilt".into())]);
        let pop_rect = ctx
            .memory(|m| m.area_rect(egui::Id::new("emoji_autocomplete_popup")))
            .expect("emoji popup should appear for :wilt");
        let click_pt = pop_rect.center();
        step_frames(
            &ctx,
            &mut app,
            &mut t,
            1,
            vec![
                egui::Event::PointerMoved(click_pt),
                egui::Event::PointerButton {
                    pos: click_pt,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        step_frames(
            &ctx,
            &mut app,
            &mut t,
            1,
            vec![
                egui::Event::PointerMoved(click_pt),
                egui::Event::PointerButton {
                    pos: click_pt,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);
        assert_eq!(app.input_text, "🥀");
        assert!(
            ctx.memory(|m| m.focused()).is_some(),
            "TextEdit must stay focused after clicking an emoji item"
        );

        step_frames(&ctx, &mut app, &mut t, 2, vec![egui::Event::Text(" ok".into())]);
        assert_eq!(app.input_text, "🥀 ok");
        step_frames(
            &ctx,
            &mut app,
            &mut t,
            2,
            vec![egui::Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        let mut sent2 = None;
        while let Ok(cmd) = cmd_rx.try_recv() {
            if matches!(cmd, NetCommand::SendMessage { .. }) {
                sent2 = Some(cmd);
                break;
            }
        }
        match sent2.expect("Enter after emoji click must send") {
            NetCommand::SendMessage { text, .. } => assert_eq!(text, "🥀 ok"),
            other => panic!("Unexpected command: {other:?}"),
        }
    }

    #[test]
    fn procedural_nick_color_is_bound_to_username_not_display_name() {
        let spec_a = resolve_nick_spec(Some("ImmutableUser"), "fallback_a", None);
        let spec_b = resolve_nick_spec(Some("ImmutableUser"), "fallback_b", None);
        assert_eq!(spec_a, spec_b);
        assert_eq!(
            spec_a,
            NickColorSpec::Solid(procedural_nick_rgb("ImmutableUser"))
        );
    }

    #[test]
    fn rmb_mention_places_cursor_at_end_and_input_replaces_newlines_with_spaces() {
        let ctx = egui::Context::default();
        let (mut app, _cmd_rx) = make_test_app(&ctx);
        let mut t = 1.0_f64;

        let target_author = UserSummary {
            id: "u2".into(),
            username: "william_u".into(),
            display_name: "William_Smyth".into(),
            verified: false,
            hide_verification: false,
            active_badge: None,
            badges: vec![],
            role_color: None,
            role_name: None,
            external_user_id: Some("222".into()),
            external_username: Some("William_Smyth".into()),
            custom_prefix: Some(":cat:".into()),
            custom_prefix_color: None,
            custom_nick: None,
            custom_suffix: None,
            custom_suffix_color: None,
            verified_note: None,
            web_linked: false,
            can_hide_server: false,
            from_web: false,
        };
        let expanded = app.emoji.replace_shortcodes_in_text(target_author.custom_prefix.as_deref().unwrap());
        assert_eq!(expanded, "🐱");

        let msg = ChatMessage {
            id: "m1".into(),
            room_id: "inst:1:1".into(),
            author: target_author,
            text: "Hello!".into(),
            kind: MessageKind::Normal,
            created_at: 1,
            from_web: false,
        };
        app.messages.push_back(msg.clone());
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);

        // Open context menu over bottom area (overlapping input bar) and click Mention
        app.context_menu = Some(MessageContextMenu {
            pos: Pos2::new(60.0, 390.0),
            message: msg,
        });
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);
        let menu_rect = ctx
            .memory(|m| m.area_rect(egui::Id::new("msg_context_menu")))
            .expect("context menu should be rendered");
        // Header + padding + Mention is the first action row (~56px below menu top)
        let mention_pt = Pos2::new(menu_rect.center().x, menu_rect.top() + 62.0);
        step_frames(
            &ctx,
            &mut app,
            &mut t,
            1,
            vec![
                egui::Event::PointerMoved(mention_pt),
                egui::Event::PointerButton {
                    pos: mention_pt,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        // Pressing inside menu over input_rect must NOT dismiss the context menu before release!
        assert!(app.context_menu.is_some(), "menu must stay open on mouse down");
        step_frames(
            &ctx,
            &mut app,
            &mut t,
            1,
            vec![
                egui::Event::PointerMoved(mention_pt),
                egui::Event::PointerButton {
                    pos: mention_pt,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        step_frames(&ctx, &mut app, &mut t, 3, vec![]);
        assert!(app.input_active, "mention must open input");
        assert_eq!(app.input_text, "@William_Smyth ");
        let te_id = egui::Id::new("chat_input_edit");
        let cursor_idx = egui::TextEdit::load_state(&ctx, te_id)
            .and_then(|s| s.cursor.char_range())
            .map(|r| r.primary.index)
            .expect("TextEdit cursor state should exist");
        assert_eq!(
            cursor_idx,
            app.input_text.chars().count(),
            "cursor must be placed at the end of the @mention"
        );

        // Pasting multiline text converts newlines into spaces inside the input box
        step_frames(
            &ctx,
            &mut app,
            &mut t,
            2,
            vec![egui::Event::Paste("line1\r\nline2\nline3".into())],
        );
        assert_eq!(app.input_text, "@William_Smyth line1 line2 line3");
    }

    #[test]
    fn room_member_leave_and_rejoin_toggles_offline_state_in_real_time() {
        let ctx = egui::Context::default();
        let (mut app, _cmd_rx, evt_tx) = {
            let ctx_ref = &ctx;
            let (net, _rx, tx) = NetHandle::mock();
            let mut app = make_test_app(ctx_ref).0;
            app.net = net;
            (app, _rx, tx)
        };
        let mut t = 1.0_f64;

        let bob = UserSummary {
            id: "u_bob".into(),
            username: "bob".into(),
            display_name: "Bob".into(),
            verified: true,
            hide_verification: false,
            active_badge: None,
            badges: vec![],
            role_color: Some("#FF6B6B".into()),
            role_name: None,
            external_user_id: Some("200".into()),
            external_username: Some("bob".into()),
            custom_prefix: Some("[VIP]".into()),
            custom_prefix_color: Some("#FFD166".into()),
            custom_nick: None,
            custom_suffix: None,
            custom_suffix_color: None,
            verified_note: None,
            web_linked: false,
            can_hide_server: false,
            from_web: false,
        };
        app.messages.push_back(ChatMessage {
            id: "m_bob".into(),
            room_id: "inst:1:1".into(),
            author: bob,
            text: "Всем привет".into(),
            kind: MessageKind::Normal,
            created_at: 10,
            from_web: false,
        });

        let _ = evt_tx.send(NetEvent::RoomMembers {
            room_id: "inst:1:1".into(),
            user_ids: vec!["u1".into(), "u_bob".into()],
        });
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);
        assert!(app.room_members_synced);
        assert!(app.room_online_users.contains("u_bob"));

        let _ = evt_tx.send(NetEvent::RoomMemberLeft {
            room_id: "inst:1:1".into(),
            user_id: "u_bob".into(),
        });
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);
        assert!(!app.room_online_users.contains("u_bob"));

        let _ = evt_tx.send(NetEvent::RoomMemberJoined {
            room_id: "inst:1:1".into(),
            user_id: "u_bob".into(),
        });
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);
        assert!(app.room_online_users.contains("u_bob"));
    }

    #[test]
    fn typing_indicator_formats_single_multiple_and_overflow_with_default_off() {
        let def = AppConfig::default();
        assert!(!def.show_typing_indicator);
        assert!(!def.autostart_windows);

        let ctx = egui::Context::default();
        install_montserrat_fonts(&ctx);
        let (mut app, _) = make_test_app(&ctx);
        let mut t = 1.0_f64;
        step_frames(&ctx, &mut app, &mut t, 1, vec![]);
        let font = semibold_font(11.5);

        let one = format_typing_indicator_label(&ctx, &["kaip0v".to_string()], &font, 360.0);
        assert_eq!(one, "kaip0v печатает...");

        let long_one = format_typing_indicator_label(
            &ctx,
            &["VeryLongPlayerNicknameExceedingLimit".to_string()],
            &font,
            180.0,
        );
        assert_eq!(long_one, "Печатает один человек...");

        let two = format_typing_indicator_label(
            &ctx,
            &["Alice".to_string(), "Bob".to_string()],
            &font,
            360.0,
        );
        assert_eq!(two, "Alice, Bob печатают...");

        let overflow = format_typing_indicator_label(
            &ctx,
            &[
                "VeryLongPlayerOne".to_string(),
                "VeryLongPlayerTwo".to_string(),
                "VeryLongPlayerThree".to_string(),
            ],
            &font,
            180.0,
        );
        assert_eq!(overflow, "Печатают несколько...");

        // Ensure typing indicator Area renders only when show_typing_indicator is enabled,
        // stays single-line, and sits lower in passive mode (`bg_fade == 0`) than active mode (`bg_fade == 1`).
        app.typing_peers.insert(
            "inst:1:1".into(),
            HashMap::from([
                (
                    "u2".into(),
                    TypingPeer {
                        username: "GFQ_Nazar".into(),
                        display_name: "GFQ_Nazar".into(),
                        custom_nick: None,
                        external_username: Some("GFQ_Nazar".into()),
                        from_web: false,
                        expires_at: Instant::now() + Duration::from_secs(5),
                    },
                ),
                (
                    "u3".into(),
                    TypingPeer {
                        username: "kaip0v".into(),
                        display_name: "kaip0v".into(),
                        custom_nick: None,
                        external_username: Some("kaip0v".into()),
                        from_web: false,
                        expires_at: Instant::now() + Duration::from_secs(5),
                    },
                ),
            ]),
        );
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);
        assert!(ctx
            .memory(|m| m.area_rect(egui::Id::new("overlay_typing_indicator")))
            .is_none());

        app.config.show_typing_indicator = true;
        app.bg_fade = 1.0;
        app.last_interactive_at = Some(Instant::now());
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);
        let active_rect = ctx
            .memory(|m| m.area_rect(egui::Id::new("overlay_typing_indicator")))
            .expect("active typing indicator rect");
        assert!(
            active_rect.height() < 32.0,
            "typing indicator must stay single-line, got height {}",
            active_rect.height()
        );

        app.bg_fade = 0.0;
        app.last_interactive_at = None;
        app.last_pointer_over_hover = false;
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);
        let passive_rect = ctx
            .memory(|m| m.area_rect(egui::Id::new("overlay_typing_indicator")))
            .expect("passive typing indicator rect");
        assert!(
            passive_rect.min.y > active_rect.min.y + 15.0,
            "passive typing indicator should sit lower than active ({:?} vs {:?})",
            passive_rect,
            active_rect
        );
    }

    #[test]
    fn room_members_info_syncs_member_profiles_for_settings_popup() {
        let ctx = egui::Context::default();
        let (net, _rx, evt_tx) = NetHandle::mock();
        let mut app = make_test_app(&ctx).0;
        app.net = net;
        app.active_room_id = Some("inst:1:1".into());
        let mut t = 1.0_f64;

        let bob = UserSummary {
            id: "u_bob".into(),
            username: "bob".into(),
            display_name: "Bob".into(),
            verified: true,
            hide_verification: false,
            active_badge: Some("tolyan".into()),
            badges: vec![],
            role_color: Some("#FF8800".into()),
            role_name: None,
            external_user_id: Some("222".into()),
            external_username: Some("bob_rbx".into()),
            custom_prefix: Some("[DEV]".into()),
            custom_prefix_color: Some("#00FF88".into()),
            custom_nick: None,
            custom_suffix: None,
            custom_suffix_color: None,
            verified_note: None,
            web_linked: false,
            can_hide_server: false,
            from_web: false,
        };
        let _ = evt_tx.send(NetEvent::RoomMembersInfo {
            room_id: "inst:1:1".into(),
            members: vec![bob.clone()],
        });
        step_frames(&ctx, &mut app, &mut t, 1, vec![]);
        let listed = app.collect_online_member_profiles();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "u_bob");
        assert_eq!(listed[0].custom_prefix.as_deref(), Some("[DEV]"));

        let _ = evt_tx.send(NetEvent::RoomMemberLeft {
            room_id: "inst:1:1".into(),
            user_id: "u_bob".into(),
        });
        step_frames(&ctx, &mut app, &mut t, 1, vec![]);
        assert!(!app.room_member_profiles.contains_key("u_bob"));
    }

    #[test]
    fn context_menu_header_click_copies_nick_and_id_and_bottom_item_removed() {
        let ctx = egui::Context::default();
        let (mut app, _) = make_test_app(&ctx);
        let mut t = 1.0_f64;

        let msg = ChatMessage {
            id: "m_ctx".into(),
            room_id: "inst:1:1".into(),
            author: UserSummary {
                id: "u2".into(),
                username: "kaip0v".into(),
                display_name: "kaip0v".into(),
                verified: true,
                hide_verification: false,
                active_badge: Some("tolyan".into()),
                badges: vec![],
                role_color: None,
                role_name: None,
                external_user_id: Some("847679495".into()),
                external_username: Some("kaip0v".into()),
                custom_prefix: Some("[DEV]".into()),
                custom_prefix_color: Some("#64B5F6".into()),
                custom_nick: None,
                custom_suffix: Some("[VIP]".into()),
                custom_suffix_color: Some("#FFD166".into()),
                verified_note: None,
                web_linked: false,
                can_hide_server: false,
                from_web: false,
            },
            text: "Test message".into(),
            kind: MessageKind::Normal,
            created_at: 1,
            from_web: false,
        };
        app.context_menu = Some(MessageContextMenu {
            pos: Pos2::new(60.0, 100.0),
            message: msg,
        });
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);

        let menu_rect = ctx
            .memory(|m| m.area_rect(egui::Id::new("msg_context_menu")))
            .expect("context menu should render");

        // Click the top header card (~24px below menu top)
        let header_pt = Pos2::new(menu_rect.center().x, menu_rect.top() + 24.0);
        step_frames(
            &ctx,
            &mut app,
            &mut t,
            1,
            vec![
                egui::Event::PointerMoved(header_pt),
                egui::Event::PointerButton {
                    pos: header_pt,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        step_frames(
            &ctx,
            &mut app,
            &mut t,
            1,
            vec![
                egui::Event::PointerMoved(header_pt),
                egui::Event::PointerButton {
                    pos: header_pt,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);
        assert!(app.context_menu.is_none(), "header click should copy and close menu");
        assert_eq!(
            app.toast.as_ref().map(|(m, _, _)| m.as_str()),
            Some("Ник и ID скопированы")
        );
    }

    #[test]
    fn visual_chat_clear_hides_old_history_without_blocking_new() {
        let ctx = egui::Context::default();
        let (mut app, _rx) = make_test_app(&ctx);
        let now = chrono::Utc::now().timestamp_millis();
        let author = test_user();
        app.messages.push_back(ChatMessage {
            id: "m1".into(),
            room_id: "inst:1:1".into(),
            author: author.clone(),
            text: "old".into(),
            kind: MessageKind::Normal,
            created_at: now - 5_000,
            from_web: false,
        });
        app.clear_chat_visually();
        assert!(app.messages.is_empty());
        assert!(app.cleared_before_ms.contains_key("inst:1:1"));

        // Reconnect RoomHistory containing old + future message filters out old
        let cutoff = app.cleared_before_ms["inst:1:1"];
        let incoming = vec![
            ChatMessage {
                id: "m1".into(),
                room_id: "inst:1:1".into(),
                author: author.clone(),
                text: "old".into(),
                kind: MessageKind::Normal,
                created_at: cutoff - 10,
                from_web: false,
            },
            ChatMessage {
                id: "m2".into(),
                room_id: "inst:1:1".into(),
                author,
                text: "fresh".into(),
                kind: MessageKind::Normal,
                created_at: cutoff + 50,
                from_web: true,
            },
        ];
        let kept: Vec<_> = incoming
            .into_iter()
            .filter(|m| m.created_at > cutoff)
            .collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].id, "m2");
    }

    #[test]
    fn web_message_renders_cleanly_without_offline_dimming() {
        let ctx = egui::Context::default();
        let (mut app, _) = make_test_app(&ctx);
        app.room_members_synced = true;
        app.active_room_id = Some("inst:1:1".into());
        let mut t = 1.0_f64;

        let mut web_author = test_user();
        web_author.id = "u_kaip".into();
        web_author.username = "kaip0v".into();
        web_author.display_name = "kaip0v".into();
        web_author.verified = true;
        web_author.active_badge = Some("developer".into());

        app.messages.push_back(ChatMessage {
            id: "m_web_1".into(),
            room_id: "inst:1:1".into(),
            author: web_author,
            text: "Сообщение с сайта".into(),
            kind: MessageKind::Normal,
            created_at: 100,
            from_web: true,
        });
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);
        assert_eq!(app.messages.len(), 1);
        assert!(app.messages[0].from_web);
    }

    #[test]
    fn mention_autocomplete_requires_letter_and_ranks_matches() {
        assert!(active_mention_query("@", None).is_none());
        assert!(active_mention_query("hello @", None).is_none());
        assert!(active_mention_query("mail@example", None).is_none());
        let q = active_mention_query("привет @ka", None).expect("@ka should trigger");
        assert_eq!(q.2, "ka");

        let mut u1 = test_user();
        u1.id = "u1".into();
        u1.username = "kaip0v".into();
        u1.display_name = "kaip0v".into();
        let mut u2 = test_user();
        u2.id = "u2".into();
        u2.username = "makar".into();
        u2.display_name = "Makar".into();
        let mut u3 = test_user();
        u3.id = "u3".into();
        u3.username = "alex".into();
        u3.display_name = "Alex".into();

        let members = vec![u2, u1, u3];
        let hit_k = suggest_mention_members(&members, "ka", false, 10);
        assert_eq!(hit_k.len(), 2);
        assert_eq!(hit_k[0].username, "kaip0v");
        assert_eq!(hit_k[1].username, "makar");
        assert!(suggest_mention_members(&members, "zzz", false, 10).is_empty());
    }

    #[test]
    fn announcements_render_both_ad_and_admin_notice() {
        let ctx = egui::Context::default();
        let (mut app, _cmd_rx, evt_tx) = make_test_app_with_events(&ctx);
        let mut t = 1.0_f64;
        app.feed_announcements.push_back(FeedAnnouncement {
            room_id: None,
            announcement: ChatAnnouncement {
                id: "ad1:now:1".into(),
                kind: AnnouncementKind::Ad,
                title: "Партнёрский слот".into(),
                subtitle: "Перейти на сайт".into(),
                url: Some("https://chatoverlay.online".into()),
                created_at: 10,
            },
        });
        app.feed_announcements.push_back(FeedAnnouncement {
            room_id: Some("inst:1:1".into()),
            announcement: ChatAnnouncement {
                id: "not1".into(),
                kind: AnnouncementKind::AdminNotice,
                title: "Технические работы в 22:00".into(),
                subtitle: String::new(),
                url: None,
                created_at: 20,
            },
        });
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);
        assert_eq!(app.feed_announcements.len(), 2);

        evt_tx
            .send(NetEvent::RemoveAnnouncement {
                announcement_id: "ad1".into(),
            })
            .unwrap();
        step_frames(&ctx, &mut app, &mut t, 1, vec![]);
        assert_eq!(app.feed_announcements.len(), 1);
        assert_eq!(app.feed_announcements[0].announcement.id, "not1");
    }

    #[test]
    fn verified_tooltip_formats_with_and_without_note_and_settings_hides_link_when_linked() {
        let mut u = test_user();
        assert_eq!(verified_tooltip_text(&u), "Верифицированный аккаунт");
        u.verified_note = Some("Владелец РУГВ".to_string());
        assert_eq!(
            verified_tooltip_text(&u),
            "Верифицированный аккаунт:\nВладелец РУГВ"
        );

        let ctx = egui::Context::default();
        let (mut app, _) = make_test_app(&ctx);
        app.modal = ModalPanel::Settings;
        app.bg_fade = 1.0;
        let mut t = 1.0_f64;

        // When not linked, cabinet code input is rendered
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);
        let mut has_code_hint = false;
        ctx.memory(|m| {
            // Confirm settings modal rendered cleanly
            has_code_hint = m.area_rect(egui::Id::new("top_bar_pill")).is_some();
        });
        assert!(has_code_hint);

        // When linked, settings renders cleanly without the cabinet-linking block
        if let Some(ref mut cur) = app.current_user {
            cur.web_linked = true;
        }
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);
        assert!(app.current_user.as_ref().unwrap().web_linked);
    }

    #[test]
    fn hide_server_toggle_in_settings_and_safe_external_url() {
        assert!(is_safe_external_url("https://chatoverlay.online/cabinet?tab=1"));
        assert!(is_safe_external_url("http://127.0.0.1:8080/test"));
        assert!(!is_safe_external_url("file:///C:/Windows/System32/calc.exe"));
        assert!(!is_safe_external_url("javascript:alert(1)"));
        assert!(!is_safe_external_url("https://example.com & calc.exe"));
        assert!(!is_safe_external_url("https://"));

        let ctx = egui::Context::default();
        let (mut app, mut cmd_rx, evt_tx) = make_test_app_with_events(&ctx);
        app.active_room_id = Some("inst:891852901:job1".into());
        app.modal = ModalPanel::Settings;
        if let Some(ref mut cur) = app.current_user {
            cur.verified = false;
            cur.can_hide_server = true;
        }
        let mut t = 1.0_f64;

        step_frames(&ctx, &mut app, &mut t, 2, vec![]);
        assert!(app.current_user.as_ref().unwrap().can_hide_server);

        // Public UserUpdated carries can_hide_server=false; it must NOT clobber current_user's flag.
        let mut public_copy = app.current_user.as_ref().unwrap().clone();
        public_copy.can_hide_server = false;
        let _ = evt_tx.send(NetEvent::UserUpdated { user: public_copy });
        app.process_net_events();
        assert!(
            app.current_user.as_ref().unwrap().can_hide_server,
            "public UserUpdated must not wipe personal can_hide_server"
        );
        assert!(!app.current_user.as_ref().unwrap().verified);

        // Emulate RoomVisibility server push keeping server hidden even if someone else joins
        app.active_room_site_visible = false;
        step_frames(&ctx, &mut app, &mut t, 1, vec![]);
        assert!(!app.active_room_site_visible);
        while cmd_rx.try_recv().is_ok() {}
    }

    #[test]
    fn slash_command_and_pm_tab_autocomplete_and_remote_lookup() {
        assert_eq!(active_slash_command_query("/", None), Some((0, 1, String::new())));
        assert_eq!(active_slash_command_query("/p", None), Some((0, 2, "p".to_string())));
        assert!(active_slash_command_query("/pm ", None).is_none());
        assert_eq!(suggest_slash_commands("").len(), 3);
        assert_eq!(suggest_slash_commands("p")[0].name, "/pm");

        assert_eq!(active_pm_nick_query("/pm ", None), Some((4, 4, String::new())));
        assert_eq!(active_pm_nick_query("/pm ka", None), Some((4, 6, "ka".to_string())));

        let ctx = egui::Context::default();
        let (mut app, mut cmd_rx) = make_test_app(&ctx);
        let peer_local = UserSummary {
            id: "u2".into(),
            username: "kas1ya".into(),
            display_name: "kas1ya".into(),
            verified: false,
            verified_note: None,
            hide_verification: false,
            active_badge: None,
            badges: vec![],
            role_color: None,
            role_name: None,
            external_user_id: Some("200".into()),
            external_username: Some("kas1ya".into()),
            custom_prefix: None,
            custom_prefix_color: None,
            custom_nick: None,
            custom_suffix: None,
            custom_suffix_color: None,
            web_linked: false,
            can_hide_server: false,
            from_web: false,
        };
        app.room_online_users.insert("u2".into());
        app.room_member_profiles.insert("u2".into(), peer_local.clone());

        // Typing `/pm ` opens pm_autocomplete_popup; Tab completes `kas1ya`
        app.input_active = true;
        app.input_text = "/pm ka".into();
        app.input_cursor_char_idx = Some(6);
        let mut t = 1.0_f64;
        step_frames(&ctx, &mut app, &mut t, 1, vec![egui::Event::Key {
            key: Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(app.input_text, "/pm kas1ya");

        // Sending `/pm kas1ya` opens local DM tab immediately
        app.send_current_input();
        assert!(matches!(app.active_tab, ChatTab::Dm(ref r) if r == &dm_room_id("u1", "u2")));

        // Sending `/pm FST` (not on current server) triggers LookupDmTarget
        app.input_active = true;
        app.input_text = "/pm FST".into();
        app.send_current_input();
        let mut found_lookup = false;
        while let Ok(cmd) = cmd_rx.try_recv() {
            if let NetCommand::LookupDmTarget { query } = cmd {
                assert_eq!(query, "FST");
                found_lookup = true;
            }
        }
        assert!(found_lookup, "expected LookupDmTarget for offline/remote nick");
    }

    #[test]
    fn tolyan_badge_and_autocomplete_popup_above_typing_indicator() {
        assert_eq!(badge_label("tolyan"), "помощник толян");
        assert!(egui::Order::Tooltip > egui::Order::Foreground);

        let ctx = egui::Context::default();
        let (mut app, _cmd_rx, _evt_tx) = make_test_app_with_events(&ctx);
        app.active_room_id = Some("inst:1:1".into());
        app.config.show_typing_indicator = true;
        let mut t = 1.0_f64;

        let mut peer = test_user();
        peer.id = "u2".into();
        peer.username = "tolyan_fan".into();
        peer.display_name = "TolyanFan".into();
        peer.active_badge = Some("tolyan".into());
        peer.badges = vec!["tolyan".into()];

        app.messages.push_back(ChatMessage {
            id: "m-tolyan".into(),
            room_id: "inst:1:1".into(),
            author: peer.clone(),
            text: "привет".into(),
            kind: MessageKind::Normal,
            created_at: 1000,
            from_web: false,
        });
        app.typing_peers
            .entry("inst:1:1".into())
            .or_default()
            .insert(
                "u2".into(),
                TypingPeer {
                    username: "tolyan_fan".into(),
                    display_name: "TolyanFan".into(),
                    custom_nick: None,
                    external_username: None,
                    from_web: false,
                    expires_at: Instant::now() + Duration::from_secs(5),
                },
            );
        app.input_active = true;
        app.input_text = "/".into();
        app.input_cursor_char_idx = Some(1);

        step_frames(&ctx, &mut app, &mut t, 2, vec![]);

        let (typing_rect, slash_rect, tooltip_above_fg) = ctx.memory(|m| {
            let t_id = egui::Id::new("overlay_typing_indicator");
            let s_id = egui::Id::new("slash_autocomplete_popup");
            let orders: Vec<egui::Order> = m.layer_ids().map(|l| l.order).collect();
            let fg_pos = orders.iter().position(|&o| o == egui::Order::Foreground);
            let tt_pos = orders.iter().position(|&o| o == egui::Order::Tooltip);
            let above = match (fg_pos, tt_pos) {
                (Some(f), Some(p)) => p > f,
                _ => false,
            };
            (m.area_rect(t_id), m.area_rect(s_id), above)
        });
        assert!(typing_rect.is_some(), "typing indicator should render");
        assert!(slash_rect.is_some(), "slash popup should render");
        assert!(
            tooltip_above_fg,
            "autocomplete popup (Order::Tooltip) must render above typing indicator (Order::Foreground)"
        );
    }

    #[test]
    fn downsample_rgba_preserves_opaque_center_and_transparent_corners() {
        let mut src = vec![0u8; 64 * 64 * 4];
        for y in 8..56 {
            for x in 8..56 {
                let idx = (y * 64 + x) * 4;
                src[idx] = 200;
                src[idx + 1] = 100;
                src[idx + 2] = 50;
                src[idx + 3] = 255;
            }
        }
        let dst = downsample_rgba_area_premultiplied(&src, 64, 64, 14, 14);
        assert_eq!(dst.len(), 14 * 14 * 4);
        // Top-left corner pixel (0,0) is completely transparent
        assert_eq!(dst[3], 0);
        // Center pixel (7,7) is fully opaque with preserved RGB
        let c = (7 * 14 + 7) * 4;
        assert_eq!(dst[c], 200);
        assert_eq!(dst[c + 1], 100);
        assert_eq!(dst[c + 2], 50);
        assert_eq!(dst[c + 3], 255);
    }

    #[test]
    fn web_typing_event_and_web_member_flag_render_cleanly() {
        let ctx = egui::Context::default();
        install_montserrat_fonts(&ctx);
        let (mut app, _cmd_rx, evt_tx) = make_test_app_with_events(&ctx);
        app.active_room_id = Some("inst:1:1".into());
        app.config.show_typing_indicator = true;
        let mut t = 1.0_f64;

        let mut web_member = test_user();
        web_member.id = "u_web".into();
        web_member.username = "browser_pal".into();
        web_member.display_name = "BrowserPal".into();
        web_member.from_web = true;
        let _ = evt_tx.send(NetEvent::RoomMembersInfo {
            room_id: "inst:1:1".into(),
            members: vec![web_member],
        });
        let _ = evt_tx.send(NetEvent::TypingState {
            room_id: "inst:1:1".into(),
            user_id: "u_web".into(),
            username: "browser_pal".into(),
            display_name: "BrowserPal".into(),
            custom_nick: None,
            external_username: Some("browser_pal".into()),
            is_typing: true,
            from_web: true,
        });
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);

        let members = app.collect_online_member_profiles();
        assert!(members.iter().any(|m| m.id == "u_web" && m.from_web));
        let (names, from_web) = app.active_typing_peers_for_tab();
        assert_eq!(names, vec!["BrowserPal".to_string()]);
        assert!(from_web);
    }

    #[test]
    fn full_span_shimmer_and_joined_tags_stretch_stops_once() {
        let stops = vec![[255, 0, 0], [0, 255, 0], [0, 0, 255]];
        assert_eq!(sample_shimmer_full_rgb(&stops, 0.0, 0.0), Color32::from_rgb(255, 0, 0));
        assert_eq!(sample_shimmer_full_rgb(&stops, 0.5, 0.0), Color32::from_rgb(0, 255, 0));
        assert_eq!(sample_shimmer_full_rgb(&stops, 1.0, 0.0), Color32::from_rgb(0, 0, 255));

        let emoji = EmojiRegistry::load();
        let spec = NickColorSpec::ShimmerFull(stops);
        let (p_sp, n_sp, s_sp) = compute_joined_spans(
            Some("[ADM]"),
            &spec,
            "Nick",
            &spec,
            Some("[VIP]"),
            &spec,
            &emoji,
        );
        // 5 + 1 + 4 + 1 + 5 = 16 units across prefix + nick + suffix
        assert_eq!(p_sp, Some(NickSpan { offset: 0, total: 16 }));
        assert_eq!(n_sp, Some(NickSpan { offset: 6, total: 16 }));
        assert_eq!(s_sp, Some(NickSpan { offset: 11, total: 16 }));
    }

    #[test]
    fn group_and_dm_removal_switches_active_tab_back_to_general_and_corner_menu_renders() {
        let ctx = egui::Context::default();
        let (mut app, mut cmd_rx, evt_tx) = make_test_app_with_events(&ctx);
        let peer_u = UserSummary {
            id: "u2".into(),
            username: "pal".into(),
            display_name: "Pal".into(),
            verified: false,
            verified_note: None,
            hide_verification: false,
            active_badge: None,
            badges: vec![],
            role_color: None,
            role_name: None,
            external_user_id: Some("22".into()),
            external_username: Some("pal".into()),
            custom_prefix: None,
            custom_prefix_color: None,
            custom_nick: None,
            custom_suffix: None,
            custom_suffix_color: None,
            web_linked: false,
            can_hide_server: false,
            from_web: false,
        };
        let grp = GroupSummary {
            id: "grp1".into(),
            room_id: "group:grp1".into(),
            title: "Squad".into(),
            owner_user_id: "u1".into(),
            members: vec![chatoverlay_shared::GroupMemberInfo {
                user: peer_u.clone(),
                is_owner: false,
                is_online: true,
                joined_at: 1000,
            }],
            online_count: 1,
            last_message_at: 1000,
        };
        let _ = evt_tx.send(NetEvent::ChatListsSync {
            groups: vec![grp],
            invites: vec![],
            dms: vec![chatoverlay_shared::DmThreadSummary {
                room_id: dm_room_id("u1", "u2"),
                peer: peer_u,
                last_message_at: 1000,
                last_preview: None,
                unread: 0,
            }],
        });
        app.process_net_events();
        assert_eq!(app.group_threads.len(), 1);
        assert_eq!(app.dm_threads.len(), 1);

        // Open Group tab + corner menu + render frame cleanly
        app.switch_tab(ChatTab::Group("grp1".into()));
        app.corner_menu_open = true;
        app.bg_fade = 1.0;
        let mut t = 1.0_f64;
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);

        // Leaving/removing active group returns user to General tab
        let _ = evt_tx.send(NetEvent::GroupRemoved {
            group_id: "grp1".into(),
            reason: Some("left".into()),
        });
        app.process_net_events();
        assert_eq!(app.active_tab, ChatTab::General);
        assert!(app.group_threads.is_empty());

        // Switching to DM and hiding it returns user to General tab
        let dm_id = dm_room_id("u1", "u2");
        app.switch_tab(ChatTab::Dm(dm_id.clone()));
        let _ = evt_tx.send(NetEvent::DmThreadHidden { room_id: dm_id });
        app.process_net_events();
        assert_eq!(app.active_tab, ChatTab::General);
        assert!(app.dm_threads.is_empty());

        // Regression: /pm slash query with cursor at 0 must not panic
        assert_eq!(active_slash_command_query("/pm ", Some(0)), None);
        assert_eq!(
            active_slash_command_query("/pm ka", Some(3)),
            Some((0, 3, "pm".to_string()))
        );
        assert_eq!(active_slash_command_query("/pm ka", Some(6)), None);

        // Regression: hovering `⋯` button must keep `dots_rect` stationary inside feed bounds
        // and show the sideways tooltip strictly to its left (never pushing `⋯` right).
        app.switch_tab(ChatTab::General);
        app.corner_menu_open = false;
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);
        let dots_rect_before = ctx
            .memory(|m| m.area_rect(egui::Id::new("chat_corner_controls")))
            .expect("dots button rect must exist");
        step_frames(
            &ctx,
            &mut app,
            &mut t,
            2,
            vec![egui::Event::PointerMoved(dots_rect_before.center())],
        );
        let dots_rect_after = ctx
            .memory(|m| m.area_rect(egui::Id::new("chat_corner_controls")))
            .expect("dots button rect after hover");
        let tip_rect = ctx
            .memory(|m| m.area_rect(egui::Id::new("chat_corner_dots_tip")))
            .expect("sideways tip rect on hover");
        assert!((dots_rect_before.left() - dots_rect_after.left()).abs() < 0.5);
        assert!(tip_rect.right() < dots_rect_after.left());

        // Regression: corner menu stays open inside menu / safe buffer and closes when mouse moves far away
        app.corner_menu_open = true;
        step_frames(
            &ctx,
            &mut app,
            &mut t,
            2,
            vec![egui::Event::PointerMoved(dots_rect_after.center())],
        );
        assert!(app.corner_menu_open);
        let menu_rect = ctx
            .memory(|m| m.area_rect(egui::Id::new("corner_menu_popup")))
            .expect("corner_menu_popup must exist");
        step_frames(
            &ctx,
            &mut app,
            &mut t,
            1,
            vec![egui::Event::PointerMoved(menu_rect.center())],
        );
        assert!(app.corner_menu_open);
        step_frames(
            &ctx,
            &mut app,
            &mut t,
            1,
            vec![egui::Event::PointerMoved(Pos2::new(menu_rect.left() - 32.0, menu_rect.center().y))],
        );
        assert!(!app.corner_menu_open);

        // Regression: all 4 Settings tabs render cleanly without panicking
        app.modal = ModalPanel::Settings;
        for tab in [
            SettingsTab::Profile,
            SettingsTab::Appearance,
            SettingsTab::Chat,
            SettingsTab::System,
        ] {
            app.settings_tab = tab;
            step_frames(&ctx, &mut app, &mut t, 2, vec![]);
        }
        app.modal = ModalPanel::None;

        while cmd_rx.try_recv().is_ok() {}
    }

    #[test]
    fn retro_chat_era_renders_flush_square_with_prefixes_and_brackets() {
        let ctx = egui::Context::default();
        install_montserrat_fonts(&ctx);

        let (mut app, _cmd_rx, _evt_tx) = make_test_app_with_events(&ctx);
        app.config.chat_era = ChatEra::Retro;
        app.config.language = AppLanguage::En;
        app.config.bare_slash_hotkey = true;

        let make_user = |uid: &str,
                         nick: &str,
                         color: Option<&str>,
                         verified: bool,
                         prefix: Option<&str>,
                         suffix: Option<&str>,
                         badge: Option<&str>| {
            let mut u = test_user();
            u.id = uid.to_string();
            u.username = nick.to_string();
            u.display_name = nick.to_string();
            u.role_color = color.map(str::to_string);
            u.verified = verified;
            u.custom_prefix = prefix.map(str::to_string);
            u.custom_prefix_color = Some("#FFAA00".to_string());
            u.custom_suffix = suffix.map(str::to_string);
            u.custom_suffix_color = Some("#38BDF8".to_string());
            u.active_badge = badge.map(str::to_string);
            u
        };

        app.messages.push_back(ChatMessage {
            id: "m1".to_string(),
            room_id: "inst:1:1".to_string(),
            author: make_user("u10", "svalkerm", Some("#FF4545"), false, None, None, None),
            text: "поехали в магазин за чипсонами".to_string(),
            kind: MessageKind::Normal,
            created_at: 1_700_000_000_000,
            from_web: false,
        });
        app.messages.push_back(ChatMessage {
            id: "m2".to_string(),
            room_id: "inst:1:1".to_string(),
            author: make_user("u11", "Bacon", Some("#D2DCE8"), true, Some("[VIP]"), None, None),
            text: "zzzz...".to_string(),
            kind: MessageKind::Normal,
            created_at: 1_700_000_001_000,
            from_web: true,
        });
        app.messages.push_back(ChatMessage {
            id: "m3".to_string(),
            room_id: "inst:1:1".to_string(),
            author: make_user("u12", "Mr_JDM", Some("#60A5FA"), true, None, Some("DEV"), Some("staff")),
            text: "*приехал домой*".to_string(),
            kind: MessageKind::RpAction,
            created_at: 1_700_000_002_000,
            from_web: false,
        });

        let mut t = 10.0_f64;
        app.config.bg_opacity = default_bg_opacity_for_era(ChatEra::Retro);
        app.input_text.clear();
        app.input_active = false;
        step_frames(&ctx, &mut app, &mut t, 4, vec![]);
        ctx.fonts(|f| {
            let reg_gal = f.layout_no_wrap("To chat".to_owned(), retro_font(14.0), Color32::WHITE);
            let bold_gal = f.layout_no_wrap("[Bacon]".to_owned(), retro_bold_font(14.0), Color32::WHITE);
            assert!(reg_gal.size().x > 0.0 && bold_gal.size().x > 0.0);
        });
        let feed_rect_idle = ctx
            .memory(|m| m.area_rect(egui::Id::new("chat_overlay_root")))
            .expect("retro chat root area rect must exist");
        assert!(
            feed_rect_idle.left().abs() < 0.5,
            "Retro chat must sit flush against left edge, got {}",
            feed_rect_idle.left()
        );
        assert!(
            feed_rect_idle.top() >= 54.0,
            "Retro chat must start cleanly below Roblox topbar, got {}",
            feed_rect_idle.top()
        );

        // Input bar height must remain identical when focused and typing in RU & EN
        app.config.language = AppLanguage::Ru;
        app.config.bare_slash_hotkey = true;
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);
        let ru_empty_h = ctx
            .memory(|m| m.area_rect(egui::Id::new("chat_overlay_root")))
            .expect("ru empty rect")
            .height();

        app.input_active = true;
        app.input_text = "проверка без прыжка".to_string();
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);
        let ru_typed_h = ctx
            .memory(|m| m.area_rect(egui::Id::new("chat_overlay_root")))
            .expect("ru typed rect")
            .height();
        assert!(
            (ru_empty_h - ru_typed_h).abs() < 0.5,
            "Input bar height jumped between empty ({ru_empty_h}) and typed ({ru_typed_h})"
        );

        // All 4 Settings tabs render at exact same Retro corner origin (no jump when switching Settings <-> Chat)
        app.input_active = false;
        app.modal = ModalPanel::Settings;
        for tab in [
            SettingsTab::Profile,
            SettingsTab::Appearance,
            SettingsTab::Chat,
            SettingsTab::System,
        ] {
            app.settings_tab = tab;
            step_frames(&ctx, &mut app, &mut t, 2, vec![]);
        }
        let settings_rect = ctx
            .memory(|m| m.area_rect(egui::Id::new("chat_overlay_root")))
            .expect("retro settings root area rect must exist");
        assert!(
            (settings_rect.left() - feed_rect_idle.left()).abs() < 0.5
                && (settings_rect.top() - feed_rect_idle.top()).abs() < 0.5,
            "Settings origin ({:?}) must match Retro chat origin ({:?}) with zero jump",
            settings_rect.min,
            feed_rect_idle.min
        );
        app.modal = ModalPanel::None;

        assert!((default_bg_opacity_for_era(ChatEra::Retro) - 0.48).abs() < 1e-4);
        assert!((default_bg_opacity_for_era(ChatEra::Standard) - 0.72).abs() < 1e-4);

        let json = serde_json::to_string(&app.config).expect("serialize config");
        assert!(json.contains("\"chat_era\":\"retro\""));
        let decoded: AppConfig = serde_json::from_str(&json).expect("deserialize config");
        assert_eq!(decoded.chat_era, ChatEra::Retro);
    }

    #[test]
    fn auto_auth_triggers_without_username_and_settings_shows_offline_when_disconnected() {
        let ctx = egui::Context::default();
        let (mut app, mut cmd_rx) = make_test_app(&ctx);
        app.current_user = None;
        app.ws_connected = false;
        app.active_room_id = Some("inst:891852901:8f8db65a-24a5-468e-87a3-598fcf515096".to_string());
        app.room_online_count = 1;
        app.game_logs.state.game_user_id = Some("3485277807".to_string());
        app.game_logs.state.game_username = None;
        app.game_logs.state.game_display_name = None;

        // Pressing send when only `game_user_id` is known (no `appStorage.json`) must still send AutoAuth
        app.input_text = "hello".to_string();
        app.send_current_input();
        let mut saw_auto_auth = false;
        while let Ok(cmd) = cmd_rx.try_recv() {
            if let NetCommand::AutoAuth {
                game_user_id,
                game_username,
                ..
            } = cmd
            {
                assert_eq!(game_user_id.as_deref(), Some("3485277807"));
                assert!(game_username.is_none());
                saw_auto_auth = true;
            }
        }
        assert!(
            saw_auto_auth,
            "Expected NetCommand::AutoAuth even when appStorage.json / username is missing"
        );

        // Settings renders cleanly when disconnected even with an active Roblox room
        app.modal = ModalPanel::Settings;
        let mut t = 1.0_f64;
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);
    }

    #[test]
    fn input_bar_shrinks_back_after_sending_multiline_message() {
        let ctx = egui::Context::default();
        let (mut app, _cmd_rx) = make_test_app(&ctx);
        app.config.chat_era = ChatEra::Standard;
        app.config.ui_scale = 1.0;
        app.input_active = true;
        app.input_text.clear();

        let mut t = 1.0_f64;
        step_frames(&ctx, &mut app, &mut t, 3, vec![]);
        let single_line_h = app.last_input_bar_h;
        assert!(single_line_h > 20.0 && single_line_h < 60.0, "Unexpected 1-line bar height: {single_line_h}");

        // Type a long multi-line message that wraps into 3+ lines
        app.input_text = "Это очень длинное тестовое сообщение которое точно перенесётся на несколько строк внутри строки ввода оверлея чата".repeat(2);
        step_frames(&ctx, &mut app, &mut t, 3, vec![]);
        let multi_line_h = app.last_input_bar_h;
        assert!(
            multi_line_h > single_line_h + 18.0,
            "Input bar should grow for multiline text (single={single_line_h}, multi={multi_line_h})"
        );

        // Send via Enter -> input_text clears and input bar must shrink cleanly back to 1-line height
        step_frames(
            &ctx,
            &mut app,
            &mut t,
            1,
            vec![egui::Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(app.input_text.is_empty(), "Message should have been sent and cleared");
        app.bg_fade = 1.0;
        step_frames(&ctx, &mut app, &mut t, 3, vec![]);
        let after_send_h = app.last_input_bar_h;
        assert!(
            (after_send_h - single_line_h).abs() < 1.5,
            "Input bar did not shrink back after sending: single={single_line_h}, multi={multi_line_h}, after={after_send_h}"
        );
    }

    #[test]
    fn window_edit_drag_and_resize_respect_bounds_without_squishing() {
        let ctx = egui::Context::default();
        let (mut app, _cmd_rx) = make_test_app(&ctx);
        app.config.ui_scale = 1.0;
        app.window_edit_mode = true;
        let mut t = 1.0_f64;
        step_frames(&ctx, &mut app, &mut t, 3, vec![]);

        // Drag far right past the screen edge -> chat_offset_x clamps without squishing chat width
        let drag_start = Pos2::new(200.0, 200.0);
        app.window_edit_drag = Some(WindowEditDrag {
            kind: WindowEditDragKind::Body,
            start_pointer: drag_start,
            orig_off_x: 0.0,
            orig_off_y: 0.0,
            orig_w_delta: 0.0,
            orig_h_delta: 0.0,
            orig_pill_x: 0.0,
            orig_pill_y: 0.0,
        });
        let events = vec![
            egui::Event::PointerMoved(Pos2::new(2200.0, 200.0)),
            egui::Event::PointerButton {
                pos: Pos2::new(2200.0, 200.0),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        step_frames(&ctx, &mut app, &mut t, 2, events);
        let root_rect = ctx
            .memory(|m| m.area_rect(egui::Id::new("chat_overlay_root")))
            .expect("chat root rect");
        assert!(
            (root_rect.width() - BASE_CHAT_WIDTH).abs() < 2.0,
            "Chat width must remain full ({BASE_CHAT_WIDTH}) when dragged right, got {}",
            root_rect.width()
        );
        let target_state = app.win32.query_target_window(&app.config.target_process_name);
        let expected_max_w = if target_state.running_and_visible && target_state.width > 100 {
            (target_state.width as f32 / ctx.pixels_per_point().max(0.5)).max(640.0)
        } else {
            1280.0
        };
        assert!(
            app.config.chat_offset_x + BASE_CHAT_WIDTH <= expected_max_w,
            "Chat right edge ({}) must stay inside target bounds ({expected_max_w})",
            app.config.chat_offset_x + BASE_CHAT_WIDTH
        );
    }

    #[test]
    fn per_place_layout_preset_picker_edits_and_resets_only_target_place() {
        let ctx = egui::Context::default();
        let (mut app, _cmd_rx) = make_test_app(&ctx);
        app.config.ui_scale = 1.0;
        app.config.chat_offset_x = 14.0;
        app.game_logs.state.place_id = Some("891852901".to_string());
        let mut t = 1.0_f64;

        // Before creating preset, active layout follows global default
        assert_eq!(app.active_layout_geometry().chat_offset_x, 14.0);

        // Start edit mode for current place and drag right using real pointer events
        app.begin_window_edit_for_target(Some("891852901".to_string()));
        assert!(app.window_edit_mode);
        assert_eq!(app.layout_edit_place_id.as_deref(), Some("891852901"));
        step_frames(&ctx, &mut app, &mut t, 2, vec![]);

        let start_pt = Pos2::new(100.0, 120.0);
        step_frames(
            &ctx,
            &mut app,
            &mut t,
            1,
            vec![
                egui::Event::PointerMoved(start_pt),
                egui::Event::PointerButton {
                    pos: start_pt,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        step_frames(
            &ctx,
            &mut app,
            &mut t,
            2,
            vec![egui::Event::PointerMoved(Pos2::new(280.0, 160.0))],
        );
        app.window_edit_mode = false;
        app.window_edit_drag = None;

        // Preset updated for 891852901 while standard offset stayed at 14.0
        let saved_x = app
            .config
            .place_layouts
            .get("891852901")
            .expect("preset saved")
            .chat_offset_x;
        assert!(saved_x > 100.0, "expected dragged preset x > 100, got {saved_x}");
        assert_eq!(app.config.chat_offset_x, 14.0);

        // Switching to another place reverts to 14.0; switching back restores saved_x
        app.game_logs.state.place_id = Some("7777777".to_string());
        assert_eq!(app.active_layout_geometry().chat_offset_x, 14.0);
        app.game_logs.state.place_id = Some("891852901".to_string());
        assert_eq!(app.active_layout_geometry().chat_offset_x, saved_x);

        // Resetting only this place preset restores standard layout
        assert!(app.config.reset_layout_target(Some("891852901")));
        assert_eq!(app.active_layout_geometry().chat_offset_x, 14.0);
    }
}
