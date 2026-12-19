//! Dashboard sign-in: email magic links, Google, sessions in Postgres, and
//! two-factor codes (TOTP) for owners and platform admins.
//!
//! The session cookie is HttpOnly and SameSite=Lax. Every request that changes
//! something must also send `x-requested-with: voxen`, which a cross-site form
//! can't do, so CSRF is blocked twice over.

use axum::extract::{FromRequestParts, Query, State};
use axum::http::header::{COOKIE, SET_COOKIE, USER_AGENT};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{Duration, Utc};
use db::auth as qa;
use integrations::crypto::{new_totp_secret, random_token, sha256_hex, totp_check, totp_uri};
use integrations::email::EmailMessage;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::AppState;
use crate::agent::{ApiError, ApiResult};

pub const SESSION_COOKIE: &str = "voxen_session";
const STATE_COOKIE: &str = "voxen_oauth_state";
const SESSION_DAYS: i64 = 30;
const MAGIC_LINK_MINUTES: i64 = 15;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/auth/magic-link", post(magic_link))
        .route("/auth/verify", post(verify))
        .route("/auth/second-factor", post(second_factor))
        .route("/auth/me", get(me))
        .route("/auth/logout", post(logout))
        .route("/auth/switch-supplier", post(switch_supplier))
        .route("/auth/totp/setup", post(totp_setup))
        .route("/auth/totp/enable", post(totp_enable))
        .route("/auth/google/start", get(google_start))
        .route("/auth/google/callback", get(google_callback))
}

// ---------- cookies ----------

fn read_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
}

fn cookie(st: &AppState, name: &str, value: &str, max_age_secs: i64) -> HeaderValue {
    let secure = if st.cfg.secure_cookies() {
        "; Secure"
    } else {
        ""
    };
    HeaderValue::from_str(&format!(
        "{name}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age_secs}{secure}"
    ))
    .unwrap_or_else(|_| HeaderValue::from_static(""))
}

fn require_csrf_header(headers: &HeaderMap) -> Result<(), ApiError> {
    match headers
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
    {
        Some("voxen") => Ok(()),
        _ => Err(ApiError::Forbidden(
            "csrf",
            "Missing x-requested-with header.".into(),
        )),
    }
}

// ---------- the signed-in person ----------

/// A signed-in person who has passed 2FA where needed. Use as an extractor.
#[derive(Debug, Clone)]
pub struct Session {
    pub id_hash: String,
    pub user_id: Uuid,
    pub email: String,
    pub is_platform_admin: bool,
    pub second_factor_ok: bool,
    pub totp_enabled: bool,
    pub active_supplier: Option<Uuid>,
}

/// Staff acting for one supplier, with their role there.
#[derive(Debug, Clone)]
pub struct Staff {
    pub session: Session,
    pub supplier_id: Uuid,
    /// owner | sales | dispatch | accounts | admin (platform admin)
    pub role: String,
}

impl Staff {
    /// Refuses unless the person has one of `roles` (platform admins always pass).
    ///
    /// # Errors
    /// `Forbidden` when the role isn't allowed.
    pub fn require(&self, roles: &[&str]) -> Result<(), ApiError> {
        if self.role == "admin" || self.role == "owner" || roles.contains(&self.role.as_str()) {
            Ok(())
        } else {
            Err(ApiError::Forbidden(
                "role",
                format!(
                    "Your role ({}) can't do this. Ask the account owner.",
                    self.role
                ),
            ))
        }
    }

    /// Who did it, for the audit log.
    #[must_use]
    pub fn actor(&self) -> String {
        format!("user:{}", self.session.email)
    }
}

