//! Money helpers. All amounts are `i64` cents in South African rand.

/// An amount of money in cents (ZAR). Negative values are allowed (credit notes).
pub type Cents = i64;

/// A VAT rate in basis points: 1500 = 15.00%.
pub type VatRateBp = u32;

/// Basis points in 100%.
pub const BP_PER_UNIT: i64 = 10_000;

/// Integer division rounding half away from zero (e.g. 2.5c -> 3c, -2.5c -> -3c).
///
/// This is the usual commercial rounding for VAT in South Africa.
/// `denominator` must be positive.
#[must_use]
pub fn round_div(numerator: i128, denominator: i128) -> i128 {
    debug_assert!(denominator > 0, "denominator must be positive");
    let half = denominator / 2;
    if numerator >= 0 {
        (numerator + half) / denominator
    } else {
        -((-numerator + half) / denominator)
    }
}

/// VAT on an amount that excludes VAT, rounded to the nearest cent.
#[must_use]
pub fn vat_on_excl(amount_excl: Cents, rate_bp: VatRateBp) -> Cents {
    let vat = round_div(
        i128::from(amount_excl) * i128::from(rate_bp),
        i128::from(BP_PER_UNIT),
    );
    // Clamp defensively instead of panicking on absurd inputs.
    i64::try_from(vat).unwrap_or(if vat > 0 { i64::MAX } else { i64::MIN })
}

/// Formats cents as rand for display, South African style: `R1 234,56`.
///
/// SA convention is a space as thousands separator and a comma as decimal
/// separator. Negative amounts are shown as `-R12,00`.
#[must_use]
pub fn format_rand(amount: Cents) -> String {
    let negative = amount < 0;
    let abs = amount.unsigned_abs();
    let rands = abs / 100;
    let cents = abs % 100;
    let digits = rands.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(' ');
        }
        grouped.push(ch);
    }
    format!("{}R{grouped},{cents:02}", if negative { "-" } else { "" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_half_away_from_zero() {
        assert_eq!(round_div(25, 10), 3);
        assert_eq!(round_div(24, 10), 2);
        assert_eq!(round_div(-25, 10), -3);
        assert_eq!(round_div(-24, 10), -2);
        assert_eq!(round_div(0, 10), 0);
    }

    #[test]
    fn vat_at_fifteen_percent() {
        assert_eq!(vat_on_excl(10_000, 1500), 1_500); // R100.00 -> R15.00
        assert_eq!(vat_on_excl(1, 1500), 0); // 0.15c -> 0c
        assert_eq!(vat_on_excl(3, 1500), 0); // 0.45c -> 0c
        assert_eq!(vat_on_excl(4, 1500), 1); // 0.60c -> 1c
        assert_eq!(vat_on_excl(10, 1500), 2); // 1.5c -> 2c (half up)
        assert_eq!(vat_on_excl(1_999, 1500), 300); // 299.85c -> 300c
        assert_eq!(vat_on_excl(-10, 1500), -2); // credit notes mirror invoices
    }

    #[test]
    fn zero_rated_has_no_vat() {
        assert_eq!(vat_on_excl(123_456, 0), 0);
    }

    #[test]
    fn huge_amounts_do_not_panic() {
        assert!(vat_on_excl(i64::MAX, 1500) > 0);
    }

    #[test]
    fn formats_rand_sa_style() {
        assert_eq!(format_rand(0), "R0,00");
        assert_eq!(format_rand(5), "R0,05");
        assert_eq!(format_rand(12_345), "R123,45");
        assert_eq!(format_rand(123_456), "R1 234,56");
        assert_eq!(format_rand(123_456_789), "R1 234 567,89");
        assert_eq!(format_rand(-1_200), "-R12,00");
    }
}
