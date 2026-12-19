//! What happens after an order is confirmed. Phase 7 adds writing the order to
//! the supplier's accounting system; for now confirmation is recorded only.

use sqlx::PgConnection;
use uuid::Uuid;

/// Called inside the transaction that confirmed the order.
///
/// # Errors
/// Database error.
pub async fn order_confirmed(
    _conn: &mut PgConnection,
    _supplier_id: Uuid,
    _order_id: Uuid,
) -> Result<(), sqlx::Error> {
    Ok(())
}

/// Called inside the transaction that marked the order dispatched.
///
/// # Errors
/// Database error.
pub async fn order_dispatched(
    _conn: &mut PgConnection,
    _supplier_id: Uuid,
    _order_id: Uuid,
) -> Result<(), sqlx::Error> {
    Ok(())
}

/// Accounting connections for the Settings screen (phase 7 fills this in).
///
/// # Errors
/// Database error.
pub async fn connections_summary(
    _conn: &mut PgConnection,
) -> Result<Vec<serde_json::Value>, sqlx::Error> {
    Ok(vec![])
}