async fn load_session(st: &AppState, headers: &HeaderMap) -> Result<Session, ApiError> {
    let token = read_cookie(headers, SESSION_COOKIE).ok_or(ApiError::Unauthorized)?;
    let id_hash = sha256_hex(&token);
    let mut conn = st.pool.acquire().await?;
    let s = qa::session(&mut conn, &id_hash)
        .await?
        .ok_or(ApiError::Unauthorized)?;
    let user = qa::user_by_id(&mut conn, s.user_id)
        .await?
        .ok_or(ApiError::Unauthorized)?;
    if Utc::now() - s.last_seen_at > Duration::minutes(5) {
        qa::touch_session(
            &mut conn,
            &id_hash,
            Utc::now() + Duration::days(SESSION_DAYS),
        )
        .await?;
    }
    Ok(Session {
        id_hash,
        user_id: user.id,
        email: user.email,
        is_platform_admin: qa::is_platform_admin(&mut conn, user.id).await?,
        second_factor_ok: s.second_factor_ok,
        totp_enabled: user.totp_enabled,
        active_supplier: s.active_supplier,
    })
}

impl FromRequestParts<AppState> for Session {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> Result<Self, Self::Rejection> {
        if parts.method != Method::GET && parts.method != Method::HEAD {
            require_csrf_header(&parts.headers)?;
        }
        load_session(st, &parts.headers).await
    }
}

impl FromRequestParts<AppState> for Staff {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> Result<Self, Self::Rejection> {
        let session = Session::from_request_parts(parts, st).await?;
        if session.totp_enabled && !session.second_factor_ok {
            return Err(ApiError::Forbidden(
                "second_factor",
                "Enter the code from your authenticator app.".into(),
            ));
        }
        let mut conn = st.pool.acquire().await?;
        let memberships = qa::memberships(&mut conn, session.user_id).await?;
        let needs_totp = session.is_platform_admin || memberships.iter().any(|m| m.role == "owner");
        if st.cfg.require_totp && needs_totp && !session.totp_enabled {
            return Err(ApiError::Forbidden(
                "setup_2fa",
                "Owners must turn on two-step sign-in first.".into(),
            ));
        }
        let wanted = session
            .active_supplier
            .or_else(|| memberships.first().map(|m| m.supplier_id));
        let Some(supplier_id) = wanted else {
            return Err(ApiError::Forbidden(
                "no_supplier",
                "Your account isn't linked to a business yet.".into(),
            ));
        };
        let role = match memberships.iter().find(|m| m.supplier_id == supplier_id) {
            Some(m) => m.role.clone(),
            None if session.is_platform_admin => "admin".into(),
            None => {
                return Err(ApiError::Forbidden(
                    "no_supplier",
                    "You don't have access to that business.".into(),
                ));
            }
        };
        Ok(Self {
            session,
            supplier_id,
            role,
        })
    }
}

// ---------- magic link ----------

#[derive(Deserialize, ToSchema)]
pub struct MagicLinkReq {
    pub email: String,
}

#[derive(Serialize, ToSchema)]
pub struct MagicLinkRes {
    /// Always true, whether or not the email exists, so nobody can probe for accounts.
    pub sent: bool,
    /// Development only (no email keys): the link, so you can sign in without email.
    pub dev_link: Option<String>,
}

/// Emails a one-time sign-in link (valid 15 minutes).
#[utoipa::path(post, path = "/auth/magic-link", request_body = MagicLinkReq, responses((status = 200, body = MagicLinkRes)), tag = "auth")]
pub async fn magic_link(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<MagicLinkReq>,
) -> ApiResult<MagicLinkRes> {
    require_csrf_header(&headers)?;
    let mut conn = st.pool.acquire().await?;
    let mut dev_link = None;
    if let Some(user) = qa::user_by_email(&mut conn, &req.email).await? {
        let link = issue_login_link(
            &st,
            &mut conn,
            user.id,
            "magic_link",
            Duration::minutes(MAGIC_LINK_MINUTES),
        )
        .await?;
        let msg = EmailMessage {
            to: vec![user.email.clone()],
            subject: "Your Voxen sign-in link".into(),
            text: format!(
                "Click to sign in to Voxen: {link}\n\nThe link works once and expires in {MAGIC_LINK_MINUTES} minutes. If you didn't ask for it, ignore this email."
            ),
            html: None,
            idempotency_key: None,
        };
        if let Err(e) = st.cfg.email.send(&msg).await {
            tracing::error!(error = %e, "magic link email failed");
        }
        if st.cfg.show_dev_login_links() {
            tracing::info!(%link, "development sign-in link");
            dev_link = Some(link);
        }
    }
    Ok(Json(MagicLinkRes {
        sent: true,
        dev_link,
    }))
}

