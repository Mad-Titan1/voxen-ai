//! What happens after an order changes, for accounting and payments. Kept as a thin
//! layer so the order code doesn't depend on the details in [`crate::accounting`].

use sqlx::PgConnection;
use uuid::Uuid;

pub use crate::accounting::{connections_summary, order_dispatched};

/// An order was confirmed: write it to accounting, and send cash-on-delivery
/// customers a payment link.
///
/// # Errors
/// Database error.
pub async fn order_confirmed(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    order_id: Uuid,
) -> Result<(), sqlx::Error> {
    crate::accounting::order_confirmed(conn, supplier_id, order_id).await?;
    crate::billing::order_confirmed(conn, supplier_id, order_id).await
}
