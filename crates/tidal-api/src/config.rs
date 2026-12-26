//! Runtime configuration: the TIDAL developer app, the native client
//! credentials used for the device-code / Hi-Res logins, and the market.

use std::path::PathBuf;

/// Prefix of every environment variable read by [`Config::from_env`].
pub const ENV_PREFIX: &str = "NYPMTIDAL";

/// Scopes a third-party TIDAL developer app may request. `playback` and
/// `r_usr` / `w_usr` are not open to third-party apps, so the official login
/// can only read the collection; streaming goes through the native logins.
pub const DEFAULT_SCOPES: &str = "collection.read playlists.read search.read user.read";

/// Native client credentials that third-party clients use for the device-code
/// login (as published by TidalSwiftLib and others). Overridable.
pub const DEFAULT_DEVICE_CLIENT_ID: &str = "4ywnjRfroi84hz7i";
pub const DEFAULT_DEVICE_CLIENT_SECRET: &str = "7cNdrLt3NIQg0CHEpMDjcbV38XlwVdstczHqf59QiI0=";
/// Android client credentials used for the Hi-Res (PKCE) login.
pub const DEFAULT_PKCE_CLIENT_ID: &str = "6BDSRdpK9hqEBTgU";
pub const DEFAULT_PKCE_CLIENT_SECRET: &str = "xeuPmY7nbpZ9IIbLAcQ93shka1VNheUAqN6IcszjTG8=";

pub const DEVICE_SCOPE: &str = "r_usr w_usr";
pub const PKCE_SCOPE: &str = "r_usr+w_usr+w_sub";

/// Market used for catalog requests that are not tied to a logged-in account.
pub const DEFAULT_COUNTRY_CODE: &str = "US";

#[derive(Debug, Clone)]
pub struct Config {
    /// TIDAL developer app (official OpenAPI). Optional: without it the
    /// official OAuth login is unavailable, everything else keeps working.
    pub client_id: String,
    pub client_secret: String,
    pub scopes: Vec<String>,
    /// ISO 3166-1 alpha-2 market code.
    pub country_code: String,
    /// Redirect URI registered with the developer app; derived per request
    /// when unset.
    pub redirect_uri: Option<String>,
    pub device_client_id: String,
    pub device_client_secret: String,
    pub pkce_client_id: String,
    pub pkce_client_secret: String,
    /// Directory for the persisted sessions.
    pub data_dir: PathBuf,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            client_id: String::new(),
            client_secret: String::new(),
            scopes: DEFAULT_SCOPES
                .split_whitespace()
                .map(str::to_string)
                .collect(),
            country_code: DEFAULT_COUNTRY_CODE.to_string(),
            redirect_uri: None,
            device_client_id: DEFAULT_DEVICE_CLIENT_ID.to_string(),
            device_client_secret: DEFAULT_DEVICE_CLIENT_SECRET.to_string(),
            pkce_client_id: DEFAULT_PKCE_CLIENT_ID.to_string(),
            pkce_client_secret: DEFAULT_PKCE_CLIENT_SECRET.to_string(),
            data_dir: PathBuf::from("./data"),
        }
    }
}

impl Config {
    /// Read the configuration from `NYPMTIDAL_*` environment variables.
    pub fn from_env() -> Self {
        let mut config = Self::default();
        let var = |name: &str| {
            std::env::var(format!("{ENV_PREFIX}_{name}"))
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        if let Some(v) = var("CLIENT_ID") {
            config.client_id = v;
        }
        if let Some(v) = var("CLIENT_SECRET") {
            config.client_secret = v;
        }
        if let Some(v) = var("SCOPES") {
            let scopes: Vec<String> = v.split_whitespace().map(str::to_string).collect();
            if !scopes.is_empty() {
                config.scopes = scopes;
            }
        }
        if let Some(v) = var("COUNTRY_CODE") {
            config.country_code = v.to_ascii_uppercase();
        }
        config.redirect_uri = var("REDIRECT_URI");
        if let Some(v) = var("LEGACY_CLIENT_ID") {
            config.device_client_id = v;
        }
        if let Some(v) = var("LEGACY_CLIENT_SECRET") {
            config.device_client_secret = v;
        }
        if let Some(v) = var("LEGACY_PKCE_CLIENT_ID") {
            config.pkce_client_id = v;
        }
        if let Some(v) = var("LEGACY_PKCE_CLIENT_SECRET") {
            config.pkce_client_secret = v;
        }
        config
    }

    /// Whether the official OAuth login can be offered.
    pub fn has_official_app(&self) -> bool {
        !self.client_id.is_empty()
    }

    pub fn scope_string(&self) -> String {
        self.scopes.join(" ")
    }
}
