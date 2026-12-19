//! Rank only names from the action connector. Scoring never changes a wire
//! ID, grant, command, message, or the recheck performed at confirmation.
use super::Problem;
use std::collections::HashMap;

// English dictation often separates initials and numbers ("E S P thirty
// two"). Keep the digits as an independent constraint on approximate matches.
fn compact(s: &str) -> String {
    const SMALL: [&str; 20] = [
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
    const TENS: [&str; 8] = [
        "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    let mut result = String::new();
    let mut words = s.split_whitespace().peekable();
    while let Some(word) = words.next() {
        if let Some(i) = SMALL.iter().position(|w| *w == word) {
            result.push_str(&i.to_string());
        } else if let Some(i) = TENS.iter().position(|w| *w == word) {
            let units = words
                .peek()
                .and_then(|next| SMALL[..10].iter().position(|w| w == next));
            if units.is_some() {
                words.next();
            }
            result.push_str(&((i + 2) * 10 + units.unwrap_or_default()).to_string());
        } else {
            result.push_str(word);
        }
    }
    result
}

pub(super) fn key(label: &str) -> String {
    label
        .to_lowercase()
        .replace(['-', '_', ',', '/', '.'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) struct Query {
    words: String,
    compact: String,
}

impl Query {
    pub fn new(name: &str) -> Result<Self, Problem> {
        if name.len() > 320 || !super::readable(name) {
            return Err(Problem::Invalid);
        }
        let words = key(name);
        let compact = compact(&words);
        if compact.is_empty() {
            return Err(Problem::Invalid);
        }
        Ok(Self { words, compact })
    }

    // Lower is better. Literal labels beat spoken equivalents, which beat
    // approximate matches. Avoid guessing tiny labels or changing numbers.
    pub fn score(&self, label: &str) -> Option<usize> {
        let words = key(label);
        if self.words == words {
            return Some(0);
        }
        let other = compact(&words);
        if self.compact == other {
            return Some(1);
        }
        let a = self.compact.chars().count();
        let b = other.chars().count();
        if a.min(b) < 4
            || a.abs_diff(b) * 4 > a.max(b)
            || !self
                .compact
                .bytes()
                .filter(u8::is_ascii_digit)
                .eq(other.bytes().filter(u8::is_ascii_digit))
        {
            return None;
        }
        let edits = strsim::osa_distance(&self.compact, &other);
        (edits * 4 <= a.max(b)).then_some(2 + 100 * edits / a.max(b))
    }
}

// Input has one score per distinct destination, including busy sessions.
// A near tie cannot be resolved by iteration order or readiness.
pub(super) fn choose<T>(
    matches: impl Iterator<Item = (T, usize)>,
    missing: Problem,
) -> Result<(T, bool), Problem> {
    let mut ranked: Vec<_> = matches.collect();
    ranked.sort_unstable_by_key(|(_, score)| *score);
    let Some((_, best)) = ranked.first() else {
        return Err(missing);
    };
    let margin = if *best >= 2 { 5 } else { 0 };
    if ranked
        .get(1)
        .is_some_and(|(_, next)| *next <= best + margin)
    {
        return Err(Problem::Ambiguous);
    }
    let (item, score) = ranked.swap_remove(0);
    Ok((item, score >= 2))
}

pub(super) fn host<'a>(
    name: &str,
    routes: impl Iterator<Item = (&'a str, &'a str)>,
) -> Result<(&'a str, bool), Problem> {
    if name.len() > 128
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" ._-".contains(&b))
    {
        return Err(Problem::Host);
    }
    let query = Query::new(name)?;
    // A misheard final digit needs the whole preceding name to agree.
    let alternate = query.words.rsplit_once(' ').and_then(|(base, word)| {
        let digit = match word {
            "won" | "fun" | "fund" => '1',
            "too" => '2',
            "tree" => '3',
            "fore" => '4',
            "ate" => '8',
            _ => return None,
        };
        Some(format!("{}{digit}", compact(base)))
    });
    let mut scores = HashMap::new();
    for (alias, host) in routes {
        if name.eq_ignore_ascii_case(alias) {
            return Ok((host, false));
        }
        let score = query.score(alias).or_else(|| {
            alternate
                .as_ref()
                .filter(|s| **s == compact(&key(alias)))
                .map(|s| 2 + 100 / s.len())
        });
        if let Some(cost) = score {
            let best = scores.entry(host).or_insert(cost);
            *best = cost.min(*best);
        }
    }
    choose(scores.into_iter(), Problem::Host).map_err(|e| match e {
        Problem::Ambiguous => Problem::AmbiguousHost,
        _ => e,
    })
}
