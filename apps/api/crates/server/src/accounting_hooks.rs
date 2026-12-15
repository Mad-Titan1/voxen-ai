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
