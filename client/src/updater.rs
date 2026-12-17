use base64::engine::general_purpose::STANDARD as BASE64_STD;
use base64::Engine;
use chatoverlay_shared::{update_signing_payload, UpdateManifest};
use ring::signature::{UnparsedPublicKey, ED25519};
use semver::Version;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const GITHUB_LATEST_MANIFEST_URL: &str =
    "https://github.com/kaip0v/ChatOverlay/releases/latest/download/latest.json";
pub const GITHUB_RELEASES_URL: &str = "https://github.com/kaip0v/ChatOverlay/releases";
const MAX_UPDATE_BINARY_BYTES: usize = 128 * 1024 * 1024;

pub fn cleanup_old_update_artifacts() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(dir) = exe.parent() else {
        return;
    };
    let candidates = [
        exe.with_extension("exe.old"),
        exe.with_extension("exe.new"),
        dir.join("ChatOverlay.exe.old"),
        dir.join("ChatOverlay.exe.new"),
    ];
    let mut remaining = Vec::new();
    for p in candidates {
        if p.exists() && fs::remove_file(&p).is_err() {
            remaining.push(p);
        }
    }
    if !remaining.is_empty() {
        // Previous instance may still be exiting for a few milliseconds on Windows; retry briefly.
        std::thread::spawn(move || {
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(100));
                remaining.retain(|p| p.exists() && fs::remove_file(p).is_err());
                if remaining.is_empty() {
                    break;
                }
            }
        });
    }
}

pub fn is_allowed_download_url(url: &str) -> bool {
    let u = url.trim();
    if u.starts_with("https://") {
        return u.len() > "https://".len();
    }
    u.starts_with("http://127.0.0.1:")
        || u.starts_with("http://127.0.0.1/")
        || u.starts_with("http://localhost:")
        || u.starts_with("http://localhost/")
}

fn constant_time_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn verify_manifest_and_binary(
    manifest: &UpdateManifest,
    binary_bytes: &[u8],
    current_version_str: &str,
    pubkey_bytes: &[u8; 32],
) -> Result<(), String> {
    if pubkey_bytes.iter().all(|&b| b == 0) {
        return Err(crate::i18n::t("Ключ проверки обновлений не настроен в этой сборке", "Update verification key is not configured in this build").to_string());
    }

    let current_ver = Version::parse(current_version_str.trim())
        .map_err(|e| format!("{}: {e}", crate::i18n::t("Некорректная текущая версия", "Invalid current version")))?;
    let target_ver = Version::parse(manifest.version.trim())
        .map_err(|e| format!("{}: {e}", crate::i18n::t("Некорректная версия в манифесте", "Invalid manifest version")))?;
    if target_ver <= current_ver {
        return Err(format!(
            "{} ({target_ver} <= {current_ver})",
            crate::i18n::t("Отказ от понижения или повторной установки версии", "Refusing downgrade or reinstall")
        ));
    }

    if !is_allowed_download_url(&manifest.download_url) {
        return Err(crate::i18n::t("Небезопасный URL загрузки обновления (требуется HTTPS)", "Unsafe update download URL (HTTPS required)").to_string());
    }
    if let Some(ref mirror) = manifest.mirror_url {
        if !is_allowed_download_url(mirror) {
            return Err(crate::i18n::t("Небезопасный mirror URL обновления (требуется HTTPS)", "Unsafe update mirror URL (HTTPS required)").to_string());
        }
    }

    if binary_bytes.is_empty() || binary_bytes.len() > MAX_UPDATE_BINARY_BYTES {
        return Err(crate::i18n::t("Некорректный размер файла обновления", "Invalid update file size").to_string());
    }

    let actual_sha = hex::encode(Sha256::digest(binary_bytes));
    let expected_sha = manifest.sha256.trim().to_ascii_lowercase();
    if expected_sha.len() != 64 || !constant_time_eq_bytes(actual_sha.as_bytes(), expected_sha.as_bytes())
    {
        return Err(crate::i18n::t("Контрольная сумма SHA-256 обновления не совпала", "Update SHA-256 checksum mismatch").to_string());
    }

    let sig_bytes = BASE64_STD
        .decode(manifest.signature.trim())
        .map_err(|_| crate::i18n::t("Некорректный формат Ed25519-подписи обновления", "Invalid update Ed25519 signature format").to_string())?;
    let payload = update_signing_payload(&manifest.version, &actual_sha);
    let verifier = UnparsedPublicKey::new(&ED25519, pubkey_bytes);
    verifier
        .verify(payload.as_bytes(), &sig_bytes)
        .map_err(|_| crate::i18n::t("Криптографическая подпись обновления недействительна", "Cryptographic update signature is invalid").to_string())?;

    Ok(())
}

