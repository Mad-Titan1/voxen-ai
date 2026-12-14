//! Order totals. The API is the single source of truth for money: the voice
//! agent only ever reads these numbers back, it never calculates them.
//!
//! Rule (see docs/DECISIONS.md): each line total is `qty × unit price excl. VAT`.
//! VAT is calculated once per VAT rate on the sum of the lines at that rate,
//! then rounded. This avoids per-line rounding drift on long orders, and matches
//! how Sage and Xero calculate tax on a document total.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::money::{Cents, VatRateBp, vat_on_excl};

/// One order line as priced by [`crate::pricing`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineInput {
    pub qty: i32,
    pub unit_price_excl_vat_cents: Cents,
    /// VAT rate at the time of sale; 0 for zero-rated or exempt products.
    pub vat_rate_bp: VatRateBp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineTotal {
    pub line_total_excl_vat_cents: Cents,
    pub vat_rate_bp: VatRateBp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderTotals {
    pub lines: Vec<LineTotal>,
    pub subtotal_excl_vat_cents: Cents,
    pub vat_cents: Cents,
    pub total_incl_vat_cents: Cents,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum TotalsError {
    #[error("line {index}: quantity must be at least 1, got {qty}")]
    InvalidQuantity { index: usize, qty: i32 },
    #[error("line {index}: unit price cannot be negative")]
    NegativePrice { index: usize },
    #[error("order total is too large")]
    Overflow,
}

/// Calculates line totals, subtotal, VAT and the VAT-inclusive total.
///
/// # Errors
/// Rejects zero or negative quantities, negative prices, and overflow.
pub fn compute_totals(lines: &[LineInput]) -> Result<OrderTotals, TotalsError> {
    let mut out = Vec::with_capacity(lines.len());
    let mut by_rate: BTreeMap<VatRateBp, Cents> = BTreeMap::new();
    let mut subtotal: Cents = 0;

    for (index, line) in lines.iter().enumerate() {
        if line.qty < 1 {
            return Err(TotalsError::InvalidQuantity {
                index,
                qty: line.qty,
            });
        }
        if line.unit_price_excl_vat_cents < 0 {
            return Err(TotalsError::NegativePrice { index });
        }
        let line_total = line
            .unit_price_excl_vat_cents
            .checked_mul(i64::from(line.qty))
            .ok_or(TotalsError::Overflow)?;
        subtotal = subtotal
            .checked_add(line_total)
            .ok_or(TotalsError::Overflow)?;
        let bucket = by_rate.entry(line.vat_rate_bp).or_insert(0);
        *bucket = bucket
            .checked_add(line_total)
            .ok_or(TotalsError::Overflow)?;
        out.push(LineTotal {
            line_total_excl_vat_cents: line_total,
            vat_rate_bp: line.vat_rate_bp,
        });
    }

    let mut vat: Cents = 0;
    for (rate, amount) in by_rate {
        vat = vat
            .checked_add(vat_on_excl(amount, rate))
            .ok_or(TotalsError::Overflow)?;
    }
    let total = subtotal.checked_add(vat).ok_or(TotalsError::Overflow)?;

    Ok(OrderTotals {
        lines: out,
        subtotal_excl_vat_cents: subtotal,
        vat_cents: vat,
        total_incl_vat_cents: total,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(qty: i32, price: Cents, rate: VatRateBp) -> LineInput {
        LineInput {
            qty,
            unit_price_excl_vat_cents: price,
            vat_rate_bp: rate,
        }
    }

    #[test]
    fn simple_order() {
        // 10 x Coke 2L at R18.50 excl, 2 x cement at R89.99 excl
        let t = compute_totals(&[line(10, 1_850, 1500), line(2, 8_999, 1500)]).unwrap();
        assert_eq!(t.lines[0].line_total_excl_vat_cents, 18_500);
        assert_eq!(t.lines[1].line_total_excl_vat_cents, 17_998);
        assert_eq!(t.subtotal_excl_vat_cents, 36_498);
        assert_eq!(t.vat_cents, 5_475); // 5474.7 -> 5475
        assert_eq!(t.total_incl_vat_cents, 41_973);
    }

    #[test]
    fn vat_is_rounded_once_per_rate_not_per_line() {
        // Per-line VAT would be 2c+2c+2c = 6c; document-level VAT on 30c is 4.5c -> 5c.
        let t = compute_totals(&[line(1, 10, 1500), line(1, 10, 1500), line(1, 10, 1500)]).unwrap();
        assert_eq!(t.vat_cents, 5);
        assert_eq!(t.total_incl_vat_cents, 35);
    }

    #[test]
    fn mixed_zero_rated_and_standard() {
        // Brown bread and maize meal are zero-rated in SA.
        let t = compute_totals(&[line(5, 1_500, 0), line(1, 10_000, 1500)]).unwrap();
        assert_eq!(t.subtotal_excl_vat_cents, 17_500);
        assert_eq!(t.vat_cents, 1_500);
        assert_eq!(t.total_incl_vat_cents, 19_000);
    }

    #[test]
    fn empty_order_is_zero() {
        assert_eq!(compute_totals(&[]).unwrap().total_incl_vat_cents, 0);
    }

    #[test]
    fn rejects_bad_quantity_and_price() {
        assert_eq!(
            compute_totals(&[line(0, 100, 1500)]),
            Err(TotalsError::InvalidQuantity { index: 0, qty: 0 })
        );
        assert_eq!(
            compute_totals(&[line(1, -1, 1500)]),
            Err(TotalsError::NegativePrice { index: 0 })
        );
    }

    #[test]
    fn rejects_overflow() {
        assert_eq!(
            compute_totals(&[line(i32::MAX, i64::MAX / 2, 1500)]),
            Err(TotalsError::Overflow)
        );
    }
}
