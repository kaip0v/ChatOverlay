use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GameSessionState {
    pub place_id: Option<String>,
    pub job_id: Option<String>,
    pub game_user_id: Option<String>,
    pub game_username: Option<String>,
    pub game_display_name: Option<String>,
    pub is_private_or_teleported: bool,
    active_network_clients: u32,
    seen_network_client_lifecycle: bool,
    teleported_pending_cleanup: bool,
    pending_teleport: bool,
    last_join_uptime_ms: Option<i64>,
}

impl GameSessionState {
    pub fn current_room_id(&self) -> Option<String> {
        match (&self.place_id, &self.job_id) {
            (Some(p), Some(j)) if !p.is_empty() && !j.is_empty() => Some(format!("inst:{p}:{j}")),
            _ => None,
        }
    }
}

/// Read-only watcher for Roblox local text logs (`%LOCALAPPDATA%\Roblox\logs\*.log`)
/// and public cached profile metadata in `%LOCALAPPDATA%\Roblox\LocalStorage\appStorage.json`.
/// Performs zero memory reading, zero DLL injection, and never reads auth cookies/tokens.
pub struct GameLogAdapter {
    logs_dir: Option<PathBuf>,
    app_storage_path: Option<PathBuf>,
    current_file: Option<PathBuf>,
    offset: u64,
    partial_line: String,
    last_app_storage_check: Option<Instant>,
    app_storage_mtime: Option<SystemTime>,
    app_storage_user_id: Option<String>,
    pub state: GameSessionState,
}

impl GameLogAdapter {
    pub fn new() -> Self {
        let roblox_dir = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .map(|p| p.join("Roblox"));
        let logs_dir = roblox_dir.as_ref().map(|p| p.join("logs"));
        let app_storage_path = roblox_dir
            .as_ref()
            .map(|p| p.join("LocalStorage").join("appStorage.json"));

        let mut adapter = Self {
            logs_dir,
            app_storage_path,
            current_file: None,
            offset: 0,
            partial_line: String::new(),
            last_app_storage_check: None,
            app_storage_mtime: None,
            app_storage_user_id: None,
            state: GameSessionState::default(),
        };
        adapter.refresh_app_storage(true);
        adapter
    }

    #[cfg(test)]
    pub fn mock() -> Self {
        Self {
            logs_dir: None,
            app_storage_path: None,
            current_file: None,
            offset: 0,
            partial_line: String::new(),
            last_app_storage_check: None,
            app_storage_mtime: None,
            app_storage_user_id: None,
            state: GameSessionState::default(),
        }
    }