pub async fn check_manifest_at_url(
    http: &reqwest::Client,
    url: &str,
) -> Result<Option<UpdateManifest>, String> {
    let resp = http
        .get(url)
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .map_err(|e| format!("Ошибка проверки обновлений: {e}"))?;

    if resp.status().as_u16() == 404 {
        return Ok(None);
    }
    if !resp.status().is_success() {
        return Err(format!("Сервер обновлений вернул HTTP {}", resp.status()));
    }

    let manifest: UpdateManifest = resp
        .json()
        .await
        .map_err(|e| format!("Ошибка чтения манифеста обновления: {e}"))?;

    let current_ver = Version::parse(CURRENT_VERSION)
        .map_err(|e| format!("Некорректная версия клиента: {e}"))?;
    let remote_ver = Version::parse(manifest.version.trim())
        .map_err(|e| format!("Некорректная версия манифеста: {e}"))?;

    if remote_ver > current_ver {
        Ok(Some(manifest))
    } else {
        Ok(None)
    }
}

/// Checks the primary server first; if the primary server does not respond (domain expired,
/// DNS/TLS/network outage, or 5xx), falls back to GitHub Releases `latest.json`.
/// If `latest.json` is not present on GitHub (404), returns `Ok(None)` without updating.
async fn check_latest_manifest_with_fetcher<F, Fut>(
    primary_url: &str,
    github_manifest_url: &str,
    mut fetch: F,
) -> Result<Option<UpdateManifest>, String>
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = Result<Option<UpdateManifest>, String>>,
{
    match fetch(primary_url.to_string()).await {
        Ok(res) => Ok(res),
        Err(primary_err) => {
            tracing::warn!(
                error = %primary_err,
                fallback = %github_manifest_url,
                "Primary update endpoint unreachable; checking GitHub latest.json fallback"
            );
            match fetch(github_manifest_url.to_string()).await {
                Ok(res) => Ok(res),
                Err(gh_err) => {
                    tracing::warn!(error = %gh_err, "GitHub fallback update check failed");
                    Err(primary_err)
                }
            }
        }
    }
}

pub async fn check_latest_manifest_with_fallback(
    http: &reqwest::Client,
    api_base: &str,
    github_manifest_url: &str,
) -> Result<Option<UpdateManifest>, String> {
    let primary_url = format!("{}/api/update/latest", api_base.trim_end_matches('/'));
    check_latest_manifest_with_fetcher(&primary_url, github_manifest_url, |url| async move {
        check_manifest_at_url(http, &url).await
    })
    .await
}

pub async fn check_latest_manifest_with_github_fallback(
    http: &reqwest::Client,
    api_base: &str,
) -> Result<Option<UpdateManifest>, String> {
    check_latest_manifest_with_fallback(http, api_base, GITHUB_LATEST_MANIFEST_URL).await
}

async fn download_bytes(http: &reqwest::Client, url: &str) -> Result<Vec<u8>, String> {
    if !is_allowed_download_url(url) {
        return Err("Загрузка разрешена только по HTTPS".to_string());
    }
    let resp = http
        .get(url)
        .timeout(Duration::from_secs(90))
        .send()
        .await
        .map_err(|e| format!("Не удалось скачать обновление: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Ошибка скачивания: HTTP {}", resp.status()));
    }
    if let Some(len) = resp.content_length() {
        if len as usize > MAX_UPDATE_BINARY_BYTES {
            return Err("Файл обновления превышает допустимый размер".to_string());
        }
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("Ошибка чтения файла обновления: {e}"))?;
    if bytes.len() > MAX_UPDATE_BINARY_BYTES {
        return Err("Файл обновления превышает допустимый размер".to_string());
    }
    Ok(bytes.to_vec())
}

pub async fn download_and_verify_update(
    http: &reqwest::Client,
    manifest: &UpdateManifest,
    pubkey_bytes: &[u8; 32],
) -> Result<Vec<u8>, String> {
    let mut last_err = None;
    let mut candidates = vec![manifest.download_url.as_str()];
    if let Some(ref mirror) = manifest.mirror_url {
        if !mirror.trim().is_empty() {
            candidates.push(mirror.as_str());
        }
    }

    for url in candidates {
        match download_bytes(http, url).await {
            Ok(bytes) => {
                verify_manifest_and_binary(manifest, &bytes, CURRENT_VERSION, pubkey_bytes)?;
                return Ok(bytes);
            }
            Err(err) => {
                tracing::warn!(url = %url, error = %err, "Update candidate failed");
                last_err = Some(err);
            }
        }
    }

    Err(last_err.unwrap_or_else(|| "Не удалось загрузить обновление".to_string()))
}

pub fn apply_windows_self_update_at(current_exe: &Path, new_bytes: &[u8]) -> Result<PathBuf, String> {
    let new_path = current_exe.with_extension("exe.new");
    let old_path = current_exe.with_extension("exe.old");

    if old_path.exists() {
        let _ = fs::remove_file(&old_path);
    }
    fs::write(&new_path, new_bytes)
        .map_err(|e| format!("Не удалось записать {}: {e}", new_path.display()))?;

    if let Err(e) = fs::rename(current_exe, &old_path) {
        let _ = fs::remove_file(&new_path);
        return Err(format!("Не удалось переименовать текущий EXE: {e}"));
    }

    if let Err(e) = fs::rename(&new_path, current_exe) {
        // Attempt rollback
        let _ = fs::rename(&old_path, current_exe);
        let _ = fs::remove_file(&new_path);
        return Err(format!("Не удалось заменить EXE на новую версию: {e}"));
    }

    Ok(current_exe.to_path_buf())
}

