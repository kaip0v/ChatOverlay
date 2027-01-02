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
    active_network_clients: u32,
    seen_network_client_lifecycle: bool,
    teleported_pending_cleanup: bool,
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

/// Read-only watcher for Roblox / Sober local text logs and public cached profile metadata (`appStorage.json`).
/// Performs zero memory reading, zero DLL injection, and never reads auth cookies/tokens.
pub struct GameLogAdapter {
    logs_dir: Option<PathBuf>,
    app_storage_path: Option<PathBuf>,
    extra_log_dirs: Vec<PathBuf>,
    extra_app_storage_paths: Vec<PathBuf>,
    current_file: Option<PathBuf>,
    offset: u64,
    partial_line: String,
    last_app_storage_check: Option<Instant>,
    app_storage_mtime: Option<SystemTime>,
    app_storage_user_id: Option<String>,
    logged_missing_dir: bool,
    logged_no_logs: bool,
    logged_open_err_for: Option<PathBuf>,
    logged_waiting_for_join_for: Option<PathBuf>,
    pub state: GameSessionState,
}

impl GameLogAdapter {
    pub fn new() -> Self {
        let paths = crate::platform::discover_roblox_paths();
        let logs_dir = paths.logs_dir;
        let app_storage_path = paths.app_storage_path;

        tracing::info!(
            logs_dir = ?logs_dir.as_deref().map(redact_user_path),
            logs_dir_exists = logs_dir.as_ref().is_some_and(|p| p.is_dir()),
            app_storage_exists = app_storage_path.as_ref().is_some_and(|p| p.is_file()),
            "GameLogAdapter initialized"
        );

        let mut adapter = Self {
            logs_dir,
            app_storage_path,
            extra_log_dirs: paths.extra_log_dirs,
            extra_app_storage_paths: paths.extra_app_storage_paths,
            current_file: None,
            offset: 0,
            partial_line: String::new(),
            last_app_storage_check: None,
            app_storage_mtime: None,
            app_storage_user_id: None,
            logged_missing_dir: false,
            logged_no_logs: false,
            logged_open_err_for: None,
            logged_waiting_for_join_for: None,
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
            extra_log_dirs: Vec::new(),
            extra_app_storage_paths: Vec::new(),
            current_file: None,
            offset: 0,
            partial_line: String::new(),
            last_app_storage_check: None,
            app_storage_mtime: None,
            app_storage_user_id: None,
            logged_missing_dir: false,
            logged_no_logs: false,
            logged_open_err_for: None,
            logged_waiting_for_join_for: None,
            state: GameSessionState::default(),
        }
    }

