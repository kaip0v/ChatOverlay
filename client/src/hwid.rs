use sha2::{Digest, Sha256};

fn is_valid_machine_id(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.len() < 8 {
        return false;
    }
    let cleaned: String = trimmed
        .chars()
        .filter(|c| !matches!(c, '-' | ':' | ' ' | '{' | '}'))
        .collect();
    if cleaned.len() < 8 {
        return false;
    }
    let lower = cleaned.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "unknown" | "unknownguid" | "uninitialized" | "defaultstring" | "tobefilledbyoem"
    ) {
        return false;
    }
    // Reject all-zero, all-F, or single-repeated-character placeholder IDs (common in cloned VMs/containers)
    let mut chars = lower.chars();
    if let Some(first) = chars.next() {
        if chars.all(|c| c == first) {
            return false;
        }
    }
    true
}

/// Computes a privacy-preserving one-way SHA-256 hardware fingerprint.
/// Open-source formula:
/// - Windows: SHA-256("ChatOverlay-HWID-v1:" + MachineGuid + ":" + SystemVolumeSerial)
/// - macOS/Linux: SHA-256("ChatOverlay-HWID-v1:" + OS machine ID + ":" + fallback/tag)
/// If an OS machine identifier is missing or degenerate (e.g. uninitialized/all-zero VM ID),
/// falls back to the persistent per-device key so devices never collide on a shared hash.
pub fn compute_hwid_hash() -> String {
    let (primary, secondary) = crate::platform::read_machine_identifiers();
    let machine_id = match primary {
        Some(id) if is_valid_machine_id(&id) => id,
        _ => crate::config::load_or_create_device_key(),
    };
    let tag = secondary.unwrap_or_else(|| "00000000".to_string());

    let mut hasher = Sha256::new();
    hasher.update(b"ChatOverlay-HWID-v1:");
    hasher.update(machine_id.trim().as_bytes());
    hasher.update(b":");
    hasher.update(tag.trim().as_bytes());
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hwid_hash_is_valid_64_hex_and_deterministic() {
        let a = compute_hwid_hash();
        let b = compute_hwid_hash();
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(a, b);
    }

    #[test]
    fn degenerate_machine_ids_are_rejected() {
        assert!(!is_valid_machine_id(""));
        assert!(!is_valid_machine_id("00000000-0000-0000-0000-000000000000"));
        assert!(!is_valid_machine_id("FFFFFFFF-FFFF-FFFF-FFFF-FFFFFFFFFFFF"));
        assert!(!is_valid_machine_id("uninitialized"));
        assert!(!is_valid_machine_id("unknown-guid"));
        assert!(is_valid_machine_id("a1b2c3d4-e5f6-7890-abcd-ef1234567890"));
    }
}
