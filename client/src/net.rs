use crate::config::{
    clear_session_credentials_for, embedded_build_code, embedded_update_pubkey,
    save_session_credentials_for,
};
use crate::updater::{
    apply_self_update_and_relaunch, check_latest_manifest_with_github_fallback,
    download_and_verify_update, CURRENT_VERSION,
};
use chatoverlay_shared::{
    decode_server_packet, encode_client_packet, AdminBanRequest, AdminReportView, ApiErrorResponse,
    AuthResponse, AutoAuthRequest, ChatAnnouncement, ChatMessage, ClientPacket, DmThreadSummary,
    GroupInviteInfo, GroupSummary, RefreshRequest, ServerPacket, UpdateManifest, UserSummary,
    PROTOCOL_VERSION,
};
use futures_util::{SinkExt, StreamExt};
use std::sync::mpsc as std_mpsc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

#[derive(serde::Deserialize)]
struct RobloxUserLookup {
    #[serde(default)]
    name: Option<String>,
    #[serde(default, rename = "displayName")]
    display_name: Option<String>,
}

async fn resolve_roblox_names_fallback(
    http: &reqwest::Client,
    user_id: &str,
) -> Option<(Option<String>, Option<String>)> {
    let clean = user_id.trim();
    if clean.is_empty() || clean.len() > 32 || !clean.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let url = format!("https://users.roblox.com/v1/users/{clean}");
    let resp = http
        .get(url)
        .timeout(Duration::from_millis(2500))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let parsed: RobloxUserLookup = resp.json().await.ok()?;
    let name = parsed
        .name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let display = parsed
        .display_name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if name.is_some() || display.is_some() {
        Some((name, display))
    } else {
        None
    }
}

fn client_build_code() -> String {
    embedded_build_code()
}

#[derive(Debug)]
pub enum NetCommand {
    RefreshSession {
        refresh_token: String,
    },
    AutoAuth {
        device_key: String,
        game_user_id: Option<String>,
        game_username: Option<String>,
        display_name: Option<String>,
    },
    UpdateGameIdentity {
        game_user_id: Option<String>,
        game_username: Option<String>,
        display_name: Option<String>,
    },
    SubscribeRoom {
        room_id: String,
    },
    SetRoomVisibility {
        room_id: String,
        visible_on_site: bool,
    },
    UnsubscribeRoom {
        room_id: String,
    },
    SendMessage {
        room_id: String,
        text: String,
        client_nonce: Option<String>,
    },
    ReportMessage {
        room_id: String,
        message_id: String,
        reason: String,
    },
    SetActiveBadge {
        badge_id: Option<String>,
    },
    SetHideVerification {
        hide: bool,
    },
    SendTyping {
        room_id: String,
        is_typing: bool,
    },
    SendDiagnostic {
        reason: String,
        game_user_id: Option<String>,
        game_username: Option<String>,
        log_excerpt: String,
    },
    FetchReports,
    AdminBan(AdminBanRequest),
    DismissReport(String),
    CheckForUpdate,
    InstallUpdate(UpdateManifest),
    CreateWebLinkTicket,
    ResolvePlaceName {
        place_id: String,
    },
    LookupDmTarget {
        query: String,
    },
    SyncChatLists,
    CreateGroup {
        title: String,
        invite_queries: Vec<String>,
    },
    InviteToGroup {
        group_id: String,
        query: String,
    },
    RespondGroupInvite {
        group_id: String,
        accept: bool,
    },
    LeaveGroup {
        group_id: String,
    },
    DeleteGroup {
        group_id: String,
    },
    GetGroupDetails {
        group_id: String,
    },
    HideDmThread {
        room_id: String,
    },
}

#[derive(Debug, Clone)]
pub enum NetEvent {
    Authenticated {
        user: UserSummary,
        is_admin: bool,
    },
    LoggedOut,
    WsConnected,
    WsDisconnected,
    RoomHistory {
        room_id: String,
        messages: Vec<ChatMessage>,
    },
    MessageCreate {
        message: ChatMessage,
    },
    UserUpdated {
        user: UserSummary,
    },
    DmIncoming {
        room_id: String,
        peer: UserSummary,
        message: ChatMessage,
    },
    DmTargetResolved {
        query: String,
        user: Option<UserSummary>,
    },
    RoomOnlineCount {
        room_id: String,
        count: u32,
    },
    RoomMembers {
        room_id: String,
        user_ids: Vec<String>,
    },
    RoomMembersInfo {
        room_id: String,
        members: Vec<UserSummary>,
    },
    RoomMemberJoined {
        room_id: String,
        user_id: String,
    },
    RoomMemberJoinedInfo {
        room_id: String,
        user: UserSummary,
    },
    RoomMemberLeft {
        room_id: String,
        user_id: String,
    },
    RoomVisibilityState {
        room_id: String,
        visible_on_site: bool,
    },
    ServerReachable(bool),
    PurgeUserMessages {
        user_ids: Vec<String>,
        external_user_id: Option<String>,
    },
    AdminReports(Vec<AdminReportView>),
    UpdateAvailable(UpdateManifest),
    ChatAnnouncement {
        room_id: Option<String>,
        announcement: ChatAnnouncement,
    },
    RemoveAnnouncement {
        announcement_id: String,
    },
    UpdateUpToDate,
    UpdateProgress(String),
    UpdateReadyToRelaunch,
    UpdateError(String),
    TypingState {
        room_id: String,
        user_id: String,
        username: String,
        display_name: String,
        custom_nick: Option<String>,
        external_username: Option<String>,
        is_typing: bool,
        from_web: bool,
    },
    VersionUnsupported,
    Notice(String),
    Error(String),
    WebLinkTicketCreated {
        confirm_code: String,
        open_url: String,
    },
    PlaceNameResolved {
        place_id: String,
        game_name: Option<String>,
    },
    ChatListsSync {
        groups: Vec<GroupSummary>,
        invites: Vec<GroupInviteInfo>,
        dms: Vec<DmThreadSummary>,
    },
    GroupUpdated {
        group: GroupSummary,
    },
    GroupRemoved {
        group_id: String,
        reason: Option<String>,
    },
    GroupInviteReceived {
        invite: GroupInviteInfo,
    },
    GroupInviteResolved {
        group_id: String,
        accepted: bool,
    },
    GroupInviteSent {
        group_id: String,
        target_name: String,
    },
    DmThreadHidden {
        room_id: String,
    },
}

