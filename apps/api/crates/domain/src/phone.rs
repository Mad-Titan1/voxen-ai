//! South African phone numbers to E.164 (+27...).

/// "082 123 4567", "0821234567", "27821234567", "+27 82 123 4567" -> "+27821234567".
/// Other countries pass through if they already start with '+'. `None` if it
/// doesn't look like a phone number.
#[must_use]
pub fn normalize_phone(raw: &str) -> Option<String> {
    let plus = raw.trim_start().starts_with('+');
    let digits: String = raw.chars().filter(char::is_ascii_digit).collect();
    let e164 = if plus {
        format!("+{digits}")
    } else if digits.len() == 10 && digits.starts_with('0') {
        format!("+27{}", &digits[1..])
    } else if digits.len() == 11 && digits.starts_with("27") {
        format!("+{digits}")
    } else {
        return None;
    };
    let n = e164.len() - 1;
    if !(8..=15).contains(&n) || (e164.starts_with("+27") && n != 11) {
        return None;
    }
    Some(e164)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        for raw in [
            "082 123 4567",
            "0821234567",
            "27821234567",
            "+27 82 123 4567",
            "(082) 123-4567",
        ] {
            assert_eq!(
                normalize_phone(raw).as_deref(),
                Some("+27821234567"),
                "{raw}"
            );
        }
        assert_eq!(
            normalize_phone("+44 20 7946 0958").as_deref(),
            Some("+442079460958")
        );
        assert_eq!(normalize_phone("12345"), None);
        assert_eq!(normalize_phone("+27 82 123"), None);
        assert_eq!(normalize_phone("hello"), None);
    }
}
