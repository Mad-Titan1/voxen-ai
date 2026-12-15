//! Normalises what speech-to-text heard into the form our spoken names use,
//! e.g. "2L Coke" -> "two litre coke", "Iwisa 12.5kg" -> "iwisa twelve and a half kilo".

use crate::speak::number_words_en;

fn unit_word(u: &str) -> Option<&'static str> {
    Some(match u {
        "l" | "lt" | "ltr" | "litre" | "litres" | "liter" | "liters" => "litre",
        "ml" | "millilitre" | "millilitres" => "ml",
        "kg" | "kgs" | "kilo" | "kilos" | "kilogram" | "kilograms" => "kilo",
        "g" | "gr" | "gram" | "grams" => "gram",
        _ => return None,
    })
}

fn number_words(token: &str) -> Option<String> {
    if let Ok(n) = token.parse::<u64>() {
        return Some(number_words_en(n));
    }
    let (whole, frac) = token.split_once(['.', ','])?;
    let w: u64 = whole.parse().ok()?;
    match frac {
        "5" => Some(format!("{} and a half", number_words_en(w))),
        "0" | "00" => Some(number_words_en(w)),
        _ => None,
    }
}

/// Lower-cases, splits "2l" into "2 l", turns numbers into words and units into
/// the words used in spoken names. Unknown words pass through unchanged.
#[must_use]
pub fn normalize_query(raw: &str) -> String {
    let lower = raw.to_lowercase();
    let mut tokens: Vec<String> = Vec::new();
    for word in lower
        .split(|c: char| c.is_whitespace() || c == '-')
        .filter(|w| !w.is_empty())
    {
        let word = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '.' && c != ',');
        let word = word.trim_end_matches(['.', ',']);
        if word.is_empty() {
            continue;
        }
        // Split a leading number from a trailing unit: "2l", "12.5kg", "500ml".
        let split = word.find(|c: char| c.is_ascii_alphabetic()).filter(|&i| {
            i > 0
                && word[..i]
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == '.' || c == ',')
        });
        let parts: Vec<&str> = match split {
            Some(i) => vec![&word[..i], &word[i..]],
            None => vec![word],
        };
        for p in parts {
            if let Some(words) = number_words(p) {
                tokens.push(words);
            } else if let Some(u) = unit_word(p) {
                tokens.push(u.to_string());
            } else {
                tokens.push(p.to_string());
            }
        }
    }
    tokens.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_units() {
        assert_eq!(normalize_query("2L Coke"), "two litre coke");
        assert_eq!(normalize_query("Coke 2 litres"), "coke two litre");
        assert_eq!(
            normalize_query("Iwisa 12.5kg"),
            "iwisa twelve and a half kilo"
        );
        assert_eq!(
            normalize_query("sunlight 750ml"),
            "sunlight seven hundred and fifty ml"
        );
        assert_eq!(normalize_query("10 kg white star"), "ten kilo white star");
    }

    #[test]
    fn leaves_words_and_codes_alone() {
        assert_eq!(
            normalize_query("the green Handy Andy"),
            "the green handy andy"
        );
        assert_eq!(normalize_query("MZ1005"), "mz1005");
        assert_eq!(normalize_query("  coke,  please. "), "coke please");
    }
}