pub struct NetHandle {
    cmd_tx: mpsc::UnboundedSender<NetCommand>,
    evt_rx: std_mpsc::Receiver<NetEvent>,
}

impl NetHandle {
    pub fn spawn(
        api_base: String,
        ws_url: String,
        hwid_hash: String,
        device_key: String,
        ctx: egui::Context,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (evt_tx, evt_rx) = std_mpsc::channel();

        std::thread::Builder::new()
            .name("chatoverlay-net".to_string())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("Failed to create tokio runtime");
                rt.block_on(network_loop(
                    api_base,
                    ws_url,
                    hwid_hash,
                    device_key,
                    cmd_rx,
                    evt_tx,
                    ctx,
                ));
            })
            .expect("Failed to spawn network thread");

        Self { cmd_tx, evt_rx }
    }

    pub fn send(&self, cmd: NetCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn try_recv(&self) -> Option<NetEvent> {
        self.evt_rx.try_recv().ok()
    }

    #[cfg(test)]
    pub fn mock() -> (
        Self,
        mpsc::UnboundedReceiver<NetCommand>,
        std_mpsc::Sender<NetEvent>,
    ) {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (evt_tx, evt_rx) = std_mpsc::channel();
        (Self { cmd_tx, evt_rx }, cmd_rx, evt_tx)
    }
}

fn emit(evt_tx: &std_mpsc::Sender<NetEvent>, ctx: &egui::Context, evt: NetEvent) {
    let _ = evt_tx.send(evt);
    ctx.request_repaint();
}

async fn parse_http_error(resp: reqwest::Response) -> String {
    let status = resp.status();
    if let Ok(err) = resp.json::<ApiErrorResponse>().await {
        return err.message;
    }
    format!("HTTP {status}")
}

#[derive(Clone)]
enum PendingAuthRetry {
    Refresh(String),
    Auto {
        device_key: String,
        game_user_id: Option<String>,
        game_username: Option<String>,
        display_name: Option<String>,
    },
}

struct NetSessionState {
    access_token: Option<String>,
    refresh_token: Option<String>,
    device_key: Option<String>,
    subscribed_rooms: Vec<String>,
    game_user_id: Option<String>,
    game_username: Option<String>,
    game_display_name: Option<String>,
    hwid_hash: String,
    ws_needs_reconnect: bool,
    pending_auth_retry: Option<PendingAuthRetry>,
}