/// Creates a one-time link for `user_id`. Also used for team invites.
///
/// # Errors
/// Database error.
pub async fn issue_login_link(
    st: &AppState,
    conn: &mut sqlx::PgConnection,
    user_id: Uuid,
    purpose: &str,
    valid_for: Duration,
) -> Result<String, ApiError> {
    let token = random_token();
    qa::create_login_token(
        conn,
        &sha256_hex(&token),
        user_id,
        purpose,
        Utc::now() + valid_for,
    )
    .await?;
    Ok(format!(
        "{}/auth/verify?token={token}",
        st.cfg.app_base_url.trim_end_matches('/')
    ))
}

#[derive(Deserialize, ToSchema)]
pub struct VerifyReq {
    pub token: String,
}

async fn start_session(
    st: &AppState,
    headers: &HeaderMap,
    user_id: Uuid,
) -> Result<(HeaderValue, Me), ApiError> {
    let mut conn = st.pool.acquire().await?;
    let token = random_token();
    let id_hash = sha256_hex(&token);
    let first = qa::memberships(&mut conn, user_id)
        .await?
        .first()
        .map(|m| m.supplier_id);
    let ua = headers.get(USER_AGENT).and_then(|v| v.to_str().ok());
    qa::create_session(
        &mut conn,
        &id_hash,
        user_id,
        first,
        false,
        Utc::now() + Duration::days(SESSION_DAYS),
        ua,
    )
    .await?;
    let cookie = cookie(st, SESSION_COOKIE, &token, SESSION_DAYS * 86_400);
    let me = build_me(st, &mut conn, user_id, &id_hash).await?;
    Ok((cookie, me))
}

/// Uses the link from the email and starts a session (sets the cookie).
#[utoipa::path(post, path = "/auth/verify", request_body = VerifyReq, responses((status = 200, body = Me), (status = 401)), tag = "auth")]
pub async fn verify(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<VerifyReq>,
) -> Result<Response, ApiError> {
    require_csrf_header(&headers)?;
    let mut conn = st.pool.acquire().await?;
    let user_id = qa::use_login_token(&mut conn, &sha256_hex(req.token.trim()))
        .await?
        .ok_or(ApiError::Unauthorized)?;
    drop(conn);
    let (cookie, me) = start_session(&st, &headers, user_id).await?;
    let mut res = Json(me).into_response();
    res.headers_mut().insert(SET_COOKIE, cookie);
    Ok(res)
}

// ---------- who am I ----------

#[derive(Serialize, ToSchema)]
pub struct SupplierAccess {
    pub supplier_id: Uuid,
    pub name: String,
    pub role: String,
}

#[derive(Serialize, ToSchema)]
pub struct Me {
    pub user_id: Uuid,
    pub email: String,
    pub name: Option<String>,
    pub is_platform_admin: bool,
    pub totp_enabled: bool,
    /// The authenticator code is still needed for this session.
    pub needs_second_factor: bool,
    /// An owner or admin who must set up two-step sign-in before using the dashboard.
    pub must_setup_2fa: bool,
    pub supplier: Option<SupplierAccess>,
    pub suppliers: Vec<SupplierAccess>,
}

