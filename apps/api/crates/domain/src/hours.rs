//! Business hours: decides between transferring a caller to a person (open)
//! and taking a message for a callback (closed).

use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Weekday};
use serde::{Deserialize, Serialize};

/// Opening hours as stored in supplier settings:
/// `{"mon_fri": ["07:00","17:00"], "sat": ["08:00","13:00"], "sun": null}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusinessHours {
    pub mon_fri: Option<(NaiveTime, NaiveTime)>,
    pub sat: Option<(NaiveTime, NaiveTime)>,
    pub sun: Option<(NaiveTime, NaiveTime)>,
}

impl BusinessHours {
    /// Open at `now_local`? Closed on any date in `closed_dates`.
    #[must_use]
    pub fn is_open(&self, now_local: NaiveDateTime, closed_dates: &[NaiveDate]) -> bool {
        if closed_dates.contains(&now_local.date()) {
            return false;
        }
        let window = match now_local.weekday() {
            Weekday::Sat => self.sat,
            Weekday::Sun => self.sun,
            _ => self.mon_fri,
        };
        window.is_some_and(|(open, close)| now_local.time() >= open && now_local.time() < close)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(h: u32, m: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(h, m, 0).unwrap()
    }

    fn hours() -> BusinessHours {
        BusinessHours {
            mon_fri: Some((t(7, 0), t(17, 0))),
            sat: Some((t(8, 0), t(13, 0))),
            sun: None,
        }
    }

    #[test]
    fn weekdays_saturday_sunday() {
        let mon = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        assert!(hours().is_open(mon.and_time(t(7, 0)), &[]));
        assert!(!hours().is_open(mon.and_time(t(17, 0)), &[]));
        assert!(!hours().is_open(mon.and_time(t(6, 59)), &[]));
        let sat = NaiveDate::from_ymd_opt(2026, 12, 19).unwrap();
        assert!(hours().is_open(sat.and_time(t(12, 0)), &[]));
        assert!(!hours().is_open(sat.and_time(t(14, 0)), &[]));
        let sun = NaiveDate::from_ymd_opt(2026, 12, 20).unwrap();
        assert!(!hours().is_open(sun.and_time(t(10, 0)), &[]));
    }

    #[test]
    fn public_holiday_is_closed() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap(); // Day of Reconciliation, a Wednesday
        assert!(!hours().is_open(day.and_time(t(10, 0)), &[day]));
    }

    #[test]
    fn parses_settings_json() {
        let h: BusinessHours = serde_json::from_str(
            r#"{"mon_fri": ["07:00:00","17:00:00"], "sat": null, "sun": null}"#,
        )
        .unwrap();
        assert_eq!(h.mon_fri, Some((t(7, 0), t(17, 0))));
    }
}
