use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::EnvFilter;

const MAX_RAM_LOG_LINES: usize = 1200;

type DiagnosticProvider = Arc<dyn Fn() -> String + Send + Sync>;

static RAM_LOG_LINES: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();
static DIAGNOSTIC_PROVIDER: OnceLock<Mutex<Option<DiagnosticProvider>>> = OnceLock::new();

pub fn register_diagnostic_provider(provider: DiagnosticProvider) {
    let slot = DIAGNOSTIC_PROVIDER.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = slot.lock() {
        *guard = Some(provider);
    }
}

fn ram_buffer() -> &'static Mutex<VecDeque<String>> {
    RAM_LOG_LINES.get_or_init(|| Mutex::new(VecDeque::with_capacity(MAX_RAM_LOG_LINES)))
}

fn push_ram_line(line: String) {
    if let Ok(mut buf) = ram_buffer().lock() {
        if buf.len() >= MAX_RAM_LOG_LINES {
            buf.pop_front();
        }
        buf.push_back(line);
    }
}

pub fn log_file_path() -> PathBuf {
    if std::env::var_os("CHATOVERLAY_E2E_DIR").is_some() {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                return dir.join("ChatOverlay.log");
            }
        }
    }
    #[cfg(unix)]
    {
        if let Some(dirs) = directories::ProjectDirs::from("online", "ChatOverlay", "ChatOverlay") {
            use std::os::unix::fs::PermissionsExt;
            let cache_dir = dirs.cache_dir();
            let _ = std::fs::create_dir_all(cache_dir);
            let _ = std::fs::set_permissions(cache_dir, std::fs::Permissions::from_mode(0o700));
            return cache_dir.join("ChatOverlay.log");
        }
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            return home.join(".ChatOverlay.log");
        }
    }
    std::env::temp_dir().join("ChatOverlay.log")
}

fn write_log_file_safely(path: &PathBuf, content: &str) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
        if let Ok(mut f) = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .custom_flags(libc::O_NOFOLLOW)
            .mode(0o600)
            .open(path)
        {
            let _ = f.write_all(content.as_bytes());
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
    }
    #[cfg(not(unix))]
    {
        let _ = std::fs::write(path, content);
    }
}

/// Flushes the in-memory ring buffer to `%TEMP%\ChatOverlay.log` on demand
/// so no stray log files are created next to `ChatOverlay.exe` during normal use.
pub fn export_log_for_viewing() -> PathBuf {
    let path = log_file_path();
    let mut content = if let Ok(buf) = ram_buffer().lock() {
        let mut s = String::new();
        for line in buf.iter() {
            s.push_str(line);
            if !line.ends_with('\n') {
                s.push('\n');
            }
        }
        s
    } else {
        String::new()
    };
    if let Some(slot) = DIAGNOSTIC_PROVIDER.get() {
        if let Ok(guard) = slot.lock() {
            if let Some(ref provider) = *guard {
                if let Ok(diag) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| provider())) {
                    if !diag.trim().is_empty() {
                        if !content.is_empty() && !content.ends_with('\n') {
                            content.push('\n');
                        }
                        content.push_str("\n=== On-Demand Diagnostic Snapshot ===\n");
                        content.push_str(&diag);
                        if !content.ends_with('\n') {
                            content.push('\n');
                        }
                    }
                }
            }
        }
    }
    write_log_file_safely(&path, &content);
    path
}

/// Writes a fatal/crash message into the standard in-memory buffer and immediately
/// flushes `%TEMP%\ChatOverlay.log` to disk so startup failures are always diagnosable.
pub fn flush_fatal_to_log(line: &str) -> PathBuf {
    push_ram_line(format!("[FATAL] {line}"));
    export_log_for_viewing()
}

pub fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = info.to_string();
        tracing::error!(panic = %msg, "Unhandled panic in ChatOverlay");
        let _ = flush_fatal_to_log(&format!("PANIC: {msg}"));
        prev(info);
    }));
}

#[derive(Clone)]
struct HybridLogWriter {
    e2e_file: Option<Arc<Mutex<File>>>,
}

impl<'a> MakeWriter<'a> for HybridLogWriter {
    type Writer = HybridGuardWriter;

    fn make_writer(&'a self) -> Self::Writer {
        HybridGuardWriter {
            buf: Vec::new(),
            e2e_file: self.e2e_file.clone(),
        }
    }
}

struct HybridGuardWriter {
    buf: Vec<u8>,
    e2e_file: Option<Arc<Mutex<File>>>,
}

impl Write for HybridGuardWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(data);
        if let Some(ref f_mtx) = self.e2e_file {
            if let Ok(mut f) = f_mtx.lock() {
                let _ = f.write_all(data);
            }
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(ref f_mtx) = self.e2e_file {
            if let Ok(mut f) = f_mtx.lock() {
                let _ = f.flush();
            }
        }
        Ok(())
    }
}

impl Drop for HybridGuardWriter {
    fn drop(&mut self) {
        if !self.buf.is_empty() {
            let text = String::from_utf8_lossy(&self.buf).into_owned();
            for line in text.lines() {
                if !line.trim().is_empty() {
                    push_ram_line(line.to_string());
                }
            }
        }
    }
}

pub fn init_logging() -> PathBuf {
    let e2e_mode = std::env::var_os("CHATOVERLAY_E2E_DIR").is_some();
    let path = log_file_path();

    let e2e_file = if e2e_mode {
        if let Ok(meta) = std::fs::metadata(&path) {
            if meta.len() > 2 * 1024 * 1024 {
                let _ = std::fs::write(&path, b"");
            }
        }
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .ok()
            .map(|f| Arc::new(Mutex::new(f)))
    } else {
        None
    };

    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("ChatOverlay=info,chatoverlay_client=info"));

    let writer = HybridLogWriter { e2e_file };
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(writer)
        .init();

    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        e2e_mode,
        "=== ChatOverlay started ==="
    );
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ram_log_ring_buffer_caps_and_exports_to_temp() {
        for i in 0..(MAX_RAM_LOG_LINES + 25) {
            push_ram_line(format!("line-{i}"));
        }
        let buf_len = ram_buffer().lock().unwrap().len();
        assert_eq!(buf_len, MAX_RAM_LOG_LINES);

        let exported = export_log_for_viewing();
        assert_eq!(exported, log_file_path());
        let txt = std::fs::read_to_string(&exported).unwrap();
        assert!(txt.contains(&format!("line-{}", MAX_RAM_LOG_LINES + 24)));
    }
}