    pub fn refresh_app_storage(&mut self, force: bool) -> bool {
        let Some(ref path) = self.app_storage_path else {
            return false;
        };
        let cur_mtime = std::fs::metadata(path).ok().and_then(|m| m.modified().ok());
        let mtime_changed = cur_mtime.is_some() && cur_mtime != self.app_storage_mtime;
        let periodic_due = self
            .last_app_storage_check
            .map(|t| t.elapsed().as_secs() >= 4)
            .unwrap_or(true);
        if !force && !mtime_changed && !periodic_due {
            return false;
        }
        self.last_app_storage_check = Some(Instant::now());
        if cur_mtime.is_some() {
            self.app_storage_mtime = cur_mtime;
        }

        let Ok(raw) = std::fs::read_to_string(path) else {
            return false;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
            return false;
        };

        let mut changed = false;
        if let Some(uid) = val
            .get("UserId")
            .and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string())))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && s != "0" && s.chars().all(|c| c.is_ascii_digit()))
        {
            self.app_storage_user_id = Some(uid.clone());
            if self.state.game_user_id.as_deref() != Some(&uid) {
                self.state.game_user_id = Some(uid);
                changed = true;
            }
        }
        if let Some(uname) = val
            .get("Username")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if self.state.game_username.as_deref() != Some(uname) {
                self.state.game_username = Some(uname.to_string());
                changed = true;
            }
        }
        if let Some(dname) = val
            .get("DisplayName")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if self.state.game_display_name.as_deref() != Some(dname) {
                self.state.game_display_name = Some(dname.to_string());
                changed = true;
            }
        }
        changed
    }

    pub fn clear_room(&mut self) -> bool {
        self.state.active_network_clients = 0;
        self.state.teleported_pending_cleanup = false;
        self.state.last_join_uptime_ms = None;
        clear_active_room(&mut self.state)
    }

    /// Polls the newest log file incrementally; returns `true` if session state changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = self.refresh_app_storage(false);

        let Some(ref dir) = self.logs_dir else {
            return changed;
        };
        let Some(latest) = find_latest_log(dir) else {
            return changed;
        };

        if self.current_file.as_ref() != Some(&latest) {
            self.current_file = Some(latest.clone());
            self.offset = 0;
            self.partial_line.clear();
            self.state.place_id = None;
            self.state.job_id = None;
            self.state.active_network_clients = 0;
            self.state.seen_network_client_lifecycle = false;
            self.state.teleported_pending_cleanup = false;
            self.state.last_join_uptime_ms = None;
            let _ = self.refresh_app_storage(true);
            changed = true;
        }

        let Ok(mut file) = File::open(&latest) else {
            return changed;
        };
        let Ok(meta) = file.metadata() else {
            return changed;
        };
        if meta.len() < self.offset {
            self.offset = 0;
            self.partial_line.clear();
        }
        if meta.len() == self.offset {
            return changed;
        }

        if file.seek(SeekFrom::Start(self.offset)).is_err() {
            return changed;
        }

        // Catch up completely on startup (up to 16 MB per poll) so launching mid-game
        // detects the current server on the very first poll instead of lagging behind.
        let mut remaining = (meta.len() - self.offset).min(16 * 1024 * 1024) as usize;
        let mut buf = vec![0u8; remaining.min(512 * 1024)];
        while remaining > 0 {
            let chunk_cap = remaining.min(buf.len());
            let Ok(n) = file.read(&mut buf[..chunk_cap]) else {
                break;
            };
            if n == 0 {
                break;
            }
            self.offset += n as u64;
            remaining -= n;
            let chunk = String::from_utf8_lossy(&buf[..n]);
            self.partial_line.push_str(&chunk);

            while let Some(pos) = self.partial_line.find('\n') {
                let line = self.partial_line[..pos].trim().to_string();
                self.partial_line.drain(..=pos);
                let prev_uid = self.state.game_user_id.clone();
                if parse_log_line(&line, &mut self.state) {
                    // `rbxuid=` in Roblox startup logs can carry a stale tracker cookie from a previous login;
                    // keep `appStorage.json`'s active UserId authoritative when `rbxuid=` disagrees.
                    if (line.contains("rbxuid=") && !line.contains("userid:"))
                        && self.app_storage_user_id.is_some()
                    {
                        self.state.game_user_id = self.app_storage_user_id.clone();
                        if self.state.game_user_id != prev_uid {
                            changed = true;
                        }
                    } else {
                        if line.contains("userid:") && self.state.game_user_id != self.app_storage_user_id {
                            let _ = self.refresh_app_storage(true);
                        }
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    pub fn build_sanitized_log_excerpt(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "app_storage_uid={:?} state_uid={:?} state_user={:?} state_dn={:?}\n",
            self.app_storage_user_id,
            self.state.game_user_id,
            self.state.game_username,
            self.state.game_display_name
        ));
        if let Some(ref p) = self.current_file {
            if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                out.push_str(&format!("file={name}\n"));
            }
            if let Ok(raw) = std::fs::read_to_string(p) {
                let mut picked = Vec::new();
                for line in raw.lines() {
                    let interesting = line.contains("Joining game")
                        || line.contains("GameJoinLoadTime")
                        || line.contains("SingleSurfaceApp")
                        || line.contains("userid:")
                        || line.contains("rbxuid=")
                        || line.contains("NetworkClient")
                        || line.contains("leaveUGCGameInternal")
                        || line.contains("Players.");
                    if interesting {
                        let mut clean = line.to_string();
                        if let Some(idx) = clean.find("browserid=") {
                            clean.truncate(idx);
                            clean.push_str("browserid=[redacted]");
                        }
                        if clean.len() > 220 {
                            clean.truncate(220);
                        }
                        picked.push(clean);
                        if picked.len() >= 18 {
                            break;
                        }
                    }
                }
                for l in picked {
                    out.push_str(&l);
                    out.push('\n');
                }
            }
        }
        out.chars().take(3500).collect()
    }
}

