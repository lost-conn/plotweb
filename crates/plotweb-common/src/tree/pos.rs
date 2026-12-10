//! Fractional positions: sibling order as string keys (phase P, slice P1).
//!
//! A key is a base-62 fraction written without its leading `0.`: `"V"` is 31/62,
//! `"V5"` is 31/62 + 5/62². Digits are `0-9A-Za-z`, which is also their ASCII order, and
//! a key never ends in `0` — so every value has exactly one spelling, and **comparing
//! two keys as strings compares them as numbers**. That is the whole trick: siblings
//! sort by `(pos, node id)` with a plain string comparison, and there is always room
//! for another key between any two different ones.
//!
//! Two siblings can share a key (two devices appending after the same chapter while
//! offline both compute the same one). The node id breaks that tie, so the order is
//! still total and the same everywhere; [`plan_order`] re-keys tied siblings when a
//! later write needs to put something between them.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

/// The digit alphabet, in ascending order (which is also ASCII order).
const DIGITS: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
const BASE: u32 = 62;
/// The largest digit's value.
const MAX_DIGIT: u8 = 61;

fn digit_char(value: u8) -> char {
    DIGITS[value as usize] as char
}

fn digit_value(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'A'..=b'Z' => Some(c - b'A' + 10),
        b'a'..=b'z' => Some(c - b'a' + 36),
        _ => None,
    }
}

/// A sibling position. Ordered as a string, which is ordered as a number — see the
/// module docs. Construct one with [`PosKey::first`], [`between`], [`before`],
/// [`after`] or [`keys_between`]; [`PosKey::parse`] accepts only well-formed keys, and
/// so does deserialisation, so a malformed key can never reach the arithmetic.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct PosKey(String);

impl PosKey {
    /// The key for the first child of an empty parent: the middle of the range, so
    /// there is equal room before and after it.
    pub fn first() -> PosKey {
        PosKey::from_digits(&[(BASE / 2) as u8])
    }

    /// A well-formed key, or `None`: non-empty, only `0-9A-Za-z`, not ending in `0`.
    pub fn parse(s: &str) -> Option<PosKey> {
        let bytes = s.as_bytes();
        if bytes.is_empty() || bytes.last() == Some(&b'0') {
            return None;
        }
        if bytes.iter().all(|&c| digit_value(c).is_some()) {
            Some(PosKey(s.to_string()))
        } else {
            None
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn digits(&self) -> Vec<u8> {
        // Well-formed by construction, so every byte is a digit.
        self.0.bytes().filter_map(digit_value).collect()
    }

    fn from_digits(digits: &[u8]) -> PosKey {
        debug_assert!(!digits.is_empty() && digits.last() != Some(&0));
        PosKey(digits.iter().map(|&d| digit_char(d)).collect())
    }
}

impl fmt::Debug for PosKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PosKey({})", self.0)
    }
}

impl fmt::Display for PosKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for PosKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        PosKey::parse(&s).ok_or_else(|| serde::de::Error::custom("malformed position key"))
    }
}

/// The midpoint-ish key strictly between `a` (as digits, `[]` meaning 0) and `b`
/// (`None` meaning 1). Requires `a < b`. Never ends in a zero digit.
fn midpoint(a: &[u8], b: Option<&[u8]>) -> Vec<u8> {
    if let Some(b) = b {
        // Skip the common prefix (`a` padded with zeros).
        let mut n = 0;
        while n < b.len() && a.get(n).copied().unwrap_or(0) == b[n] {
            n += 1;
        }
        if n > 0 {
            let mut out = b[..n].to_vec();
            let rest_a = a.get(n..).unwrap_or(&[]);
            out.extend(midpoint(rest_a, Some(&b[n..])));
            return out;
        }
    }
    let da = a.first().copied().unwrap_or(0) as u32;
    let db = b.map(|b| b[0] as u32).unwrap_or(BASE);
    if db - da > 1 {
        return vec![((da + db) / 2) as u8];
    }
    // Consecutive first digits.
    if let Some(b) = b
        && b.len() > 1
    {
        // `b`'s first digit alone is below `b` (its tail is non-zero) and above `a`.
        return vec![b[0]];
    }
    let mut out = vec![da as u8];
    out.extend(midpoint(a.get(1..).unwrap_or(&[]), None));
    out
}

