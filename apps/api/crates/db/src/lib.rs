//! Database access for Voxen.
//!
//! Tenant isolation is enforced by Postgres row-level security (see
//! `migrations/0002_rls.sql`). Every request that acts for a supplier must use
//! [`begin_tenant`], which switches to the restricted `voxen_app` role and sets
//! `app.supplier_id` for the life of the transaction. Rows of other suppliers
//! are then invisible and cannot be written, whatever the query says.

use sqlx::postgres::{PgPool, PgPoolOptions};
use sqlx::{Postgres, Transaction};
use thiserror::Error;
use uuid::Uuid;

pub mod accounting;
pub mod agent;
pub mod auth;
pub mod dash;
pub mod dash2;
pub mod messaging;
pub mod seed;

/// All SQL migrations, embedded at compile time.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("../../migrations");

#[derive(Debug, Error)]
pub enum DbError {
    #[error(transparent)]
    Sqlx(#[from] sqlx::Error),
    #[error(transparent)]
    Migrate(#[from] sqlx::migrate::MigrateError),
}

impl From<DbError> for sqlx::Error {
    fn from(e: DbError) -> Self {
        match e {
            DbError::Sqlx(e) => e,
            DbError::Migrate(e) => Self::Migrate(Box::new(e)),
        }
    }
}

/// Connects a pool to `database_url`.
///
/// # Errors
/// The database is unreachable or the URL is invalid.
pub async fn connect(database_url: &str, max_connections: u32) -> Result<PgPool, DbError> {
    Ok(PgPoolOptions::new()
        .max_connections(max_connections)
        .connect(database_url)
        .await?)
}

/// Runs all pending migrations.
///
/// # Errors
/// A migration failed.
pub async fn migrate(pool: &PgPool) -> Result<(), DbError> {
    MIGRATOR.run(pool).await?;
    Ok(())
}

/// Starts a transaction scoped to one supplier. Everything run on it is
/// filtered by row-level security to `supplier_id`.
///
/// # Errors
/// The transaction could not be started or configured.
pub async fn begin_tenant(
    pool: &PgPool,
    supplier_id: Uuid,
) -> Result<Transaction<'static, Postgres>, DbError> {
    let mut tx = pool.begin().await?;
    sqlx::query("set local role voxen_app")
        .execute(&mut *tx)
        .await?;
    sqlx::query("select set_config('app.supplier_id', $1, true)")
        .bind(supplier_id.to_string())
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

/// Checks the database answers. Used by the health route.
///
/// # Errors
/// The database did not answer.
pub async fn ping(pool: &PgPool) -> Result<(), DbError> {
    sqlx::query("select 1").execute(pool).await?;
    Ok(())
}
