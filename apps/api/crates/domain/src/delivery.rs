//! Delivery-day logic.
//!
//! Each route delivers on some weekdays. Each route day has a cut-off time on
//! the **previous calendar day**: route day Tuesday with cut-off 14:00 means
//! "order by Monday 14:00 for Tuesday delivery". Dates in `closed_dates`
//! (public holidays) are skipped. Times are local (Africa/Johannesburg).

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Weekday};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteDay {
    pub weekday: Weekday,
    pub cut_off: NaiveTime,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum DeliveryError {
    #[error("this route has no delivery days")]
    NoRouteDays,
    #[error("no delivery day in the next {0} days")]
    NoneWithinHorizon(i64),
}

pub const HORIZON_DAYS: i64 = 28;

/// The earliest delivery date for an order placed at `now_local`.
///
/// # Errors
/// The route has no days, or every candidate in the horizon is closed.
pub fn next_delivery_date(
    route_days: &[RouteDay],
    now_local: NaiveDateTime,
    closed_dates: &[NaiveDate],
) -> Result<NaiveDate, DeliveryError> {
    if route_days.is_empty() {
        return Err(DeliveryError::NoRouteDays);
    }
    let today = now_local.date();
    for offset in 1..=HORIZON_DAYS {
        let candidate = today + Duration::days(offset);
        if closed_dates.contains(&candidate) {
            continue;
        }
        let deadline = candidate - Duration::days(1);
        if route_days.iter().any(|rd| {
            rd.weekday == candidate.weekday() && now_local <= deadline.and_time(rd.cut_off)
        }) {
            return Ok(candidate);
        }
    }
    Err(DeliveryError::NoneWithinHorizon(HORIZON_DAYS))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(h: u32, m: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(h, m, 0).unwrap()
    }
    fn d(y: i32, mo: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, mo, day).unwrap()
    }
    // 2026-12-14 is a Monday.
    fn tue_thu() -> Vec<RouteDay> {
        vec![
            RouteDay {
                weekday: Weekday::Tue,
                cut_off: t(14, 0),
            },
            RouteDay {
                weekday: Weekday::Thu,
                cut_off: t(14, 0),
            },
        ]
    }

    #[test]
    fn before_and_at_cut_off_gets_next_day() {
        assert_eq!(
            next_delivery_date(&tue_thu(), d(2026, 12, 14).and_time(t(13, 59)), &[]),
            Ok(d(2026, 12, 15))
        );
        assert_eq!(
            next_delivery_date(&tue_thu(), d(2026, 12, 14).and_time(t(14, 0)), &[]),
            Ok(d(2026, 12, 15))
        );
    }

    #[test]
    fn after_cut_off_rolls_to_next_route_day() {
        assert_eq!(
            next_delivery_date(&tue_thu(), d(2026, 12, 14).and_time(t(14, 1)), &[]),
            Ok(d(2026, 12, 17))
        );
    }

    #[test]
    fn same_day_is_never_offered() {
        assert_eq!(
            next_delivery_date(&tue_thu(), d(2026, 12, 15).and_time(t(6, 0)), &[]),
            Ok(d(2026, 12, 17))
        );
    }

    #[test]
    fn skips_closed_dates_and_wraps_weeks() {
        let now = d(2026, 12, 24).and_time(t(9, 0));
        assert_eq!(
            next_delivery_date(&tue_thu(), now, &[d(2026, 12, 29)]),
            Ok(d(2026, 12, 31))
        );
        assert_eq!(
            next_delivery_date(&tue_thu(), d(2026, 12, 18).and_time(t(10, 0)), &[]),
            Ok(d(2026, 12, 22))
        );
    }

    #[test]
    fn errors() {
        let now = d(2026, 12, 14).and_time(t(9, 0));
        assert_eq!(
            next_delivery_date(&[], now, &[]),
            Err(DeliveryError::NoRouteDays)
        );
        let route = [RouteDay {
            weekday: Weekday::Mon,
            cut_off: t(12, 0),
        }];
        let mondays: Vec<NaiveDate> = (0..10)
            .map(|i| d(2026, 12, 21) + Duration::days(7 * i))
            .collect();
        assert_eq!(
            next_delivery_date(&route, now, &mondays),
            Err(DeliveryError::NoneWithinHorizon(HORIZON_DAYS))
        );
    }
}
