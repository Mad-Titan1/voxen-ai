//! Voxen HTTP API (axum): health, OpenAPI, the voice agent's tools (`/agent/v1/*`),
//! sign-in (`/auth/*`) and the dashboard (`/api/v1/*`).

pub mod accounting;
pub mod accounting_hooks;
pub mod admin;
pub mod agent;
pub mod auth;
pub mod billing;
pub mod config;
pub mod dash_misc;
pub mod dash_orders;
pub mod invoices;
pub mod notify;
pub mod pdf;
pub mod privacy;
pub mod qa_review;
pub mod telemetry;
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
        agent::end_call,
        auth::magic_link,
        auth::verify,
        auth::me,
        auth::logout,
        auth::switch_supplier,
        auth::second_factor,
        auth::totp_setup,
        auth::totp_enable,
        dash_orders::today,
        dash_orders::list_orders,
        dash_orders::order_detail,
        dash_orders::create_order,
        dash_orders::add_line,
        dash_orders::update_line,
        dash_orders::remove_line,
        dash_orders::order_action,
        dash_orders::picking_slip,
        dash_orders::import_fallback,
        dash_orders::list_tasks,
        dash_orders::update_task,
        accounting::get_accounting,
        accounting::update_accounting_settings,
        accounting::connect_sage,
        accounting::xero_start,
        accounting::sync_now,
        accounting::disconnect,
        invoices::list_invoices,
        billing::billing,
        billing::subscribe,
        billing::create_payment_link,
        privacy::lookup,
        privacy::erase,
        admin::suppliers,
        admin::reviews,
        admin::update_review,
        admin::audit_log,
        invoices::invoice_detail,
        invoices::invoice_pdf,
        invoices::create_credit_note,
        invoices::credit_note_pdf,
        dash_misc::list_calls,
        dash_misc::call_detail,
        dash_misc::call_recording,
        dash_misc::list_customers,
        dash_misc::customer_detail,
        dash_misc::create_customer,
        dash_misc::update_customer,
        dash_misc::add_contact,
        dash_misc::update_contact,
        dash_misc::delete_contact,
        dash_misc::list_products,
        dash_misc::product_detail,
        dash_misc::create_product,
        dash_misc::update_product,
        dash_misc::set_price,
        dash_misc::delete_price,
        dash_misc::set_stock,
        dash_misc::add_spoken_name,
        dash_misc::pending_spoken_names,
        dash_misc::approve_spoken_name,
        dash_misc::delete_spoken_name,
        dash_misc::add_substitute,
        dash_misc::delete_substitute,
        dash_misc::get_settings,
        dash_misc::update_settings,
        dash_misc::create_route,
        dash_misc::update_route,
        dash_misc::delete_route,
        dash_misc::create_special,
        dash_misc::delete_special,
        dash_misc::invite_member,
        dash_misc::change_role,
        dash_misc::remove_member,
        dash_misc::test_call,
        dash_misc::report,
        dash_misc::monthly_csv
    ),
    components(schemas(Health)),
    info(title = "Voxen API"),
    modifiers(&CookieAuth)
)]
pub struct ApiDoc;

/// Documents the session cookie and the agent's bearer token, and makes operation ids unique.
struct CookieAuth;

impl utoipa::Modify for CookieAuth {
    fn modify(&self, api: &mut utoipa::openapi::OpenApi) {
        use utoipa::openapi::security::{
            ApiKey, ApiKeyValue, HttpAuthScheme, HttpBuilder, SecurityScheme,
        };
        // Operation ids must be unique (the agent and the dashboard both have `create_order`),
        // or generated clients mix them up: prefix each with its tag.
        for item in api.paths.paths.values_mut() {
            for op in [
                &mut item.get,
                &mut item.post,
                &mut item.put,
                &mut item.patch,
                &mut item.delete,
            ]
            .into_iter()
            .flatten()
            {
                let tag = op
                    .tags
                    .as_ref()
                    .and_then(|t| t.first().cloned())
                    .unwrap_or_else(|| "api".into());
                if let Some(id) = &op.operation_id {
                    op.operation_id = Some(format!("{tag}_{id}"));
                }
            }
        }
        let c = api.components.get_or_insert_with(Default::default);
        c.add_security_scheme(
            "session",
            SecurityScheme::ApiKey(ApiKey::Cookie(ApiKeyValue::new("voxen_session"))),
        );
        c.add_security_scheme(
            "agent",
            SecurityScheme::Http(HttpBuilder::new().scheme(HttpAuthScheme::Bearer).build()),
        );
    }
}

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
        .merge(auth::routes())
        .merge(dash_orders::routes())
        .merge(dash_misc::routes())
        .merge(accounting::routes())
        .merge(invoices::routes())
        .merge(billing::routes())
        .merge(privacy::routes())
        .merge(admin::routes())
        .layer(tower_http::trace::TraceLayer::new_for_http())
        .with_state(state)
}
