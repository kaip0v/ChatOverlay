use crate::auth::{
    constant_time_eq, extract_geo_coords, extract_ip_prefix, extract_raw_client_ip, hash_ip_str,
    normalize_hwid_hash, verify_access_token,
};
use crate::db::{
    authorize_room_access, check_global_ban, create_group_chat, create_report, delete_group_chat,
    fetch_public_user_summaries, fetch_user_summary, fetch_user_summary_with_admin,
    get_group_summary_for_member, hide_dm_thread_for_user, insert_player_diagnostic,
    invite_user_to_group, leave_group_chat, list_user_accepted_group_ids, list_user_chat_lists,
    list_user_ids_for_web_account, load_recent_room_messages, record_telemetry_and_check_anomalies,
    resolve_dm_target_user, respond_group_invite, sanitize_unverified_display_name,
    set_user_active_badge, set_user_hide_verification, snapshot_report_context_from_db,
    touch_group_last_message, touch_user_last_seen, unhide_dm_thread_all,
    update_auto_display_name, PlayerDiagnosticInput, TelemetryInput,
};
use crate::state::{
    scoped_room_key, AdminLiveEvent, AppState, WebRoomDelta, ROOM_RING_BUFFER_CAPACITY,
};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use chatoverlay_shared::{
    classify_and_format_message, decode_client_packet, encode_server_packet, sanitize_display_name,
    sanitize_message_text, validate_build_code, validate_room_id, ChatMessage, ClientPacket,
    ServerPacket, MAX_REPORT_REASON_LEN, MIN_PROTOCOL_VERSION, OPENSOURCE_FALLBACK_BUILD_CODE,
    PROTOCOL_VERSION,
};
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc};
use uuid::Uuid;

const MAX_ROOMS_PER_CONN: usize = 32;
const RETENTION_7D_MS: i64 = 7 * 24 * 60 * 60 * 1000;
const GROUP_PROTOCOL_MIN: u16 = 8;

static NEXT_CONN_ID: AtomicU64 = AtomicU64::new(1);

pub async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let raw_ip = extract_raw_client_ip(&headers, peer);
    let ip_hash = hash_ip_str(&raw_ip, &state.config.ip_hash_salt);
    let ip_prefix = extract_ip_prefix(&raw_ip);
    let geo = extract_geo_coords(&headers, peer);

    if state.ws_limiter.check(&format!("ws:{ip_hash}")).await.is_err() {
        return (StatusCode::TOO_MANY_REQUESTS, "Too many WebSocket connections").into_response();
    }

    ws.max_message_size(16 * 1024)
        .on_upgrade(move |socket| handle_socket(socket, state, ip_hash, ip_prefix, geo))
        .into_response()
}

struct ConnIdentity {
    conn_id: u64,
    user_id: String,
    username: String,
    external_user_id: Option<String>,
    hwid_hash: Option<String>,
    version_tag: String,
    protocol_version: u16,
}

pub fn validate_client_build_code(
    client_hash: Option<&str>,
    allowed_build_codes: &[String],
    allow_opensource_build: bool,
) -> Option<String> {
    let valid = client_hash.and_then(validate_build_code)?;
    if allowed_build_codes.is_empty() {
        return Some(valid);
    }
    if allowed_build_codes
        .iter()
        .any(|expected| constant_time_eq(&valid, expected))
    {
        return Some(valid);
    }
    if allow_opensource_build && constant_time_eq(&valid, OPENSOURCE_FALLBACK_BUILD_CODE) {
        return Some(valid);
    }
    None
}