async fn build_me(
    st: &AppState,
    conn: &mut sqlx::PgConnection,
    user_id: Uuid,
    id_hash: &str,
) -> Result<Me, ApiError> {
    let user = qa::user_by_id(conn, user_id)
        .await?
        .ok_or(ApiError::Unauthorized)?;
    let session = qa::session(conn, id_hash)
        .await?
        .ok_or(ApiError::Unauthorized)?;
    let admin = qa::is_platform_admin(conn, user_id).await?;
    let mut list = qa::memberships(conn, user_id).await?;
    let needs_totp_role = admin || list.iter().any(|m| m.role == "owner");
    if admin {
        let own: Vec<Uuid> = list.iter().map(|m| m.supplier_id).collect();
        list.extend(
            qa::all_suppliers(conn)
                .await?
                .into_iter()
                .filter(|s| !own.contains(&s.supplier_id)),
        );
    }
    let suppliers: Vec<SupplierAccess> = list
        .into_iter()
        .map(|m| SupplierAccess {
            supplier_id: m.supplier_id,
            name: m.supplier_name,
            role: m.role,
        })
        .collect();
    let active = session
        .active_supplier
        .or_else(|| suppliers.first().map(|s| s.supplier_id));
    let supplier = suppliers
        .iter()
        .find(|s| Some(s.supplier_id) == active)
        .map(|s| SupplierAccess {
            supplier_id: s.supplier_id,
            name: s.name.clone(),
            role: s.role.clone(),
        });
    Ok(Me {
        user_id,
        email: user.email,
        name: user.name,
        is_platform_admin: admin,
        totp_enabled: user.totp_enabled,
        needs_second_factor: user.totp_enabled && !session.second_factor_ok,
        must_setup_2fa: st.cfg.require_totp && needs_totp_role && !user.totp_enabled,
        supplier,
        suppliers,
    })
}

/// The signed-in person, their businesses and what sign-in step is still needed.
#[utoipa::path(get, path = "/auth/me", responses((status = 200, body = Me), (status = 401)), tag = "auth")]
pub async fn me(State(st): State<AppState>, s: Session) -> ApiResult<Me> {
    let mut conn = st.pool.acquire().await?;
    Ok(Json(build_me(&st, &mut conn, s.user_id, &s.id_hash).await?))
}

/// Ends this session.
#[utoipa::path(post, path = "/auth/logout", responses((status = 200)), tag = "auth")]
pub async fn logout(State(st): State<AppState>, s: Session) -> Result<Response, ApiError> {
    let mut conn = st.pool.acquire().await?;
    qa::delete_session(&mut conn, &s.id_hash).await?;
    let mut res = StatusCode::OK.into_response();
    res.headers_mut()
        .insert(SET_COOKIE, cookie(&st, SESSION_COOKIE, "", 0));
    Ok(res)
}

#[derive(Deserialize, ToSchema)]
pub struct SwitchReq {
    pub supplier_id: Uuid,
}

/// Switches which business the dashboard shows (people in more than one, and admins).
#[utoipa::path(post, path = "/auth/switch-supplier", request_body = SwitchReq, responses((status = 200, body = Me)), tag = "auth")]
pub async fn switch_supplier(
    State(st): State<AppState>,
    s: Session,
    Json(req): Json<SwitchReq>,
) -> ApiResult<Me> {
    let mut conn = st.pool.acquire().await?;
    let allowed = s.is_platform_admin
        || qa::memberships(&mut conn, s.user_id)
            .await?
            .iter()
            .any(|m| m.supplier_id == req.supplier_id);
    if !allowed {
        return Err(ApiError::Forbidden(
            "no_supplier",
            "You don't have access to that business.".into(),
        ));
    }
    qa::set_session_supplier(&mut conn, &s.id_hash, req.supplier_id).await?;
    Ok(Json(build_me(&st, &mut conn, s.user_id, &s.id_hash).await?))
}

// ---------- two-factor ----------

#[derive(Deserialize, ToSchema)]
pub struct CodeReq {
    pub code: String,
}

fn sealer(st: &AppState) -> Result<&integrations::crypto::Sealer, ApiError> {
    st.cfg
        .sealer
        .as_ref()
        .ok_or_else(|| ApiError::Internal("ENCRYPTION_KEY is not set (run `make secrets`)".into()))
}

