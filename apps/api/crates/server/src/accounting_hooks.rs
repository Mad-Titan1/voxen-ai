//! What happens after an order changes, for the accounting system. Kept as a thin layer
//! so the order code doesn't depend on the details in [`crate::accounting`].

pub use crate::accounting::{connections_summary, order_confirmed, order_dispatched};