async fn handle_socket(
    socket: WebSocket,
    state: AppState,
    ip_hash: String,
    ip_prefix: String,
    geo: Option<(f64, f64)>,
) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (out_tx, mut out_rx) = mpsc::channel::<Arc<Vec<u8>>>(128);
    let mut kick_rx = state.kick_tx.subscribe();

    let writer_task = tokio::spawn(async move {
        while let Some(bytes) = out_rx.recv().await {
            if ws_tx
                .send(Message::Binary((*bytes).clone().into()))
                .await
                .is_err()
            {
                break;
            }
        }
    });

    let mut identity: Option<ConnIdentity> = None;
    let mut room_tasks: HashMap<String, (String, tokio::task::JoinHandle<()>)> = HashMap::new();
    let mut last_rx = tokio::time::Instant::now();
    let mut heartbeat = tokio::time::interval(std::time::Duration::from_secs(15));
    heartbeat.tick().await;

    loop {
        let frame_opt = tokio::select! {
            kick = kick_rx.recv() => {
                if let Ok(sig) = kick {
                    if let Some(ref id) = identity {
                        let matches_user = sig.user_id.as_deref() == Some(id.user_id.as_str());
                        let matches_ext = sig.external_user_id.is_some() && sig.external_user_id == id.external_user_id;
                        let matches_ip = sig.ip_hash.as_deref() == Some(ip_hash.as_str());
                        let matches_hwid = sig.hwid_hash.is_some() && sig.hwid_hash == id.hwid_hash;
                        if matches_user || matches_ext || matches_ip || matches_hwid {
                            let _ = send_error(&out_tx, "banned", &format!("Вы заблокированы: {}", sig.reason)).await;
                            break;
                        }
                    }
                }
                continue;
            }
            _ = heartbeat.tick() => {
                // Drop half-open / abruptly disconnected sockets (e.g. internet drop or crash)
                // when no ping or frame arrived within 70s, or if writer task closed.
                if out_tx.is_closed() || last_rx.elapsed() >= std::time::Duration::from_secs(70) {
                    break;
                }
                continue;
            }
            next = ws_rx.next() => next,
        };

        let Some(Ok(frame)) = frame_opt else {
            break;
        };
        last_rx = tokio::time::Instant::now();

        let bytes = match frame {
            Message::Binary(b) => b,
            Message::Close(_) => break,
            Message::Ping(_) | Message::Pong(_) => continue,
            Message::Text(_) => {
                let _ = send_error(&out_tx, "binary_required", "MessagePack binary frames required").await;
                continue;
            }
        };

        let packet = match decode_client_packet(&bytes) {
            Ok(p) => p,
            Err(_) => {
                let _ = send_error(&out_tx, "bad_packet", "Failed to decode MessagePack packet").await;
                continue;
            }
        };

        match packet {
            ClientPacket::Hello {
                protocol_version,
                client_hash,
                client_version,
                access_token,
                hwid_hash,
                game_user_id,
                game_username,
            } => {
                if identity.is_some() {
                    let _ = send_error(&out_tx, "already_authenticated", "Already authenticated").await;
                    continue;
                }
                if !(MIN_PROTOCOL_VERSION..=PROTOCOL_VERSION).contains(&protocol_version) {
                    let _ = send_error(
                        &out_tx,
                        "unsupported_version",
                        "Версия клиента устарела. Обновите ChatOverlay",
                    )
                    .await;
                    break;
                }

                let Some(version_tag) = validate_client_build_code(
                    client_hash.as_deref(),
                    &state.config.allowed_build_codes,
                    state.config.allow_opensource_build,
                ) else {
                    let _ = send_error(
                        &out_tx,
                        "unsupported_version",
                        "Неактуальная или неподтверждённая сборка клиента. Скачайте обновление",
                    )
                    .await;
                    break;
                };

                let norm_hwid = normalize_hwid_hash(Some(&hwid_hash));
                if norm_hwid.is_none() {
                    let _ = send_error(&out_tx, "invalid_client", "Invalid client hardware fingerprint").await;
                    break;
                }

                let uid = match verify_access_token(&access_token, &state.config.jwt_secret) {
                    Ok(uid) => uid,
                    Err(_) => {
                        let _ = send_error(&out_tx, "unauthorized", "Invalid or expired token").await;
                        break;
                    }
                };

                let clean_ext_id = game_user_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && s.len() <= 32 && s.chars().all(|c| c.is_ascii_digit()))
                    .map(str::to_string);
                let clean_ext_name = game_username
                    .as_deref()
                    .and_then(sanitize_display_name);

                if let Ok(Some(reason)) = check_global_ban(
                    &state.pool,
                    Some(&uid),
                    clean_ext_id.as_deref(),
                    Some(&ip_hash),
                    norm_hwid.as_deref(),
                )
                .await
                {
                    let _ = send_error(&out_tx, "banned", &format!("Доступ заблокирован: {reason}")).await;
                    break;
                }

                let outcome = record_telemetry_and_check_anomalies(
                    &state.pool,
                    &uid,
                    TelemetryInput {
                        ip_hash: Some(&ip_hash),
                        ip_prefix: Some(&ip_prefix),
                        geo,
                        hwid_hash: norm_hwid.as_deref(),
                        log_external_user_id: clean_ext_id.as_deref(),
                        log_external_username: clean_ext_name.as_deref(),
                    },
                )
                .await;
                let (effective_ext, alerts_changed) = match outcome {
                    Ok(o) => (o.allowed_ext_id.or_else(|| clean_ext_id.clone()), o.alerts_changed),
                    Err(_) => (clean_ext_id.clone(), false),
                };
                if alerts_changed {
                    state.emit_admin_event(AdminLiveEvent::AlertsChanged);
                }

                match fetch_user_summary_with_admin(&state.pool, &state.config, &uid, None).await {
                    Ok(Some((user, is_admin))) => {
                        if user.external_user_id.as_deref() != clean_ext_id.as_deref() {
                            if let Some(ref stored_ext) = user.external_user_id {
                                if let Ok(Some(reason)) = check_global_ban(
                                    &state.pool,
                                    Some(&uid),
                                    Some(stored_ext),
                                    Some(&ip_hash),
                                    norm_hwid.as_deref(),
                                )
                                .await
                                {
                                    let _ = send_error(
                                        &out_tx,
                                        "banned",
                                        &format!("Доступ заблокирован: {reason}"),
                                    )
                                    .await;
                                    break;
                                }
                            }
                        }
                        let conn_id = NEXT_CONN_ID.fetch_add(1, Ordering::Relaxed);
                        if let Some(ref prev) = identity {
                            if state.hub.unregister_online_user(&prev.user_id, prev.conn_id).await {
                                state.emit_admin_event(AdminLiveEvent::PresenceChanged {
                                    user_id: prev.user_id.clone(),
                                    is_online: false,
                                });
                            }
                        }
                        state.hub.set_conn_protocol(conn_id, protocol_version).await;
                        let became_online = state
                            .hub
                            .register_online_user(&uid, conn_id, version_tag.clone(), out_tx.clone())
                            .await;
                        if became_online {
                            state.emit_admin_event(AdminLiveEvent::PresenceChanged {
                                user_id: uid.clone(),
                                is_online: true,
                            });
                        }
                        let user_is_player_placeholder = user.username.to_ascii_lowercase().starts_with("player_")
                            || user.username.eq_ignore_ascii_case("player")
                            || user.display_name.eq_ignore_ascii_case("player");
                        if user_is_player_placeholder {
                            tracing::warn!(
                                user_id = %user.id,
                                username = %user.username,
                                display_name = %user.display_name,
                                game_user_id = ?clean_ext_id,
                                game_username = ?clean_ext_name,
                                client_version = ?client_version,
                                "WS Hello authenticated user with player placeholder name"
                            );
                        }
                        state.hub.set_cached_user_summary(&user).await;
                        identity = Some(ConnIdentity {
                            conn_id,
                            user_id: uid,
                            username: user.username.clone(),
                            external_user_id: user.external_user_id.clone().or(effective_ext),
                            hwid_hash: norm_hwid,
                            version_tag: version_tag.clone(),
                            protocol_version,
                        });
                        let _ = send_packet(
                            &out_tx,
                            &ServerPacket::Welcome {
                                protocol_version: PROTOCOL_VERSION,
                                user: user.clone(),
                                is_admin,
                                server_time: chrono::Utc::now().timestamp_millis(),
                            },
                        )
                        .await;
                        if protocol_version >= GROUP_PROTOCOL_MIN {
                            send_chat_lists_sync(&state, &out_tx, &user.id, &version_tag).await;
                        }
                        if let Some(manifest) = state.latest_manifest.read().await.clone() {
                            let should_notify = match (
                                client_version.as_deref().and_then(|v| semver::Version::parse(v.trim()).ok()),
                                semver::Version::parse(manifest.version.trim()).ok(),
                            ) {
                                (Some(cur), Some(rem)) => rem > cur,
                                _ => false,
                            };
                            if should_notify {
                                let _ = send_packet(&out_tx, &ServerPacket::UpdateAvailable { manifest }).await;
                            }
                        }
                    }
                    _ => {
                        let _ = send_error(&out_tx, "unauthorized", "User not found").await;
                        break;
                    }
                }
            }
            ClientPacket::Ping { ts } => {
                let _ = send_packet(&out_tx, &ServerPacket::Pong { ts }).await;
            }
            ClientPacket::LookupDmTarget { query } => {
                let Some(ref id) = identity else {
                    let _ = send_error(&out_tx, "unauthorized", "Authenticate first with HELLO").await;
                    continue;
                };
                if state
                    .typing_limiter
                    .check(&format!("dm_lookup:{}", id.user_id))
                    .await
                    .is_err()
                {
                    let _ = send_error(&out_tx, "rate_limited", "Слишком частый поиск игрока").await;
                    continue;
                }
                let user = resolve_dm_target_user(&state.pool, &state.config, &query, &id.user_id)
                    .await
                    .ok()
                    .flatten();
                let _ = send_packet(&out_tx, &ServerPacket::DmTargetResolved { query, user }).await;
            }
            ClientPacket::UpdateProfile {
                game_user_id,
                game_username,
                display_name,
            } => {
                let Some(ref mut id) = identity else {
                    continue;
                };
                if state
                    .auth_limiter
                    .check(&format!("ws_prof:{}", id.user_id))
                    .await
                    .is_err()
                {
                    continue;
                }
                let clean_ext_id = game_user_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && s.len() <= 32 && s.chars().all(|c| c.is_ascii_digit()))
                    .map(str::to_string);
                let clean_ext_name = game_username
                    .as_deref()
                    .and_then(sanitize_display_name);
                let clean_display_name = display_name
                    .as_deref()
                    .and_then(sanitize_display_name)
                    .or_else(|| clean_ext_name.clone());

                if let Some(ref ext_id) = clean_ext_id {
                    if let Ok(Some(reason)) = check_global_ban(
                        &state.pool,
                        Some(&id.user_id),
                        Some(ext_id),
                        Some(&ip_hash),
                        id.hwid_hash.as_deref(),
                    )
                    .await
                    {
                        let _ = send_error(&out_tx, "banned", &format!("Доступ заблокирован: {reason}")).await;
                        break;
                    }
                }

                let outcome = record_telemetry_and_check_anomalies(
                    &state.pool,
                    &id.user_id,
                    TelemetryInput {
                        ip_hash: Some(&ip_hash),
                        ip_prefix: Some(&ip_prefix),
                        geo,
                        hwid_hash: id.hwid_hash.as_deref(),
                        log_external_user_id: clean_ext_id.as_deref(),
                        log_external_username: clean_ext_name.as_deref(),
                    },
                )
                .await;

                let (spoof_blocked, id_matches_bound, alerts_changed) = match outcome {
                    Ok(o) => {
                        let matches = clean_ext_id.is_none()
                            || o.allowed_ext_id.as_deref() == clean_ext_id.as_deref();
                        if let Some(ext) = o.allowed_ext_id {
                            id.external_user_id = Some(ext);
                        }
                        (o.spoof_blocked, matches, o.alerts_changed)
                    }
                    Err(_) => (false, true, false),
                };
                if alerts_changed {
                    state.emit_admin_event(AdminLiveEvent::AlertsChanged);
                }

                let mut profile_updated = false;
                if !spoof_blocked && id_matches_bound {
                    if let Ok(safe_dn) = sanitize_unverified_display_name(
                        &state.pool,
                        &state.config,
                        &id.user_id,
                        clean_display_name.as_deref(),
                    )
                    .await
                    {
                        if update_auto_display_name(
                            &state.pool,
                            &id.user_id,
                            safe_dn.as_deref(),
                        )
                        .await
                        .is_ok()
                        {
                            profile_updated = true;
                        }
                    }
                }
                if profile_updated {
                    state.emit_admin_event(AdminLiveEvent::UserChanged {
                        user_id: Some(id.user_id.clone()),
                    });
                }

                if let Ok(Some((user, is_admin))) =
                    fetch_user_summary_with_admin(&state.pool, &state.config, &id.user_id, None)
                        .await
                {
                    state.hub.set_cached_user_summary(&user).await;
                    let _ = send_packet(
                        &out_tx,
                        &ServerPacket::Welcome {
                            protocol_version: PROTOCOL_VERSION,
                            user,
                            is_admin,
                            server_time: chrono::Utc::now().timestamp_millis(),
                        },
                    )
                    .await;
                }
            }
            ClientPacket::SetActiveBadge { badge_id } => {
                let Some(ref id) = identity else {
                    let _ = send_error(&out_tx, "unauthorized", "Authenticate first with HELLO").await;
                    continue;
                };
                if state
                    .auth_limiter
                    .check(&format!("ws_prof:{}", id.user_id))
                    .await
                    .is_err()
                {
                    let _ = send_error(&out_tx, "rate_limited", "Слишком много запросов").await;
                    continue;
                }
                match set_user_active_badge(
                    &state.pool,
                    &state.config,
                    &id.user_id,
                    badge_id.as_deref(),
                )
                .await
                {
                    Ok((user, _is_admin)) => {
                        let _ = broadcast_user_profile_refresh(&state, &user.id).await;
                        state.emit_admin_event(AdminLiveEvent::UserChanged {
                            user_id: Some(user.id),
                        });
                    }
                    Err(e) => {
                        let _ = send_error(&out_tx, "bad_request", &e.to_string()).await;
                    }
                }
            }
            ClientPacket::SetHideVerification { hide } => {
                let Some(ref id) = identity else {
                    let _ = send_error(&out_tx, "unauthorized", "Authenticate first with HELLO").await;
                    continue;
                };
                if state
                    .auth_limiter
                    .check(&format!("ws_prof:{}", id.user_id))
                    .await
                    .is_err()
                {
                    let _ = send_error(&out_tx, "rate_limited", "Слишком много запросов").await;
                    continue;
                }
                match set_user_hide_verification(&state.pool, &state.config, &id.user_id, hide)
                    .await
                {
                    Ok((user, _is_admin)) => {
                        let _ = broadcast_user_profile_refresh(&state, &user.id).await;
                        state.emit_admin_event(AdminLiveEvent::UserChanged {
                            user_id: Some(user.id),
                        });
                    }
                    Err(e) => {
                        let _ = send_error(&out_tx, "bad_request", &e.to_string()).await;
                    }
                }
            }
            ClientPacket::SubscribeRoom { room_id } => {
                let Some(ref id) = identity else {
                    let _ = send_error(&out_tx, "unauthorized", "Authenticate first with HELLO").await;
                    continue;
                };
                if !validate_room_id(&room_id) {
                    let _ = send_error(&out_tx, "invalid_room", "Invalid room identifier").await;
                    continue;
                }
                if !room_tasks.contains_key(&room_id) && room_tasks.len() >= MAX_ROOMS_PER_CONN {
                    let _ = send_error(&out_tx, "too_many_rooms", "Слишком много открытых комнат").await;
                    continue;
                }

                if let Err(e) = authorize_room_access(&state.pool, &id.user_id, &room_id).await {
                    let _ = send_error(&out_tx, "forbidden", &e.to_string()).await;
                    continue;
                }

                let hub_key = scoped_room_key(&id.version_tag, &room_id);
                let (history, online_info) = if !room_tasks.contains_key(&room_id) {
                    // Only DMs restore history from SQLite when re-opening after everyone disconnected.
                    // Game servers stay pure RAM while active and start fresh once everyone leaves
                    // (7-day DB logs remain stored strictly for moderation/report archives).
                    let initial_history = if (room_id.starts_with("dm:") || room_id.starts_with("group:"))
                        && !state.hub.has_room(&hub_key).await
                    {
                        load_recent_room_messages(
                            &state.pool,
                            &state.config,
                            &id.version_tag,
                            &room_id,
                            ROOM_RING_BUFFER_CAPACITY,
                        )
                        .await
                        .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    let (
                        mut rx,
                        recent,
                        count,
                        member_ids,
                        web_only_ids,
                        just_joined,
                        became_in_game,
                        visible_on_site,
                    ) = state
                        .hub
                        .subscribe(&hub_key, id.conn_id, &id.user_id, initial_history)
                        .await;
                    let fwd_tx = out_tx.clone();
                    let rid = room_id.clone();
                    let handle = tokio::spawn(async move {
                        loop {
                            match rx.recv().await {
                                Ok(payload) => {
                                    if fwd_tx.send(payload).await.is_err() {
                                        break;
                                    }
                                }
                                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                                    tracing::debug!(room_id = %rid, skipped, "WS subscriber lagged");
                                }
                                Err(broadcast::error::RecvError::Closed) => break,
                            }
                        }
                    });
                    room_tasks.insert(room_id.clone(), (hub_key.clone(), handle));
                    (
                        recent,
                        Some((
                            count,
                            member_ids,
                            web_only_ids,
                            just_joined,
                            became_in_game,
                            visible_on_site,
                        )),
                    )
                } else {
                    (Vec::new(), None)
                };

                let _ = send_packet(
                    &out_tx,
                    &ServerPacket::Subscribed {
                        room_id: room_id.clone(),
                    },
                )
                .await;

                let _ = send_packet(
                    &out_tx,
                    &ServerPacket::RoomHistory {
                        room_id: room_id.clone(),
                        messages: history,
                    },
                )
                .await;

                if let Some((
                    count,
                    member_ids,
                    web_only_ids,
                    just_joined,
                    became_in_game,
                    visible_on_site,
                )) = online_info
                {
                    let _ = send_packet(
                        &out_tx,
                        &ServerPacket::RoomVisibilityState {
                            room_id: room_id.clone(),
                            visible_on_site,
                        },
                    )
                    .await;
                    let _ = send_packet(
                        &out_tx,
                        &ServerPacket::RoomMembers {
                            room_id: room_id.clone(),
                            user_ids: member_ids.clone(),
                        },
                    )
                    .await;
                    if let Ok(mut members) = fetch_public_user_summaries(
                        &state.pool,
                        &state.config,
                        &member_ids,
                        Some(&room_id),
                    )
                    .await
                    {
                        for m in &mut members {
                            m.from_web = web_only_ids.contains(&m.id);
                        }
                        let _ = send_packet(
                            &out_tx,
                            &ServerPacket::RoomMembersInfo {
                                room_id: room_id.clone(),
                                members,
                            },
                        )
                        .await;
                    }
                    if let Ok(bytes) = encode_server_packet(&ServerPacket::RoomOnlineCount {
                        room_id: room_id.clone(),
                        count,
                    }) {
                        let arc = Arc::new(bytes);
                        let _ = out_tx.send(Arc::clone(&arc)).await;
                        state.hub.broadcast_bytes(&hub_key, arc).await;
                    }
                    if just_joined || became_in_game {
                        if just_joined {
                            if let Ok(bytes) = encode_server_packet(&ServerPacket::RoomMemberJoined {
                                room_id: room_id.clone(),
                                user_id: id.user_id.clone(),
                            }) {
                                state.hub.broadcast_bytes(&hub_key, Arc::new(bytes)).await;
                            }
                        }
                        if let Ok(Some(mut joined_user)) = fetch_user_summary(
                            &state.pool,
                            &state.config,
                            &id.user_id,
                            Some(&room_id),
                        )
                        .await
                        {
                            joined_user.badges.clear();
                            joined_user.can_hide_server = false;
                            joined_user.from_web = false;
                            if let Ok(bytes) = encode_server_packet(&ServerPacket::RoomMemberJoinedInfo {
                                room_id: room_id.clone(),
                                user: joined_user,
                            }) {
                                state.hub.broadcast_bytes(&hub_key, Arc::new(bytes)).await;
                            }
                        }
                        if room_id.starts_with("inst:") {
                            if let Some(place_id) = crate::analytics::parse_place_id(&room_id) {
                                let ext_opt = match id.external_user_id.as_deref() {
                                    Some(e) if !e.is_empty() => Some(e.to_string()),
                                    _ => state
                                        .hub
                                        .get_cached_user_summary(&id.user_id)
                                        .await
                                        .and_then(|u| u.external_user_id),
                                };
                                if let Some(ext_id) = ext_opt {
                                    state
                                        .analytics
                                        .record_place_join_in_room(&ext_id, &room_id, place_id);
                                }
                            }
                            state.emit_admin_event(AdminLiveEvent::PresenceChanged {
                                user_id: id.user_id.clone(),
                                is_online: true,
                            });
                            notify_user_groups_presence_change(&state, &id.user_id, &id.version_tag).await;
                        }
                        state.emit_admin_event(AdminLiveEvent::RoomsChanged);
                    }
                }
            }
            ClientPacket::UnsubscribeRoom { room_id } => {
                if let Some((hub_key, handle)) = room_tasks.remove(&room_id) {
                    handle.abort();
                    if let Some(conn_id) = identity.as_ref().map(|i| i.conn_id) {
                        handle_ws_room_unsubscribe(&state, &hub_key, &room_id, conn_id, true).await;
                    } else {
                        state.hub.cleanup_empty(&hub_key).await;
                    }
                }
                if room_id.starts_with("inst:") {
                    if let Some(ref id) = identity {
                        notify_user_groups_presence_change(&state, &id.user_id, &id.version_tag)
                            .await;
                    }
                }
                let _ = send_packet(&out_tx, &ServerPacket::Unsubscribed { room_id }).await;
            }
            ClientPacket::SetRoomVisibility {
                room_id,
                visible_on_site,
            } => {
                let Some(ref id) = identity else {
                    let _ = send_error(&out_tx, "unauthorized", "Authenticate first with HELLO").await;
                    continue;
                };
                if !validate_room_id(&room_id)
                    || !room_id.starts_with("inst:")
                    || !room_tasks.contains_key(&room_id)
                {
                    continue;
                }
                let can_hide = fetch_user_summary_with_admin(&state.pool, &state.config, &id.user_id, None)
                    .await
                    .ok()
                    .flatten()
                    .map(|(u, _)| u.can_hide_server)
                    .unwrap_or(false);
                if !can_hide {
                    let _ = send_error(
                        &out_tx,
                        "forbidden",
                        "Управление видимостью сервера доступно только при наличии доступа на аккаунте",
                    )
                    .await;
                    continue;
                }
                let hub_key = scoped_room_key(&id.version_tag, &room_id);
                if state.hub.set_room_site_visibility(&hub_key, visible_on_site).await {
                    if !visible_on_site {
                        evict_unauthorized_web_members_in_hidden_room(&state, &hub_key).await;
                    }
                    if let Ok(bytes) = encode_server_packet(&ServerPacket::RoomVisibilityState {
                        room_id,
                        visible_on_site,
                    }) {
                        state.hub.broadcast_bytes(&hub_key, Arc::new(bytes)).await;
                    }
                    state.emit_admin_event(AdminLiveEvent::RoomsChanged);
                }
            }
            ClientPacket::SendMessage {
                room_id,
                text,
                client_nonce,
            } => {
                let Some(ref id) = identity else {
                    let _ = send_error(&out_tx, "unauthorized", "Authenticate first with HELLO").await;
                    continue;
                };
                if !validate_room_id(&room_id) {
                    let _ = send_error(&out_tx, "invalid_room", "Invalid room identifier").await;
                    continue;
                }
                if state.msg_limiter.check(&id.user_id).await.is_err() {
                    let _ = send_error(
                        &out_tx,
                        "rate_limited",
                        "Вы отправляете сообщения слишком быстро",
                    )
                    .await;
                    continue;
                }

                let server_id = match authorize_room_access(&state.pool, &id.user_id, &room_id).await {
                    Ok(sid) => sid,
                    Err(e) => {
                        let _ = send_error(&out_tx, "forbidden", &e.to_string()).await;
                        continue;
                    }
                };

                let Some(sanitized) = sanitize_message_text(&text) else {
                    let _ = send_error(&out_tx, "empty_message", "Сообщение не может быть пустым").await;
                    continue;
                };

                let (kind, formatted_text) = classify_and_format_message(&sanitized);

                // Zero Trust: use server-cached UserSummary (invalidated on profile/admin edits)
                // or load from SQLite when channel-specific / uncached.
                let mut author = if server_id.is_none() {
                    if let Some(cached) = state.hub.get_cached_user_summary(&id.user_id).await {
                        cached
                    } else {
                        let Ok(Some((loaded, _))) = fetch_user_summary_with_admin(
                            &state.pool,
                            &state.config,
                            &id.user_id,
                            None,
                        )
                        .await
                        else {
                            let _ = send_error(&out_tx, "unauthorized", "Account unavailable").await;
                            break;
                        };
                        state.hub.set_cached_user_summary(&loaded).await;
                        loaded
                    }
                } else {
                    let Ok(Some((loaded, _))) = fetch_user_summary_with_admin(
                        &state.pool,
                        &state.config,
                        &id.user_id,
                        server_id.as_deref(),
                    )
                    .await
                    else {
                        let _ = send_error(&out_tx, "unauthorized", "Account unavailable").await;
                        break;
                    };
                    loaded
                };
                // Save RAM in the room ring buffer by omitting the full owned-badges list and private flags on messages
                author.badges.clear();
                author.can_hide_server = false;

                let msg_id = Uuid::new_v4().to_string();
                let now_ms = chrono::Utc::now().timestamp_millis();

                let chat_msg = ChatMessage {
                    id: msg_id,
                    room_id: room_id.clone(),
                    author: author.clone(),
                    text: formatted_text,
                    kind,
                    created_at: now_ms,
                    from_web: false,
                };

                // Broadcast immediately in RAM (zero SQLite lock latency), then persist asynchronously in batches!
                let hub_key = scoped_room_key(&id.version_tag, &room_id);
                if let Ok(encoded) = encode_server_packet(&ServerPacket::MessageCreate {
                    message: chat_msg.clone(),
                    client_nonce,
                }) {
                    state
                        .hub
                        .push_and_broadcast(&hub_key, chat_msg.clone(), Arc::new(encoded))
                        .await;
                }

                // If this is a DM room (`dm:user_a:user_b`), unhide for participants (Discord-style)
                // and push `DmIncoming` directly to recipient's active WS sessions.
                if let Some(rest) = room_id.strip_prefix("dm:") {
                    let _ = unhide_dm_thread_all(&state.pool, &room_id).await;
                    let mut parts = rest.split(':');
                    if let (Some(a), Some(b), None) = (parts.next(), parts.next(), parts.next()) {
                        let recipient = if a == id.user_id { b } else { a };
                        if recipient != id.user_id {
                            if let Ok(dm_pkt) = encode_server_packet(&ServerPacket::DmIncoming {
                                room_id: room_id.clone(),
                                peer: author,
                                message: chat_msg.clone(),
                            }) {
                                state
                                    .hub
                                    .notify_user_in_version(
                                        recipient,
                                        &id.version_tag,
                                        Arc::new(dm_pkt),
                                    )
                                    .await;
                            }
                        }
                    }
                } else if let Some(group_id) = room_id.strip_prefix("group:") {
                    let _ = touch_group_last_message(&state.pool, group_id, now_ms).await;
                }

                state.emit_admin_event(AdminLiveEvent::RoomMessage {
                    scoped_key: hub_key.clone(),
                    message: chat_msg.clone(),
                });
                state.enqueue_message_log(id.version_tag.clone(), chat_msg);
                state.maybe_inject_room_announcement(&hub_key, &room_id).await;
            }
            ClientPacket::ReportMessage {
                room_id,
                message_id,
                reason,
            } => {
                let Some(ref id) = identity else {
                    let _ = send_error(&out_tx, "unauthorized", "Authenticate first with HELLO").await;
                    continue;
                };
                if !validate_room_id(&room_id) || !room_tasks.contains_key(&room_id) {
                    let _ = send_error(&out_tx, "invalid_room", "Invalid or unsubscribed room identifier").await;
                    continue;
                }
                if let Err(e) = authorize_room_access(&state.pool, &id.user_id, &room_id).await {
                    let _ = send_error(&out_tx, "forbidden", &e.to_string()).await;
                    continue;
                }
                if state.report_limiter.check(&id.user_id).await.is_err() {
                    let _ = send_error(&out_tx, "rate_limited", "Слишком много жалоб, подождите минуту").await;
                    continue;
                }
                let clean_reason: String = sanitize_message_text(&reason)
                    .unwrap_or_else(|| "Нарушение правил".to_string())
                    .chars()
                    .take(MAX_REPORT_REASON_LEN)
                    .collect();

                let hub_key = scoped_room_key(&id.version_tag, &room_id);
                let snapshot = match state.hub.snapshot_report_context(&hub_key, &message_id).await {
                    Some(pair) => Some(pair),
                    None => snapshot_report_context_from_db(
                        &state.pool,
                        &state.config,
                        &id.version_tag,
                        &room_id,
                        &message_id,
                    )
                    .await
                    .ok()
                    .flatten(),
                };
                let Some((target_msg, context)) = snapshot else {
                    let _ = send_error(
                        &out_tx,
                        "not_found",
                        "Сообщение уже удалено из буфера памяти",
                    )
                    .await;
                    continue;
                };

                if target_msg.author.id == id.user_id {
                    let _ = send_error(&out_tx, "bad_request", "Нельзя пожаловаться на себя").await;
                    continue;
                }

                match create_report(
                    &state.pool,
                    &room_id,
                    &target_msg,
                    &context,
                    &id.user_id,
                    &id.username,
                    &clean_reason,
                )
                .await
                {
                    Ok(report_id) => {
                        state.emit_admin_event(AdminLiveEvent::ReportsChanged);
                        let _ = send_packet(&out_tx, &ServerPacket::ReportSubmitted { report_id }).await;
                    }
                    Err(err) => {
                        tracing::error!(error = %err, "Failed to persist report");
                        let _ = send_error(&out_tx, "internal_error", "Не удалось отправить жалобу").await;
                    }
                }
            }
            ClientPacket::Typing { room_id, is_typing } => {
                let Some(ref id) = identity else {
                    continue;
                };
                if !validate_room_id(&room_id) || !room_tasks.contains_key(&room_id) {
                    continue;
                }
                if (room_id.starts_with("group:") || room_id.starts_with("dm:"))
                    && authorize_room_access(&state.pool, &id.user_id, &room_id)
                        .await
                        .is_err()
                {
                    if let Some((hub_key, handle)) = room_tasks.remove(&room_id) {
                        handle.abort();
                        handle_ws_room_unsubscribe(&state, &hub_key, &room_id, id.conn_id, false).await;
                    }
                    continue;
                }
                if state
                    .typing_limiter
                    .check(&format!("typ:{}", id.user_id))
                    .await
                    .is_err()
                {
                    continue;
                }
                let cached_user = if let Some(u) = state.hub.get_cached_user_summary(&id.user_id).await {
                    Some(u)
                } else if let Ok(Some((u, _))) =
                    fetch_user_summary_with_admin(&state.pool, &state.config, &id.user_id, None)
                        .await
                {
                    state.hub.set_cached_user_summary(&u).await;
                    Some(u)
                } else {
                    None
                };
                if let Some(user) = cached_user {
                    let hub_key = scoped_room_key(&id.version_tag, &room_id);
                    if let Ok(bytes) = encode_server_packet(&ServerPacket::TypingState {
                        room_id: room_id.clone(),
                        user_id: user.id.clone(),
                        username: user.username.clone(),
                        display_name: user.display_name.clone(),
                        custom_nick: user.custom_nick.clone(),
                        external_username: user.external_username.clone(),
                        is_typing,
                        from_web: false,
                    }) {
                        state.hub.broadcast_bytes(&hub_key, Arc::new(bytes)).await;
                    }
                    if (room_id.starts_with("inst:") || room_id.starts_with("world:"))
                        && !state.hub.is_room_hidden_on_site(&hub_key).await
                    {
                        state.emit_admin_event(AdminLiveEvent::RoomTyping {
                            scoped_key: hub_key,
                            user_id: user.id,
                            username: user.username,
                            display_name: user.display_name,
                            custom_nick: user.custom_nick,
                            external_username: user.external_username,
                            from_web: false,
                            is_typing,
                        });
                    }
                }
            }
            ClientPacket::ClientDiagnostic {
                reason,
                game_user_id,
                game_username,
                client_version,
                log_excerpt,
            } => {
                let Some(ref id) = identity else {
                    continue;
                };
                if state
                    .report_limiter
                    .check(&format!("diag:{}", id.user_id))
                    .await
                    .is_err()
                {
                    continue;
                }
                tracing::warn!(
                    user_id = %id.user_id,
                    username = %id.username,
                    reason = %reason,
                    game_user_id = ?game_user_id,
                    game_username = ?game_username,
                    client_version = ?client_version,
                    "Received client player diagnostic log"
                );
                insert_player_diagnostic(
                    &state.pool,
                    PlayerDiagnosticInput {
                        user_id: Some(&id.user_id),
                        reason: &reason,
                        username: Some(&id.username),
                        display_name: None,
                        game_user_id: game_user_id.as_deref(),
                        game_username: game_username.as_deref(),
                        client_version: client_version.as_deref(),
                        log_excerpt: Some(&log_excerpt),
                    },
                )
                .await;
            }
            ClientPacket::SyncChatLists => {
                let Some(ref id) = identity else {
                    continue;
                };
                if state
                    .typing_limiter
                    .check(&format!("grp_sync:{}", id.user_id))
                    .await
                    .is_err()
                {
                    continue;
                }
                if id.protocol_version >= GROUP_PROTOCOL_MIN {
                    send_chat_lists_sync(&state, &out_tx, &id.user_id, &id.version_tag).await;
                }
            }
            ClientPacket::CreateGroup {
                title,
                invite_queries,
            } => {
                let Some(ref id) = identity else {
                    continue;
                };
                if state
                    .auth_limiter
                    .check(&format!("grp_create:{}", id.user_id))
                    .await
                    .is_err()
                {
                    let _ = send_error(&out_tx, "rate_limited", "Подождите перед созданием новой группы").await;
                    continue;
                }
                let online_ids = state.hub.online_in_game_user_ids().await;
                match create_group_chat(
                    &state.pool,
                    &state.config,
                    &id.user_id,
                    &title,
                    &invite_queries,
                    &online_ids,
                )
                .await
                {
                    Ok((group, invites)) => {
                        let _ = send_packet(
                            &out_tx,
                            &ServerPacket::GroupUpdated {
                                group: group.clone(),
                            },
                        )
                        .await;
                        for (target_uid, invite) in invites {
                            if let Ok(bytes) = encode_server_packet(&ServerPacket::GroupInviteReceived {
                                invite,
                            }) {
                                state
                                    .hub
                                    .notify_user_min_proto(
                                        &target_uid,
                                        &id.version_tag,
                                        GROUP_PROTOCOL_MIN,
                                        Arc::new(bytes),
                                    )
                                    .await;
                            }
                        }
                    }
                    Err(e) => {
                        let _ = send_error(&out_tx, "group_error", &e.to_string()).await;
                    }
                }
            }
            ClientPacket::InviteToGroup { group_id, query } => {
                let Some(ref id) = identity else {
                    continue;
                };
                if state
                    .typing_limiter
                    .check(&format!("grp_inv:{}", id.user_id))
                    .await
                    .is_err()
                {
                    let _ = send_error(&out_tx, "rate_limited", "Слишком частые приглашения").await;
                    continue;
                }
                match invite_user_to_group(&state.pool, &state.config, &group_id, &id.user_id, &query)
                    .await
                {
                    Ok((target_uid, target_name, invite)) => {
                        let _ = send_packet(
                            &out_tx,
                            &ServerPacket::GroupInviteSent {
                                group_id,
                                target_name,
                            },
                        )
                        .await;
                        if let Ok(bytes) = encode_server_packet(&ServerPacket::GroupInviteReceived {
                            invite,
                        }) {
                            state
                                .hub
                                .notify_user_min_proto(
                                    &target_uid,
                                    &id.version_tag,
                                    GROUP_PROTOCOL_MIN,
                                    Arc::new(bytes),
                                )
                                .await;
                        }
                    }
                    Err(e) => {
                        let _ = send_error(&out_tx, "group_invite_error", &e.to_string()).await;
                    }
                }
            }
            ClientPacket::RespondGroupInvite { group_id, accept } => {
                let Some(ref id) = identity else {
                    continue;
                };
                let online_ids = state.hub.online_in_game_user_ids().await;
                match respond_group_invite(
                    &state.pool,
                    &state.config,
                    &group_id,
                    &id.user_id,
                    accept,
                    &online_ids,
                )
                .await
                {
                    Ok(opt_group) => {
                        let _ = send_packet(
                            &out_tx,
                            &ServerPacket::GroupInviteResolved {
                                group_id: group_id.clone(),
                                accepted: accept,
                            },
                        )
                        .await;
                        if let Some(group) = opt_group {
                            broadcast_group_update_to_members(&state, &group, &id.version_tag).await;
                        }
                    }
                    Err(e) => {
                        let _ = send_error(&out_tx, "group_error", &e.to_string()).await;
                    }
                }
            }
            ClientPacket::LeaveGroup { group_id } => {
                let Some(ref id) = identity else {
                    continue;
                };
                let online_ids = state.hub.online_in_game_user_ids().await;
                match leave_group_chat(&state.pool, &state.config, &group_id, &id.user_id, &online_ids)
                    .await
                {
                    Ok(opt_group) => {
                        let room_id = format!("group:{group_id}");
                        if let Some((hub_key, handle)) = room_tasks.remove(&room_id) {
                            handle.abort();
                            handle_ws_room_unsubscribe(&state, &hub_key, &room_id, id.conn_id, false).await;
                        }
                        let _ = send_packet(
                            &out_tx,
                            &ServerPacket::GroupRemoved {
                                group_id: group_id.clone(),
                                reason: None,
                            },
                        )
                        .await;
                        if let Some(group) = opt_group {
                            broadcast_group_update_to_members(&state, &group, &id.version_tag).await;
                        }
                    }
                    Err(e) => {
                        let _ = send_error(&out_tx, "group_error", &e.to_string()).await;
                    }
                }
            }
            ClientPacket::DeleteGroup { group_id } => {
                let Some(ref id) = identity else {
                    continue;
                };
                match delete_group_chat(&state.pool, &group_id, &id.user_id).await {
                    Ok(affected_uids) => {
                        let room_id = format!("group:{group_id}");
                        if let Some((hub_key, handle)) = room_tasks.remove(&room_id) {
                            handle.abort();
                            handle_ws_room_unsubscribe(&state, &hub_key, &room_id, id.conn_id, false).await;
                        }
                        if let Ok(bytes) = encode_server_packet(&ServerPacket::GroupRemoved {
                            group_id,
                            reason: Some("Группа удалена создателем".to_string()),
                        }) {
                            let arc = Arc::new(bytes);
                            for uid in affected_uids {
                                state
                                    .hub
                                    .notify_user_min_proto(
                                        &uid,
                                        &id.version_tag,
                                        GROUP_PROTOCOL_MIN,
                                        Arc::clone(&arc),
                                    )
                                    .await;
                            }
                        }
                    }
                    Err(e) => {
                        let _ = send_error(&out_tx, "group_error", &e.to_string()).await;
                    }
                }
            }
            ClientPacket::GetGroupDetails { group_id } => {
                let Some(ref id) = identity else {
                    continue;
                };
                if state
                    .typing_limiter
                    .check(&format!("grp_det:{}", id.user_id))
                    .await
                    .is_err()
                {
                    continue;
                }
                let online_ids = state.hub.online_in_game_user_ids().await;
                if let Ok(group) = get_group_summary_for_member(
                    &state.pool,
                    &state.config,
                    &group_id,
                    &id.user_id,
                    &online_ids,
                )
                .await
                {
                    let _ = send_packet(&out_tx, &ServerPacket::GroupUpdated { group }).await;
                }
            }
            ClientPacket::HideDmThread { room_id } => {
                let Some(ref id) = identity else {
                    continue;
                };
                if authorize_room_access(&state.pool, &id.user_id, &room_id)
                    .await
                    .is_err()
                    || !room_id.starts_with("dm:")
                {
                    continue;
                }
                if let Some((hub_key, handle)) = room_tasks.remove(&room_id) {
                    handle.abort();
                    handle_ws_room_unsubscribe(&state, &hub_key, &room_id, id.conn_id, false).await;
                }
                let now_ms = chrono::Utc::now().timestamp_millis();
                let _ = hide_dm_thread_for_user(&state.pool, &id.user_id, &room_id, now_ms).await;
                let _ = send_packet(&out_tx, &ServerPacket::DmThreadHidden { room_id }).await;
            }
        }
    }

    let conn_id_opt = identity.as_ref().map(|i| i.conn_id);
    let mut disconnected_user: Option<(String, String)> = None;
    if let Some(ref id) = identity {
        if state.hub.unregister_online_user(&id.user_id, id.conn_id).await {
            state.emit_admin_event(AdminLiveEvent::PresenceChanged {
                user_id: id.user_id.clone(),
                is_online: false,
            });
            disconnected_user = Some((id.user_id.clone(), id.version_tag.clone()));
        }
        touch_user_last_seen(&state.pool, &id.user_id).await;
    }
    let had_rooms = !room_tasks.is_empty();
    for (room_id, (hub_key, handle)) in room_tasks {
        handle.abort();
        if let Some(conn_id) = conn_id_opt {
            handle_ws_room_unsubscribe(&state, &hub_key, &room_id, conn_id, false).await;
        } else {
            state.hub.cleanup_empty(&hub_key).await;
        }
    }
    if let Some((uid, vtag)) = disconnected_user {
        notify_user_groups_presence_change(&state, &uid, &vtag).await;
    }
    if had_rooms {
        state.emit_admin_event(AdminLiveEvent::RoomsChanged);
    }
    drop(out_tx);
    let _ = writer_task.await;
}

