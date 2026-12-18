use chatoverlay_shared::validate_build_code;
use std::env;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub bind_addr: String,
    pub database_url: String,
    pub jwt_secret: String,
    pub ip_hash_salt: String,
    pub admin_api_key: String,
    pub admin_allowed_ips: Vec<String>,
    pub admin_usernames: Vec<String>,
    pub access_token_ttl_secs: u64,
    pub refresh_token_ttl_days: i64,
    pub allowed_build_codes: Vec<String>,
    pub allow_opensource_build: bool,
    pub releases_dir: PathBuf,
    pub public_base_url: String,
    pub google_client_id: Option<String>,
    pub google_client_secret: Option<String>,
    pub discord_app_id: Option<String>,
    pub nick_moderation_api_base: String,
    pub nick_moderation_api_key: Option<String>,
    pub nick_moderation_model: String,
}

impl AppConfig {
    pub fn from_env() -> Result<Self, String> {
        let bind_addr = env::var("BIND_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".to_string());
        let database_url =
            env::var("DATABASE_URL").unwrap_or_else(|_| "sqlite://data/chatoverlay.db".to_string());

        let jwt_secret = match env::var("JWT_SECRET") {
            Ok(s) if s.len() >= 32 => s,
            Ok(_) => return Err("JWT_SECRET must be at least 32 characters".to_string()),
            Err(_) => {
                if env::var("ALLOW_EPHEMERAL_DEV_SECRET").as_deref() == Ok("1") {
                    tracing::warn!("Using ephemeral dev JWT_SECRET; do NOT use in production");
                    "dev-ephemeral-jwt-secret-must-be-32-bytes-long!".to_string()
                } else {
                    return Err("JWT_SECRET is required".to_string());
                }
            }
        };

        let ip_hash_salt = env::var("IP_HASH_SALT")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("ip-salt:{jwt_secret}"));

        let admin_api_key = env::var("ADMIN_API_KEY").unwrap_or_default();
        if !admin_api_key.is_empty() && admin_api_key.len() < 32 {
            return Err("ADMIN_API_KEY must be at least 32 characters when set".to_string());
        }

        let admin_allowed_ips = env::var("ADMIN_ALLOWED_IPS")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let admin_usernames = env::var("ADMIN_USERNAMES")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect();

        let access_token_ttl_secs = env::var("ACCESS_TOKEN_TTL_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(900);
        let refresh_token_ttl_days = env::var("REFRESH_TOKEN_TTL_DAYS")
            .ok()
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(30);

        let raw_build_codes = env::var("ALLOWED_BUILD_CODES")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| env::var("REQUIRED_CLIENT_HASH").ok())
            .unwrap_or_default();
        let mut allowed_build_codes = Vec::new();
        for raw in raw_build_codes.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            match validate_build_code(raw) {
                Some(valid) => allowed_build_codes.push(valid),
                None => {
                    return Err(format!(
                        "Each entry in ALLOWED_BUILD_CODES must be 32..=128 chars ([A-Za-z0-9_-]): invalid '{raw}'"
                    ));
                }
            }
        }
        let allow_opensource_build = matches!(
            env::var("ALLOW_OPENSOURCE_BUILD").ok().as_deref(),
            Some("1") | Some("true") | Some("TRUE")
        );
        let releases_dir = env::var("RELEASES_DIR")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("releases"));
        let public_base_url = env::var("PUBLIC_BASE_URL")
            .ok()
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "https://chatoverlay.online".to_string());
        let google_client_id = env::var("GOOGLE_CLIENT_ID")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let google_client_secret = env::var("GOOGLE_CLIENT_SECRET")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let discord_app_id = env::var("CHATOVERLAY_DISCORD_APP_ID")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| (17..=22).contains(&s.len()) && s.chars().all(|c| c.is_ascii_digit()));
        let nick_moderation_api_base = env::var("NICK_MODERATION_API_BASE")
            .ok()
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
            .unwrap_or_else(|| "https://ai.starimg.ru/v1".to_string());
        let nick_moderation_api_key = env::var("NICK_MODERATION_API_KEY")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let nick_moderation_model = env::var("NICK_MODERATION_MODEL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "deepseek-v4.1-flash-1214".to_string());

        Ok(Self {
            bind_addr,
            database_url,
            jwt_secret,
            ip_hash_salt,
            admin_api_key,
            admin_allowed_ips,
            admin_usernames,
            access_token_ttl_secs,
            refresh_token_ttl_days,
            allowed_build_codes,
            allow_opensource_build,
            releases_dir,
            public_base_url,
            google_client_id,
            google_client_secret,
            discord_app_id,
            nick_moderation_api_base,
            nick_moderation_api_key,
            nick_moderation_model,
        })
    }

    pub fn is_admin_username(&self, username: &str) -> bool {
        self.admin_usernames.contains(&username.to_lowercase())
    }
}