    pub fn refresh_app_storage(&mut self, force: bool) -> bool {
        let mut best_path: Option<PathBuf> = None;
        let mut best_mtime: Option<SystemTime> = None;
        for candidate in self
            .app_storage_path
            .iter()
            .chain(self.extra_app_storage_paths.iter())
        {
            if !candidate.is_file() {
                continue;
            }
            if let Ok(meta) = std::fs::metadata(candidate) {
                if let Ok(mtime) = meta.modified() {
                    if best_mtime.map(|bm| mtime > bm).unwrap_or(true) {
                        best_mtime = Some(mtime);
                        best_path = Some(candidate.clone());
                    }
                } else if best_path.is_none() {
                    best_path = Some(candidate.clone());
                }
            }
        }
        if let Some(found) = best_path {
            if self.app_storage_path.as_ref() != Some(&found) {
                self.app_storage_path = Some(found);
                self.app_storage_mtime = None;
            }
        }
        let Some(ref path) = self.app_storage_path else {
            return false;
        };
        if !path.is_file() {
            return false;
        }
        let cur_mtime = best_mtime
            .or_else(|| std::fs::metadata(path).ok().and_then(|m| m.modified().ok()));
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

    /// Polls the newest log file incrementally across all known Roblox directories;
    /// returns `true` if session state changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = self.refresh_app_storage(false);

        let mut candidate_dirs: Vec<PathBuf> = Vec::new();
        if let Some(ref d) = self.logs_dir {
            candidate_dirs.push(d.clone());
        }
        for d in &self.extra_log_dirs {
            if !candidate_dirs.contains(d) {
                candidate_dirs.push(d.clone());
            }
        }

        let any_dir_exists = candidate_dirs.iter().any(|d| d.is_dir());
        if !any_dir_exists {
            if let Some(ref dir) = self.logs_dir {
                if !self.logged_missing_dir {
                    self.logged_missing_dir = true;
                    tracing::warn!(logs_dir = %redact_user_path(dir), "Roblox logs directory not found");
                }
            }
            return changed;
        }
        self.logged_missing_dir = false;

        let Some((latest, _, file_len)) =
            latest_player_log_across_dirs(candidate_dirs.iter().filter(|d| d.is_dir()).map(PathBuf::as_path))
        else {
            if !self.logged_no_logs {
                self.logged_no_logs = true;
                if let Some(ref dir) = self.logs_dir {
                    tracing::info!(logs_dir = %redact_user_path(dir), "No Roblox player .log files found in logs directory");
                }
            }
            return changed;
        };
        if let Some(parent_dir) = latest.parent() {
            if self.logs_dir.as_deref() != Some(parent_dir) {
                self.logs_dir = Some(parent_dir.to_path_buf());
            }
        }
        self.logged_no_logs = false;

        if self.current_file.as_ref() != Some(&latest) {
            let prev = self.current_file.as_deref().map(redact_user_path);
            let prev_room = self.state.current_room_id();
            tracing::info!(
                prev_file = ?prev,
                new_file = %redact_user_path(&latest),
                size_bytes = file_len,
                cleared_room = ?prev_room,
                "GameLogAdapter attached to Roblox log file"
            );
            self.current_file = Some(latest.clone());
            self.offset = 0;
            self.partial_line.clear();
            self.logged_open_err_for = None;
            self.logged_waiting_for_join_for = None;
            self.state.place_id = None;
            self.state.job_id = None;
            self.state.active_network_clients = 0;
            self.state.seen_network_client_lifecycle = false;
            self.state.teleported_pending_cleanup = false;
            self.state.last_join_uptime_ms = None;
            let _ = self.refresh_app_storage(true);
            changed = true;
        }

        let mut file = match File::open(&latest) {
            Ok(f) => f,
            Err(err) => {
                if self.logged_open_err_for.as_ref() != Some(&latest) {
                    self.logged_open_err_for = Some(latest.clone());
                    tracing::warn!(file = %redact_user_path(&latest), error = %err, "Failed to open Roblox log file");
                }
                return changed;
            }
        };
        let Ok(meta) = file.metadata() else {
            return changed;
        };
        if meta.len() < self.offset {
            tracing::info!(
                file = %redact_user_path(&latest),
                prev_offset = self.offset,
                new_len = meta.len(),
                "Roblox log file truncated; resetting read offset"
            );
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
                let prev_room = self.state.current_room_id();
                let prev_nc = self.state.active_network_clients;
                let prev_tp = self.state.teleported_pending_cleanup;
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
                    let new_room = self.state.current_room_id();
                    if new_room != prev_room {
                        if let Some(ref room) = new_room {
                            self.logged_waiting_for_join_for = None;
                            tracing::info!(
                                room_id = %room,
                                place_id = ?self.state.place_id,
                                job_id = ?self.state.job_id,
                                active_nc = self.state.active_network_clients,
                                "GameLogAdapter detected room"
                            );
                        } else if let Some(ref old_room) = prev_room {
                            tracing::info!(
                                old_room = %old_room,
                                reason = %summarize_log_trigger(&line),
                                active_nc = self.state.active_network_clients,
                                "GameLogAdapter cleared room"
                            );
                        }
                    }
                } else if line.contains("Client:Disconnect") && prev_room.is_some() {
                    tracing::info!(
                        room_id = ?prev_room,
                        active_nc = self.state.active_network_clients,
                        teleported = self.state.teleported_pending_cleanup,
                        "GameLogAdapter ignored Client:Disconnect during teleport/teardown grace"
                    );
                } else if self.state.active_network_clients != prev_nc || self.state.teleported_pending_cleanup != prev_tp {
                    tracing::info!(
                        trigger = %summarize_log_trigger(&line),
                        active_nc = self.state.active_network_clients,
                        teleported = self.state.teleported_pending_cleanup,
                        "GameLogAdapter lifecycle event"
                    );
                }
            }
        }
        if self.state.current_room_id().is_none()
            && self.offset > 0
            && self.logged_waiting_for_join_for.as_ref() != Some(&latest)
        {
            self.logged_waiting_for_join_for = Some(latest);
            tracing::info!(
                offset = self.offset,
                place_id = ?self.state.place_id,
                job_id = ?self.state.job_id,
                game_user_id = ?self.state.game_user_id,
                "GameLogAdapter read Roblox log, waiting for server join marker"
            );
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
                        picked.push(sanitize_roblox_log_line(line));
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

pub(crate) fn is_ignored_log_name(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    low.contains("crashhandler")
        || low.contains("installer")
        || low.contains("webview")
        || low.contains("cef")
        || low.contains("robloxstudio")
}

fn summarize_log_trigger(line: &str) -> &'static str {
    if line.contains("leaveUGCGameInternal") {
        "leaveUGCGameInternal"
    } else if line.contains("SessionTransitionFSM] Tearing down.") {
        "SessionTransitionFSM:TearingDown"
    } else if line.contains("destroyLuaApp") {
        "destroyLuaApp"
    } else if line.contains("Disconnect from ") {
        "DisconnectFrom"
    } else if line.contains("Time to shutdown") {
        "TimeToShutdown"
    } else if line.contains("Connection lost") {
        "ConnectionLost"
    } else if line.contains("NetworkClient:Create") {
        "NetworkClient:Create"
    } else if line.contains("NetworkClient:Remove") {
        "NetworkClient:Remove"
    } else if line.contains("SessionTransitionFSM] Teleported.") {
        "SessionTransitionFSM:Teleported"
    } else if line.contains("Client:Disconnect") {
        "Client:Disconnect"
    } else {
        "other"
    }
}