/// Checks the authenticator code after the email link.
#[utoipa::path(post, path = "/auth/second-factor", request_body = CodeReq, responses((status = 200, body = Me), (status = 401)), tag = "auth")]
pub async fn second_factor(
    State(st): State<AppState>,
    s: Session,
    Json(req): Json<CodeReq>,
) -> ApiResult<Me> {
    let mut conn = st.pool.acquire().await?;
    let user = qa::user_by_id(&mut conn, s.user_id)
        .await?
        .ok_or(ApiError::Unauthorized)?;
    let secret = match (&user.totp_secret_enc, user.totp_enabled) {
        (Some(enc), true) => sealer(&st)?
            .open(enc)
            .map_err(|e| ApiError::Internal(e.to_string()))?,
        _ => {
            return Err(ApiError::BadRequest(
                "Two-step sign-in isn't turned on.".into(),
            ));
        }
    };
    if !totp_check(&secret, &req.code, Utc::now().timestamp()) {
        return Err(ApiError::BadRequest(
            "That code didn't work. Check the time on your phone and try the newest code.".into(),
        ));
    }
    qa::set_second_factor_ok(&mut conn, &s.id_hash).await?;
    Ok(Json(build_me(&st, &mut conn, s.user_id, &s.id_hash).await?))
}

#[derive(Serialize, ToSchema)]
pub struct TotpSetupRes {
    /// Type this into the authenticator app if you can't scan the QR code.
    pub secret: String,
    /// Show as a QR code.
    pub otpauth_uri: String,
}

/// Starts two-step sign-in setup: a new secret for the authenticator app.
#[utoipa::path(post, path = "/auth/totp/setup", responses((status = 200, body = TotpSetupRes)), tag = "auth")]
pub async fn totp_setup(State(st): State<AppState>, s: Session) -> ApiResult<TotpSetupRes> {
    if s.totp_enabled && !s.second_factor_ok {
        return Err(ApiError::Forbidden(
            "second_factor",
            "Enter your current code first.".into(),
        ));
    }
    let secret = new_totp_secret();
    let enc = sealer(&st)?
        .seal(&secret)
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let mut conn = st.pool.acquire().await?;
    // Saved but not on until a correct code proves the app has it.
    qa::set_totp(&mut conn, s.user_id, Some(&enc), false).await?;
    Ok(Json(TotpSetupRes {
        secret: integrations::crypto::base32_encode(&secret),
        otpauth_uri: totp_uri(&secret, "Voxen", &s.email),
    }))
}

/// Turns two-step sign-in on once the first code is right. Signs out other sessions.
#[utoipa::path(post, path = "/auth/totp/enable", request_body = CodeReq, responses((status = 200, body = Me)), tag = "auth")]
pub async fn totp_enable(
    State(st): State<AppState>,
    s: Session,
    Json(req): Json<CodeReq>,
) -> ApiResult<Me> {
    let mut conn = st.pool.acquire().await?;
    let user = qa::user_by_id(&mut conn, s.user_id)
        .await?
        .ok_or(ApiError::Unauthorized)?;
    let enc = user
        .totp_secret_enc
        .ok_or_else(|| ApiError::BadRequest("Start setup first.".into()))?;
    let secret = sealer(&st)?
        .open(&enc)
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !totp_check(&secret, &req.code, Utc::now().timestamp()) {
        return Err(ApiError::BadRequest(
            "That code didn't work. Try the newest one.".into(),
        ));
    }
    qa::set_totp(&mut conn, s.user_id, Some(&enc), true).await?;
    qa::set_second_factor_ok(&mut conn, &s.id_hash).await?;
    qa::delete_user_sessions(&mut conn, s.user_id, Some(&s.id_hash)).await?;
    Ok(Json(build_me(&st, &mut conn, s.user_id, &s.id_hash).await?))
}

// ---------- Google ----------

#[derive(Deserialize)]
pub struct GoogleCallback {
    code: Option<String>,
    state: Option<String>,
}

