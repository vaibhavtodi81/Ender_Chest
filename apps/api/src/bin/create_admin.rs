use std::io::{self, Write};

use newtonbotics_api::{
    config::Config,
    db::{init_pool, upsert_admin_account},
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    dotenvy::dotenv().ok();
    let email = prompt("Admin email: ")?;
    let name = prompt("Admin name: ")?;

    let config = Config::from_env()?;
    let pool = init_pool(&config.database_url).await?;
    let (id, email) = upsert_admin_account(&pool, &email, &name).await?;
    println!(
        "Admin account ready: {email} ({id}). No password was set; use a configured sign-in method."
    );
    pool.close().await;
    Ok(())
}

fn prompt(label: &str) -> Result<String, io::Error> {
    print!("{label}");
    io::stdout().flush()?;
    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    Ok(input)
}