fn redact_user_path(path: &Path) -> String {
    crate::platform::redact_user_path(path)
}

fn read_tail_lossy(path: &Path, max_bytes: usize) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let start = len.saturating_sub(max_bytes as u64);
    if start > 0 && file.seek(SeekFrom::Start(start)).is_err() {
        return None;
    }
    let mut buf = Vec::with_capacity((len - start).min(max_bytes as u64) as usize);
    file.take(max_bytes as u64).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn sanitize_roblox_log_line(line: &str) -> String {
    let mut clean = line.trim().to_string();
    let lower = clean.to_ascii_lowercase();
    let mut cut_at: Option<usize> = None;
    for secret_key in [
        "browserid=",
        "ticket=",
        "authticket=",
        "cookie=",
        "roblosecurity",
        "token=",
        "sessionid=",
    ] {
        if let Some(idx) = lower.find(secret_key) {
            let candidate = idx + secret_key.len();
            cut_at = Some(match cut_at {
                Some(prev) => prev.min(candidate),
                None => candidate,
            });
        }
    }
    if let Some(idx) = cut_at {
        clean.truncate(idx);
        clean.push_str("[redacted]");
    }
    if let Some(at_idx) = clean.find("Joining game ") {
        if let Some(rel_ip) = clean[at_idx..].find(" at ") {
            clean.truncate(at_idx + rel_ip + 4);
            clean.push_str("[redacted-ip]");
        }
    }
    if clean.chars().count() > 220 {
        clean = clean.chars().take(220).collect();
    }
    clean
}