fn google_redirect_uri(st: &AppState) -> String {
    format!(
        "{}/auth/google/callback",
        st.cfg.app_base_url.trim_end_matches('/')
    )
}

/// Sends the browser to Google. 404 when Google sign-in isn't configured.
async fn google_start(State(st): State<AppState>) -> Result<Response, ApiError> {
    let Some(client_id) = st.cfg.google_client_id.as_deref() else {
        return Err(ApiError::NotFound("Google sign-in (not configured)"));
    };
    let state = random_token();
    let mut url = reqwest::Url::parse("https://accounts.google.com/o/oauth2/v2/auth")
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    url.query_pairs_mut()
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", &google_redirect_uri(&st))
        .append_pair("response_type", "code")
        .append_pair("scope", "openid email profile")
        .append_pair("state", &state)
        .append_pair("prompt", "select_account");
    let mut res = Redirect::to(url.as_str()).into_response();
    res.headers_mut()
        .insert(SET_COOKIE, cookie(&st, STATE_COOKIE, &state, 600));
    Ok(res)
}

async fn google_callback(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<GoogleCallback>,
) -> Response {
    let fail = |why: &str| {
        tracing::warn!(why, "Google sign-in failed");
        Redirect::to(&format!("/login?error={}", why.replace(' ', "+"))).into_response()
    };
    let (Some(code), Some(state)) = (q.code, q.state) else {
        return fail("cancelled");
    };
    if read_cookie(&headers, STATE_COOKIE).as_deref() != Some(state.as_str()) {
        return fail("expired, try again");
    }
    let (Some(id), Some(secret)) = (
        st.cfg.google_client_id.clone(),
        st.cfg.google_client_secret.clone(),
    ) else {
        return fail("not configured");
    };
    let http = reqwest::Client::new();
    let token: serde_json::Value = match http
        .post("https://oauth2.googleapis.com/token")
        .form(&[
            ("code", code.as_str()),
            ("client_id", id.as_str()),
            ("client_secret", secret.as_str()),
            ("redirect_uri", google_redirect_uri(&st).as_str()),
            ("grant_type", "authorization_code"),
        ])
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => r.json().await.unwrap_or_default(),
        _ => return fail("Google refused"),
    };
    let Some(access) = token.get("access_token").and_then(|v| v.as_str()) else {
        return fail("Google refused");
    };
    let info: serde_json::Value = match http
        .get("https://openidconnect.googleapis.com/v1/userinfo")
        .bearer_auth(access)
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => r.json().await.unwrap_or_default(),
        _ => return fail("Google refused"),
    };
    let email = info
        .get("email")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let verified = info
        .get("email_verified")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let sub = info.get("sub").and_then(|v| v.as_str()).unwrap_or_default();
    if email.is_empty() || !verified {
        return fail("email not verified");
    }
    let Ok(mut conn) = st.pool.acquire().await else {
        return fail("server busy");
    };
    let user = match qa::user_by_email(&mut conn, email).await {
        Ok(Some(u)) => u,
        _ => return fail("no Voxen account for that email"),
    };
    if qa::link_google(&mut conn, user.id, sub).await.is_err() {
        return fail("server busy");
    }
    drop(conn);
    match start_session(&st, &headers, user.id).await {
        Ok((cookie, me)) => {
            let next = if me.needs_second_factor {
                "/login/code"
            } else {
                "/"
            };
            let mut res = Redirect::to(next).into_response();
            res.headers_mut().append(SET_COOKIE, cookie);
            res.headers_mut()
                .append(SET_COOKIE, self::cookie(&st, STATE_COOKIE, "", 0));
            res
        }
        Err(_) => fail("server busy"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_cookies() {
        let mut h = HeaderMap::new();
        h.insert(
            COOKIE,
            HeaderValue::from_static("a=1; voxen_session=abc; b=2"),
        );
        assert_eq!(read_cookie(&h, SESSION_COOKIE).as_deref(), Some("abc"));
        assert_eq!(read_cookie(&h, "missing"), None);
    }
}
