//! Pure business rules for Voxen. Nothing in this crate touches the network,
//! the database or the clock: callers pass in everything a rule needs, which keeps
//! every rule easy to unit-test.
//!
//! Money is always integer cents (ZAR). VAT rates are basis points (1500 = 15%).

pub mod credit;
pub mod delivery;
pub mod hours;
pub mod money;
pub mod phone;
pub mod pricing;
pub mod speak;
pub mod spoken;
pub mod totals;

pub use credit::{CreditDecision, CreditHoldReason, CreditPosition, PaymentType, check_credit};
pub use delivery::{DeliveryError, RouteDay, next_delivery_date};
pub use hours::BusinessHours;
pub use money::{Cents, VatRateBp, format_rand, round_div, vat_on_excl};
pub use phone::normalize_phone;
pub use pricing::{PriceTier, PricingError, Special, SpecialKind, unit_price_excl_vat};
pub use speak::{number_words_en, speak_rand_en};
pub use spoken::{normalize_query, spoken_code};
pub use totals::{LineInput, LineTotal, OrderTotals, TotalsError, compute_totals};
