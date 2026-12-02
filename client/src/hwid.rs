use sha2::{Digest, Sha256};

/// Computes a privacy-preserving one-way SHA-256 hardware fingerprint.
/// Open-source formula: SHA-256("ChatOverlay-HWID-v1:" + MachineGuid + ":" + SystemVolumeSerial).
/// Raw registry or disk identifiers never leave the user's machine.
pub fn compute_hwid_hash() -> String {
    let machine_guid = read_machine_guid().unwrap_or_else(|| "unknown-guid".to_string());
    let vol_serial = read_system_volume_serial().unwrap_or(0);

    let mut hasher = Sha256::new();
    hasher.update(b"ChatOverlay-HWID-v1:");
    hasher.update(machine_guid.trim().as_bytes());
    hasher.update(b":");
    hasher.update(format!("{vol_serial:08x}").as_bytes());
    hex::encode(hasher.finalize())
}

#[cfg(windows)]
fn read_machine_guid() -> Option<String> {
    use windows::core::w;
    use windows::Win32::System::Registry::{
        RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ,
    };

    let mut buf = [0u16; 128];
    let mut size_bytes = (buf.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Cryptography"),
            w!("MachineGuid"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size_bytes),
        )
    };
    if status.is_ok() && size_bytes >= 2 {
        let len = (size_bytes as usize / 2).saturating_sub(1);
        let s = String::from_utf16_lossy(&buf[..len]);
        if !s.trim().is_empty() {
            return Some(s);
        }
    }
    None
}

#[cfg(windows)]
fn read_system_volume_serial() -> Option<u32> {
    use windows::core::w;
    use windows::Win32::Storage::FileSystem::GetVolumeInformationW;

    let mut serial = 0u32;
    let ok = unsafe {
        GetVolumeInformationW(
            w!("C:\\"),
            None,
            Some(&mut serial),
            None,
            None,
            None,
        )
        .is_ok()
    };
    if ok {
        Some(serial)
    } else {
        None
    }
}

#[cfg(not(windows))]
fn read_machine_guid() -> Option<String> {
    None
}

#[cfg(not(windows))]
fn read_system_volume_serial() -> Option<u32> {
    None
}
