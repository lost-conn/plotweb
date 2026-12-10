//! Fractional positions: sibling order as string keys (phase P, slice P1).
//!
//! A key is a base-62 fraction written without its leading `0.`: `"V"` is 31/62,
//! `"V5"` is 31/62 + 5/62². Digits are `0-9A-Za-z`, which is also their ASCII order, and
//! a key never ends in `0` — so every value has exactly one spelling, and **comparing
//! two keys as strings compares them as numbers**. That is the whole trick: siblings
//! sort by `(pos, node id)` with a plain string comparison, and there is always room
//! for another key between any two different ones.
//!
//! # The grammar is frozen
//!
//! This grammar is part of the project document's format (client schema 2): alphabet
//! `0-9A-Za-z` in that order, no trailing `0`, at most [`MAX_KEY_LEN`] characters,
//! compared as byte strings. Every replica must read every key the same way, so none of
//! it may change without a schema bump. A key outside it is unreadable
//! ([`PosKey::parse`] refuses it), which makes its whole `loc` unreadable — see
//! `Recovery::UnreadableLocation`.
//!
//! # Keys a device writes are unique: the salt
//!
//! Two devices appending after the same chapter while offline would compute the same
//! midpoint. So every key a device *writes* ends in a [`Salt`] taken from its actor id:
//! [`between_unique`] finds a midpoint that no extension can push out of the gap, then
//! appends the salt. Two devices never share a salt (to 48 bits), so concurrent inserts
//! never tie, and nothing ever has to re-key a neighbour to make room: a write to a
//! node's position happens only because that node was moved.
//!
//! The unsalted [`between`] and [`keys_between`] remain for a document's *first*
//! layout (a migration), which has exactly one writer and must be deterministic.
//!
//! A tie can still be read (a hand-edited document, or two salts that collide): the
//! node id breaks it, so the order is still total and the same everywhere.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

/// The digit alphabet, in ascending order (which is also ASCII order).
const DIGITS: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
const BASE: u32 = 62;
/// The largest digit's value.
const MAX_DIGIT: u8 = 61;

/// The longest key anyone may write or read. Longer is unreadable: it bounds the work a
/// hostile key can cause. Ordinary use never comes near it — keys grow by about one
/// character per six inserts at *exactly the same spot*, and appending costs nothing.
pub const MAX_KEY_LEN: usize = 256;

/// Characters of a writer's actor id a [`Salt`] keeps (48 bits as hex).
pub const SALT_LEN: usize = 12;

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
/// module docs. Construct one with [`PosKey::first`], [`between_unique`] or the other
/// generators; [`PosKey::parse`] accepts only well-formed keys, and so does
/// deserialisation, so a malformed key can never reach the arithmetic.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct PosKey(String);

impl PosKey {
    /// The key for the first child of an empty parent: the middle of the range, so
    /// there is equal room before and after it.
    pub fn first() -> PosKey {
        PosKey::from_digits(&[(BASE / 2) as u8])
    }