async fn handle_ws_room_unsubscribe(
    state: &AppState,
    hub_key: &str,
    room_id: &str,
    conn_id: u64,
    emit_rooms_changed: bool,
) {
    if let Some((count, left_uid, transitioned_to_web_uid)) =
        state.hub.unsubscribe(hub_key, conn_id).await
    {
        if let Ok(bytes) = encode_server_packet(&ServerPacket::RoomOnlineCount {
            room_id: room_id.to_string(),
            count,
        }) {
            state.hub.broadcast_bytes(hub_key, Arc::new(bytes)).await;
        }
        if let Some(uid) = left_uid {
            if let Ok(bytes) = encode_server_packet(&ServerPacket::RoomMemberLeft {
                room_id: room_id.to_string(),
                user_id: uid.clone(),
            }) {
                state.hub.broadcast_bytes(hub_key, Arc::new(bytes)).await;
            }
            if room_id.starts_with("inst:") && emit_rooms_changed {
                state.emit_admin_event(AdminLiveEvent::PresenceChanged {
                    user_id: uid.clone(),
                    is_online: true,
                });
                let raw_vtag = hub_key.split_once('|').map(|(v, _)| v).unwrap_or("ver:inst");
                let vtag = raw_vtag.strip_prefix("ver:").unwrap_or(raw_vtag);
                notify_user_groups_presence_change(state, &uid, vtag).await;
            }
        } else if let Some(uid) = transitioned_to_web_uid {
            if let Ok(Some(mut web_user)) =
                fetch_user_summary(&state.pool, &state.config, &uid, Some(room_id)).await
            {
                web_user.badges.clear();
                web_user.can_hide_server = false;
                web_user.from_web = true;
                if let Ok(bytes) = encode_server_packet(&ServerPacket::RoomMemberJoinedInfo {
                    room_id: room_id.to_string(),
                    user: web_user,
                }) {
                    state.hub.broadcast_bytes(hub_key, Arc::new(bytes)).await;
                }
            }
        }
        evict_unauthorized_web_members_in_hidden_room(state, hub_key).await;
    } else {
        state.clear_room_announcements(hub_key).await;
    }
    if emit_rooms_changed {
        state.emit_admin_event(AdminLiveEvent::RoomsChanged);
    }
}

