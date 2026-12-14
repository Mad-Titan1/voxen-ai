//! Unit pricing: picks the right price-list tier for a quantity and applies an
//! active special. The caller resolves which price list applies (the
//! customer's own list, or the supplier's default list for unverified callers).

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::money::{BP_PER_UNIT, Cents, round_div};

/// One row of `price_list_items`: a price that applies from `min_qty` upwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceTier {
    pub min_qty: i32,
    pub price_excl_vat_cents: Cents,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpecialKind {
    /// Percentage off, in basis points (1000 = 10% off).
    PercentOffBp,
    /// A fixed amount off each unit, in cents.
    AmountOffCents,
    /// A fixed special unit price excl. VAT, in cents.
    FixedPriceCents,
}

/// An active special. The caller only passes specials whose date window includes "now".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Special {
    pub kind: SpecialKind,
    pub value: i64,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum PricingError {
    #[error("no price on this price list")]
    NoPrice,
    #[error("quantity {0} is below the minimum of {1}")]
    BelowMinimumQty(i32, i32),
    #[error("quantity must be at least 1")]
    InvalidQuantity,
    #[error("invalid special")]
    InvalidSpecial,
}

/// Unit price excl. VAT for `qty` units, given the tiers of one price list.
///
/// The tier with the highest `min_qty` that is `<= qty` wins. A special is
/// applied to that tier price but never makes a customer pay more than the
/// normal price, and never goes below zero.
///
/// # Errors
/// No tiers, quantity below every tier's minimum, bad quantity or bad special.
pub fn unit_price_excl_vat(
    tiers: &[PriceTier],
    qty: i32,
    special: Option<Special>,
) -> Result<Cents, PricingError> {
    if qty < 1 {
        return Err(PricingError::InvalidQuantity);
    }
    let lowest_min = tiers
        .iter()
        .map(|t| t.min_qty)
        .min()
        .ok_or(PricingError::NoPrice)?;
    let tier = tiers
        .iter()
        .filter(|t| t.min_qty <= qty)
        .max_by_key(|t| t.min_qty)
        .ok_or(PricingError::BelowMinimumQty(qty, lowest_min))?;
    let base = tier.price_excl_vat_cents;

    let Some(special) = special else {
        return Ok(base);
    };
    if special.value < 0 {
        return Err(PricingError::InvalidSpecial);
    }
    let discounted = match special.kind {
        SpecialKind::PercentOffBp => {
            if special.value > BP_PER_UNIT {
                return Err(PricingError::InvalidSpecial);
            }
            let off = round_div(
                i128::from(base) * i128::from(special.value),
                i128::from(BP_PER_UNIT),
            );
            base - i64::try_from(off).map_err(|_| PricingError::InvalidSpecial)?
        }
        SpecialKind::AmountOffCents => base.saturating_sub(special.value),
        SpecialKind::FixedPriceCents => special.value,
    };
    Ok(discounted.clamp(0, base))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIERS: [PriceTier; 3] = [
        PriceTier {
            min_qty: 1,
            price_excl_vat_cents: 2_000,
        },
        PriceTier {
            min_qty: 12,
            price_excl_vat_cents: 1_850,
        },
        PriceTier {
            min_qty: 48,
            price_excl_vat_cents: 1_700,
        },
    ];

    #[test]
    fn picks_highest_applicable_tier() {
        assert_eq!(unit_price_excl_vat(&TIERS, 1, None), Ok(2_000));
        assert_eq!(unit_price_excl_vat(&TIERS, 11, None), Ok(2_000));
        assert_eq!(unit_price_excl_vat(&TIERS, 12, None), Ok(1_850));
        assert_eq!(unit_price_excl_vat(&TIERS, 47, None), Ok(1_850));
        assert_eq!(unit_price_excl_vat(&TIERS, 1_000, None), Ok(1_700));
    }

    #[test]
    fn tier_order_does_not_matter() {
        let mut reversed = TIERS;
        reversed.reverse();
        assert_eq!(unit_price_excl_vat(&reversed, 12, None), Ok(1_850));
    }

    #[test]
    fn errors() {
        assert_eq!(
            unit_price_excl_vat(&[], 1, None),
            Err(PricingError::NoPrice)
        );
        assert_eq!(
            unit_price_excl_vat(&TIERS, 0, None),
            Err(PricingError::InvalidQuantity)
        );
        let min_six = [PriceTier {
            min_qty: 6,
            price_excl_vat_cents: 500,
        }];
        assert_eq!(
            unit_price_excl_vat(&min_six, 5, None),
            Err(PricingError::BelowMinimumQty(5, 6))
        );
    }

    #[test]
    fn specials() {
        let pct = Special {
            kind: SpecialKind::PercentOffBp,
            value: 1_000,
        };
        assert_eq!(unit_price_excl_vat(&TIERS, 1, Some(pct)), Ok(1_800));
        let off = Special {
            kind: SpecialKind::AmountOffCents,
            value: 150,
        };
        assert_eq!(unit_price_excl_vat(&TIERS, 12, Some(off)), Ok(1_700));
        let fixed = Special {
            kind: SpecialKind::FixedPriceCents,
            value: 1_599,
        };
        assert_eq!(unit_price_excl_vat(&TIERS, 1, Some(fixed)), Ok(1_599));
    }

    #[test]
    fn special_never_raises_price_or_goes_negative() {
        let fixed_higher = Special {
            kind: SpecialKind::FixedPriceCents,
            value: 9_999,
        };
        assert_eq!(
            unit_price_excl_vat(&TIERS, 48, Some(fixed_higher)),
            Ok(1_700)
        );
        let huge_off = Special {
            kind: SpecialKind::AmountOffCents,
            value: 1_000_000,
        };
        assert_eq!(unit_price_excl_vat(&TIERS, 1, Some(huge_off)), Ok(0));
        let bad = Special {
            kind: SpecialKind::PercentOffBp,
            value: 10_001,
        };
        assert_eq!(
            unit_price_excl_vat(&TIERS, 1, Some(bad)),
            Err(PricingError::InvalidSpecial)
        );
    }

    #[test]
    fn percent_discount_rounds_half_up() {
        // 3% off 1 999c = 59.97c -> 60c off
        let tiers = [PriceTier {
            min_qty: 1,
            price_excl_vat_cents: 1_999,
        }];
        let pct = Special {
            kind: SpecialKind::PercentOffBp,
            value: 300,
        };
        assert_eq!(unit_price_excl_vat(&tiers, 1, Some(pct)), Ok(1_939));
    }
}
