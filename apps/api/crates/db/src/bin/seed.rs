//! `cargo run -p db --bin seed` (or `make seed`): migrates the database and
//! loads the fake supplier "Mzansi Traders". Safe to run again: it deletes and
//! recreates that supplier only.

use anyhow::Context;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let _ = dotenvy::from_filename("../../.env");
    let _ = dotenvy::dotenv();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let url = std::env::var("DATABASE_URL")
        .context("DATABASE_URL is not set (copy .env.example to .env)")?;
    let pool = db::connect(&url, 5).await?;
    db::migrate(&pool).await?;

    let catalogue_path = std::env::var("SEED_CATALOGUE").unwrap_or_else(|_| {
        format!(
            "{}/../../../../seed/catalogue.json",
            env!("CARGO_MANIFEST_DIR")
        )
    });
    let catalogue = std::fs::read_to_string(&catalogue_path)
        .with_context(|| format!("reading {catalogue_path}"))?;
    let summary = db::seed::seed_mzansi(&pool, &catalogue, chrono::Utc::now()).await?;
    println!("{summary}");
    Ok(())
}
