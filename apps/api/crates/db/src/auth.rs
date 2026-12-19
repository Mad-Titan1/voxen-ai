//! Users, sessions and sign-in tokens. These are platform tables (no tenant
//! row-level security); every query filters by an explicit id.

use chrono::{DateTime, Utc};
use sqlx::PgConnection;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct User {
    pub id: Uuid,
    pub email: String,
    pub name: Option<String>,
    pub totp_enabled: bool,
    pub totp_secret_enc: Option<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct SessionRow {
    pub id: String,
    pub user_id: Uuid,
    pub active_supplier: Option<Uuid>,
    pub second_factor_ok: bool,
    pub expires_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct Membership {
    pub supplier_id: Uuid,
    pub supplier_name: String,
    pub role: String,
}

/// # Errors
/// Database error.
pub async fn user_by_email(
    conn: &mut PgConnection,
    email: &str,
) -> Result<Option<User>, sqlx::Error> {
    sqlx::query_as!(
        User,
        "select id, email, name, totp_enabled, totp_secret_enc from users where lower(email) = lower($1)",
        email.trim()
    )
    .fetch_optional(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn user_by_id(conn: &mut PgConnection, id: Uuid) -> Result<Option<User>, sqlx::Error> {
    sqlx::query_as!(
        User,
        "select id, email, name, totp_enabled, totp_secret_enc from users where id = $1",
        id
    )
    .fetch_optional(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn create_user(
    conn: &mut PgConnection,
    email: &str,
    name: Option<&str>,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar!(
        "insert into users (email, name) values (lower($1), $2)
         on conflict (email) do update set name = coalesce(users.name, excluded.name) returning id",
        email.trim(),
        name
    )
    .fetch_one(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn link_google(
    conn: &mut PgConnection,
    user_id: Uuid,
    sub: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!("update users set google_sub = $2 where id = $1 and (google_sub is null or google_sub = $2)", user_id, sub)
        .execute(conn)
        .await?;
    Ok(())
}

/// # Errors
/// Database error.
pub async fn is_platform_admin(
    conn: &mut PgConnection,
    user_id: Uuid,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query_scalar!(
        "select exists(select 1 from platform_admins where user_id = $1)",
        user_id
    )
    .fetch_one(conn)
    .await?
    .unwrap_or(false))
}

/// # Errors
/// Database error.
pub async fn memberships(
    conn: &mut PgConnection,
    user_id: Uuid,
) -> Result<Vec<Membership>, sqlx::Error> {
    sqlx::query_as!(
        Membership,
        r#"select m.supplier_id, coalesce(s.trading_name, s.name) as "supplier_name!", m.role
           from memberships m join suppliers s on s.id = m.supplier_id
           where m.user_id = $1 and s.status <> 'closed' order by s.name"#,
        user_id
    )
    .fetch_all(conn)
    .await
}

/// Every supplier, for platform admins.
///
/// # Errors
/// Database error.
pub async fn all_suppliers(conn: &mut PgConnection) -> Result<Vec<Membership>, sqlx::Error> {
    sqlx::query_as!(
        Membership,
        r#"select id as supplier_id, coalesce(trading_name, name) as "supplier_name!", 'admin' as "role!"
           from suppliers order by name"#
    )
    .fetch_all(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn create_login_token(
    conn: &mut PgConnection,
    token_hash: &str,
    user_id: Uuid,
    purpose: &str,
    expires_at: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "insert into login_tokens (id, user_id, purpose, expires_at) values ($1, $2, $3, $4)",
        token_hash,
        user_id,
        purpose,
        expires_at
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Uses a sign-in token once. Returns the user when it was valid and unused.
///
/// # Errors
/// Database error.
pub async fn use_login_token(
    conn: &mut PgConnection,
    token_hash: &str,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "update login_tokens set used_at = now() where id = $1 and used_at is null and expires_at > now() returning user_id",
        token_hash
    )
    .fetch_optional(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn create_session(
    conn: &mut PgConnection,
    id_hash: &str,
    user_id: Uuid,
    supplier: Option<Uuid>,
    second_factor_ok: bool,
    expires_at: DateTime<Utc>,
    user_agent: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "insert into sessions (id, user_id, active_supplier, second_factor_ok, expires_at, user_agent) values ($1, $2, $3, $4, $5, $6)",
        id_hash,
        user_id,
        supplier,
        second_factor_ok,
        expires_at,
        user_agent
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "update users set last_login_at = now() where id = $1",
        user_id
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// # Errors
/// Database error.
pub async fn session(
    conn: &mut PgConnection,
    id_hash: &str,
) -> Result<Option<SessionRow>, sqlx::Error> {
    sqlx::query_as!(
        SessionRow,
        "select id, user_id, active_supplier, second_factor_ok, expires_at, last_seen_at from sessions where id = $1 and expires_at > now()",
        id_hash
    )
    .fetch_optional(conn)
    .await
}

/// Slides the expiry forward. Called at most every few minutes per session.
///
/// # Errors
/// Database error.
pub async fn touch_session(
    conn: &mut PgConnection,
    id_hash: &str,
    expires_at: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update sessions set last_seen_at = now(), expires_at = $2 where id = $1",
        id_hash,
        expires_at
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// # Errors
/// Database error.
pub async fn set_session_supplier(
    conn: &mut PgConnection,
    id_hash: &str,
    supplier: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update sessions set active_supplier = $2 where id = $1",
        id_hash,
        supplier
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// # Errors
/// Database error.
pub async fn set_second_factor_ok(
    conn: &mut PgConnection,
    id_hash: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update sessions set second_factor_ok = true where id = $1",
        id_hash
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// # Errors
/// Database error.
pub async fn delete_session(conn: &mut PgConnection, id_hash: &str) -> Result<(), sqlx::Error> {
    sqlx::query!("delete from sessions where id = $1", id_hash)
        .execute(conn)
        .await?;
    Ok(())
}

/// Signs a user out everywhere (after changing 2FA, removing from a team).
///
/// # Errors
/// Database error.
pub async fn delete_user_sessions(
    conn: &mut PgConnection,
    user_id: Uuid,
    keep: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "delete from sessions where user_id = $1 and id is distinct from $2",
        user_id,
        keep
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// # Errors
/// Database error.
pub async fn set_totp(
    conn: &mut PgConnection,
    user_id: Uuid,
    secret_enc: Option<&[u8]>,
    enabled: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update users set totp_secret_enc = $2, totp_enabled = $3 where id = $1",
        user_id,
        secret_enc,
        enabled
    )
    .execute(conn)
    .await?;
    Ok(())
}
