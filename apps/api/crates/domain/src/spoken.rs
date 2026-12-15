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

fn digit_word(w: &str) -> Option<char> {
    Some(match w {
        "zero" | "oh" | "o" | "nought" => '0',
        "one" => '1',
        "two" | "to" | "too" => '2',
        "three" => '3',
        "four" | "for" => '4',
        "five" => '5',
        "six" => '6',
        "seven" => '7',
        "eight" => '8',
        "nine" => '9',
        _ => return None,
    })
}

fn letter_word(w: &str) -> Option<char> {
    let mut chars = w.chars();
    if let (Some(c), None) = (chars.next(), chars.next())
        && c.is_ascii_alphabetic()
    {
        return Some(c);
    }
    Some(match w {
        "ay" => 'a',
        "bee" => 'b',
        "cee" | "see" => 'c',
        "dee" => 'd',
        "ef" | "eff" => 'f',
        "gee" => 'g',
        "aitch" | "haitch" => 'h',
        "jay" => 'j',
        "kay" => 'k',
        "el" | "ell" => 'l',
        "em" => 'm',
        "en" => 'n',
        "pee" => 'p',
        "cue" | "queue" => 'q',
        "ar" => 'r',
        "es" | "ess" => 's',
        "tee" => 't',
        "you" => 'u',
        "vee" => 'v',
        "ex" => 'x',
        "why" => 'y',
        "zed" | "zee" => 'z',
        _ => return None,
    })
}

/// Turns a product code spelled out loud into the code itself, e.g.
/// "M Z one double oh five" -> "mz1005", "mz 1005" -> "mz1005".
/// Returns `None` unless the whole phrase reads as a code with at least one digit.
#[must_use]
pub fn spoken_code(raw: &str) -> Option<String> {
    let lower = raw.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| c.is_whitespace() || c == '-' || c == ',' || c == '.')
        .filter(|w| !w.is_empty())
        .collect();
    let mut out = String::new();
    let mut i = 0;
    while i < words.len() {
        let w = words[i];
        let (times, w) = match w {
            "double" => (2, words.get(i + 1).copied()?),
            "triple" => (3, words.get(i + 1).copied()?),
            _ => (1, w),
        };
        if times > 1 {
            i += 1;
        }
        let piece: String = if w.chars().all(|c| c.is_ascii_alphanumeric())
            && w.chars().any(|c| c.is_ascii_digit())
        {
            w.to_string()
        } else if let Some(d) = digit_word(w) {
            d.to_string()
        } else if out.chars().all(|c| c.is_ascii_alphabetic())
            && let Some(l) = letter_word(w)
        {
            // Letters only make sense before the digits start ("MZ 1005").
            l.to_string()
        } else if out.is_empty() && w.len() <= 3 && w.chars().all(|c| c.is_ascii_alphabetic()) {
            // A short prefix said as one word: "mz 1005".
            w.to_string()
        } else {
            return None;
        };
        for _ in 0..times {
            out.push_str(&piece);
        }
        i += 1;
    }
    (out.chars().any(|c| c.is_ascii_digit()) && out.len() >= 3).then_some(out)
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

    #[test]
    fn codes_spelled_out() {
        assert_eq!(
            spoken_code("M Z one double oh five").as_deref(),
            Some("mz1005")
        );
        assert_eq!(spoken_code("mz 1005").as_deref(), Some("mz1005"));
        assert_eq!(
            spoken_code("em zed one zero zero five").as_deref(),
            Some("mz1005")
        );
        assert_eq!(spoken_code("MZ1005").as_deref(), Some("mz1005"));
        assert_eq!(spoken_code("coke two litre"), None);
        assert_eq!(spoken_code("two"), None);
    }
}
