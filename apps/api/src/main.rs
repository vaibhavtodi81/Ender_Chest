use newtonbotics_api::{
    AppState,
    auth::{oauth::GoogleOAuth, passkey::build_webauthn},
    build_router,
    cache::RedisStore,
    config::Config,
    db::{init_pool, upsert_admin_account},
    mailer::create_mailer,
};
use redis::Client;
use std::sync::Arc;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    let config = Config::from_env()?;
    let pool = init_pool(&config.database_url).await?;
    if !config.bootstrap_admin_email.trim().is_empty() {
        let (id, email) = upsert_admin_account(
            &pool,
            &config.bootstrap_admin_email,
            &config.bootstrap_admin_name,
        )
        .await?;
        tracing::info!(%email, %id, "Bootstrapped admin account");
    }
    let manager = Client::open(config.redis_url.as_str())?
        .get_connection_manager()
        .await?;
    let redis = RedisStore::new(manager);
    let mailer = create_mailer(&config)?;
    let google_oauth = Arc::new(GoogleOAuth::new(config.clone()));
    let webauthn =
        Arc::new(build_webauthn(&config.app_base_url).map_err(|error| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, error.message)
        })?);
    let listener = tokio::net::TcpListener::bind(config.listen_addr()).await?;
    tracing::info!(address = %listener.local_addr()?, "API listening");
    axum::serve(
        listener,
        build_router(AppState {
            config,
            pool,
            redis,
            mailer,
            google_oauth,
            webauthn,
        })
        .into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await?;
    Ok(())
}