pub async fn evict_unauthorized_web_members_in_hidden_room(state: &AppState, hub_key: &str) {
    if !state.hub.is_room_hidden_on_site(hub_key).await {
        return;
    }
    let accounts = state.hub.list_web_member_accounts_in_room(hub_key).await;
    if accounts.is_empty() {
        return;
    }
    let mut to_evict = Vec::new();
    for acc_id in accounts {
        let uids = list_user_ids_for_web_account(&state.pool, &acc_id)
            .await
            .unwrap_or_default();
        if !state.hub.is_any_user_in_game_room(hub_key, &uids).await {
            to_evict.push(acc_id);
        }
    }
    if !to_evict.is_empty() {
        let deltas = state.hub.evict_web_accounts_in_room(hub_key, &to_evict).await;
        apply_web_room_deltas(state, deltas).await;
    }
}

pub async fn apply_web_room_deltas(state: &AppState, deltas: Vec<WebRoomDelta>) {
    if deltas.is_empty() {
        return;
    }
    for d in deltas {
        if let Ok(bytes) = encode_server_packet(&ServerPacket::RoomOnlineCount {
            room_id: d.room_id.clone(),
            count: d.online_count,
        }) {
            state.hub.broadcast_bytes(&d.scoped_key, Arc::new(bytes)).await;
        }
        for uid in d.left_user_ids {
            if let Ok(bytes) = encode_server_packet(&ServerPacket::RoomMemberLeft {
                room_id: d.room_id.clone(),
                user_id: uid,
            }) {
                state.hub.broadcast_bytes(&d.scoped_key, Arc::new(bytes)).await;
            }
        }
        for uid in d.joined_user_ids {
            if let Ok(bytes) = encode_server_packet(&ServerPacket::RoomMemberJoined {
                room_id: d.room_id.clone(),
                user_id: uid.clone(),
            }) {
                state.hub.broadcast_bytes(&d.scoped_key, Arc::new(bytes)).await;
            }
            if let Ok(Some(mut joined_user)) =
                fetch_user_summary(&state.pool, &state.config, &uid, Some(&d.room_id)).await
            {
                joined_user.badges.clear();
                joined_user.can_hide_server = false;
                joined_user.from_web = true;
                if let Ok(bytes) = encode_server_packet(&ServerPacket::RoomMemberJoinedInfo {
                    room_id: d.room_id.clone(),
                    user: joined_user,
                }) {
                    state.hub.broadcast_bytes(&d.scoped_key, Arc::new(bytes)).await;
                }
            }
        }
    }
    state.emit_admin_event(AdminLiveEvent::RoomsChanged);
}