/// A key strictly between `lo` and `hi` (`None` = unbounded on that side), or `None`
/// when `lo >= hi` and there is no such key.
pub fn between(lo: Option<&PosKey>, hi: Option<&PosKey>) -> Option<PosKey> {
    match (lo, hi) {
        (Some(lo), Some(hi)) if lo >= hi => None,
        (Some(lo), Some(hi)) => Some(PosKey::from_digits(&midpoint(
            &lo.digits(),
            Some(&hi.digits()),
        ))),
        (Some(lo), None) => Some(after(lo)),
        (None, Some(hi)) => Some(before(hi)),
        (None, None) => Some(PosKey::first()),
    }
}

/// A key after `key`, kept short for the common case of appending: it bumps the first
/// digit that has room, so thirty-odd appends cost no extra length.
pub fn after(key: &PosKey) -> PosKey {
    let digits = key.digits();
    match digits.iter().position(|&d| d < MAX_DIGIT) {
        Some(i) => {
            let mut out = digits[..i].to_vec();
            out.push(digits[i] + 1);
            PosKey::from_digits(&out)
        }
        None => PosKey::from_digits(&midpoint(&digits, None)),
    }
}

/// A key before `key`, the mirror of [`after`].
pub fn before(key: &PosKey) -> PosKey {
    let digits = key.digits();
    // A digit of 2 or more can drop by one and still not end the key in zero.
    match digits.iter().position(|&d| d >= 2) {
        Some(i) => {
            let mut out = digits[..i].to_vec();
            out.push(digits[i] - 1);
            PosKey::from_digits(&out)
        }
        None => PosKey::from_digits(&midpoint(&[], Some(&digits))),
    }
}