pub fn build_on_demand_roblox_diagnostics() -> String {
    let mut out = String::new();
    let paths = crate::platform::discover_roblox_paths();
    let resolved_logs = paths
        .logs_dir
        .filter(|d| d.is_dir())
        .or_else(|| paths.extra_log_dirs.into_iter().find(|d| d.is_dir()));
    let Some(logs_dir) = resolved_logs else {
        out.push_str("roblox_logs_dir=<not-found>\n");
        return out;
    };

    out.push_str(&format!(
        "roblox_logs_dir={} (exists={})\n",
        redact_user_path(&logs_dir),
        logs_dir.is_dir()
    ));
    let resolved_storage = paths
        .app_storage_path
        .filter(|p| p.is_file())
        .or_else(|| paths.extra_app_storage_paths.into_iter().find(|p| p.is_file()));
    if let Some(ref app_storage) = resolved_storage {
        out.push_str(&format!(
            "app_storage={} (exists={})\n",
            redact_user_path(app_storage),
            app_storage.is_file()
        ));
    }
    #[cfg(windows)]
    if let Some(base) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        let bloxstrap_logs = base.join("Bloxstrap").join("Logs");
        let fishstrap_logs = base.join("Fishstrap").join("Logs");
        if bloxstrap_logs.exists() || fishstrap_logs.exists() {
            out.push_str(&format!(
                "bootstrappers: bloxstrap_logs={} fishstrap_logs={}\n",
                bloxstrap_logs.is_dir(),
                fishstrap_logs.is_dir()
            ));
        }
        let xbox_content = Path::new(r"C:\XboxGames\Roblox\Content");
        if xbox_content.exists() {
            out.push_str(&format!(
                "xbox_roblox_content_exists=true (exe={})\n",
                xbox_content.join("RobloxPlayerBeta.exe").is_file()
            ));
        }
        let packages_dir = base.join("Packages");
        if let Ok(entries) = std::fs::read_dir(&packages_dir) {
            let store_pkgs: Vec<String> = entries
                .flatten()
                .filter_map(|e| {
                    let n = e.file_name().to_string_lossy().to_string();
                    if n.to_ascii_lowercase().starts_with("robloxcorporation.") {
                        Some(n)
                    } else {
                        None
                    }
                })
                .collect();
            if !store_pkgs.is_empty() {
                out.push_str(&format!("store_packages: {}\n", store_pkgs.join(", ")));
            }
        }
    }

    if let Ok(entries) = std::fs::read_dir(&logs_dir) {
        let now = SystemTime::now();
        let mut files: Vec<(SystemTime, u64, String, PathBuf)> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("log") {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
                continue;
            };
            if let Ok(meta) = entry.metadata() {
                if let Ok(mtime) = meta.modified() {
                    files.push((mtime, meta.len(), name, path));
                }
            }
        }
        files.sort_by(|a, b| b.0.cmp(&a.0));
        out.push_str(&format!("roblox_logs_count={}\n", files.len()));
        for (idx, (mtime, size, name, _)) in files.iter().take(10).enumerate() {
            let age_s = now
                .duration_since(*mtime)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let ignored = if is_ignored_log_name(name) { " [ignored]" } else { "" };
            out.push_str(&format!(
                "  log[{idx}]: {name} ({size} bytes, age={age_s}s){ignored}\n"
            ));
        }

        if let Some((_, _, name, path)) = files.iter().find(|(_, _, n, _)| !is_ignored_log_name(n)) {
            if let Some(raw) = read_tail_lossy(path, 512 * 1024) {
                let mut picked = Vec::new();
                for line in raw.lines() {
                    let interesting = line.contains("Joining game")
                        || line.contains("GameJoinLoadTime")
                        || line.contains("SingleSurfaceApp")
                        || line.contains("userid:")
                        || line.contains("rbxuid=")
                        || line.contains("NetworkClient")
                        || line.contains("SessionTransitionFSM")
                        || line.contains("leaveUGCGameInternal")
                        || line.contains("Client:Disconnect")
                        || line.contains("Disconnect from ")
                        || line.contains("Connection lost")
                        || line.contains("Time to shutdown")
                        || line.contains("destroyLuaApp");
                    if interesting {
                        picked.push(sanitize_roblox_log_line(line));
                    }
                }
                let start = picked.len().saturating_sub(25);
                out.push_str(&format!(
                    "latest_game_log_events ({name}, matched={}):\n",
                    picked.len()
                ));
                for l in &picked[start..] {
                    out.push_str("  ");
                    out.push_str(l);
                    out.push('\n');
                }
            }
        }
    }

    out
}

pub(crate) fn latest_player_log_across_dirs<'a, I>(dirs: I) -> Option<(PathBuf, SystemTime, u64)>
where
    I: Iterator<Item = &'a Path>,
{
    let mut best: Option<(PathBuf, SystemTime, u64)> = None;
    for dir in dirs {
        if !dir.is_dir() {
            continue;
        }
        if let Some((path, mtime, len)) = latest_player_log_info(dir) {
            if best.as_ref().map(|(_, bt, _)| mtime > *bt).unwrap_or(true) {
                best = Some((path, mtime, len));
            }
        }
    }
    best
}

/// Returns the newest non-ignored Roblox player `.log` file and its live `(mtime, len)`.
/// Queries open-handle metadata on the top few candidates so Windows NTFS directory-entry
/// metadata caching does not hide recent writes.
pub(crate) fn latest_player_log_info(dir: &Path) -> Option<(PathBuf, SystemTime, u64)> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut candidates: Vec<(SystemTime, SystemTime, u64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        if !entry.file_type().ok().is_some_and(|t| t.is_file()) {
            continue;
        }
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("log") {
            continue;
        }
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            if is_ignored_log_name(name) {
                continue;
            }
        }
        if let Ok(meta) = entry.metadata() {
            if let Ok(mtime) = meta.modified() {
                let sort_key = meta.created().ok().map(|c| mtime.max(c)).unwrap_or(mtime);
                candidates.push((sort_key, mtime, meta.len(), path));
            }
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    candidates.truncate(3);

    let mut best: Option<(PathBuf, SystemTime, u64)> = None;
    for (_, dir_mtime, dir_len, path) in candidates {
        let (mtime, len) = File::open(&path)
            .ok()
            .and_then(|f| f.metadata().ok())
            .and_then(|m| m.modified().ok().map(|mt| (mt, m.len())))
            .unwrap_or((dir_mtime, dir_len));
        if best.as_ref().map(|(_, bt, _)| mtime > *bt).unwrap_or(true) {
            best = Some((path, mtime, len));
        }
    }
    best
}

