//! Credit control. Account customers over their limit or with overdue
//! amounts get their order taken but put `on_hold` for the accounts team.
//! Cash-on-delivery customers pay by link, so no credit check applies.

use serde::{Deserialize, Serialize};

use crate::money::Cents;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaymentType {
    Account,
    Cod,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreditPosition {
    pub payment_type: PaymentType,
    pub credit_limit_cents: Cents,
    /// Current outstanding balance before this order.
    pub balance_cents: Cents,
    /// Part of the balance that is past its due date.
    pub overdue_cents: Cents,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CreditHoldReason {
    Overdue,
    OverLimit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum CreditDecision {
    Approved,
    Hold {
        reason: CreditHoldReason,
        available_cents: Cents,
    },
}

/// Decides whether an order can go straight through. Overdue is checked first.
#[must_use]
pub fn check_credit(position: CreditPosition, order_total_incl_vat_cents: Cents) -> CreditDecision {
    if position.payment_type == PaymentType::Cod {
        return CreditDecision::Approved;
    }
    let available = position
        .credit_limit_cents
        .saturating_sub(position.balance_cents);
    if position.overdue_cents > 0 {
        return CreditDecision::Hold {
            reason: CreditHoldReason::Overdue,
            available_cents: available,
        };
    }
    if order_total_incl_vat_cents > available {
        return CreditDecision::Hold {
            reason: CreditHoldReason::OverLimit,
            available_cents: available,
        };
    }
    CreditDecision::Approved
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(limit: Cents, balance: Cents, overdue: Cents) -> CreditPosition {
        CreditPosition {
            payment_type: PaymentType::Account,
            credit_limit_cents: limit,
            balance_cents: balance,
            overdue_cents: overdue,
        }
    }

    #[test]
    fn within_limit_is_approved() {
        assert_eq!(
            check_credit(account(1_000_000, 400_000, 0), 600_000),
            CreditDecision::Approved
        );
    }

    #[test]
    fn over_limit_is_held() {
        assert_eq!(
            check_credit(account(1_000_000, 400_000, 0), 600_001),
            CreditDecision::Hold {
                reason: CreditHoldReason::OverLimit,
                available_cents: 600_000
            }
        );
    }

    #[test]
    fn overdue_is_held_even_if_order_is_small() {
        assert_eq!(
            check_credit(account(1_000_000, 100_000, 1), 100),
            CreditDecision::Hold {
                reason: CreditHoldReason::Overdue,
                available_cents: 900_000
            }
        );
    }

    #[test]
    fn cod_is_always_approved() {
        let cod = CreditPosition {
            payment_type: PaymentType::Cod,
            credit_limit_cents: 0,
            balance_cents: 0,
            overdue_cents: 500,
        };
        assert_eq!(check_credit(cod, 99_999_999), CreditDecision::Approved);
    }
}
