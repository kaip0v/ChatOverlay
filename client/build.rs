use std::path::PathBuf;
use std::process::Command;

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(out) = Command::new("where.exe").arg("rc.exe").output() {
        if out.status.success() {
            if let Some(line) = String::from_utf8_lossy(&out.stdout).lines().next() {
                let p = PathBuf::from(line.trim());
                if p.exists() {
                    return Some(p);
                }
            }
        }
    }
    let kits = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = std::fs::read_dir(kits) {
        let mut candidates: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path().join("x64").join("rc.exe"))
            .filter(|p| p.exists())
            .collect();
        candidates.sort();
        return candidates.pop();
    }
    None
}

fn load_secret_build_code() -> Option<String> {
    if let Ok(val) = std::env::var("CHATOVERLAY_BUILD_CODE") {
        let trimmed = val.trim().to_string();
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    let key_path = PathBuf::from("..").join(".build_code.key");
    if let Ok(raw) = std::fs::read_to_string(&key_path) {
        let first = raw.lines().next().unwrap_or("").trim().to_string();
        if !first.is_empty() {
            return Some(first);
        }
    }
    None
}

fn load_endpoints_from_env_or_file() -> (String, String, String) {
    let mut api_base = std::env::var("CHATOVERLAY_API_BASE")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let mut ws_url = std::env::var("CHATOVERLAY_WS_URL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let mut discord_app_id = std::env::var("CHATOVERLAY_DISCORD_APP_ID")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| (17..=22).contains(&s.len()) && s.chars().all(|c| c.is_ascii_digit()));

    let env_path = PathBuf::from("..").join(".endpoints.env");
    if let Ok(raw) = std::fs::read_to_string(&env_path) {
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('=') {
                let key = k.trim();
                let val = v.trim();
                if val.is_empty() {
                    continue;
                }
                if key == "CHATOVERLAY_API_BASE" && api_base.is_none() {
                    api_base = Some(val.to_string());
                } else if key == "CHATOVERLAY_WS_URL" && ws_url.is_none() {
                    ws_url = Some(val.to_string());
                } else if key == "CHATOVERLAY_DISCORD_APP_ID"
                    && discord_app_id.is_none()
                    && (17..=22).contains(&val.len())
                    && val.chars().all(|c| c.is_ascii_digit())
                {
                    discord_app_id = Some(val.to_string());
                }
            }
        }
    }

    (
        api_base.unwrap_or_else(|| "http://127.0.0.1:8080".to_string()),
        ws_url.unwrap_or_else(|| "ws://127.0.0.1:8080/ws".to_string()),
        discord_app_id.unwrap_or_default(),
    )
}

fn format_xor_const(fn_name: &str, raw: &str, seed_byte: u8) -> String {
    let bytes = raw.as_bytes();
    let mut key = Vec::with_capacity(bytes.len());
    let mut enc = Vec::with_capacity(bytes.len());
    let mut acc = seed_byte;
    for (idx, &b) in bytes.iter().enumerate() {
        acc = acc.wrapping_mul(33).wrapping_add((idx as u8) ^ 0xA5);
        let k = acc | 1;
        key.push(k);
        enc.push(b ^ k);
    }
    format!(
        "pub fn {fn_name}() -> String {{\n    const ENC: &[u8] = &{enc:?};\n    const KEY: &[u8] = &{key:?};\n    let raw: Vec<u8> = ENC.iter().zip(KEY.iter()).map(|(a, b)| a ^ b).collect();\n    String::from_utf8(raw).unwrap_or_default()\n}}\n"
    )
}

fn load_update_pubkey_hex() -> String {
    if let Ok(val) = std::env::var("CHATOVERLAY_UPDATE_PUBLIC_KEY") {
        let trimmed = val.trim().to_ascii_lowercase();
        if trimmed.len() == 64 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
            return trimmed;
        }
        panic!("CHATOVERLAY_UPDATE_PUBLIC_KEY must be a 64-char hex Ed25519 public key");
    }
    let pub_path = PathBuf::from("..").join(".release_signing.pub");
    if let Ok(raw) = std::fs::read_to_string(&pub_path) {
        let trimmed = raw.lines().next().unwrap_or("").trim().to_ascii_lowercase();
        if trimmed.len() == 64 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
            return trimmed;
        }
    }
    // Official Ed25519 public verifying key (safe for open source; private signing key stays offline).
    "5a656c7eed0e17e79f64212aaf52070c64f4575f516323f6f77b2b7160d1e195".to_string()
}

fn decode_hex_32(hex_str: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    let bytes = hex_str.as_bytes();
    for i in 0..32 {
        let hi = (bytes[i * 2] as char).to_digit(16).unwrap_or(0) as u8;
        let lo = (bytes[i * 2 + 1] as char).to_digit(16).unwrap_or(0) as u8;
        out[i] = (hi << 4) | lo;
    }
    out
}

fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=../assets/logo/favicon.ico");
    println!("cargo:rerun-if-changed=../.build_code.key");
    println!("cargo:rerun-if-changed=../.endpoints.env");
    println!("cargo:rerun-if-changed=../.release_signing.pub");
    println!("cargo:rerun-if-env-changed=CHATOVERLAY_BUILD_CODE");
    println!("cargo:rerun-if-env-changed=CHATOVERLAY_API_BASE");
    println!("cargo:rerun-if-env-changed=CHATOVERLAY_WS_URL");
    println!("cargo:rerun-if-env-changed=CHATOVERLAY_DISCORD_APP_ID");
    println!("cargo:rerun-if-env-changed=CHATOVERLAY_UPDATE_PUBLIC_KEY");

    let effective_code = if let Some(code) = load_secret_build_code() {
        let valid = (32..=128).contains(&code.len())
            && code
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if !valid {
            panic!("CHATOVERLAY_BUILD_CODE / .build_code.key must be 32..=128 chars of [A-Za-z0-9_-]");
        }
        code
    } else {
        "opensource-selfbuild-0000000000000000000000000000000000000000000".to_string()
    };

    let (api_base, ws_url, discord_app_id) = load_endpoints_from_env_or_file();
    let pubkey = decode_hex_32(&load_update_pubkey_hex());
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let secrets_rs = format!(
        "{}\n{}\n{}\n{}\npub fn embedded_update_pubkey() -> [u8; 32] {{ {pubkey:?} }}\n",
        format_xor_const("embedded_build_code", &effective_code, 0x5A),
        format_xor_const("embedded_api_base", &api_base, 0x3C),
        format_xor_const("embedded_ws_url", &ws_url, 0x7E),
        format_xor_const("embedded_discord_app_id", &discord_app_id, 0x4D),
    );
    std::fs::write(out_dir.join("build_secrets.rs"), secrets_rs)
        .expect("Failed to write build_secrets.rs");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let Some(rc_exe) = find_rc_exe() else {
        println!("cargo:warning=rc.exe not found; skipping Windows EXE icon embedding");
        return;
    };

    let res_path = out_dir.join("app.res");
    let status = Command::new(rc_exe)
        .args(["/nologo", "/fo"])
        .arg(&res_path)
        .arg("assets/app.rc")
        .status();

    if let Ok(st) = status {
        if st.success() && res_path.exists() {
            println!("cargo:rustc-link-arg-bins={}", res_path.display());
        }
    }
}