#[cfg(test)]
fn find_latest_log(dir: &Path) -> Option<PathBuf> {
    latest_player_log_info(dir).map(|(p, _, _)| p)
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
    was_active
}

/// Parses standard Roblox client log entries for PlaceId, JobId, UserId, and disconnect events.
pub fn parse_log_line(line: &str, state: &mut GameSessionState) -> bool {
    let mut changed = false;

    if line.contains("NetworkClient:Create") {
        state.seen_network_client_lifecycle = true;
        state.active_network_clients = state.active_network_clients.saturating_add(1);
    }
    if line.contains("SessionTransitionFSM] Teleported.") {
        state.teleported_pending_cleanup = true;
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

            if !job.is_empty() && state.job_id.as_deref() != Some(job) {
                state.job_id = Some(job.to_string());
                changed = true;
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

    // Explicit experience leave / shutdown / connection drop markers.
    // Do NOT reset `active_network_clients` here: on `Disconnect from ` / `Connection lost`
    // (or before delayed cleanup after `leaveUGCGameInternal`), Roblox keeps the old NetworkClient
    // alive until `NetworkClient:Remove` is logged; zeroing it early desyncs refcounting on reconnect.
    if line.contains("leaveUGCGameInternal")
        || line.contains("SessionTransitionFSM] Tearing down.")
        || line.contains("destroyLuaApp")
        || line.contains("Disconnect from ")
        || line.contains("Time to shutdown")
        || line.contains("Connection lost")
    {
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
    fn preserves_rejoined_room_after_internet_drop_disconnect_from() {
        let mut st = GameSessionState::default();
        parse_log_line("2027-01-02T15:04:12.185Z,8.185989,30e4,7 [FLog::Network] NetworkClient:Create", &mut st);
        parse_log_line("2027-01-02T15:04:12.193Z,8.193980,30e4,6 [FLog::Output] ! Joining game 'priv-job' place 891852901 at 10.206.17.37", &mut st);
        assert_eq!(st.current_room_id().as_deref(), Some("inst:891852901:priv-job"));

        // Internet drop clears active room immediately, while old NetworkClient stays live until Remove.
        parse_log_line("2027-01-02T16:58:37.517Z,6873.517578,2d24,6,Info [FLog::CreatorOutput] Disconnect from 128.116.44.33|60554", &mut st);
        assert!(st.current_room_id().is_none());

        // Reconnect teleports into server 2, then tears down pre-drop NetworkClient ~1.4s later.
        parse_log_line("2027-01-02T16:58:41.265Z,6877.265625,30e4,6,Info [DFLog::NetworkClient] Client:Disconnect", &mut st);
        parse_log_line("2027-01-02T16:58:41.400Z,6877.400391,0b00,7 [FLog::Network] NetworkClient:Create", &mut st);
        parse_log_line("2027-01-02T16:58:41.403Z,6877.403320,0b00,6 [FLog::SessionTransitionFSM] Teleported.", &mut st);
        parse_log_line("2027-01-02T16:58:41.415Z,6877.415039,0b00,6 [FLog::Output] ! Joining game 'pub-job' place 891852901 at 10.206.17.37", &mut st);
        parse_log_line("2027-01-02T16:58:42.626Z,6878.626465,2d24,6,Info [DFLog::NetworkClient] Client:Disconnect", &mut st);
        parse_log_line("2027-01-02T16:58:42.793Z,6878.793457,2d24,7 [FLog::Network] NetworkClient:Remove", &mut st);
        assert_eq!(st.current_room_id().as_deref(), Some("inst:891852901:pub-job"));

        // Second hop back to private server + delayed removal of server 2's NetworkClient ~1.5s later.
        parse_log_line("2027-01-02T16:59:01.057Z,6897.057129,4568,7 [FLog::Network] NetworkClient:Create", &mut st);
        parse_log_line("2027-01-02T16:59:01.059Z,6897.059082,4568,6 [FLog::SessionTransitionFSM] Teleported.", &mut st);
        parse_log_line("2027-01-02T16:59:01.069Z,6897.069824,4568,6 [FLog::Output] ! Joining game 'priv-job' place 891852901 at 10.9.1.157", &mut st);
        parse_log_line("2027-01-02T16:59:01.098Z,6897.098633,0b00,6,Info [DFLog::NetworkClient] Client:Disconnect", &mut st);
        parse_log_line("2027-01-02T16:59:02.503Z,6898.503906,30e4,6,Info [DFLog::NetworkClient] Client:Disconnect", &mut st);
        parse_log_line("2027-01-02T16:59:02.580Z,6898.580566,30e4,7 [FLog::Network] NetworkClient:Remove", &mut st);
        assert_eq!(st.current_room_id().as_deref(), Some("inst:891852901:priv-job"));

        // Leaving experience + final NetworkClient:Remove clears room cleanly.
        parse_log_line("2027-01-02T17:00:15.787Z,6971.787109,29c8,6 [FLog::SingleSurfaceApp] leaveUGCGameInternal", &mut st);
        assert!(st.current_room_id().is_none());
        parse_log_line("2027-01-02T17:00:17.146Z,6973.146973,29c8,7 [FLog::Network] NetworkClient:Remove", &mut st);
        assert_eq!(st.active_network_clients, 0);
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
            extra_log_dirs: Vec::new(),
            extra_app_storage_paths: Vec::new(),
            current_file: None,
            offset: 0,
            partial_line: String::new(),
            last_app_storage_check: None,
            app_storage_mtime: None,
            app_storage_user_id: None,
            logged_missing_dir: false,
            logged_no_logs: false,
            logged_open_err_for: None,
            logged_waiting_for_join_for: None,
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
    fn teleport_cleanup_disconnect_preserves_joined_room() {
        let mut st = GameSessionState::default();
        parse_log_line("2026-12-14T19:03:05Z [FLog::SingleSurfaceApp] launchUGCGameInternal", &mut st);
        parse_log_line("2026-12-14T19:03:06Z [FLog::Output] ! Joining game 'public-job' place 891852901 at 10.30.3.76", &mut st);
        assert_eq!(st.job_id.as_deref(), Some("public-job"));

        // Teleport followed by old Client:Disconnect must keep the new room active
        parse_log_line("2026-12-14T19:18:44Z [FLog::SessionTransitionFSM] Teleported.", &mut st);
        parse_log_line("2026-12-14T19:18:44Z [FLog::Output] ! Joining game '7e2e5b3f-346e-43e0-b2d0-0ddcedd340cf' place 891852901 at 3.127.135.17", &mut st);
        parse_log_line("2026-12-14T19:18:45Z [FLog::Network] Client:Disconnect", &mut st);
        assert_eq!(st.job_id.as_deref(), Some("7e2e5b3f-346e-43e0-b2d0-0ddcedd340cf"));
    }

    #[test]
    fn find_latest_log_skips_installer_crashhandler_and_webview_logs() {
        let base = std::env::temp_dir().join(format!("co_ga_filter_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let player_log = base.join("0.750.0_Player_last.log");
        std::fs::write(&player_log, "player log").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(base.join("RobloxPlayerInstaller_123.log"), "installer").unwrap();
        std::fs::write(base.join("CrashHandler_123.log"), "crash").unwrap();
        std::fs::write(base.join("WebView2_123.log"), "webview").unwrap();

        assert_eq!(find_latest_log(&base).as_ref(), Some(&player_log));
        let info = latest_player_log_info(&base).unwrap();
        assert_eq!(info.0, player_log);
        assert_eq!(info.2, "player log".len() as u64);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn sanitize_roblox_log_line_redacts_secrets_case_insensitively() {
        let s1 = sanitize_roblox_log_line("2026-12-18 cookie AuthTicket=secret-abc-123");
        assert!(s1.ends_with("AuthTicket=[redacted]"));
        assert!(!s1.contains("secret-abc-123"));

        let s2 = sanitize_roblox_log_line("rbxuid=12345&browserid=999999999");
        assert_eq!(s2, "rbxuid=12345&browserid=[redacted]");

        let s3 = sanitize_roblox_log_line("warn: .ROBLOSECURITY=|WARNING:-DO-NOT-SHARE");
        assert!(!s3.contains("DO-NOT-SHARE"));
    }

    #[test]
    fn poll_detects_room_when_join_flushes_later_even_with_newer_installer_log() {
        use std::io::Write;
        let base = std::env::temp_dir().join(format!("co_ga_late_join_{}", std::process::id()));
        let logs = base.join("logs");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&logs).unwrap();

        let player_log = logs.join("0.751.0_Player_last.log");
        std::fs::write(
            &player_log,
            "2026-12-19T20:18:33Z [FLog::RobloxStarter] Starting\n",
        )
        .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(logs.join("RobloxPlayerInstaller_123.log"), "installer\n").unwrap();

        let mut adapter = GameLogAdapter {
            logs_dir: Some(logs.clone()),
            app_storage_path: None,
            extra_log_dirs: Vec::new(),
            extra_app_storage_paths: Vec::new(),
            current_file: None,
            offset: 0,
            partial_line: String::new(),
            last_app_storage_check: None,
            app_storage_mtime: None,
            app_storage_user_id: None,
            logged_missing_dir: false,
            logged_no_logs: false,
            logged_open_err_for: None,
            logged_waiting_for_join_for: None,
            state: GameSessionState::default(),
        };

        assert!(adapter.poll());
        assert!(adapter.state.current_room_id().is_none());
        assert_eq!(adapter.logged_waiting_for_join_for.as_ref(), Some(&player_log));

        // Subsequent poll with no new bytes returns false
        assert!(!adapter.poll());

        // Roblox flushes the join marker later
        let mut f = std::fs::OpenOptions::new().append(true).open(&player_log).unwrap();
        writeln!(
            f,
            "2026-12-19T20:18:49Z [FLog::Output] ! Joining game 'job-late' place 891852901 at 10.0.0.1"
        )
        .unwrap();
        drop(f);

        assert!(adapter.poll());
        assert_eq!(
            adapter.state.current_room_id().as_deref(),
            Some("inst:891852901:job-late")
        );
        assert!(adapter.logged_waiting_for_join_for.is_none());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn extra_log_dirs_and_extra_app_storage_fallback_work_when_primary_missing() {
        let base = std::env::temp_dir().join(format!("co_ga_extra_fallback_{}", uuid::Uuid::new_v4()));
        let missing_logs = base.join("missing_primary_logs");
        let missing_extra_logs = base.join("missing_extra_logs");
        let valid_extra_logs = base.join("valid_extra_logs");
        let missing_storage = base.join("missing").join("appStorage.json");
        let valid_storage = base.join("valid").join("appStorage.json");

        std::fs::create_dir_all(&valid_extra_logs).unwrap();
        std::fs::create_dir_all(valid_storage.parent().unwrap()).unwrap();
        std::fs::write(
            &valid_storage,
            r#"{"UserId":"778899","Username":"extra_user","DisplayName":"ExtraUser"}"#,
        )
        .unwrap();
        std::fs::write(
            valid_extra_logs.join("0.752.0_Player_last.log"),
            "2026-12-20T10:00:00Z [FLog::Output] ! Joining game 'extra-job' place 11223344 at 10.0.0.2\n",
        )
        .unwrap();

        let mut adapter = GameLogAdapter {
            logs_dir: Some(missing_logs),
            app_storage_path: Some(missing_storage),
            extra_log_dirs: vec![missing_extra_logs, valid_extra_logs.clone()],
            extra_app_storage_paths: vec![valid_storage.clone()],
            current_file: None,
            offset: 0,
            partial_line: String::new(),
            last_app_storage_check: None,
            app_storage_mtime: None,
            app_storage_user_id: None,
            logged_missing_dir: false,
            logged_no_logs: false,
            logged_open_err_for: None,
            logged_waiting_for_join_for: None,
            state: GameSessionState::default(),
        };

        assert!(adapter.poll());
        assert_eq!(adapter.logs_dir.as_ref(), Some(&valid_extra_logs));
        assert_eq!(adapter.app_storage_path.as_ref(), Some(&valid_storage));
        assert_eq!(adapter.state.game_user_id.as_deref(), Some("778899"));
        assert_eq!(adapter.state.game_username.as_deref(), Some("extra_user"));
        assert_eq!(
            adapter.state.current_room_id().as_deref(),
            Some("inst:11223344:extra-job")
        );

        assert!(adapter.clear_room());
        assert!(adapter.state.current_room_id().is_none());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn extra_log_dirs_fallback_recovers_when_dir_created_later() {
        let base = std::env::temp_dir().join(format!("co_ga_late_dir_{}", uuid::Uuid::new_v4()));
        let missing_primary = base.join("primary_logs");
        let delayed_extra = base.join("delayed_logs");

        let mut adapter = GameLogAdapter {
            logs_dir: Some(missing_primary),
            app_storage_path: None,
            extra_log_dirs: vec![delayed_extra.clone()],
            extra_app_storage_paths: Vec::new(),
            current_file: None,
            offset: 0,
            partial_line: String::new(),
            last_app_storage_check: None,
            app_storage_mtime: None,
            app_storage_user_id: None,
            logged_missing_dir: false,
            logged_no_logs: false,
            logged_open_err_for: None,
            logged_waiting_for_join_for: None,
            state: GameSessionState::default(),
        };

        assert!(!adapter.poll());
        assert!(adapter.logged_missing_dir);

        std::fs::create_dir_all(&delayed_extra).unwrap();
        std::fs::write(
            delayed_extra.join("0.752.0_Player_last.log"),
            "2026-12-20T10:05:00Z [FLog::Output] ! Joining game 'late-dir-job' place 556677 at 10.0.0.3\n",
        )
        .unwrap();

        assert!(adapter.poll());
        assert!(!adapter.logged_missing_dir);
        assert_eq!(adapter.logs_dir.as_ref(), Some(&delayed_extra));
        assert_eq!(
            adapter.state.current_room_id().as_deref(),
            Some("inst:556677:late-dir-job")
        );

        let mut mock = GameLogAdapter::mock();
        assert!(!mock.poll());
        assert!(!mock.refresh_app_storage(true));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn redact_user_path_redacts_env_dirs_when_present() {
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            let sample = PathBuf::from(local).join("Roblox").join("logs").join("p.log");
            let redacted = redact_user_path(&sample);
            assert!(
                redacted.starts_with("%LOCALAPPDATA%"),
                "expected %LOCALAPPDATA% prefix, got {redacted}"
            );
        }
        if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            let sample = PathBuf::from(home).join(".var").join("app").join("p.log");
            let redacted = redact_user_path(&sample);
            assert!(
                redacted.starts_with('~'),
                "expected ~ prefix, got {redacted}"
            );
        }
    }

    #[test]
    fn prefers_newest_log_and_storage_across_store_and_standard_dirs() {
        let base = std::env::temp_dir().join(format!(
            "chatoverlay_test_store_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let std_logs = base.join("Roblox").join("logs");
        let store_logs = base
            .join("Packages")
            .join("ROBLOXCORPORATION.ROBLOX_55nm5eh3cm0pr")
            .join("LocalCache")
            .join("Local")
            .join("Roblox")
            .join("logs");
        let std_storage = base.join("Roblox").join("LocalStorage").join("appStorage.json");
        let store_storage = base
            .join("Packages")
            .join("ROBLOXCORPORATION.ROBLOX_55nm5eh3cm0pr")
            .join("LocalState")
            .join("LocalStorage")
            .join("appStorage.json");

        std::fs::create_dir_all(&std_logs).unwrap();
        std::fs::create_dir_all(&store_logs).unwrap();
        std::fs::create_dir_all(std_storage.parent().unwrap()).unwrap();
        std::fs::create_dir_all(store_storage.parent().unwrap()).unwrap();

        std::fs::write(
            &std_storage,
            r#"{"UserId":"1111","Username":"OldStdUser","DisplayName":"OldStd"}"#,
        )
        .unwrap();
        std::fs::write(
            std_logs.join("0.700.0_Player_old.log"),
            "2026-12-20T10:00:00Z [FLog::Output] ! Joining game 'old-job' place 111 at 10.0.0.1\n",
        )
        .unwrap();

        // Wait slightly so Store files have strictly newer mtime even on coarse FS
        std::thread::sleep(std::time::Duration::from_millis(30));

        std::fs::write(
            &store_storage,
            r#"{"UserId":"2222","Username":"StoreUser","DisplayName":"StoreDisplay"}"#,
        )
        .unwrap();
        std::fs::write(
            store_logs.join("0.760.0_Player_store.log"),
            "2027-01-01T15:00:00Z [FLog::Output] ! Joining game 'store-job-99' place 999888 at 10.0.0.2\n",
        )
        .unwrap();

        let mut adapter = GameLogAdapter {
            logs_dir: Some(std_logs),
            app_storage_path: Some(std_storage),
            extra_log_dirs: vec![store_logs.clone()],
            extra_app_storage_paths: vec![store_storage],
            current_file: None,
            offset: 0,
            partial_line: String::new(),
            last_app_storage_check: None,
            app_storage_mtime: None,
            app_storage_user_id: None,
            logged_missing_dir: false,
            logged_no_logs: false,
            logged_open_err_for: None,
            logged_waiting_for_join_for: None,
            state: GameSessionState::default(),
        };

        assert!(adapter.poll());
        assert_eq!(adapter.logs_dir.as_ref(), Some(&store_logs));
        assert_eq!(adapter.state.game_user_id.as_deref(), Some("2222"));
        assert_eq!(adapter.state.game_username.as_deref(), Some("StoreUser"));
        assert_eq!(
            adapter.state.current_room_id().as_deref(),
            Some("inst:999888:store-job-99")
        );

        let _ = std::fs::remove_dir_all(&base);
    }
}