async fn network_loop(
    api_base: String,
    ws_url: String,
    hwid_hash: String,
    device_key: String,
    mut cmd_rx: mpsc::UnboundedReceiver<NetCommand>,
    evt_tx: std_mpsc::Sender<NetEvent>,
    ctx: egui::Context,
) {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("reqwest client");

    let mut st = NetSessionState {
        access_token: None,
        refresh_token: None,
        device_key: Some(device_key),
        subscribed_rooms: Vec::new(),
        game_user_id: None,
        game_username: None,
        game_display_name: None,
        hwid_hash,
        ws_needs_reconnect: false,
        pending_auth_retry: None,
    };
    let (ws_out_tx, mut ws_out_rx) = mpsc::unbounded_channel::<Vec<u8>>();

    let mut last_fallback_upd_check: Option<tokio::time::Instant> = None;

    // Background startup check for client updates (non-blocking, with GitHub latest.json fallback)
    {
        let http_upd = http.clone();
        let api_upd = api_base.clone();
        let evt_upd = evt_tx.clone();
        let ctx_upd = ctx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            if let Ok(Some(manifest)) =
                check_latest_manifest_with_github_fallback(&http_upd, &api_upd).await
            {
                emit(&evt_upd, &ctx_upd, NetEvent::UpdateAvailable(manifest));
            }
        });
    }

    loop {
        if let Some(ref token) = st.access_token {
            match connect_async(&ws_url).await {
                Ok((ws_stream, _)) => {
                    emit(&evt_tx, &ctx, NetEvent::ServerReachable(true));
                    emit(&evt_tx, &ctx, NetEvent::WsConnected);

                    let (mut write, mut read) = ws_stream.split();
                    if let Ok(hello) = encode_client_packet(&ClientPacket::Hello {
                        protocol_version: PROTOCOL_VERSION,
                        client_hash: Some(client_build_code()),
                        client_version: Some(CURRENT_VERSION.to_string()),
                        access_token: token.clone(),
                        hwid_hash: st.hwid_hash.clone(),
                        game_user_id: st.game_user_id.clone(),
                        game_username: st.game_username.clone(),
                    }) {
                        let _ = write.send(Message::Binary(hello.into())).await;
                    }
                    for rid in &st.subscribed_rooms {
                        if let Ok(sub) = encode_client_packet(&ClientPacket::SubscribeRoom {
                            room_id: rid.clone(),
                        }) {
                            let _ = write.send(Message::Binary(sub.into())).await;
                        }
                    }

                    let mut ping_interval = tokio::time::interval(Duration::from_secs(25));
                    ping_interval.tick().await;
                    let mut upd_interval = tokio::time::interval(Duration::from_secs(1800));
                    upd_interval.tick().await;
                    let mut token_refresh_interval = tokio::time::interval(Duration::from_secs(600));
                    token_refresh_interval.tick().await;

                    loop {
                        tokio::select! {
                            Some(cmd) = cmd_rx.recv() => {
                                handle_cmd(cmd, &http, &api_base, &mut st, &ws_out_tx, &evt_tx, &ctx).await;
                                if st.access_token.is_none() || st.ws_needs_reconnect {
                                    st.ws_needs_reconnect = false;
                                    break;
                                }
                            }
                            Some(bytes) = ws_out_rx.recv() => {
                                if write.send(Message::Binary(bytes.into())).await.is_err() {
                                    break;
                                }
                            }
                            _ = ping_interval.tick() => {
                                if let Ok(ping) = encode_client_packet(&ClientPacket::Ping {
                                    ts: chrono::Utc::now().timestamp_millis(),
                                }) {
                                    if write.send(Message::Binary(ping.into())).await.is_err() {
                                        break;
                                    }
                                }
                            }
                            _ = token_refresh_interval.tick() => {
                                let _ = refresh_access_token_silently(&http, &api_base, &mut st, &evt_tx, &ctx).await;
                            }
                            _ = upd_interval.tick() => {
                                let http_upd = http.clone();
                                let api_upd = api_base.clone();
                                let evt_upd = evt_tx.clone();
                                let ctx_upd = ctx.clone();
                                tokio::spawn(async move {
                                    if let Ok(Some(m)) =
                                        check_latest_manifest_with_github_fallback(&http_upd, &api_upd).await
                                    {
                                        emit(&evt_upd, &ctx_upd, NetEvent::UpdateAvailable(m));
                                    }
                                });
                            }
                            msg = read.next() => {
                                match msg {
                                    Some(Ok(Message::Binary(b))) => {
                                        if let Ok(pkt) = decode_server_packet(&b) {
                                            match pkt {
                                                ServerPacket::Welcome { user, is_admin, .. } => {
                                                    emit(&evt_tx, &ctx, NetEvent::Authenticated { user, is_admin });
                                                }
                                                ServerPacket::RoomHistory { room_id, messages } => {
                                                    emit(&evt_tx, &ctx, NetEvent::RoomHistory { room_id, messages });
                                                }
                                                ServerPacket::MessageCreate { message, .. } => {
                                                    emit(&evt_tx, &ctx, NetEvent::MessageCreate { message });
                                                }
                                                ServerPacket::UserUpdated { user } => {
                                                    emit(&evt_tx, &ctx, NetEvent::UserUpdated { user });
                                                }
                                                ServerPacket::DmIncoming { room_id, peer, message } => {
                                                    emit(
                                                        &evt_tx,
                                                        &ctx,
                                                        NetEvent::DmIncoming {
                                                            room_id,
                                                            peer,
                                                            message,
                                                        },
                                                    );
                                                }
                                                ServerPacket::DmTargetResolved { query, user } => {
                                                    emit(
                                                        &evt_tx,
                                                        &ctx,
                                                        NetEvent::DmTargetResolved { query, user },
                                                    );
                                                }
                                                ServerPacket::RoomOnlineCount { room_id, count } => {
                                                    emit(&evt_tx, &ctx, NetEvent::RoomOnlineCount { room_id, count });
                                                }
                                                ServerPacket::RoomMembers { room_id, user_ids } => {
                                                    emit(&evt_tx, &ctx, NetEvent::RoomMembers { room_id, user_ids });
                                                }
                                                ServerPacket::RoomMembersInfo { room_id, members } => {
                                                    emit(&evt_tx, &ctx, NetEvent::RoomMembersInfo { room_id, members });
                                                }
                                                ServerPacket::RoomMemberJoined { room_id, user_id } => {
                                                    emit(&evt_tx, &ctx, NetEvent::RoomMemberJoined { room_id, user_id });
                                                }
                                                ServerPacket::RoomMemberJoinedInfo { room_id, user } => {
                                                    emit(&evt_tx, &ctx, NetEvent::RoomMemberJoinedInfo { room_id, user });
                                                }
                                                ServerPacket::RoomMemberLeft { room_id, user_id } => {
                                                    emit(&evt_tx, &ctx, NetEvent::RoomMemberLeft { room_id, user_id });
                                                }
                                                ServerPacket::RoomVisibilityState {
                                                    room_id,
                                                    visible_on_site,
                                                } => {
                                                    emit(
                                                        &evt_tx,
                                                        &ctx,
                                                        NetEvent::RoomVisibilityState {
                                                            room_id,
                                                            visible_on_site,
                                                        },
                                                    );
                                                }
                                                ServerPacket::PurgeUserMessages { user_ids, external_user_id } => {
                                                    emit(
                                                        &evt_tx,
                                                        &ctx,
                                                        NetEvent::PurgeUserMessages {
                                                            user_ids,
                                                            external_user_id,
                                                        },
                                                    );
                                                }
                                                ServerPacket::ReportSubmitted { .. } => {
                                                    emit(&evt_tx, &ctx, NetEvent::Notice(crate::i18n::t("Жалоба отправлена модератору", "Report sent to moderators").to_string()));
                                                }
                                                ServerPacket::TypingState {
                                                    room_id,
                                                    user_id,
                                                    username,
                                                    display_name,
                                                    custom_nick,
                                                    external_username,
                                                    is_typing,
                                                    from_web,
                                                } => {
                                                    emit(
                                                        &evt_tx,
                                                        &ctx,
                                                        NetEvent::TypingState {
                                                            room_id,
                                                            user_id,
                                                            username,
                                                            display_name,
                                                            custom_nick,
                                                            external_username,
                                                            is_typing,
                                                            from_web,
                                                        },
                                                    );
                                                }
                                                ServerPacket::UpdateAvailable { mut manifest } => {
                                                    let newer = match (
                                                        semver::Version::parse(CURRENT_VERSION),
                                                        semver::Version::parse(manifest.version.trim()),
                                                    ) {
                                                        (Ok(cur), Ok(rem)) => rem > cur,
                                                        _ => false,
                                                    };
                                                    if newer {
                                                        crate::updater::resolve_platform_manifest(&mut manifest);
                                                        if crate::updater::is_manifest_compatible_with_current_os(&manifest) {
                                                            emit(&evt_tx, &ctx, NetEvent::UpdateAvailable(manifest));
                                                        }
                                                    }
                                                }
                                                ServerPacket::ChatAnnouncement { room_id, announcement } => {
                                                    emit(&evt_tx, &ctx, NetEvent::ChatAnnouncement { room_id, announcement });
                                                }
                                                ServerPacket::RemoveAnnouncement { announcement_id } => {
                                                    emit(&evt_tx, &ctx, NetEvent::RemoveAnnouncement { announcement_id });
                                                }
                                                ServerPacket::ChatListsSync { groups, invites, dms } => {
                                                    emit(&evt_tx, &ctx, NetEvent::ChatListsSync { groups, invites, dms });
                                                }
                                                ServerPacket::GroupUpdated { group } => {
                                                    emit(&evt_tx, &ctx, NetEvent::GroupUpdated { group });
                                                }
                                                ServerPacket::GroupRemoved { group_id, reason } => {
                                                    emit(&evt_tx, &ctx, NetEvent::GroupRemoved { group_id, reason });
                                                }
                                                ServerPacket::GroupInviteReceived { invite } => {
                                                    emit(&evt_tx, &ctx, NetEvent::GroupInviteReceived { invite });
                                                }
                                                ServerPacket::GroupInviteResolved { group_id, accepted } => {
                                                    emit(&evt_tx, &ctx, NetEvent::GroupInviteResolved { group_id, accepted });
                                                }
                                                ServerPacket::GroupInviteSent { group_id, target_name } => {
                                                    emit(&evt_tx, &ctx, NetEvent::GroupInviteSent { group_id, target_name });
                                                }
                                                ServerPacket::DmThreadHidden { room_id } => {
                                                    emit(&evt_tx, &ctx, NetEvent::DmThreadHidden { room_id });
                                                }
                                                ServerPacket::Error { code, message } => {
                                                    if code == "unauthorized" {
                                                        break;
                                                    }
                                                    if code == "unsupported_version" {
                                                        emit(&evt_tx, &ctx, NetEvent::VersionUnsupported);
                                                        emit(&evt_tx, &ctx, NetEvent::Error(message));
                                                        let http_upd = http.clone();
                                                        let api_upd = api_base.clone();
                                                        let evt_upd = evt_tx.clone();
                                                        let ctx_upd = ctx.clone();
                                                        tokio::spawn(async move {
                                                            if let Ok(Some(m)) = check_latest_manifest_with_github_fallback(&http_upd, &api_upd).await {
                                                                emit(&evt_upd, &ctx_upd, NetEvent::UpdateAvailable(m));
                                                            }
                                                        });
                                                        break;
                                                    }
                                                    if code == "banned" {
                                                        clear_session_credentials_for(st.game_user_id.as_deref());
                                                        st.access_token = None;
                                                        st.refresh_token = None;
                                                        emit(&evt_tx, &ctx, NetEvent::Error(message));
                                                        emit(&evt_tx, &ctx, NetEvent::LoggedOut);
                                                        break;
                                                    }
                                                    emit(&evt_tx, &ctx, NetEvent::Error(message));
                                                }
                                                _ => {}
                                            }
                                        }
                                    }
                                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                                    _ => {}
                                }
                            }
                        }
                    }

                    emit(&evt_tx, &ctx, NetEvent::WsDisconnected);

                    let _ = refresh_access_token_silently(&http, &api_base, &mut st, &evt_tx, &ctx).await;
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    continue;
                }
                Err(err) => {
                    tracing::warn!(error = %err, "WebSocket connect failed");
                    emit(&evt_tx, &ctx, NetEvent::ServerReachable(false));
                    emit(&evt_tx, &ctx, NetEvent::WsDisconnected);
                    let due = last_fallback_upd_check
                        .map(|t| t.elapsed() >= Duration::from_secs(60))
                        .unwrap_or(true);
                    if due {
                        last_fallback_upd_check = Some(tokio::time::Instant::now());
                        let http_upd = http.clone();
                        let api_upd = api_base.clone();
                        let evt_upd = evt_tx.clone();
                        let ctx_upd = ctx.clone();
                        tokio::spawn(async move {
                            if let Ok(Some(m)) =
                                check_latest_manifest_with_github_fallback(&http_upd, &api_upd).await
                            {
                                emit(&evt_upd, &ctx_upd, NetEvent::UpdateAvailable(m));
                            }
                        });
                    }
                    tokio::select! {
                        Some(cmd) = cmd_rx.recv() => {
                            handle_cmd(cmd, &http, &api_base, &mut st, &ws_out_tx, &evt_tx, &ctx).await;
                        }
                        _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                    }
                    continue;
                }
            }
        }

        if st.pending_auth_retry.is_some() {
            tokio::select! {
                Some(cmd) = cmd_rx.recv() => {
                    handle_cmd(cmd, &http, &api_base, &mut st, &ws_out_tx, &evt_tx, &ctx).await;
                }
                _ = tokio::time::sleep(Duration::from_secs(3)) => {
                    if let Some(retry) = st.pending_auth_retry.clone() {
                        let cmd = match retry {
                            PendingAuthRetry::Refresh(refresh_token) => NetCommand::RefreshSession { refresh_token },
                            PendingAuthRetry::Auto { device_key, game_user_id, game_username, display_name } => NetCommand::AutoAuth {
                                device_key,
                                game_user_id,
                                game_username,
                                display_name,
                            },
                        };
                        handle_cmd(cmd, &http, &api_base, &mut st, &ws_out_tx, &evt_tx, &ctx).await;
                    }
                }
            }
        } else {
            match cmd_rx.recv().await {
                Some(cmd) => {
                    handle_cmd(cmd, &http, &api_base, &mut st, &ws_out_tx, &evt_tx, &ctx).await;
                }
                None => break,
            }
        }
    }
}