    /// A well-formed key, or `None`: 1 to [`MAX_KEY_LEN`] characters, only `0-9A-Za-z`,
    /// not ending in `0`.
    pub fn parse(s: &str) -> Option<PosKey> {
        let bytes = s.as_bytes();
        if bytes.is_empty() || bytes.len() > MAX_KEY_LEN || bytes.last() == Some(&b'0') {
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

    /// Whether every extension of `self` is still below `hi` (`self` is not a prefix
    /// of it). Only then can a salt be appended without leaving the gap.
    fn clear_of(&self, hi: Option<&PosKey>) -> bool {
        hi.is_none_or(|hi| !hi.0.starts_with(&self.0))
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

/// The tail every key a writer generates ends in, from its actor id: the first
/// [`SALT_LEN`] alphanumeric characters (an Automerge actor's hex is already in the
/// alphabet), trailing zeros dropped so a key can end in it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Salt(Vec<u8>);

impl Salt {
    pub fn from_actor(actor: &str) -> Salt {
        let mut digits: Vec<u8> = actor
            .bytes()
            .filter_map(digit_value)
            .take(SALT_LEN)
            .collect();
        while digits.last() == Some(&0) {
            digits.pop();
        }
        if digits.is_empty() {
            digits.push(1);
        }
        Salt(digits)
    }
}

/// The midpoint-ish key strictly between `a` (as digits, `[]` meaning 0) and `b`
/// (`None` meaning 1). Requires `a < b`. Never ends in a zero digit. Iterative, so a
/// long key costs time linear in its length and no stack.
fn midpoint(a: &[u8], b: Option<&[u8]>) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut a, mut b) = (a, b);
    loop {
        if let Some(bb) = b {
            // Skip the common prefix (`a` padded with zeros).
            let mut n = 0;
            while n < bb.len() && a.get(n).copied().unwrap_or(0) == bb[n] {
                n += 1;
            }
            if n > 0 {
                out.extend_from_slice(&bb[..n]);
                a = a.get(n..).unwrap_or(&[]);
                // `a < b` means `b` cannot run out here; if it somehow did, the rest
                // is unbounded above.
                b = (n < bb.len()).then(|| &bb[n..]);
                continue;
            }
        }
        let da = a.first().copied().unwrap_or(0) as u32;
        let db = b.map(|b| b[0] as u32).unwrap_or(BASE);
        if db > da + 1 {
            out.push(((da + db) / 2) as u8);
            return out;
        }
        // Consecutive first digits.
        if let Some(bb) = b
            && bb.len() > 1
        {
            // `b`'s first digit alone is below `b` (its tail is non-zero) and above `a`.
            out.push(bb[0]);
            return out;
        }
        out.push(da as u8);
        a = a.get(1..).unwrap_or(&[]);
        b = None;
    }
}

/// A key strictly between `lo` and `hi` (`None` = unbounded on that side), or `None`
/// when `lo >= hi` and there is no such key. Unsalted: for a first layout only; a
/// device's own writes use [`between_unique`].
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

/// A key strictly between `lo` and `hi` that ends in `salt`, so no other writer can
/// produce it. `None` when there is no gap (`lo >= hi`) or the key would be longer than
/// [`MAX_KEY_LEN`].
pub fn between_unique(lo: Option<&PosKey>, hi: Option<&PosKey>, salt: &Salt) -> Option<PosKey> {
    let mut base = between(lo, hi)?;
    // Narrow until no extension of `base` can reach `hi`. Each round lengthens `base`
    // by at least one digit and stays below `hi`, so it ends within `hi`'s length.
    while !base.clear_of(hi) {
        base = between(Some(&base), hi)?;
    }
    if base.0.len() + salt.0.len() > MAX_KEY_LEN {
        return None;
    }
    let mut digits = base.digits();
    digits.extend_from_slice(&salt.0);
    Some(PosKey::from_digits(&digits))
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
/// Unsalted: for a first layout only.
pub fn keys_between(lo: Option<&PosKey>, hi: Option<&PosKey>, n: usize) -> Vec<PosKey> {
    spread(lo, hi, n, between)
}

/// [`keys_between`] for a device's own writes: every key ends in `salt`. Shorter than
/// `n` only when the keys would pass [`MAX_KEY_LEN`].
pub fn keys_between_unique(
    lo: Option<&PosKey>,
    hi: Option<&PosKey>,
    n: usize,
    salt: &Salt,
) -> Vec<PosKey> {
    spread(lo, hi, n, |lo, hi| between_unique(lo, hi, salt))
}

/// Bisection, iteratively: an explicit stack in place of recursion, `O(log n)` deep.
fn spread(
    lo: Option<&PosKey>,
    hi: Option<&PosKey>,
    n: usize,
    key: impl Fn(Option<&PosKey>, Option<&PosKey>) -> Option<PosKey>,
) -> Vec<PosKey> {
    enum Task {
        Range(Option<PosKey>, Option<PosKey>, usize),
        Emit(PosKey),
    }
    if let (Some(lo), Some(hi)) = (lo, hi)
        && lo >= hi
    {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(n);
    let mut stack = vec![Task::Range(lo.cloned(), hi.cloned(), n)];
    while let Some(task) = stack.pop() {
        match task {
            Task::Emit(k) => out.push(k),
            Task::Range(_, _, 0) => {}
            Task::Range(lo, hi, n) => {
                let Some(mid) = key(lo.as_ref(), hi.as_ref()) else {
                    continue;
                };
                let left = n / 2;
                stack.push(Task::Range(Some(mid.clone()), hi, n - left - 1));
                stack.push(Task::Emit(mid.clone()));
                stack.push(Task::Range(lo, Some(mid), left));
            }
        }
    }
    out
}

/// New keys that make `items`, sorted by `(key, id)`, come out in exactly the given
/// order — touching as few of them as possible.
///
/// `items` is the wanted order of **one parent's** children. Each carries its current
/// key, or `None` when it has none worth keeping (it is new here, or arriving from
/// another parent). The longest run of existing keys that is already strictly
/// increasing stays as it is; everything else gets a fresh salted key in the gap
/// between its kept neighbours. Kept keys are strictly increasing, so every gap has
/// room, and the result has no ties at all. A node that keeps its key is not written;
/// one that gets a key is written by the caller with *this* parent — so a plan can
/// only ever reorder within the list or bring a node into it, never send a neighbour
/// somewhere else.
///
/// Returns `(index into items, new key)` for each item that needs one, in order, or
/// `None` if a key would pass [`MAX_KEY_LEN`].
pub fn plan_order<T>(items: &[(T, Option<PosKey>)], salt: &Salt) -> Option<Vec<(usize, PosKey)>> {
    let keep = longest_increasing(items);
    let mut out = Vec::new();
    let mut lo: Option<&PosKey> = None;
    let mut run: Vec<usize> = Vec::new();
    for (i, (_, key)) in items.iter().enumerate() {
        if keep.contains(&i) {
            let hi = key.as_ref();
            let keys = keys_between_unique(lo, hi, run.len(), salt);
            if keys.len() != run.len() {
                return None;
            }
            out.extend(run.drain(..).zip(keys));
            lo = hi;
        } else {
            run.push(i);
        }
    }
    let keys = keys_between_unique(lo, None, run.len(), salt);
    if keys.len() != run.len() {
        return None;
    }
    out.extend(run.drain(..).zip(keys));
    Some(out)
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

    fn salt(s: &str) -> Salt {
        Salt::from_actor(s)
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
        let long = "V".repeat(MAX_KEY_LEN + 1);
        for bad in ["", "V0", "V-", "é", long.as_str()] {
            assert!(PosKey::parse(bad).is_none(), "{bad:?}");
        }
        assert!(PosKey::parse(&"V".repeat(MAX_KEY_LEN)).is_some());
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
            ("V", "WV"),
        ];
        for (lo, hi) in cases {
            let k = between(Some(&key(lo)), Some(&key(hi))).unwrap();
            assert!(key(lo) < k && k < key(hi), "{lo} < {k} < {hi}");
            let u = between_unique(Some(&key(lo)), Some(&key(hi)), &salt("ab12cd")).unwrap();
            assert!(key(lo) < u && u < key(hi), "{lo} < {u} < {hi}");
            assert!(u.as_str().ends_with("ab12cd"), "{u}");
        }
        assert_eq!(between(Some(&key("V")), Some(&key("V"))), None);
        assert_eq!(between(Some(&key("W")), Some(&key("V"))), None);
        assert_eq!(
            between_unique(Some(&key("V")), Some(&key("V")), &salt("a")),
            None
        );
    }

    #[test]
    fn two_writers_in_one_gap_never_tie() {
        let (lo, hi) = (key("V"), key("W"));
        let a = between_unique(Some(&lo), Some(&hi), &salt("1f2e3d4c5b6a7980")).unwrap();
        let b = between_unique(Some(&lo), Some(&hi), &salt("9a8b7c6d5e4f3021")).unwrap();
        assert_ne!(a, b);
        for k in [&a, &b] {
            assert!(lo < *k && *k < hi);
        }
        // And appending after the same key, the commonest race of all.
        let a = between_unique(Some(&lo), None, &salt("1f2e3d")).unwrap();
        let b = between_unique(Some(&lo), None, &salt("9a8b7c")).unwrap();
        assert!(a != b && a > lo && b > lo);
    }

    #[test]
    fn salts_come_from_actor_ids() {
        assert_eq!(salt("00ab3400").0, salt("00ab34").0, "trailing zeros dropped");
        assert_eq!(salt("0000").0, vec![1], "never empty, never ending in zero");
        assert_eq!(salt(&"f".repeat(64)).0.len(), SALT_LEN);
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
        let s = salt("c0ffee");
        let mut k = PosKey::first();
        for _ in 0..300 {
            let next = between_unique(Some(&k), None, &s).unwrap();
            assert!(next > k);
            k = next;
        }
        assert!(k.as_str().len() <= 12 + SALT_LEN, "{k}");
    }

    #[test]
    fn key_generation_stops_at_the_length_cap() {
        // Hugging one side as hard as possible ends in `None`, never an unreadable key.
        let s = salt("c0ffee");
        let lo = key("V");
        let mut hi = key("W");
        let mut made = 0;
        while let Some(k) = between_unique(Some(&lo), Some(&hi), &s) {
            assert!(lo < k && k < hi && k.as_str().len() <= MAX_KEY_LEN);
            hi = k;
            made += 1;
            assert!(made < 100_000);
        }
        assert!(made > 1000, "{made}");
    }

    #[test]
    fn spread_keys_are_ordered_and_short() {
        let keys = keys_between(None, None, 500);
        assert_eq!(keys.len(), 500);
        assert!(keys.windows(2).all(|w| w[0] < w[1]));
        assert!(keys.iter().all(|k| k.as_str().len() <= 3), "{keys:?}");
        let keys = keys_between_unique(None, None, 500, &salt("beef"));
        assert_eq!(keys.len(), 500);
        assert!(keys.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn plan_order_keeps_what_is_already_in_order() {
        let items = vec![
            ("c", Some(key("X"))),
            ("a", Some(key("V"))),
            ("b", Some(key("W"))),
            ("d", Some(key("Y"))),
        ];
        let plan = plan_order(&items, &salt("a1")).unwrap();
        assert_eq!(plan.len(), 1, "only c moves: {plan:?}");
        assert_eq!(plan[0].0, 0);
        assert!(plan[0].1 < key("V"));
    }

    #[test]
    fn plan_order_separates_tied_keys() {
        let items = vec![("a", Some(key("V"))), ("new", None), ("b", Some(key("V")))];
        let plan = plan_order(&items, &salt("a1")).unwrap();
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