async fn send_packet(tx: &mpsc::Sender<Arc<Vec<u8>>>, packet: &ServerPacket) -> Result<(), ()> {
    let encoded = encode_server_packet(packet).map_err(|_| ())?;
    tx.send(Arc::new(encoded)).await.map_err(|_| ())
}

async fn send_error(tx: &mpsc::Sender<Arc<Vec<u8>>>, code: &str, message: &str) -> Result<(), ()> {
    send_packet(
        tx,
        &ServerPacket::Error {
            code: code.to_string(),
            message: message.to_string(),
        },
    )
    .await
}

/// Pushes an updated `Welcome` (with full owned badges list) to the user's own
/// online WS sessions and broadcasts `ServerPacket::UserUpdated` to all active rooms
/// containing that user's messages (updating cached room history too).
pub async fn broadcast_user_profile_refresh(state: &AppState, user_id: &str) {
    let Ok(Some((user, is_admin))) =
        fetch_user_summary_with_admin(&state.pool, &state.config, user_id, None).await
    else {
        state.hub.invalidate_cached_user(user_id).await;
        return;
    };
    state.hub.set_cached_user_summary(&user).await;

    if let Ok(welcome_bytes) = encode_server_packet(&ServerPacket::Welcome {
        protocol_version: PROTOCOL_VERSION,
        user: user.clone(),
        is_admin,
        server_time: chrono::Utc::now().timestamp_millis(),
    }) {
        state
            .hub
            .notify_user(user_id, Arc::new(welcome_bytes))
            .await;
    }

    let mut public_user = user;
    public_user.badges.clear();
    public_user.can_hide_server = false;
    if let Ok(update_bytes) = encode_server_packet(&ServerPacket::UserUpdated {
        user: public_user.clone(),
    }) {
        state
            .hub
            .update_user_and_broadcast(&public_user, Arc::new(update_bytes))
            .await;
    }
}