async fn handle_cmd(
    cmd: NetCommand,
    http: &reqwest::Client,
    api_base: &str,
    st: &mut NetSessionState,
    ws_out_tx: &mpsc::UnboundedSender<Vec<u8>>,
    evt_tx: &std_mpsc::Sender<NetEvent>,
    ctx: &egui::Context,
) {
    match cmd {
        NetCommand::RefreshSession { refresh_token } => {
            let had_session = st.access_token.is_some();
            let build_code = client_build_code();
            let res = http
                .post(format!("{api_base}/api/auth/refresh"))
                .header("X-ChatOverlay-Build", &build_code)
                .json(&RefreshRequest {
                    refresh_token: refresh_token.clone(),
                    hwid_hash: Some(st.hwid_hash.clone()),
                })
                .send()
                .await;
            match &res {
                Ok(r) if r.status().is_success() => {
                    st.pending_auth_retry = None;
                    handle_auth_response(res, st, evt_tx, ctx, had_session).await;
                }
                Ok(r) if r.status().as_u16() == 403 => {
                    st.pending_auth_retry = None;
                    handle_auth_response(res, st, evt_tx, ctx, false).await;
                }
                Ok(r) if r.status().as_u16() >= 500 => {
                    st.pending_auth_retry = Some(PendingAuthRetry::Refresh(refresh_token));
                    handle_auth_response(res, st, evt_tx, ctx, had_session).await;
                }
                Err(_) => {
                    st.pending_auth_retry = Some(PendingAuthRetry::Refresh(refresh_token));
                    handle_auth_response(res, st, evt_tx, ctx, had_session).await;
                }
                Ok(_) => {
                    // 401/400: refresh token expired/invalidated -> fall back to device_key auto auth
                    if let Some(ref dk) = st.device_key {
                        clear_session_credentials_for(st.game_user_id.as_deref());
                        let auto_res = http
                            .post(format!("{api_base}/api/auth/auto"))
                            .header("X-ChatOverlay-Build", &build_code)
                            .json(&AutoAuthRequest {
                                device_key: dk.clone(),
                                hwid_hash: Some(st.hwid_hash.clone()),
                                game_user_id: st.game_user_id.clone(),
                                game_username: st.game_username.clone(),
                                display_name: st.game_display_name.clone(),
                            })
                            .send()
                            .await;
                        match &auto_res {
                            Err(_) => {
                                st.pending_auth_retry = Some(PendingAuthRetry::Auto {
                                    device_key: dk.clone(),
                                    game_user_id: st.game_user_id.clone(),
                                    game_username: st.game_username.clone(),
                                    display_name: st.game_display_name.clone(),
                                });
                            }
                            Ok(ar) if ar.status().as_u16() >= 500 => {
                                st.pending_auth_retry = Some(PendingAuthRetry::Auto {
                                    device_key: dk.clone(),
                                    game_user_id: st.game_user_id.clone(),
                                    game_username: st.game_username.clone(),
                                    display_name: st.game_display_name.clone(),
                                });
                            }
                            _ => {
                                st.pending_auth_retry = None;
                            }
                        }
                        handle_auth_response(auto_res, st, evt_tx, ctx, true).await;
                    } else {
                        st.pending_auth_retry = None;
                        handle_auth_response(res, st, evt_tx, ctx, false).await;
                    }
                }
            }
        }
        NetCommand::AutoAuth {
            device_key,
            game_user_id,
            game_username,
            display_name,
        } => {
            let had_session = st.access_token.is_some();
            st.device_key = Some(device_key.clone());
            if game_user_id.is_some() {
                st.game_user_id = game_user_id.clone();
            }
            if game_username.is_some() {
                st.game_username = game_username.clone();
            }
            if display_name.is_some() {
                st.game_display_name = display_name.clone();
            }
            if st.game_username.is_none() && st.game_display_name.is_none() {
                if let Some(uid) = st.game_user_id.clone() {
                    if let Some((uname, dname)) = resolve_roblox_names_fallback(http, &uid).await {
                        if st.game_username.is_none() {
                            st.game_username = uname;
                        }
                        if st.game_display_name.is_none() {
                            st.game_display_name = dname;
                        }
                    }
                }
            }
            tracing::info!(
                game_user_id = ?st.game_user_id,
                has_username = st.game_username.is_some(),
                "Sending AutoAuth request"
            );
            let res = http
                .post(format!("{api_base}/api/auth/auto"))
                .header("X-ChatOverlay-Build", client_build_code())
                .json(&AutoAuthRequest {
                    device_key: device_key.clone(),
                    hwid_hash: Some(st.hwid_hash.clone()),
                    game_user_id: st.game_user_id.clone(),
                    game_username: st.game_username.clone(),
                    display_name: st.game_display_name.clone(),
                })
                .send()
                .await;
            match &res {
                Err(_) => {
                    st.pending_auth_retry = Some(PendingAuthRetry::Auto {
                        device_key,
                        game_user_id: st.game_user_id.clone(),
                        game_username: st.game_username.clone(),
                        display_name: st.game_display_name.clone(),
                    });
                }
                Ok(r) if r.status().as_u16() >= 500 => {
                    st.pending_auth_retry = Some(PendingAuthRetry::Auto {
                        device_key,
                        game_user_id: st.game_user_id.clone(),
                        game_username: st.game_username.clone(),
                        display_name: st.game_display_name.clone(),
                    });
                }
                _ => {
                    st.pending_auth_retry = None;
                }
            }
            handle_auth_response(res, st, evt_tx, ctx, had_session).await;
        }
        NetCommand::UpdateGameIdentity {
            game_user_id,
            game_username,
            display_name,
        } => {
            st.game_user_id = game_user_id.clone();
            st.game_username = game_username.clone();
            st.game_display_name = display_name.clone();
            if st.access_token.is_some() {
                if let Ok(bytes) = encode_client_packet(&ClientPacket::UpdateProfile {
                    game_user_id,
                    game_username,
                    display_name,
                }) {
                    let _ = ws_out_tx.send(bytes);
                }
            }
        }
        NetCommand::SubscribeRoom { room_id } => {
            if !st.subscribed_rooms.contains(&room_id) {
                st.subscribed_rooms.push(room_id.clone());
            }
            if st.access_token.is_some() {
                if let Ok(bytes) = encode_client_packet(&ClientPacket::SubscribeRoom { room_id }) {
                    let _ = ws_out_tx.send(bytes);
                }
            }
        }
        NetCommand::SetRoomVisibility {
            room_id,
            visible_on_site,
        } => {
            if let Ok(bytes) = encode_client_packet(&ClientPacket::SetRoomVisibility {
                room_id,
                visible_on_site,
            }) {
                let _ = ws_out_tx.send(bytes);
            }
        }
        NetCommand::UnsubscribeRoom { room_id } => {
            st.subscribed_rooms.retain(|r| r != &room_id);
            if let Ok(bytes) = encode_client_packet(&ClientPacket::UnsubscribeRoom { room_id }) {
                let _ = ws_out_tx.send(bytes);
            }
        }
        NetCommand::SendMessage {
            room_id,
            text,
            client_nonce,
        } => {
            if let Ok(bytes) = encode_client_packet(&ClientPacket::SendMessage {
                room_id,
                text,
                client_nonce,
            }) {
                let _ = ws_out_tx.send(bytes);
            }
        }
        NetCommand::ReportMessage {
            room_id,
            message_id,
            reason,
        } => {
            if let Ok(bytes) = encode_client_packet(&ClientPacket::ReportMessage {
                room_id,
                message_id,
                reason,
            }) {
                let _ = ws_out_tx.send(bytes);
            }
        }
        NetCommand::SetActiveBadge { badge_id } => {
            if let Ok(bytes) = encode_client_packet(&ClientPacket::SetActiveBadge { badge_id }) {
                let _ = ws_out_tx.send(bytes);
            }
        }
        NetCommand::SetHideVerification { hide } => {
            if let Ok(bytes) = encode_client_packet(&ClientPacket::SetHideVerification { hide }) {
                let _ = ws_out_tx.send(bytes);
            }
        }
        NetCommand::SendTyping { room_id, is_typing } => {
            if let Ok(bytes) = encode_client_packet(&ClientPacket::Typing { room_id, is_typing }) {
                let _ = ws_out_tx.send(bytes);
            }
        }
        NetCommand::SendDiagnostic {
            reason,
            game_user_id,
            game_username,
            log_excerpt,
        } => {
            if let Ok(bytes) = encode_client_packet(&ClientPacket::ClientDiagnostic {
                reason,
                game_user_id,
                game_username,
                client_version: Some(CURRENT_VERSION.to_string()),
                log_excerpt,
            }) {
                let _ = ws_out_tx.send(bytes);
            }
        }
        NetCommand::FetchReports => {
            if st.access_token.is_none() {
                return;
            }
            match send_authed_with_refresh(http, api_base, st, evt_tx, ctx, |http_c, base, tok| {
                http_c
                    .get(format!("{base}/api/admin/reports"))
                    .bearer_auth(tok)
            })
            .await
            {
                Ok(resp) if resp.status().is_success() => {
                    if let Ok(list) = resp.json::<Vec<AdminReportView>>().await {
                        emit(evt_tx, ctx, NetEvent::AdminReports(list));
                    }
                }
                Ok(resp) => emit(evt_tx, ctx, NetEvent::Error(parse_http_error(resp).await)),
                Err(err) => emit(evt_tx, ctx, NetEvent::Error(format!("Ошибка сети: {err}"))),
            }
        }
        NetCommand::AdminBan(req) => {
            if st.access_token.is_none() {
                return;
            }
            match send_authed_with_refresh(http, api_base, st, evt_tx, ctx, |http_c, base, tok| {
                http_c
                    .post(format!("{base}/api/admin/ban"))
                    .bearer_auth(tok)
                    .json(&req)
            })
            .await
            {
                Ok(resp) if resp.status().is_success() => {
                    emit(evt_tx, ctx, NetEvent::Notice(crate::i18n::t("Блокировка применена", "Ban applied").to_string()));
                }
                Ok(resp) => emit(evt_tx, ctx, NetEvent::Error(parse_http_error(resp).await)),
                Err(err) => emit(evt_tx, ctx, NetEvent::Error(format!("Ошибка сети: {err}"))),
            }
        }
        NetCommand::DismissReport(report_id) => {
            if st.access_token.is_none() {
                return;
            }
            match send_authed_with_refresh(http, api_base, st, evt_tx, ctx, |http_c, base, tok| {
                http_c
                    .post(format!("{base}/api/admin/reports/{report_id}/dismiss"))
                    .bearer_auth(tok)
            })
            .await
            {
                Ok(resp) if resp.status().is_success() => {
                    emit(evt_tx, ctx, NetEvent::Notice(crate::i18n::t("Жалоба отклонена", "Report dismissed").to_string()));
                }
                Ok(resp) => emit(evt_tx, ctx, NetEvent::Error(parse_http_error(resp).await)),
                Err(err) => emit(evt_tx, ctx, NetEvent::Error(format!("Ошибка сети: {err}"))),
            }
        }
        NetCommand::CreateWebLinkTicket => {
            if st.access_token.is_none() {
                emit(evt_tx, ctx, NetEvent::Error(crate::i18n::t("Дождитесь подключения к серверу", "Wait for server connection").to_string()));
                return;
            }
            match send_authed_with_refresh(http, api_base, st, evt_tx, ctx, |http_c, base, tok| {
                http_c
                    .post(format!("{base}/api/client/link-ticket"))
                    .bearer_auth(tok)
            })
            .await
            {
                Ok(resp) if resp.status().is_success() => {
                    if let Ok(val) = resp.json::<serde_json::Value>().await {
                        let code = val["confirm_code"].as_str().unwrap_or("").to_string();
                        let url = val["open_url"].as_str().unwrap_or("").to_string();
                        if !code.is_empty() && !url.is_empty() {
                            emit(
                                evt_tx,
                                ctx,
                                NetEvent::WebLinkTicketCreated {
                                    confirm_code: code,
                                    open_url: url,
                                },
                            );
                        } else {
                            emit(evt_tx, ctx, NetEvent::Error(crate::i18n::t("Некорректный ответ сервера", "Invalid server response").to_string()));
                        }
                    }
                }
                Ok(resp) => emit(evt_tx, ctx, NetEvent::Error(parse_http_error(resp).await)),
                Err(err) => emit(evt_tx, ctx, NetEvent::Error(format!("Ошибка сети: {err}"))),
            }
        }
        NetCommand::ResolvePlaceName { place_id } => {
            let pid = place_id.trim().to_string();
            if pid.is_empty() || pid.len() > 24 || !pid.chars().all(|c| c.is_ascii_digit()) {
                return;
            }
            let http_c = http.clone();
            let base = api_base.trim_end_matches('/').to_string();
            let evt_p = evt_tx.clone();
            let ctx_p = ctx.clone();
            tokio::spawn(async move {
                let url = format!("{base}/api/rpc/place/{pid}");
                let game_name = match http_c.get(url).send().await {
                    Ok(resp) if resp.status().is_success() => resp
                        .json::<serde_json::Value>()
                        .await
                        .ok()
                        .and_then(|v| v["game_name"].as_str().map(|s| s.trim().to_string()))
                        .filter(|s| !s.is_empty()),
                    _ => None,
                };
                emit(
                    &evt_p,
                    &ctx_p,
                    NetEvent::PlaceNameResolved {
                        place_id: pid,
                        game_name,
                    },
                );
            });
        }
        NetCommand::LookupDmTarget { query } => {
            if st.access_token.is_some() {
                if let Ok(bytes) = encode_client_packet(&ClientPacket::LookupDmTarget { query }) {
                    let _ = ws_out_tx.send(bytes);
                }
            }
        }
        NetCommand::SyncChatLists => {
            if st.access_token.is_some() {
                if let Ok(bytes) = encode_client_packet(&ClientPacket::SyncChatLists) {
                    let _ = ws_out_tx.send(bytes);
                }
            }
        }
        NetCommand::CreateGroup {
            title,
            invite_queries,
        } => {
            if st.access_token.is_some() {
                if let Ok(bytes) = encode_client_packet(&ClientPacket::CreateGroup {
                    title,
                    invite_queries,
                }) {
                    let _ = ws_out_tx.send(bytes);
                }
            }
        }
        NetCommand::InviteToGroup { group_id, query } => {
            if st.access_token.is_some() {
                if let Ok(bytes) =
                    encode_client_packet(&ClientPacket::InviteToGroup { group_id, query })
                {
                    let _ = ws_out_tx.send(bytes);
                }
            }
        }
        NetCommand::RespondGroupInvite { group_id, accept } => {
            if st.access_token.is_some() {
                if let Ok(bytes) =
                    encode_client_packet(&ClientPacket::RespondGroupInvite { group_id, accept })
                {
                    let _ = ws_out_tx.send(bytes);
                }
            }
        }
        NetCommand::LeaveGroup { group_id } => {
            if st.access_token.is_some() {
                let room_id = format!("group:{group_id}");
                st.subscribed_rooms.retain(|r| r != &room_id);
                if let Ok(bytes) = encode_client_packet(&ClientPacket::LeaveGroup { group_id }) {
                    let _ = ws_out_tx.send(bytes);
                }
            }
        }
        NetCommand::DeleteGroup { group_id } => {
            if st.access_token.is_some() {
                let room_id = format!("group:{group_id}");
                st.subscribed_rooms.retain(|r| r != &room_id);
                if let Ok(bytes) = encode_client_packet(&ClientPacket::DeleteGroup { group_id }) {
                    let _ = ws_out_tx.send(bytes);
                }
            }
        }
        NetCommand::GetGroupDetails { group_id } => {
            if st.access_token.is_some() {
                if let Ok(bytes) = encode_client_packet(&ClientPacket::GetGroupDetails { group_id })
                {
                    let _ = ws_out_tx.send(bytes);
                }
            }
        }
        NetCommand::HideDmThread { room_id } => {
            if st.access_token.is_some() {
                st.subscribed_rooms.retain(|r| r != &room_id);
                if let Ok(bytes) = encode_client_packet(&ClientPacket::HideDmThread { room_id }) {
                    let _ = ws_out_tx.send(bytes);
                }
            }
        }
        NetCommand::CheckForUpdate => {
            let http_upd = http.clone();
            let api_upd = api_base.to_string();
            let evt_upd = evt_tx.clone();
            let ctx_upd = ctx.clone();
            tokio::spawn(async move {
                match check_latest_manifest_with_github_fallback(&http_upd, &api_upd).await {
                    Ok(Some(m)) => emit(&evt_upd, &ctx_upd, NetEvent::UpdateAvailable(m)),
                    Ok(None) => emit(&evt_upd, &ctx_upd, NetEvent::UpdateUpToDate),
                    Err(e) => emit(&evt_upd, &ctx_upd, NetEvent::UpdateError(e)),
                }
            });
        }
        NetCommand::InstallUpdate(manifest) => {
            let http_upd = http.clone();
            let evt_upd = evt_tx.clone();
            let ctx_upd = ctx.clone();
            tokio::spawn(async move {
                emit(
                    &evt_upd,
                    &ctx_upd,
                    NetEvent::UpdateProgress(format!("{} v{}...", crate::i18n::t("Скачивание", "Downloading"), manifest.version)),
                );
                let pubkey = embedded_update_pubkey();
                match download_and_verify_update(&http_upd, &manifest, &pubkey).await {
                    Ok(bytes) => {
                        emit(
                            &evt_upd,
                            &ctx_upd,
                            NetEvent::UpdateProgress(crate::i18n::t("Установка и перезапуск...", "Installing and restarting...").to_string()),
                        );
                        match apply_self_update_and_relaunch(&bytes) {
                            Ok(()) => {
                                emit(&evt_upd, &ctx_upd, NetEvent::UpdateReadyToRelaunch);
                                tokio::time::sleep(Duration::from_millis(250)).await;
                                std::process::exit(0);
                            }
                            Err(e) => emit(&evt_upd, &ctx_upd, NetEvent::UpdateError(e)),
                        }
                    }
                    Err(e) => emit(&evt_upd, &ctx_upd, NetEvent::UpdateError(e)),
                }
            });
        }
    }
}