/// `n` strictly increasing keys strictly between `lo` and `hi`, spread by bisection
/// so that their length grows with `log n` rather than `n`. Empty when `lo >= hi`.
pub fn keys_between(lo: Option<&PosKey>, hi: Option<&PosKey>, n: usize) -> Vec<PosKey> {
    if let (Some(lo), Some(hi)) = (lo, hi)
        && lo >= hi
    {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(n);
    spread(lo.cloned(), hi.cloned(), n, &mut out);
    out
}

fn spread(lo: Option<PosKey>, hi: Option<PosKey>, n: usize, out: &mut Vec<PosKey>) {
    if n == 0 {
        return;
    }
    let Some(mid) = between(lo.as_ref(), hi.as_ref()) else {
        return;
    };
    let left = n / 2;
    spread(lo, Some(mid.clone()), left, out);
    out.push(mid.clone());
    spread(Some(mid), hi, n - left - 1, out);
}

/// New keys that make `items`, sorted by `(key, id)`, come out in exactly the given
/// order — touching as few of them as possible.
///
/// `items` is the wanted order. Each carries its current key, or `None` when it has
/// none worth keeping (it is new here, or arriving from another parent). The longest
/// run of existing keys that is already strictly increasing stays as it is; everything
/// else gets a fresh key in the gap between its kept neighbours. Kept keys are strictly
/// increasing, so every gap has room, and the result has no ties at all.
///
/// Returns `(index into items, new key)` for each item that needs one, in order.
pub fn plan_order<T>(items: &[(T, Option<PosKey>)]) -> Vec<(usize, PosKey)> {
    let keep = longest_increasing(items);
    let mut out = Vec::new();
    let mut lo: Option<&PosKey> = None;
    let mut run: Vec<usize> = Vec::new();
    for (i, (_, key)) in items.iter().enumerate() {
        if keep.contains(&i) {
            let hi = key.as_ref();
            let keys = keys_between(lo, hi, run.len());
            out.extend(run.drain(..).zip(keys));
            lo = hi;
        } else {
            run.push(i);
        }
    }
    let keys = keys_between(lo, None, run.len());
    out.extend(run.drain(..).zip(keys));
    out
}

/// Indices of a longest subsequence of `items` whose keys are present and strictly
/// increasing (patience sorting, deterministic: ties resolve to the earliest item).
fn longest_increasing<T>(items: &[(T, Option<PosKey>)]) -> std::collections::BTreeSet<usize> {
    // tails[k] = index of the smallest-keyed item ending an increasing run of length k+1.
    let mut tails: Vec<usize> = Vec::new();
    let mut prev: Vec<Option<usize>> = vec![None; items.len()];
    for (i, (_, key)) in items.iter().enumerate() {
        let Some(key) = key else { continue };
        // First tail whose key is >= this key (strictly increasing runs).
        let at = tails.partition_point(|&t| items[t].1.as_ref().is_some_and(|k| k < key));
        if at > 0 {
            prev[i] = Some(tails[at - 1]);
        }
        if at == tails.len() {
            tails.push(i);
        } else {
            tails[at] = i;
        }
    }
    let mut keep = std::collections::BTreeSet::new();
    let mut at = tails.last().copied();
    while let Some(i) = at {
        keep.insert(i);
        at = prev[i];
    }
    keep
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(s: &str) -> PosKey {
        PosKey::parse(s).unwrap()
    }

    #[test]
    fn keys_compare_as_numbers() {
        assert!(key("V") < key("V1"));
        assert!(key("V1") < key("W"));
        assert!(key("9") < key("A"));
        assert!(key("Z") < key("a"));
    }

    #[test]
    fn malformed_keys_are_refused() {
        for bad in ["", "V0", "V-", "é"] {
            assert!(PosKey::parse(bad).is_none(), "{bad:?}");
        }
        assert!(serde_json::from_str::<PosKey>("\"V0\"").is_err());
        assert_eq!(serde_json::from_str::<PosKey>("\"V1\"").unwrap(), key("V1"));
    }

    #[test]
    fn between_is_strictly_between() {
        let cases = [
            ("1", "2"),
            ("V", "W"),
            ("V", "V1"),
            ("01", "1"),
            ("z", "zz"),
            ("1", "z"),
        ];
        for (lo, hi) in cases {
            let k = between(Some(&key(lo)), Some(&key(hi))).unwrap();
            assert!(key(lo) < k && k < key(hi), "{lo} < {k} < {hi}");
        }
        assert_eq!(between(Some(&key("V")), Some(&key("V"))), None);
        assert_eq!(between(Some(&key("W")), Some(&key("V"))), None);
    }

    #[test]
    fn appending_stays_short() {
        let mut k = PosKey::first();
        for _ in 0..300 {
            let next = after(&k);
            assert!(next > k);
            k = next;
        }
        assert!(k.as_str().len() <= 12, "{k}");
        let mut k = PosKey::first();
        for _ in 0..300 {
            let next = before(&k);
            assert!(next < k);
            k = next;
        }
        assert!(k.as_str().len() <= 12, "{k}");
    }

    #[test]
    fn spread_keys_are_ordered_and_short() {
        let keys = keys_between(None, None, 500);
        assert_eq!(keys.len(), 500);
        assert!(keys.windows(2).all(|w| w[0] < w[1]));
        assert!(keys.iter().all(|k| k.as_str().len() <= 3), "{keys:?}");
    }

    #[test]
    fn plan_order_keeps_what_is_already_in_order() {
        let items = vec![
            ("c", Some(key("X"))),
            ("a", Some(key("V"))),
            ("b", Some(key("W"))),
            ("d", Some(key("Y"))),
        ];
        let plan = plan_order(&items);
        assert_eq!(plan.len(), 1, "only c moves: {plan:?}");
        assert_eq!(plan[0].0, 0);
        assert!(plan[0].1 < key("V"));
    }

    #[test]
    fn plan_order_separates_tied_keys() {
        let items = vec![("a", Some(key("V"))), ("new", None), ("b", Some(key("V")))];
        let plan = plan_order(&items);
        let mut keys: Vec<PosKey> = items
            .iter()
            .map(|(_, k)| k.clone().unwrap_or_else(PosKey::first))
            .collect();
        for (i, k) in plan {
            keys[i] = k;
        }
        assert!(keys.windows(2).all(|w| w[0] < w[1]), "{keys:?}");
    }
}
