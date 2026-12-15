//! Voxen HTTP API (axum): health, OpenAPI, and the voice agent's tools (`/agent/v1/*`).

pub mod accounting_hooks;
pub mod agent;
pub mod config;
pub mod notify;
pub mod webhooks;

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub app_name: String,
    /// Shared secret the voice agent sends. Empty means agent routes refuse everything.
    pub agent_service_token: String,
    pub cfg: Arc<config::Config>,
}

impl AppState {
    /// State with fake providers (tests and tools). `main` builds it from the environment.
    #[must_use]
    pub fn new(pool: PgPool, app_name: &str, agent_service_token: &str) -> Self {
        Self {
            pool,
            app_name: app_name.into(),
            agent_service_token: agent_service_token.into(),
            cfg: Arc::new(config::Config::for_tests()),
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Health {
    /// "ok" when the API and database are both up.
    pub status: &'static str,
    pub app: String,
    pub version: &'static str,
    pub database: &'static str,
}

#[derive(OpenApi)]
#[openapi(
    paths(
        health,
        agent::start_call,
        agent::identify,
        agent::search_products,
        agent::usual_order,
        agent::create_order,
        agent::add_line,
        agent::update_line,
        agent::remove_line,
        agent::order_summary,
        agent::submit_order,
        agent::log_turn,
        agent::end_call
    ),
    components(schemas(Health)),
    info(title = "Voxen API")
)]
pub struct ApiDoc;

/// Liveness and database check.
#[utoipa::path(get, path = "/health", responses((status = 200, body = Health), (status = 503, body = Health)))]
pub async fn health(State(state): State<AppState>) -> (StatusCode, Json<Health>) {
    let db_ok = db::ping(&state.pool).await.is_ok();
    let body = Health {
        status: if db_ok { "ok" } else { "degraded" },
        app: state.app_name.clone(),
        version: env!("CARGO_PKG_VERSION"),
        database: if db_ok { "ok" } else { "unreachable" },
    };
    (
        if db_ok {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        },
        Json(body),
    )
}

async fn openapi_json() -> Json<utoipa::openapi::OpenApi> {
    Json(ApiDoc::openapi())
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/openapi.json", get(openapi_json))
        .merge(agent::routes())
        .merge(webhooks::routes())
        .layer(tower_http::trace::TraceLayer::new_for_http())
        .layer(tower_http::cors::CorsLayer::permissive())
        .with_state(state)
}
