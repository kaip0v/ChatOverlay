use base64::engine::general_purpose::STANDARD as BASE64_STD;
use base64::Engine;
use chatoverlay_shared::{update_signing_payload, UpdateManifest};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use sha2::{Digest, Sha256};
use std::env;
use std::fs;
use std::path::PathBuf;

fn print_usage() {
    eprintln!(
        "Usage:\n  release-signer --keygen [--key-out .release_signing.key] [--pub-out .release_signing.pub]\n  release-signer --sign <exe_path> --version <semver> --url <https_url> [--mirror <https_url>] [--mandatory] [--notes <text>] [--key <.release_signing.key>] [--out <latest.json>]"
    );
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        print_usage();
        std::process::exit(1);
    }

    if args[0] == "--keygen" {
        let mut key_out = PathBuf::from(".release_signing.key");
        let mut pub_out = PathBuf::from(".release_signing.pub");
        let mut i = 1;
        while i < args.len() {
            match args[i].as_str() {
                "--key-out" if i + 1 < args.len() => {
                    key_out = PathBuf::from(&args[i + 1]);
                    i += 2;
                }
                "--pub-out" if i + 1 < args.len() => {
                    pub_out = PathBuf::from(&args[i + 1]);
                    i += 2;
                }
                other => {
                    eprintln!("Unknown option: {other}");
                    std::process::exit(1);
                }
            }
        }

        if key_out.exists() {
            eprintln!("Refusing to overwrite existing key: {}", key_out.display());
            std::process::exit(1);
        }

        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).expect("keygen failed");
        let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("parse pkcs8");
        let pub_hex = hex::encode(kp.public_key().as_ref());

        fs::write(&key_out, BASE64_STD.encode(pkcs8.as_ref())).expect("write private key");
        fs::write(&pub_out, &pub_hex).expect("write public key");
        println!("Generated private key: {}", key_out.display());
        println!("Generated public key:  {} ({pub_hex})", pub_out.display());
        return;
    }

    if args[0] == "--sign" {
        if args.len() < 2 {
            print_usage();
            std::process::exit(1);
        }
        let exe_path = PathBuf::from(&args[1]);
        let mut version = None::<String>;
        let mut url = None::<String>;
        let mut mirror = None::<String>;
        let mut mandatory = false;
        let mut notes = None::<String>;
        let mut key_path = PathBuf::from(".release_signing.key");
        let mut out_path = PathBuf::from("latest.json");

        let mut i = 2;
        while i < args.len() {
            match args[i].as_str() {
                "--version" if i + 1 < args.len() => {
                    version = Some(args[i + 1].clone());
                    i += 2;
                }
                "--url" if i + 1 < args.len() => {
                    url = Some(args[i + 1].clone());
                    i += 2;
                }
                "--mirror" if i + 1 < args.len() => {
                    mirror = Some(args[i + 1].clone());
                    i += 2;
                }
                "--notes" if i + 1 < args.len() => {
                    notes = Some(args[i + 1].clone());
                    i += 2;
                }
                "--key" if i + 1 < args.len() => {
                    key_path = PathBuf::from(&args[i + 1]);
                    i += 2;
                }
                "--out" if i + 1 < args.len() => {
                    out_path = PathBuf::from(&args[i + 1]);
                    i += 2;
                }
                "--mandatory" => {
                    mandatory = true;
                    i += 1;
                }
                other => {
                    eprintln!("Unknown option: {other}");
                    std::process::exit(1);
                }
            }
        }

        let version = version.expect("--version is required");
        let download_url = url.expect("--url is required");
        semver::Version::parse(&version).expect("Invalid SemVer in --version");

        let key_b64 = env::var("CHATOVERLAY_RELEASE_SIGNING_KEY")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                fs::read_to_string(&key_path)
                    .unwrap_or_else(|e| panic!("Failed to read {}: {e}", key_path.display()))
            });
        let pkcs8 = BASE64_STD
            .decode(key_b64.trim())
            .expect("Invalid base64 PKCS#8 private key");
        let kp = Ed25519KeyPair::from_pkcs8(&pkcs8).expect("Invalid Ed25519 PKCS#8 key");

        let bin = fs::read(&exe_path)
            .unwrap_or_else(|e| panic!("Failed to read {}: {e}", exe_path.display()));
        let sha256 = hex::encode(Sha256::digest(&bin));
        let payload = update_signing_payload(&version, &sha256);
        let sig = kp.sign(payload.as_bytes());

        let manifest = UpdateManifest {
            version,
            download_url,
            mirror_url: mirror,
            sha256: sha256.clone(),
            signature: BASE64_STD.encode(sig.as_ref()),
            mandatory,
            notes,
            published_at: Some(chrono::Utc::now().to_rfc3339()),
            size_bytes: Some(bin.len() as u64),
            platforms: None,
        };

        let json = serde_json::to_string_pretty(&manifest).expect("serialize manifest");
        fs::write(&out_path, json).expect("write latest.json");
        println!("Signed {} -> {}", exe_path.display(), out_path.display());
        println!("SHA-256: {sha256}");
        println!("PubKey:  {}", hex::encode(kp.public_key().as_ref()));
        return;
    }

    print_usage();
    std::process::exit(1);
}
