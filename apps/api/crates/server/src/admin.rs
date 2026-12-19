//! Phase 8: the founder's admin area (all suppliers, the call QA queue) and each
//! supplier's own audit log.

use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::request::Parts;
use axum::routing::{get, patch};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::AppState;
use crate::agent::{ApiError, ApiResult};
use crate::auth::{Session, Staff};
use crate::qa_review::Issue;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/admin/suppliers", get(suppliers))
        .route("/api/v1/admin/reviews", get(reviews))
        .route("/api/v1/admin/reviews/{id}", patch(update_review))
        .route("/api/v1/audit", get(audit_log))
}

/// A Voxen platform admin (the founder), signed in with their second factor.
pub struct PlatformAdmin(pub Session);

impl FromRequestParts<AppState> for PlatformAdmin {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> Result<Self, Self::Rejection> {
        let s = Session::from_request_parts(parts, st).await?;
        if !s.is_platform_admin {
            return Err(ApiError::Forbidden("admin", "Voxen staff only.".into()));
        }
        if !s.totp_enabled || !s.second_factor_ok {
            return Err(ApiError::Forbidden(
                "second_factor",
                "Admins must sign in with their authenticator app.".into(),
            ));
        }
        Ok(Self(s))
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AdminSupplier {
    pub id: Uuid,
    pub name: String,
    pub plan: String,
    /// trialing | active | past_due | cancelled
    pub status: String,
    pub calls_month: i64,
    pub minutes_month: i64,
    pub orders_month: i64,
    pub open_reviews: i64,
    pub staff: i64,
    pub created_at: DateTime<Utc>,
}

/// Every supplier with this month's usage and open QA flags.
#[utoipa::path(get, path = "/api/v1/admin/suppliers", responses((status = 200, body = [AdminSupplier])), tag = "admin")]
pub async fn suppliers(
    State(st): State<AppState>,
    _a: PlatformAdmin,
) -> ApiResult<Vec<AdminSupplier>> {
    let mut conn = st.pool.acquire().await?;
    let rows = sqlx::query_as!(
        AdminSupplier,
        r#"with m as (select (date_trunc('month', now() at time zone 'Africa/Johannesburg') at time zone 'Africa/Johannesburg') as start)
           select s.id, coalesce(s.trading_name, s.name) as "name!", s.plan,
                  coalesce(sub.status, 'trialing') as "status!",
                  (select count(*) from calls c where c.supplier_id = s.id and c.started_at >= m.start) as "calls_month!",
                  (select coalesce(sum((coalesce(duration_s, 0) + 59) / 60), 0)::bigint from calls c
                     where c.supplier_id = s.id and c.started_at >= m.start) as "minutes_month!",
                  (select count(*) from orders o where o.supplier_id = s.id and o.call_id is not null
                     and o.status not in ('draft','cancelled') and o.created_at >= m.start) as "orders_month!",
                  (select count(*) from call_reviews r where r.supplier_id = s.id and r.flagged and r.status = 'open') as "open_reviews!",
                  (select count(*) from memberships mb where mb.supplier_id = s.id) as "staff!",
                  s.created_at
           from suppliers s cross join m left join subscriptions sub on sub.supplier_id = s.id
           order by s.created_at desc"#
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(Json(rows))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReviewQuery {
    /// open | resolved | dismissed (default open)
    pub status: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AdminReview {
    pub id: Uuid,
    pub supplier_id: Uuid,
    pub supplier_name: String,
    pub call_id: Uuid,
    pub reviewer: String,
    pub score: Option<i32>,
    pub issues: Vec<Issue>,
    pub status: String,
    pub resolution_note: Option<String>,
    pub call_started_at: DateTime<Utc>,
    pub call_summary: Option<String>,
}

/// Flagged calls across all suppliers, newest first.
#[utoipa::path(get, path = "/api/v1/admin/reviews", params(ReviewQuery), responses((status = 200, body = [AdminReview])), tag = "admin")]
pub async fn reviews(
    State(st): State<AppState>,
    _a: PlatformAdmin,
    Query(q): Query<ReviewQuery>,
) -> ApiResult<Vec<AdminReview>> {
    let status = q.status.unwrap_or_else(|| "open".into());
    let mut conn = st.pool.acquire().await?;
    let rows = sqlx::query!(
        r#"select r.id, r.supplier_id, coalesce(s.trading_name, s.name) as "supplier_name!", r.call_id,
                  r.reviewer, r.score, r.issues, r.status, r.resolution_note,
                  c.started_at as call_started_at, c.summary as call_summary
           from call_reviews r join suppliers s on s.id = r.supplier_id join calls c on c.id = r.call_id
           where r.flagged and r.status = $1 order by r.created_at desc limit 200"#,
        status
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|r| AdminReview {
                id: r.id,
                supplier_id: r.supplier_id,
                supplier_name: r.supplier_name,
                call_id: r.call_id,
                reviewer: r.reviewer,
                score: r.score,
                issues: serde_json::from_value(r.issues).unwrap_or_default(),
                status: r.status,
                resolution_note: r.resolution_note,
                call_started_at: r.call_started_at,
                call_summary: r.call_summary,
            })
            .collect(),
    ))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct ReviewUpdate {
    /// resolved | dismissed | open
    pub status: String,
    pub note: Option<String>,
}

/// Closes (or reopens) a flagged call.
#[utoipa::path(patch, path = "/api/v1/admin/reviews/{id}", params(("id" = Uuid, Path)), request_body = ReviewUpdate, responses((status = 200)), tag = "admin")]
pub async fn update_review(
    State(st): State<AppState>,
    a: PlatformAdmin,
    Path(id): Path<Uuid>,
    Json(r): Json<ReviewUpdate>,
) -> Result<axum::http::StatusCode, ApiError> {
    if !matches!(r.status.as_str(), "resolved" | "dismissed" | "open") {
        return Err(ApiError::BadRequest("unknown status".into()));
    }
    let mut conn = st.pool.acquire().await?;
    let sid = sqlx::query_scalar!(
        "update call_reviews set status = $2, resolution_note = $3, resolved_by = $4 where id = $1 returning supplier_id",
        id,
        r.status,
        r.note,
        a.0.user_id
    )
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(ApiError::NotFound("review"))?;
    db::dash::audit(
        &mut conn,
        sid,
        &format!("admin:{}", a.0.email),
        &format!("review.{}", r.status),
        "call_review",
        Some(id),
    )
    .await?;
    Ok(axum::http::StatusCode::OK)
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AuditQuery {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AuditEntry {
    pub id: Uuid,
    pub at: DateTime<Utc>,
    pub actor: String,
    pub action: String,
    pub entity: String,
    pub entity_id: Option<Uuid>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AuditList {
    pub entries: Vec<AuditEntry>,
    pub total: i64,
}

/// Who did what, newest first (owner only).
#[utoipa::path(get, path = "/api/v1/audit", params(AuditQuery), responses((status = 200, body = AuditList)), tag = "dashboard")]
pub async fn audit_log(
    State(st): State<AppState>,
    staff: Staff,
    Query(q): Query<AuditQuery>,
) -> ApiResult<AuditList> {
    staff.require(&[])?;
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let offset = q.offset.unwrap_or(0).max(0);
    let mut tx = db::begin_tenant(&st.pool, staff.supplier_id).await?;
    let entries = sqlx::query_as!(
        AuditEntry,
        "select id, at, actor, action, entity, entity_id from audit_log order by at desc limit $1 offset $2",
        limit,
        offset
    )
    .fetch_all(&mut *tx)
    .await?;
    let total = sqlx::query_scalar!(r#"select count(*) as "n!" from audit_log"#)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(AuditList { entries, total }))
}