pub fn apply_self_update_and_relaunch(new_bytes: &[u8]) -> Result<(), String> {
    let current_exe = std::env::current_exe()
        .map_err(|e| format!("Не удалось определить путь к текущему EXE: {e}"))?;
    let target_exe = apply_windows_self_update_at(&current_exe, new_bytes)?;

    std::process::Command::new(&target_exe)
        .spawn()
        .map_err(|e| format!("Обновление установлено, но перезапуск не удался: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    fn signed_fixture() -> (UpdateManifest, Vec<u8>, [u8; 32]) {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let pubkey: [u8; 32] = kp.public_key().as_ref().try_into().unwrap();

        let binary = b"MZ-fake-chatoverlay-binary-v0.2.0".to_vec();
        let sha256 = hex::encode(Sha256::digest(&binary));
        let payload = update_signing_payload("0.2.0", &sha256);
        let sig = kp.sign(payload.as_bytes());

        let manifest = UpdateManifest {
            version: "0.2.0".to_string(),
            download_url: "https://chatoverlay.online/releases/ChatOverlay.exe".to_string(),
            mirror_url: None,
            sha256,
            signature: BASE64_STD.encode(sig.as_ref()),
            mandatory: false,
            notes: Some("Release notes".to_string()),
            published_at: None,
            size_bytes: Some(binary.len() as u64),
        };
        (manifest, binary, pubkey)
    }

    #[test]
    fn valid_signed_update_passes_and_tampering_fails() {
        let (manifest, binary, pubkey) = signed_fixture();
        assert!(verify_manifest_and_binary(&manifest, &binary, "0.1.0", &pubkey).is_ok());

        // Downgrade / same version rejected
        assert!(verify_manifest_and_binary(&manifest, &binary, "0.2.0", &pubkey).is_err());
        assert!(verify_manifest_and_binary(&manifest, &binary, "0.3.0", &pubkey).is_err());

        // Tampered binary rejected
        let mut tampered = binary.clone();
        tampered[0] ^= 0xFF;
        assert!(verify_manifest_and_binary(&manifest, &tampered, "0.1.0", &pubkey).is_err());

        // Wrong public key rejected
        let mut wrong_pub = pubkey;
        wrong_pub[0] ^= 0x01;
        assert!(verify_manifest_and_binary(&manifest, &binary, "0.1.0", &wrong_pub).is_err());

        // Non-HTTPS non-localhost URL rejected
        let mut bad_url = manifest.clone();
        bad_url.download_url = "http://evil.example/ChatOverlay.exe".to_string();
        assert!(verify_manifest_and_binary(&bad_url, &binary, "0.1.0", &pubkey).is_err());
    }

    #[test]
    fn self_update_swap_replaces_binary_and_keeps_old_backup() {
        let dir = std::env::temp_dir().join(format!("co_upd_test_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("ChatOverlay.exe");
        fs::write(&exe, b"old-exe-bytes").unwrap();

        let res = apply_windows_self_update_at(&exe, b"new-exe-bytes");
        assert!(res.is_ok());
        assert_eq!(fs::read(&exe).unwrap(), b"new-exe-bytes");
        assert_eq!(fs::read(dir.join("ChatOverlay.exe.old")).unwrap(), b"old-exe-bytes");

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn github_fallback_handles_404_and_valid_manifest_when_primary_is_down() {
        let (manifest, _, _) = signed_fixture();
        let primary = "https://old-domain.invalid/api/update/latest";
        let gh_url = "https://github.com/kaip0v/ChatOverlay/releases/latest/download/latest.json";

        // 1) Primary dead + GitHub 404 => Ok(None) (no error, no update)
        let res_404 = check_latest_manifest_with_fetcher(primary, gh_url, |url| async move {
            if url == primary {
                Err("dns error".to_string())
            } else {
                Ok(None)
            }
        })
        .await
        .expect("404 on GitHub fallback must return Ok(None)");
        assert!(res_404.is_none());

        // 2) Primary dead + GitHub 200 => Ok(Some(manifest))
        let m_clone = manifest.clone();
        let res_ok = check_latest_manifest_with_fetcher(primary, gh_url, move |url| {
            let m = m_clone.clone();
            async move {
                if url == primary {
                    Err("dns error".to_string())
                } else {
                    Ok(Some(m))
                }
            }
        })
        .await
        .expect("200 on GitHub fallback must return manifest");
        assert_eq!(res_ok.unwrap().version, manifest.version);

        // 3) Primary alive (up to date) => GitHub must NOT be queried
        let res_primary_ok = check_latest_manifest_with_fetcher(primary, gh_url, |url| async move {
            assert_eq!(url, primary);
            Ok(None)
        })
        .await
        .expect("primary ok");
        assert!(res_primary_ok.is_none());
    }
}
