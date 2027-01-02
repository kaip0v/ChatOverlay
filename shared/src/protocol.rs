use serde::{Deserialize, Serialize};

pub const MIN_PROTOCOL_VERSION: u16 = 5;
pub const PROTOCOL_VERSION: u16 = 8;
pub const MAX_GROUP_TITLE_LEN: usize = 24;
pub const MAX_GROUP_MEMBERS: usize = 20;
pub const MAX_GROUPS_PER_USER: usize = 10;
pub const MIN_BUILD_CODE_LEN: usize = 32;
pub const MAX_BUILD_CODE_LEN: usize = 128;
/// Fallback 64-char build code embedded when compiling directly from open-source
/// without a release `.build_code.key` / `CHATOVERLAY_BUILD_CODE`. Isolated from official releases.
pub const OPENSOURCE_FALLBACK_BUILD_CODE: &str =
    "opensource-selfbuild-0000000000000000000000000000000000000000000";
pub const MAX_MESSAGE_LEN: usize = 256;
pub const MAX_REPORT_REASON_LEN: usize = 160;
pub const MIN_USERNAME_LEN: usize = 3;
pub const MAX_USERNAME_LEN: usize = 24;
pub const MIN_PASSWORD_LEN: usize = 8;
pub const MAX_PASSWORD_LEN: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    Normal,
    RpAction,
    Ooc,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoomKind {
    Instance,
    World,
    CustomChannel,
    DirectMessage,
    Group,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupMemberInfo {
    pub user: UserSummary,
    pub is_owner: bool,
    pub is_online: bool,
    pub joined_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupSummary {
    pub id: String,
    pub room_id: String,
    pub title: String,
    pub owner_user_id: String,
    pub members: Vec<GroupMemberInfo>,
    pub online_count: u32,
    pub last_message_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupInviteInfo {
    pub invite_id: String,
    pub group_id: String,
    pub group_title: String,
    pub inviter: UserSummary,
    pub member_count: u32,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmThreadSummary {
    pub room_id: String,
    pub peer: UserSummary,
    pub last_message_at: i64,
    #[serde(default)]
    pub last_preview: Option<String>,
    #[serde(default)]
    pub unread: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserSummary {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub verified: bool,
    #[serde(default)]
    pub verified_note: Option<String>,
    #[serde(default)]
    pub hide_verification: bool,
    #[serde(default)]
    pub active_badge: Option<String>,
    #[serde(default)]
    pub badges: Vec<String>,
    pub role_color: Option<String>,
    pub role_name: Option<String>,
    pub external_user_id: Option<String>,
    pub external_username: Option<String>,
    #[serde(default)]
    pub custom_prefix: Option<String>,
    #[serde(default)]
    pub custom_prefix_color: Option<String>,
    #[serde(default)]
    pub custom_nick: Option<String>,
    #[serde(default)]
    pub custom_suffix: Option<String>,
    #[serde(default)]
    pub custom_suffix_color: Option<String>,
    #[serde(default)]
    pub web_linked: bool,
    #[serde(default)]
    pub can_hide_server: bool,
    #[serde(default)]
    pub from_web: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnnouncementKind {
    Ad,
    AdminNotice,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatAnnouncement {
    pub id: String,
    pub kind: AnnouncementKind,
    pub title: String,
    pub subtitle: String,
    #[serde(default)]
    pub url: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: String,
    pub room_id: String,
    pub author: UserSummary,
    pub text: String,
    pub kind: MessageKind,
    pub created_at: i64,
    #[serde(default)]
    pub from_web: bool,
}

/// Packets sent from Client -> Server over WSS (encoded as MessagePack).
/// Client NEVER sends author, userId, role, or verified status on messages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", content = "d", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ClientPacket {
    Hello {
        protocol_version: u16,
        #[serde(default)]
        client_hash: Option<String>,
        #[serde(default)]
        client_version: Option<String>,
        access_token: String,
        hwid_hash: String,
        game_user_id: Option<String>,
        game_username: Option<String>,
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
    Ping {
        ts: i64,
    },
    UpdateProfile {
        game_user_id: Option<String>,
        game_username: Option<String>,
        display_name: Option<String>,
    },
    SetActiveBadge {
        badge_id: Option<String>,
    },
    SetHideVerification {
        hide: bool,
    },
    Typing {
        room_id: String,
        is_typing: bool,
    },
    ClientDiagnostic {
        reason: String,
        game_user_id: Option<String>,
        game_username: Option<String>,
        #[serde(default)]
        client_version: Option<String>,
        log_excerpt: String,
    },
    LookupDmTarget {
        query: String,
    },
    SyncChatLists,
    CreateGroup {
        title: String,
        #[serde(default)]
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

/// Packets sent from Server -> Client over WSS (encoded as MessagePack).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", content = "d", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ServerPacket {
    Welcome {
        protocol_version: u16,
        user: UserSummary,
        is_admin: bool,
        server_time: i64,
    },
    RoomHistory {
        room_id: String,
        messages: Vec<ChatMessage>,
    },
    MessageCreate {
        message: ChatMessage,
        client_nonce: Option<String>,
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
    Subscribed {
        room_id: String,
    },
    Unsubscribed {
        room_id: String,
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
    PurgeUserMessages {
        user_ids: Vec<String>,
        external_user_id: Option<String>,
    },
    ReportSubmitted {
        report_id: String,
    },
    TypingState {
        room_id: String,
        user_id: String,
        username: String,
        display_name: String,
        custom_nick: Option<String>,
        external_username: Option<String>,
        is_typing: bool,
        #[serde(default)]
        from_web: bool,
    },
    UpdateAvailable {
        manifest: UpdateManifest,
    },
    ChatAnnouncement {
        #[serde(default)]
        room_id: Option<String>,
        announcement: ChatAnnouncement,
    },
    RemoveAnnouncement {
        announcement_id: String,
    },
    Error {
        code: String,
        message: String,
    },
    Pong {
        ts: i64,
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
        #[serde(default)]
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

pub fn encode_client_packet(packet: &ClientPacket) -> Result<Vec<u8>, rmp_serde::encode::Error> {
    rmp_serde::to_vec_named(packet)
}

pub fn decode_client_packet(bytes: &[u8]) -> Result<ClientPacket, rmp_serde::decode::Error> {
    rmp_serde::from_slice(bytes)
}

pub fn encode_server_packet(packet: &ServerPacket) -> Result<Vec<u8>, rmp_serde::encode::Error> {
    rmp_serde::to_vec_named(packet)
}

pub fn decode_server_packet(bytes: &[u8]) -> Result<ServerPacket, rmp_serde::decode::Error> {
    rmp_serde::from_slice(bytes)
}

// --- HTTP API DTOs ---

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterRequest {
    pub username: String,
    pub password: String,
    pub display_name: Option<String>,
    pub hwid_hash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
    pub hwid_hash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefreshRequest {
    pub refresh_token: String,
    pub hwid_hash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoAuthRequest {
    pub device_key: String,
    pub hwid_hash: Option<String>,
    pub game_user_id: Option<String>,
    pub game_username: Option<String>,
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in_secs: u64,
    pub user: UserSummary,
    pub is_admin: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportContextLine {
    pub id: String,
    pub author_username: String,
    pub author_display_name: String,
    pub external_user_id: Option<String>,
    pub text: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminReportView {
    pub id: String,
    pub room_id: String,
    #[serde(default)]
    pub message_id: String,
    pub target_user_id: String,
    pub target_username: String,
    pub target_external_user_id: Option<String>,
    pub target_external_username: Option<String>,
    pub reporter_username: String,
    pub reason: String,
    pub message_text: String,
    pub context: Vec<ReportContextLine>,
    pub status: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminBanRequest {
    pub report_id: Option<String>,
    pub target_user_id: Option<String>,
    pub external_user_id: Option<String>,
    pub reason: String,
    pub duration_hours: Option<i64>,
    pub ban_ip: bool,
    pub ban_hwid: bool,
    pub ban_external_id: bool,
    #[serde(default)]
    pub delete_messages: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminVerifyRequest {
    pub user_id: Option<String>,
    pub external_user_id: Option<String>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminUserLookupItem {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub verified: bool,
    #[serde(default)]
    pub active_badge: Option<String>,
    #[serde(default)]
    pub badges: Vec<String>,
    #[serde(default)]
    pub role_color: Option<String>,
    pub external_user_id: Option<String>,
    pub external_username: Option<String>,
    #[serde(default)]
    pub custom_prefix: Option<String>,
    #[serde(default)]
    pub custom_prefix_color: Option<String>,
    #[serde(default)]
    pub custom_nick: Option<String>,
    #[serde(default)]
    pub custom_suffix: Option<String>,
    #[serde(default)]
    pub custom_suffix_color: Option<String>,
    #[serde(default)]
    pub is_banned: bool,
    pub created_at: i64,
    #[serde(default)]
    pub last_seen_at: i64,
    #[serde(default)]
    pub is_online: bool,
    #[serde(default)]
    pub in_game: bool,
    #[serde(default)]
    pub web_online: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminUsersPage {
    pub items: Vec<AdminUserLookupItem>,
    pub total: i64,
    pub page: i64,
    pub page_size: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminCustomTagsRequest {
    pub user_id: Option<String>,
    pub external_user_id: Option<String>,
    pub custom_prefix: Option<String>,
    pub custom_prefix_color: Option<String>,
    pub custom_nick: Option<String>,
    pub custom_suffix: Option<String>,
    pub custom_suffix_color: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminBadgeRequest {
    pub user_id: Option<String>,
    pub external_user_id: Option<String>,
    pub badge_id: String,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminColorRequest {
    pub user_id: Option<String>,
    pub external_user_id: Option<String>,
    pub color: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminDeviceRecord {
    pub kind: String,
    pub value_hash: String,
    pub hint: Option<String>,
    pub status: String,
    pub first_seen_at: i64,
    pub last_seen_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminSecurityAlertView {
    pub id: String,
    pub user_id: String,
    pub username: String,
    pub display_name: String,
    pub external_user_id: Option<String>,
    pub alert_type: String,
    pub old_value: Option<String>,
    pub new_value: Option<String>,
    pub new_hwid_hash: Option<String>,
    pub new_ip_hash: Option<String>,
    pub new_hint: Option<String>,
    pub distance_km: Option<f64>,
    pub details: String,
    pub related_accounts: Vec<String>,
    pub status: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminWebCabinetProfile {
    pub user_id: String,
    pub roblox_user_id: String,
    pub roblox_username: String,
    pub roblox_display_name: String,
    pub link_method: String,
    pub linked_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminWebCabinetInfo {
    pub account_id: String,
    pub email: Option<String>,
    pub display_name: String,
    pub has_google: bool,
    #[serde(default)]
    pub can_hide_server: bool,
    pub linked_profiles: Vec<AdminWebCabinetProfile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminWebAccountLinkedProfile {
    pub user_id: String,
    pub roblox_user_id: String,
    pub roblox_username: String,
    pub roblox_display_name: String,
    pub link_method: String,
    pub linked_at: i64,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub verified_note: Option<String>,
    #[serde(default)]
    pub hide_verification: bool,
    #[serde(default)]
    pub active_badge: Option<String>,
    #[serde(default)]
    pub is_banned: bool,
    #[serde(default)]
    pub is_online: bool,
    #[serde(default)]
    pub in_game: bool,
    #[serde(default)]
    pub web_online: bool,
    #[serde(default)]
    pub custom_prefix: Option<String>,
    #[serde(default)]
    pub custom_prefix_color: Option<String>,
    #[serde(default)]
    pub custom_nick: Option<String>,
    #[serde(default)]
    pub custom_suffix: Option<String>,
    #[serde(default)]
    pub custom_suffix_color: Option<String>,
    #[serde(default)]
    pub role_color: Option<String>,
    #[serde(default)]
    pub linked_hwid_hash: Option<String>,
    #[serde(default)]
    pub linked_ip_prefix: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminWebAccountManualRequest {
    pub id: String,
    pub roblox_username: String,
    pub status: String,
    pub resolved_roblox_user_id: Option<String>,
    pub admin_note: Option<String>,
    pub created_at: i64,
    pub reviewed_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminWebAccountItem {
    pub id: String,
    pub email: Option<String>,
    pub display_name: String,
    pub has_google: bool,
    pub has_password: bool,
    #[serde(default)]
    pub can_hide_server: bool,
    #[serde(default)]
    pub is_web_online: bool,
    pub created_at: i64,
    pub last_login_at: i64,
    pub pending_requests_count: i64,
    pub linked_profiles: Vec<AdminWebAccountLinkedProfile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminSetHideServerRequest {
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminWebAccountDetail {
    pub account: AdminWebAccountItem,
    pub manual_requests: Vec<AdminWebAccountManualRequest>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminWebAccountsPage {
    pub items: Vec<AdminWebAccountItem>,
    pub total: i64,
    pub page: i64,
    pub page_size: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminUpdateWebAccountRequest {
    pub display_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminUnlinkWebAccountRequest {
    pub roblox_user_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminCreateRobloxAccountRequest {
    #[serde(default)]
    pub roblox_user_id: Option<String>,
    #[serde(default)]
    pub roblox_username: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub web_account_id: Option<String>,
    #[serde(default)]
    pub custom_prefix: Option<String>,
    #[serde(default)]
    pub custom_prefix_color: Option<String>,
    #[serde(default)]
    pub custom_nick: Option<String>,
    #[serde(default)]
    pub role_color: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminLinkWebAccountProfileRequest {
    #[serde(default)]
    pub existing_user_id: Option<String>,
    #[serde(default)]
    pub roblox_user_id: Option<String>,
    #[serde(default)]
    pub roblox_username: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminUserDetailView {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub verified: bool,
    #[serde(default)]
    pub verified_note: Option<String>,
    #[serde(default)]
    pub hide_verification: bool,
    pub badges: Vec<String>,
    pub active_badge: Option<String>,
    pub role_color: Option<String>,
    pub external_user_id: Option<String>,
    pub external_username: Option<String>,
    #[serde(default)]
    pub custom_prefix: Option<String>,
    #[serde(default)]
    pub custom_prefix_color: Option<String>,
    #[serde(default)]
    pub custom_nick: Option<String>,
    #[serde(default)]
    pub custom_suffix: Option<String>,
    #[serde(default)]
    pub custom_suffix_color: Option<String>,
    pub is_banned: bool,
    pub active_ban_id: Option<String>,
    pub active_ban_reason: Option<String>,
    pub devices: Vec<AdminDeviceRecord>,
    pub related_accounts: Vec<AdminUserLookupItem>,
    pub open_alerts: Vec<AdminSecurityAlertView>,
    #[serde(default)]
    pub web_cabinet: Option<AdminWebCabinetInfo>,
    pub created_at: i64,
    #[serde(default)]
    pub last_seen_at: i64,
    #[serde(default)]
    pub is_online: bool,
    #[serde(default)]
    pub in_game: bool,
    #[serde(default)]
    pub web_online: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminPlayerDiagnosticView {
    pub id: String,
    pub user_id: Option<String>,
    pub reason: String,
    pub username: Option<String>,
    pub display_name: Option<String>,
    pub game_user_id: Option<String>,
    pub game_username: Option<String>,
    pub client_version: Option<String>,
    pub log_excerpt: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminAnnouncementView {
    pub id: String,
    pub kind: AnnouncementKind,
    pub title: String,
    pub subtitle: String,
    #[serde(default)]
    pub url: Option<String>,
    pub every_n_messages: i64,
    pub enabled: bool,
    pub created_at: i64,
    pub created_by: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminAnnouncementRequest {
    pub kind: AnnouncementKind,
    pub title: String,
    pub subtitle: String,
    #[serde(default)]
    pub url: Option<String>,
    pub every_n_messages: Option<i64>,
    #[serde(default)]
    pub send_now: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiErrorResponse {
    pub error: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformReleaseAsset {
    pub download_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror_url: Option<String>,
    pub sha256: String,
    pub signature: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateManifest {
    pub version: String,
    pub download_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror_url: Option<String>,
    pub sha256: String,
    pub signature: String,
    #[serde(default)]
    pub mandatory: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    /// Optional per-platform release map (`windows-x64`, `macos-universal`, `linux-x64`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platforms: Option<std::collections::BTreeMap<String, PlatformReleaseAsset>>,
}

/// Canonical string signed with the release Ed25519 key:
/// binds both the target SemVer version (anti-downgrade) and exact binary SHA-256.
pub fn update_signing_payload(version: &str, sha256_hex: &str) -> String {
    format!(
        "chatoverlay-release-v1:{}:{}",
        version.trim(),
        sha256_hex.trim().to_ascii_lowercase()
    )
}

pub fn dm_room_id(user_a: &str, user_b: &str) -> String {
    if user_a <= user_b {
        format!("dm:{user_a}:{user_b}")
    } else {
        format!("dm:{user_b}:{user_a}")
    }
}

pub fn parse_room_kind(room_id: &str) -> Option<RoomKind> {
    if room_id.starts_with("inst:") {
        Some(RoomKind::Instance)
    } else if room_id.starts_with("world:") {
        Some(RoomKind::World)
    } else if room_id.starts_with("chan:") {
        Some(RoomKind::CustomChannel)
    } else if room_id.starts_with("dm:") {
        Some(RoomKind::DirectMessage)
    } else if room_id.starts_with("group:") {
        Some(RoomKind::Group)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn msgpack_roundtrip_client_and_server() {
        let client_pkt = ClientPacket::SendMessage {
            room_id: "inst:123:abc".to_string(),
            text: "Hello world".to_string(),
            client_nonce: Some("n1".to_string()),
        };
        let bytes = encode_client_packet(&client_pkt).unwrap();
        let decoded = decode_client_packet(&bytes).unwrap();
        assert_eq!(client_pkt, decoded);

        let report_pkt = ClientPacket::ReportMessage {
            room_id: "inst:123:abc".to_string(),
            message_id: "m1".to_string(),
            reason: "Spam".to_string(),
        };
        assert_eq!(
            decode_client_packet(&encode_client_packet(&report_pkt).unwrap()).unwrap(),
            report_pkt
        );

        let hide_pkt = ClientPacket::SetHideVerification { hide: true };
        assert_eq!(
            decode_client_packet(&encode_client_packet(&hide_pkt).unwrap()).unwrap(),
            hide_pkt
        );

        let srv_pkt = ServerPacket::MessageCreate {
            message: ChatMessage {
                id: "m1".to_string(),
                room_id: "inst:123:abc".to_string(),
                author: UserSummary {
                    id: "u1".to_string(),
                    username: "alice".to_string(),
                    display_name: "Alice".to_string(),
                    verified: true,
                    hide_verification: false,
                    active_badge: Some("alpha_tester".to_string()),
                    badges: vec!["alpha_tester".to_string()],
                    role_color: Some("#64B5F6".to_string()),
                    role_name: Some("Moderator".to_string()),
                    external_user_id: Some("999".to_string()),
                    external_username: Some("AliceExt".to_string()),
                    custom_prefix: None,
                    custom_prefix_color: None,
                    custom_nick: None,
                    custom_suffix: None,
                    custom_suffix_color: None,
                    verified_note: Some("Owner".to_string()),
                    web_linked: true,
                    can_hide_server: false,
                    from_web: false,
                },
                text: "Hello world".to_string(),
                kind: MessageKind::Normal,
                created_at: 1_700_000_000_000,
                from_web: true,
            },
            client_nonce: Some("n1".to_string()),
        };
        let srv_bytes = encode_server_packet(&srv_pkt).unwrap();
        let srv_decoded = decode_server_packet(&srv_bytes).unwrap();
        assert_eq!(srv_pkt, srv_decoded);

        let purge_pkt = ServerPacket::PurgeUserMessages {
            user_ids: vec!["u1".to_string()],
            external_user_id: Some("999".to_string()),
        };
        assert_eq!(
            decode_server_packet(&encode_server_packet(&purge_pkt).unwrap()).unwrap(),
            purge_pkt
        );

        let sample_member = UserSummary {
            id: "u1".to_string(),
            username: "alice".to_string(),
            display_name: "Alice".to_string(),
            verified: true,
            hide_verification: false,
            badges: vec![],
            active_badge: None,
            role_color: None,
            role_name: None,
            external_user_id: Some("101".to_string()),
            external_username: Some("AliceRbx".to_string()),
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
        for pkt in [
            ServerPacket::RoomMembers {
                room_id: "inst:123:abc".to_string(),
                user_ids: vec!["u1".to_string(), "u2".to_string()],
            },
            ServerPacket::RoomMembersInfo {
                room_id: "inst:123:abc".to_string(),
                members: vec![sample_member.clone()],
            },
            ServerPacket::RoomMemberJoined {
                room_id: "inst:123:abc".to_string(),
                user_id: "u3".to_string(),
            },
            ServerPacket::RoomMemberJoinedInfo {
                room_id: "inst:123:abc".to_string(),
                user: sample_member,
            },
            ServerPacket::RoomMemberLeft {
                room_id: "inst:123:abc".to_string(),
                user_id: "u1".to_string(),
            },
        ] {
            assert_eq!(
                decode_server_packet(&encode_server_packet(&pkt).unwrap()).unwrap(),
                pkt
            );
        }
    }

    #[test]
    fn dm_room_id_is_canonical() {
        assert_eq!(dm_room_id("user_b", "user_a"), "dm:user_a:user_b");
        assert_eq!(dm_room_id("user_a", "user_b"), "dm:user_a:user_b");
    }

    #[test]
    fn chat_message_from_web_is_backwards_compatible() {
        #[derive(Debug, Serialize, Deserialize)]
        struct LegacyChatMessage {
            id: String,
            room_id: String,
            author: UserSummary,
            text: String,
            kind: MessageKind,
            created_at: i64,
        }
        let author = UserSummary {
            id: "u1".to_string(),
            username: "kaip0v".to_string(),
            display_name: "kaip0v".to_string(),
            verified: true,
            hide_verification: false,
            active_badge: Some("developer".to_string()),
            badges: vec![],
            role_color: None,
            role_name: None,
            external_user_id: None,
            external_username: None,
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
        let msg = ChatMessage {
            id: "m-web".to_string(),
            room_id: "inst:1:2".to_string(),
            author: author.clone(),
            text: "hi from web".to_string(),
            kind: MessageKind::Normal,
            created_at: 1_700_000_000_123,
            from_web: true,
        };
        let encoded = rmp_serde::to_vec_named(&msg).unwrap();
        let legacy: LegacyChatMessage = rmp_serde::from_slice(&encoded).unwrap();
        assert_eq!(legacy.id, "m-web");
        assert_eq!(legacy.text, "hi from web");

        let legacy_bytes = rmp_serde::to_vec_named(&legacy).unwrap();
        let modern: ChatMessage = rmp_serde::from_slice(&legacy_bytes).unwrap();
        assert!(!modern.from_web);
    }

    #[test]
    fn subscribe_room_ignores_legacy_is_private_field() {
        #[derive(Serialize, Deserialize)]
        #[serde(tag = "op", content = "d", rename_all = "SCREAMING_SNAKE_CASE")]
        enum LegacyClientPacket {
            SubscribeRoom { room_id: String, is_private: bool },
        }

        let old_bytes = rmp_serde::to_vec_named(&LegacyClientPacket::SubscribeRoom {
            room_id: "inst:100:abc".to_string(),
            is_private: true,
        })
        .unwrap();
        let decoded = decode_client_packet(&old_bytes).unwrap();
        assert_eq!(
            decoded,
            ClientPacket::SubscribeRoom {
                room_id: "inst:100:abc".to_string(),
            }
        );

        let vis_pkt = ServerPacket::RoomVisibilityState {
            room_id: "inst:100:abc".to_string(),
            visible_on_site: true,
        };
        assert_eq!(
            decode_server_packet(&encode_server_packet(&vis_pkt).unwrap()).unwrap(),
            vis_pkt
        );

        let rm_pkt = ServerPacket::RemoveAnnouncement {
            announcement_id: "ann-123".to_string(),
        };
        assert_eq!(
            decode_server_packet(&encode_server_packet(&rm_pkt).unwrap()).unwrap(),
            rm_pkt
        );

        let typ_pkt = ServerPacket::TypingState {
            room_id: "inst:100:abc".to_string(),
            user_id: "u1".to_string(),
            username: "web_user".to_string(),
            display_name: "WebUser".to_string(),
            custom_nick: None,
            external_username: Some("web_user".to_string()),
            is_typing: true,
            from_web: true,
        };
        assert_eq!(
            decode_server_packet(&encode_server_packet(&typ_pkt).unwrap()).unwrap(),
            typ_pkt
        );
        assert_eq!(parse_room_kind("group:abc123"), Some(RoomKind::Group));
    }
}
