use anyhow::Context;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let _ = dotenvy::from_filename("../../.env");
    let _ = dotenvy::dotenv();
    let _telemetry = server::telemetry::init("voxen-api");

    let url = std::env::var("DATABASE_URL")
        .context("DATABASE_URL is not set (copy .env.example to .env)")?;
    let app_name = std::env::var("APP_NAME").unwrap_or_else(|_| "Voxen".into());
    let port: u16 = std::env::var("API_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8080);

    let agent_service_token = std::env::var("AGENT_SERVICE_TOKEN").unwrap_or_default();
    if agent_service_token.is_empty() {
        tracing::warn!(
            "AGENT_SERVICE_TOKEN is not set: agent routes will refuse every request (run `make secrets`)"
        );
    }
    let pool = db::connect(&url, 10).await?;
    db::migrate(&pool).await?;

    let cfg = std::sync::Arc::new(server::config::Config::from_env());
    tracing::info!("{}", cfg.provider_summary());
    let state = server::AppState {
        pool,
        app_name,
        agent_service_token,
        cfg,
    };
    if std::env::var("JOBS_ENABLED").map_or(true, |v| v != "false") {
        let worker_state = state.clone();
        tokio::spawn(async move {
            let pool = worker_state.pool.clone();
            jobs::run_worker(
                pool,
                server::notify::queue_names(),
                move |job| {
                    let st = worker_state.clone();
                    async move { server::notify::handle(&st, job).await }
                },
                std::time::Duration::from_secs(2),
                std::future::pending::<()>(),
            )
            .await;
        });
    }
    if std::env::var("JOBS_ENABLED").map_or(true, |v| v != "false") {
        let sched = state.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
            loop {
                tick.tick().await;
                if let Err(e) = server::accounting::queue_due_syncs(&sched).await {
                    tracing::warn!(error = %e, "could not queue accounting syncs");
                }
                let now = chrono::Utc::now();
                let sast_hour = (now + chrono::Duration::hours(2)).format("%H").to_string();
                if sast_hour.parse::<u32>().ok() == Some(sched.cfg.maintenance_hour)
                    && let Err(e) = server::privacy::queue_daily(&sched, now).await
                {
                    tracing::warn!(error = %e, "could not queue daily maintenance");
                }
            }
        });
    }
    let app = server::router(state);
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
    tracing::info!("API listening on http://localhost:{port}");
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