async fn refresh_access_token_silently(
    http: &reqwest::Client,
    api_base: &str,
    st: &mut NetSessionState,
    evt_tx: &std_mpsc::Sender<NetEvent>,
    ctx: &egui::Context,
) -> bool {
    let Some(ref rt_tok) = st.refresh_token else {
        return false;
    };
    let request_scope = st.game_user_id.clone();
    let Ok(resp) = http
        .post(format!("{api_base}/api/auth/refresh"))
        .header("X-ChatOverlay-Build", client_build_code())
        .json(&RefreshRequest {
            refresh_token: rt_tok.clone(),
            hwid_hash: Some(st.hwid_hash.clone()),
        })
        .send()
        .await
    else {
        return false;
    };
    if resp.status().is_success() {
        if let Ok(auth) = resp.json::<AuthResponse>().await {
            let scope_id = auth
                .user
                .external_user_id
                .as_deref()
                .or(request_scope.as_deref());
            save_session_credentials_for(scope_id, &auth.user.username, &auth.refresh_token);
            st.access_token = Some(auth.access_token);
            st.refresh_token = Some(auth.refresh_token);
            emit(
                evt_tx,
                ctx,
                NetEvent::Authenticated {
                    user: auth.user,
                    is_admin: auth.is_admin,
                },
            );
            return true;
        }
    } else if matches!(resp.status().as_u16(), 401 | 403) {
        clear_session_credentials_for(request_scope.as_deref());
        st.access_token = None;
        st.refresh_token = None;
        emit(evt_tx, ctx, NetEvent::LoggedOut);
    }
    false
}

