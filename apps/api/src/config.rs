use std::{env, net::SocketAddr, path::PathBuf};

#[derive(Clone, Debug)]
pub struct Config {
    pub database_url: String,
    pub redis_url: String,
    pub app_base_url: String,
    pub app_env: String,
    pub port: u16,
    /// Directory holding the built web app (`index.html` and assets).
    pub static_dir: PathBuf,
    /// Trust the proxy's `X-Forwarded-For` for the client address (rate limits). Only enable
    /// when every request really arrives through a proxy that sets it.
    pub trust_proxy_headers: bool,
    pub google_client_id: String,
    pub google_client_secret: String,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_user: String,
    pub smtp_pass: String,
    pub smtp_from: String,
    pub welcome_email_from: String,
    pub brevo_api_key: String,
    pub bootstrap_admin_email: String,
    pub bootstrap_admin_name: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("PORT must be a valid TCP port")]
    InvalidPort,
    #[error("SMTP_PORT must be a valid TCP port")]
    InvalidSmtpPort,
    #[error("APP_ENV must be development, production, or test")]
    InvalidAppEnv,
    #[error("TRUST_PROXY_HEADERS must be true or false")]
    InvalidTrustProxy,
    #[error("APP_BASE_URL is https but APP_ENV is not production; set APP_ENV=production")]
    InsecureEnvironment,
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        let app_env = env::var("APP_ENV").unwrap_or_else(|_| "development".into());
        if !matches!(app_env.as_str(), "development" | "production" | "test") {
            return Err(ConfigError::InvalidAppEnv);
        }
        let app_base_url =
            env::var("APP_BASE_URL").unwrap_or_else(|_| "http://localhost:5173".into());
        // An unset APP_ENV defaults to development, which drops the Secure cookie flag.
        // A hosted https site must never run that way.
        if app_base_url.starts_with("https://") && app_env != "production" {
            return Err(ConfigError::InsecureEnvironment);
        }
        let trust_proxy_headers = match env::var("TRUST_PROXY_HEADERS").as_deref() {
            Err(_) | Ok("") | Ok("false") => false,
            Ok("true") => true,
            Ok(_) => return Err(ConfigError::InvalidTrustProxy),
        };
        let port = env::var("PORT")
            .unwrap_or_else(|_| "3000".into())
            .parse()
            .map_err(|_| ConfigError::InvalidPort)?;
        let smtp_port = env::var("SMTP_PORT")
            .unwrap_or_else(|_| "465".into())
            .parse()
            .map_err(|_| ConfigError::InvalidSmtpPort)?;
        Ok(Self {
            database_url: env::var("DATABASE_URL")
                .unwrap_or_else(|_| "postgres://newton:newton@127.0.0.1:5432/newtonbotics".into()),
            redis_url: env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6379".into()),
            app_base_url,
            app_env,
            port,
            static_dir: env::var("STATIC_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("apps/web/dist")),
            trust_proxy_headers,
            google_client_id: env::var("GOOGLE_CLIENT_ID").unwrap_or_default(),
            google_client_secret: env::var("GOOGLE_CLIENT_SECRET").unwrap_or_default(),
            smtp_host: env::var("SMTP_HOST").unwrap_or_else(|_| "smtp.gmail.com".into()),
            smtp_port,
            smtp_user: env::var("SMTP_USER").unwrap_or_default(),
            smtp_pass: env::var("SMTP_PASS").unwrap_or_default(),
            smtp_from: env::var("SMTP_FROM").unwrap_or_default(),
            welcome_email_from: env::var("WELCOME_EMAIL_FROM").unwrap_or_default(),
            brevo_api_key: env::var("BREVO_API_KEY").unwrap_or_default(),
            bootstrap_admin_email: env::var("BOOTSTRAP_ADMIN_EMAIL").unwrap_or_default(),
            bootstrap_admin_name: env::var("BOOTSTRAP_ADMIN_NAME")
                .ok()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| "Lab Admin".into()),
        })
    }

    pub fn listen_addr(&self) -> SocketAddr {
        SocketAddr::from(([0, 0, 0, 0], self.port))
    }
}