fn find_latest_log(dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("log") {
            continue;
        }
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            if name.contains("CrashHandler") {
                continue;
            }
        }
        if let Ok(meta) = entry.metadata() {
            if let Ok(mtime) = meta.modified() {
                if best.as_ref().map(|(t, _)| mtime > *t).unwrap_or(true) {
                    best = Some((mtime, path));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

fn parse_roblox_uptime_ms(line: &str) -> Option<i64> {
    let mut parts = line.split(',');
    let _iso = parts.next()?;
    let secs_str = parts.next()?.trim();
    let secs: f64 = secs_str.parse().ok()?;
    if secs.is_finite() && secs >= 0.0 {
        Some((secs * 1000.0) as i64)
    } else {
        None
    }
}

fn clear_active_room(state: &mut GameSessionState) -> bool {
    let was_active = state.place_id.is_some() || state.job_id.is_some();
    state.place_id = None;
    state.job_id = None;
    state.is_private_or_teleported = false;
    state.pending_teleport = false;
    was_active
}

/// Place IDs where in-game teleports (e.g. custom/hosted servers) should auto-hide the room
/// from the public website session list. Add additional Place IDs manually as needed.
pub const TELEPORT_HIDE_PLACE_IDS: &[&str] = &[
    "891852901", // Greenville
];

pub fn is_teleport_hide_place(place_id: &str) -> bool {
    TELEPORT_HIDE_PLACE_IDS.contains(&place_id.trim())
}

/// Parses standard Roblox client log entries for PlaceId, JobId, UserId, and disconnect events.
pub fn parse_log_line(line: &str, state: &mut GameSessionState) -> bool {
    let mut changed = false;

    if line.contains("NetworkClient:Create") {
        state.seen_network_client_lifecycle = true;
        state.active_network_clients = state.active_network_clients.saturating_add(1);
    }
    if line.contains("launchUGCGameInternal") {
        state.pending_teleport = false;
    }
    if line.contains("SessionTransitionFSM] Teleported.") {
        state.teleported_pending_cleanup = true;
        state.pending_teleport = true;
    }
    if line.contains("UgcExperienceController: doTeleport:")
        || line.contains("\"IsTeleport\":true")
        || line.contains("\"IsTeleport\"%3atrue")
    {
        state.pending_teleport = true;
    }

    // Example: "! Joining game '12345678-1234-1234-1234-1234567890ab' place 123456789 at 1.2.3.4"
    if let Some(after_join) = line.split("Joining game '").nth(1) {
        if let Some((job, rest)) = after_join.split_once('\'') {
            let job = job.trim();
            let parsed_place: Option<String> = rest
                .split("place ")
                .nth(1)
                .map(|after_place| {
                    after_place
                        .chars()
                        .take_while(|c| c.is_ascii_digit())
                        .collect::<String>()
                })
                .filter(|p| !p.is_empty());
            let effective_place = parsed_place
                .as_deref()
                .or(state.place_id.as_deref())
                .unwrap_or("");

            if !job.is_empty() && state.job_id.as_deref() != Some(job) {
                state.job_id = Some(job.to_string());
                state.is_private_or_teleported =
                    state.pending_teleport && is_teleport_hide_place(effective_place);
                state.pending_teleport = false;
                changed = true;
            } else if !job.is_empty() {
                state.pending_teleport = false;
            }
            if let Some(place) = parsed_place {
                if state.place_id.as_deref() != Some(&place) {
                    state.place_id = Some(place);
                    changed = true;
                }
            }
            if let Some(ts_ms) = parse_roblox_uptime_ms(line) {
                state.last_join_uptime_ms = Some(ts_ms);
            }
        }
    }

    // Authoritative local player ID: "userid:123456789" (GameJoinLoadTime / SingleSurfaceApp).
    // Fallback markers ("rbxuid=", "\"userId\":", "UserId=", "user_id=") are only used when
    // `game_user_id` is not yet known, so stale cookies or other players' metadata never overwrite it.
    if let Some(after) = line.split("userid:").nth(1) {
        let digits: String = after
            .trim_start()
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if !digits.is_empty() && digits != "0" && state.game_user_id.as_deref() != Some(&digits) {
            state.game_user_id = Some(digits);
            changed = true;
        }
    } else if state.game_user_id.is_none() {
        for marker in ["rbxuid=", "\"userId\":", "UserId=", "user_id="] {
            if let Some(after) = line.split(marker).nth(1) {
                let digits: String = after
                    .trim_start()
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                if !digits.is_empty() && digits != "0" {
                    state.game_user_id = Some(digits);
                    changed = true;
                    break;
                }
            }
        }
    }

    // Fallback local username extraction from CreatorOutput/Warning e.g. `Players.kaip0v.PlayerGui`
    if state.game_username.is_none() {
        if let Some(after_players) = line.split("Players.").nth(1) {
            if let Some((cand, rest)) = after_players.split_once('.') {
                let c = cand.trim();
                if (rest.starts_with("PlayerGui") || rest.starts_with("PlayerScripts"))
                    && (3..=24).contains(&c.len())
                    && !c.eq_ignore_ascii_case("player")
                    && c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
                {
                    state.game_username = Some(c.to_string());
                    changed = true;
                }
            }
        }
    }

    // Explicit experience leave / shutdown / connection drop markers
    if line.contains("leaveUGCGameInternal")
        || line.contains("SessionTransitionFSM] Tearing down.")
        || line.contains("destroyLuaApp")
        || line.contains("Disconnect from ")
        || line.contains("Time to shutdown")
        || line.contains("Connection lost")
    {
        state.active_network_clients = 0;
        state.teleported_pending_cleanup = false;
        state.last_join_uptime_ms = None;
        if clear_active_room(state) {
            changed = true;
        }
    } else if line.contains("NetworkClient:Remove") {
        state.active_network_clients = state.active_network_clients.saturating_sub(1);
        state.teleported_pending_cleanup = false;
        if state.seen_network_client_lifecycle && state.active_network_clients == 0 {
            state.last_join_uptime_ms = None;
            if clear_active_room(state) {
                changed = true;
            }
        }
    } else if line.contains("Client:Disconnect") {
        // When teleporting / hopping servers in-game, Roblox emits `Client:Disconnect`
        // for the OLD NetworkClient 0.3s-3s AFTER `! Joining game` for the NEW server.
        // Do not wipe the new room during that overlap.
        let recent_join_grace = match (state.last_join_uptime_ms, parse_roblox_uptime_ms(line)) {
            (Some(join_ms), Some(now_ms)) => now_ms.saturating_sub(join_ms) <= 10_000,
            _ => false,
        };
        let is_old_client_teardown =
            state.active_network_clients > 1 || state.teleported_pending_cleanup || recent_join_grace;
        if !is_old_client_teardown && clear_active_room(state) {
            changed = true;
        }
    }

    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_roblox_join_userid_and_disconnect() {
        let mut st = GameSessionState::default();
        assert!(parse_log_line(
            "2026-11-28T19:05:50.652Z,0.652907,2bcc,6 [FLog::LogWin32BTId] cookie Native => Engine set RBXEventTrackerV2 as CreateDate=11/22/2026 14:12:38&rbxuid=847679495&browserid=1755615534732001",
            &mut st
        ));
        assert_eq!(st.game_user_id.as_deref(), Some("847679495"));

        assert!(parse_log_line(
            "2026-11-28T18:00:00.000Z,1.0, [FLog::Output] ! Joining game 'a1b2c3d4-1111-2222-3333-444455556666' place 987654321 at 128.116.1.1",
            &mut st
        ));
        assert_eq!(st.place_id.as_deref(), Some("987654321"));
        assert_eq!(
            st.job_id.as_deref(),
            Some("a1b2c3d4-1111-2222-3333-444455556666")
        );
        assert_eq!(
            st.current_room_id().as_deref(),
            Some("inst:987654321:a1b2c3d4-1111-2222-3333-444455556666")
        );

        assert!(parse_log_line("[FLog::SingleSurfaceApp] userid:44556677", &mut st));
        assert_eq!(st.game_user_id.as_deref(), Some("44556677"));

        assert!(parse_log_line("[FLog::Network] Disconnect from 128.116.1.1", &mut st));
        assert!(st.current_room_id().is_none());
    }

    #[test]
    fn preserves_new_server_room_across_teleport_teardown_disconnects() {
        let mut st = GameSessionState::default();
        parse_log_line("2026-11-29T14:33:02.149Z,10.149653,5ea8,7 [FLog::Network] NetworkClient:Create", &mut st);
        parse_log_line("2026-11-29T14:33:02.155Z,10.155631,5ea8,6 [FLog::Output] ! Joining game 'old-job' place 891852901 at 10.1.1.1", &mut st);
        assert_eq!(st.current_room_id().as_deref(), Some("inst:891852901:old-job"));

        // Teleport / server-management hop: new NetworkClient created + Joining new job BEFORE old Client:Disconnect!
        parse_log_line("2026-11-29T18:13:05.280Z,13213.280273,5ea8,6,Info [DFLog::NetworkClient] Client:Disconnect", &mut st);
        parse_log_line("2026-11-29T18:13:05.516Z,13213.516602,4870,7 [FLog::Network] NetworkClient:Create", &mut st);
        parse_log_line("2026-11-29T18:13:05.522Z,13213.522461,4870,6 [FLog::SessionTransitionFSM] Teleported.", &mut st);
        parse_log_line("2026-11-29T18:13:05.527Z,13213.527344,4870,6 [FLog::Output] ! Joining game '65980946-b883-4de8-a92f-2b64e1fcb3e3' place 891852901 at 10.9.7.96", &mut st);
        // Delayed teardown of old NetworkClient 0.6s later
        parse_log_line("2026-11-29T18:13:06.146Z,13214.146484,4870,6,Info [DFLog::NetworkClient] Client:Disconnect", &mut st);
        parse_log_line("2026-11-29T18:13:06.227Z,13214.227539,4870,7 [FLog::Network] NetworkClient:Remove", &mut st);
        assert_eq!(
            st.current_room_id().as_deref(),
            Some("inst:891852901:65980946-b883-4de8-a92f-2b64e1fcb3e3")
        );

        // Creator script error containing 'Disconnect' must not affect room state
        parse_log_line("2026-11-29T18:16:35.408Z,13423.408203,3778,6,Error [FLog::CreatorError] Error: Players.kaip0v.PlayerScripts.Client.CoreModules.DirtTexture:178: attempt to index nil with 'Disconnect'", &mut st);
        assert_eq!(
            st.current_room_id().as_deref(),
            Some("inst:891852901:65980946-b883-4de8-a92f-2b64e1fcb3e3")
        );

        // Actual game exit clears the room
        parse_log_line("2026-11-29T18:20:00.000Z,13600.000000,16d4,6 [FLog::SingleSurfaceApp] leaveUGCGameInternal", &mut st);
        assert!(st.current_room_id().is_none());
    }

    #[test]
    fn app_storage_identity_not_overwritten_by_stale_rbxuid_cookie() {
        let base = std::env::temp_dir().join(format!("co_ga_test_{}", std::process::id()));
        let logs = base.join("logs");
        let ls = base.join("LocalStorage");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::create_dir_all(&ls).unwrap();
        let app_storage_path = ls.join("appStorage.json");
        std::fs::write(
            &app_storage_path,
            r#"{"UserId":"222222","Username":"user_b","DisplayName":"UserB"}"#,
        )
        .unwrap();
        std::fs::write(
            logs.join("0.748.0_Player_last.log"),
            "2026-12-01T21:50:40Z [FLog::LogWin32BTId] cookie => rbxuid=111111\n\
             2026-12-01T21:50:42Z [FLog::Output] ! Joining game 'job-1' place 891852901 at 10.0.0.1\n",
        )
        .unwrap();

        let mut adapter = GameLogAdapter {
            logs_dir: Some(logs),
            app_storage_path: Some(app_storage_path),
            current_file: None,
            offset: 0,
            partial_line: String::new(),
            last_app_storage_check: None,
            app_storage_mtime: None,
            app_storage_user_id: None,
            state: GameSessionState::default(),
        };
        adapter.refresh_app_storage(true);
        adapter.poll();
        assert_eq!(adapter.state.game_user_id.as_deref(), Some("222222"));
        assert_eq!(adapter.state.game_username.as_deref(), Some("user_b"));
        assert_eq!(adapter.state.game_display_name.as_deref(), Some("UserB"));
        assert_eq!(
            adapter.state.current_room_id().as_deref(),
            Some("inst:891852901:job-1")
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn random_userid_json_does_not_overwrite_known_id_and_extracts_players_name() {
        let mut st = GameSessionState::default();
        parse_log_line("[FLog::GameJoinLoadTime] userid:847679495", &mut st);
        assert_eq!(st.game_user_id.as_deref(), Some("847679495"));

        // Stale cookie or unrelated JSON userId must NOT overwrite authoritative userid:
        parse_log_line(r#"{"userId":999999999}"#, &mut st);
        parse_log_line("cookie rbxuid=111111111", &mut st);
        assert_eq!(st.game_user_id.as_deref(), Some("847679495"));

        // Fallback username extraction from Players.<name>.PlayerGui
        parse_log_line(
            "Info: Script 'Players.kaip0v.PlayerGui.Tutorial.Handler', Line 26",
            &mut st,
        );
        assert_eq!(st.game_username.as_deref(), Some("kaip0v"));
    }

    #[test]
    fn detects_teleported_custom_servers_without_false_positive_on_creator_warning() {
        let mut st = GameSessionState::default();
        parse_log_line("2026-12-14T19:03:05Z [FLog::SingleSurfaceApp] launchUGCGameInternal", &mut st);
        parse_log_line("2026-12-14T19:03:06Z [FLog::Output] ! Joining game 'public-job' place 891852901 at 10.30.3.76", &mut st);
        assert!(!st.is_private_or_teleported);

        // Private server metadata / warnings on public servers must NOT flag room as private
        parse_log_line("Warning [FLog::CreatorWarning] Warning: PrivateServerId cannot be checked on the client, please check on the server.", &mut st);
        parse_log_line("https://games.roblox.com/v1/games/891852901/privateServerLinkCode=&ReservedServerAccessCode=null&VipServerId=0", &mut st);
        parse_log_line("2026-12-14T19:05:06Z [FLog::Output] ! Joining game 'public-job-after-meta' place 891852901 at 10.30.3.76", &mut st);
        assert!(!st.is_private_or_teleported);

        // Teleport / custom server hop from inside whitelisted Greenville -> marks new room as hidden
        parse_log_line("2026-12-14T19:18:44Z [FLog::UgcExperienceController] UgcExperienceController: doTeleport: joinScriptUrl https://assetgame.roblox.com/Game/Join.ashx?ticket={\"GameId\":\"7e2e5b3f\",\"IsTeleport\":true,\"JoinTypeId\":4}", &mut st);
        parse_log_line("2026-12-14T19:18:44Z [FLog::SessionTransitionFSM] Teleported.", &mut st);
        parse_log_line("2026-12-14T19:18:44Z [FLog::Output] ! Joining game '7e2e5b3f-346e-43e0-b2d0-0ddcedd340cf' place 891852901 at 3.127.135.17", &mut st);
        assert!(st.is_private_or_teleported);

        // Non-whitelisted places do NOT auto-hide on teleports
        parse_log_line("2026-12-14T19:19:00Z [FLog::SingleSurfaceApp] leaveUGCGameInternal", &mut st);
        parse_log_line("2026-12-14T19:19:05Z [FLog::UgcExperienceController] UgcExperienceController: doTeleport: https://example", &mut st);
        parse_log_line("2026-12-14T19:19:06Z [FLog::Output] ! Joining game 'other-place-job' place 999999999 at 10.30.3.76", &mut st);
        assert!(!st.is_private_or_teleported);

        // Leaving resets back to false on next normal app launch
        parse_log_line("2026-12-14T19:20:00Z [FLog::SingleSurfaceApp] leaveUGCGameInternal", &mut st);
        assert!(!st.is_private_or_teleported);
        parse_log_line("2026-12-14T19:20:05Z [FLog::SingleSurfaceApp] launchUGCGameInternal", &mut st);
        parse_log_line("2026-12-14T19:20:06Z [FLog::Output] ! Joining game 'public-job-2' place 891852901 at 10.30.3.76", &mut st);
        assert!(!st.is_private_or_teleported);
    }
}