async fn send_authed_with_refresh<F>(
    http: &reqwest::Client,
    api_base: &str,
    st: &mut NetSessionState,
    evt_tx: &std_mpsc::Sender<NetEvent>,
    ctx: &egui::Context,
    build_req: F,
) -> Result<reqwest::Response, reqwest::Error>
where
    F: Fn(&reqwest::Client, &str, &str) -> reqwest::RequestBuilder,
{
    let tok = st.access_token.clone().unwrap_or_default();
    let resp = build_req(http, api_base, &tok).send().await?;
    if resp.status() == reqwest::StatusCode::UNAUTHORIZED
        && refresh_access_token_silently(http, api_base, st, evt_tx, ctx).await
    {
        if let Some(new_tok) = st.access_token.as_deref() {
            return build_req(http, api_base, new_tok).send().await;
        }
    }
    Ok(resp)
}

async fn handle_auth_response(
    res: Result<reqwest::Response, reqwest::Error>,
    st: &mut NetSessionState,
    evt_tx: &std_mpsc::Sender<NetEvent>,
    ctx: &egui::Context,
    reconnect_ws: bool,
) {
    match res {
        Ok(resp) if resp.status().is_success() => match resp.json::<AuthResponse>().await {
            Ok(auth) => {
                emit(evt_tx, ctx, NetEvent::ServerReachable(true));
                let scope_id = auth
                    .user
                    .external_user_id
                    .as_deref()
                    .or(st.game_user_id.as_deref());
                save_session_credentials_for(scope_id, &auth.user.username, &auth.refresh_token);
                st.access_token = Some(auth.access_token);
                st.refresh_token = Some(auth.refresh_token);
                if reconnect_ws {
                    st.ws_needs_reconnect = true;
                }
                emit(
                    evt_tx,
                    ctx,
                    NetEvent::Authenticated {
                        user: auth.user,
                        is_admin: auth.is_admin,
                    },
                );
            }
            Err(err) => emit(evt_tx, ctx, NetEvent::Error(format!("Ошибка ответа сервера: {err}"))),
        },
        Ok(resp) => {
            let status = resp.status().as_u16();
            let msg = parse_http_error(resp).await;
            tracing::warn!(status, error = %msg, "Auth request rejected by server");
            if status == 401 || status == 403 {
                clear_session_credentials_for(st.game_user_id.as_deref());
            }
            emit(evt_tx, ctx, NetEvent::Error(msg));
        }
        Err(err) => {
            tracing::warn!(error = %err, "Auth request transport failure");
            emit(evt_tx, ctx, NetEvent::ServerReachable(false));
            emit(evt_tx, ctx, NetEvent::Error(format!("Нет связи с сервером: {err}")));
        }
    }
}
