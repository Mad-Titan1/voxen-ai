//! Voxen HTTP API (axum). Phase 0: health route and OpenAPI document.
//! Agent tool endpoints (`/agent/v1/*`) arrive in phase 2.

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
#[openapi(paths(health), components(schemas(Health)), info(title = "Voxen API"))]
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
        .layer(tower_http::trace::TraceLayer::new_for_http())
        .layer(tower_http::cors::CorsLayer::permissive())
        .with_state(state)
}
