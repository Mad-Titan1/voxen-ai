//! Speakable money strings, so text-to-speech never has to guess how to read
//! "R1 234,56". The voice agent reads these strings as they are.

use crate::money::Cents;

const ONES: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
const TENS: [&str; 10] = [
    "", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];

fn below_hundred(n: u64) -> String {
    let n = usize::try_from(n).unwrap_or(0);
    if n < 20 {
        return ONES[n].to_string();
    }
    let (t, o) = (n / 10, n % 10);
    if o == 0 {
        TENS[t].to_string()
    } else {
        format!("{}-{}", TENS[t], ONES[o])
    }
}

fn below_thousand(n: u64) -> String {
    let (h, rest) = (n / 100, n % 100);
    match (h, rest) {
        (0, r) => below_hundred(r),
        (h, 0) => format!("{} hundred", below_hundred(h)),
        (h, r) => format!("{} hundred and {}", below_hundred(h), below_hundred(r)),
    }
}

/// English words for a whole number, British/South African style ("one hundred and five").
#[must_use]
pub fn number_words_en(n: u64) -> String {
    if n == 0 {
        return "zero".into();
    }
    let scales = [
        (1_000_000_000, "billion"),
        (1_000_000, "million"),
        (1_000, "thousand"),
    ];
    let mut parts = Vec::new();
    let mut rest = n;
    for (size, name) in scales {
        if rest >= size {
            parts.push(format!("{} {name}", number_words_en(rest / size)));
            rest %= size;
        }
    }
    if rest > 0 {
        if !parts.is_empty() && rest < 100 {
            parts.push(format!("and {}", below_hundred(rest)));
        } else {
            parts.push(below_thousand(rest));
        }
    }
    parts.join(" ")
}

/// "four hundred and nineteen rand seventy-three", "one rand", "fifty cents".
#[must_use]
pub fn speak_rand_en(amount: Cents) -> String {
    let negative = amount < 0;
    let abs = amount.unsigned_abs();
    let (rands, cents) = (abs / 100, abs % 100);
    let mut s = match (rands, cents) {
        (0, 0) => "zero rand".to_string(),
        (0, c) => format!("{} cents", number_words_en(c)),
        (r, 0) => format!("{} rand", number_words_en(r)),
        (r, c) => format!("{} rand {}", number_words_en(r), number_words_en(c)),
    };
    if negative {
        s = format!("minus {s}");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(number_words_en(7), "seven");
        assert_eq!(number_words_en(42), "forty-two");
        assert_eq!(number_words_en(105), "one hundred and five");
        assert_eq!(number_words_en(1_005), "one thousand and five");
        assert_eq!(
            number_words_en(1_234),
            "one thousand two hundred and thirty-four"
        );
        assert_eq!(number_words_en(2_000_000), "two million");
    }

    #[test]
    fn rand_amounts() {
        assert_eq!(
            speak_rand_en(41_973),
            "four hundred and nineteen rand seventy-three"
        );
        assert_eq!(speak_rand_en(100), "one rand");
        assert_eq!(speak_rand_en(50), "fifty cents");
        assert_eq!(speak_rand_en(0), "zero rand");
        assert_eq!(
            speak_rand_en(123_400),
            "one thousand two hundred and thirty-four rand"
        );
    }
}