async fn send_chat_lists_sync(
    state: &AppState,
    tx: &mpsc::Sender<Arc<Vec<u8>>>,
    user_id: &str,
    version_tag: &str,
) {
    let online_ids = state.hub.online_in_game_user_ids().await;
    if let Ok((groups, invites, dms)) = list_user_chat_lists(
        &state.pool,
        &state.config,
        user_id,
        version_tag,
        &online_ids,
        RETENTION_7D_MS,
    )
    .await
    {
        let _ = send_packet(
            tx,
            &ServerPacket::ChatListsSync {
                groups,
                invites,
                dms,
            },
        )
        .await;
    }
}

async fn broadcast_group_update_to_members(
    state: &AppState,
    group: &chatoverlay_shared::GroupSummary,
    version_tag: &str,
) {
    let Ok(bytes) = encode_server_packet(&ServerPacket::GroupUpdated {
        group: group.clone(),
    }) else {
        return;
    };
    let arc = Arc::new(bytes);
    for m in &group.members {
        state
            .hub
            .notify_user_min_proto(&m.user.id, version_tag, GROUP_PROTOCOL_MIN, Arc::clone(&arc))
            .await;
    }
}

async fn notify_user_groups_presence_change(
    state: &AppState,
    user_id: &str,
    version_tag: &str,
) {
    let Ok(group_ids) = list_user_accepted_group_ids(&state.pool, user_id).await else {
        return;
    };
    if group_ids.is_empty() {
        return;
    }
    let online_ids = state.hub.online_in_game_user_ids().await;
    for gid in group_ids {
        if let Ok(group) =
            get_group_summary_for_member(&state.pool, &state.config, &gid, user_id, &online_ids)
                .await
        {
            broadcast_group_update_to_members(state, &group, version_tag).await;
        }
    }
}
