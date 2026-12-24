//! Word count goals: a manuscript's optional daily and weekly goal, what counts toward
//! it, and the words written toward it (pure; stored by `plotweb_crdt::project::goal`).
//!
//! **Progress is one entry per writer per day** ([`DayWords`]). A *writer* is one open copy
//! of the app (a tab, a desktop window: [`is_writer`]), not a device, so no two running
//! copies ever write one entry, and progress is simply the sum over writers
//! ([`progress`]): devices that wrote offline at the same time add up exactly, whatever
//! order they sync in. An entry holds both figures, so changing what counts ([`Counting`])
//! only reads the other one. Each says how many times its writer has written it
//! ([`DayWords::rev`]): where two copies of an entry meet, the later is the one to keep
//! ([`DayWords::later`]), so carrying an entry twice never counts it twice.
//!
//! A day is the author's local date where they write, and a week starts on **Monday**.

use std::collections::BTreeMap;

/// The largest goal that can be set.
pub const MAX_GOAL: u64 = 1_000_000;
/// The largest figure an entry may hold, either way (and the bound on sums of a day).
pub const MAX_WORDS: i64 = 100_000_000;
/// The largest `rev` (what a JSON number holds exactly).
const MAX_REV: u64 = 1 << 53;
/// How long a writer's name may be.
const MAX_WRITER_LEN: usize = 32;
/// Entries older than this many days are dropped when a writer next records one: only
/// this week's are ever read.
pub const KEEP_DAYS: i64 = 14;
/// How many words taken back one at a time are not counted as written again when they are
/// retyped (see [`Tally::edit`]).
const MAX_RETYPED: i64 = 5;

/// What counts toward a goal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Counting {
    /// The manuscript's words now less its words when the day (the week) began.
    #[default]
    Net,
    /// Words written; what is cut takes nothing away.
    Added,
}

impl Counting {
    /// The stored word.
    pub fn as_str(self) -> &'static str {
        match self {
            Counting::Net => "net",
            Counting::Added => "added",
        }
    }

    pub fn parse(word: &str) -> Option<Counting> {
        match word {
            "net" => Some(Counting::Net),
            "added" => Some(Counting::Added),
            _ => None,
        }
    }
}

/// A manuscript's goal. With neither a daily nor a weekly one there is no goal
/// ([`WordGoal::is_set`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WordGoal {
    pub daily: Option<u64>,
    pub weekly: Option<u64>,
    pub counting: Counting,
}

impl WordGoal {
    pub fn is_set(&self) -> bool {
        self.daily.is_some() || self.weekly.is_some()
    }
}

/// Whether `n` may be stored as a goal (none is stored as nothing, never as 0).
pub fn is_goal(n: u64) -> bool {
    (1..=MAX_GOAL).contains(&n)
}

/// What the author typed in a goal field: nothing, or 0, is no goal; commas and spaces
/// between digits are theirs to write. `Err` for anything else.
pub fn parse_goal(text: &str) -> Result<Option<u64>, &'static str> {
    let digits: String = text.chars().filter(|c| !c.is_whitespace() && *c != ',').collect();
    if digits.is_empty() {
        return Ok(None);
    }
    if !digits.chars().all(|c| c.is_ascii_digit()) {
        return Err("Give the goal as a number of words.");
    }
    match digits.parse::<u64>() {
        Ok(0) => Ok(None),
        Ok(n) if is_goal(n) => Ok(Some(n)),
        _ => Err("A goal is at most 1,000,000 words."),
    }
}

// ── Days ─────────────────────────────────────────────────────────────────────

/// A calendar date, as days since 1970-01-01.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Day(pub i64);

impl Day {
    /// The date `year-month-day` (Howard Hinnant's `days_from_civil`).
    pub fn from_civil(year: i32, month: u32, day: u32) -> Day {
        let y = i64::from(year) - i64::from(month <= 2);
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let mp = (i64::from(month) + 9) % 12;
        let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        Day(era * 146_097 + doe - 719_468)
    }

    /// `(year, month, day)`.
    pub fn civil(self) -> (i64, u32, u32) {
        let z = self.0 + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        (yoe + era * 400 + i64::from(month <= 2), month, day)
    }

    /// The Monday its week starts on (1970-01-01 was a Thursday).
    pub fn week_start(self) -> Day {
        Day(self.0 - (self.0 + 3).rem_euclid(7))
    }

    /// `YYYY-MM-DD` of a date that exists, exactly as [`Day`]'s `Display` writes it.
    pub fn parse(text: &str) -> Option<Day> {
        let bytes = text.as_bytes();
        if bytes.len() != 10 || !bytes.iter().enumerate().all(|(i, b)| if i == 4 || i == 7 { *b == b'-' } else { b.is_ascii_digit() }) {
            return None;
        }
        let day = Day::from_civil(text[..4].parse().ok()?, text[5..7].parse().ok()?, text[8..].parse().ok()?);
        (day.to_string() == text).then_some(day)
    }
}

impl std::fmt::Display for Day {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (y, m, d) = self.civil();
        write!(f, "{y:04}-{m:02}-{d:02}")
    }
}

// ── Entries ──────────────────────────────────────────────────────────────────

/// Whether `name` may name a writer: 1 to 32 lower-case letters and digits.
pub fn is_writer(name: &str) -> bool {
    (1..=MAX_WRITER_LEN).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// What one writer did to a manuscript in one day.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DayWords {
    /// How many times its writer has written it, from 1.
    pub rev: u64,
    /// The change it made to the manuscript's included words, signed.
    pub net: i64,
    /// The words it wrote.
    pub added: u64,
}

impl DayWords {
    /// The stored value: `[rev,net,added]`.
    pub fn to_json(self) -> String {
        format!("[{},{},{}]", self.rev, self.net, self.added)
    }

    /// A stored value, if it reads and is within bounds.
    pub fn from_json(json: &str) -> Option<DayWords> {
        let (rev, net, added) = serde_json::from_str::<(u64, i64, u64)>(json).ok()?;
        ((1..=MAX_REV).contains(&rev) && (-MAX_WORDS..=MAX_WORDS).contains(&net) && added <= MAX_WORDS as u64)
            .then_some(DayWords { rev, net, added })
    }

    /// The later of two copies of one entry. (Equal `rev`s are the same write; were they
    /// ever not, every device picks the same.)
    pub fn later(self, other: DayWords) -> DayWords {
        let rank = |w: DayWords| (w.rev, w.added, w.net);
        if rank(other) > rank(self) { other } else { self }
    }

    /// Itself with `net` and `added` more, kept within bounds.
    pub fn plus(self, net: i64, added: u64) -> DayWords {
        DayWords {
            rev: self.rev,
            net: self.net.saturating_add(net).clamp(-MAX_WORDS, MAX_WORDS),
            added: self.added.saturating_add(added).min(MAX_WORDS as u64),
        }
    }
}

/// A manuscript's entries, by day and writer.
pub type Entries = BTreeMap<(Day, String), DayWords>;

/// Where a goal stands: the words that count today and this week, never below zero.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub today: u64,
    pub week: u64,
}

/// Every writer's entries of `today`, and of its week, added up. The week's cuts count
/// against the whole week, not only the day they were made on.
pub fn progress(entries: &Entries, today: Day, counting: Counting) -> Progress {
    let figure = |w: &DayWords| match counting {
        Counting::Net => w.net,
        Counting::Added => w.added as i64,
    };
    let monday = today.week_start();
    let mut sums = (0i64, 0i64);
    for ((day, _), words) in entries.range((monday, String::new())..(Day(monday.0 + 7), String::new())) {
        if *day == today {
            sums.0 += figure(words);
        }
        sums.1 += figure(words);
    }
    Progress { today: sums.0.max(0) as u64, week: sums.1.max(0) as u64 }
}

// ── Counting an editor's edits ───────────────────────────────────────────────

/// What the edits made in one editor came to, added up edit by edit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub net: i64,
    pub added: u64,
    /// Words just taken back one at a time, whose retyping is not writing.
    retyping: i64,
}

impl Tally {
    /// One local edit that changed the text by `net` words as the word counts show them,
    /// and by `prose` words read across formatting (so making half a word bold, which
    /// the word counts see as one more, is not writing). `history`: an undo or a redo.
    ///
    /// Words written are what each edit leaves more of: typing and pasting count, moving
    /// text by cut and paste counts where it lands, and pasting over a selection counts
    /// what is longer. An undo or a redo writes nothing and unwrites nothing. A word
    /// backspaced away and typed again (a slip at its first letter) counts once, up to
    /// the last [`MAX_RETYPED`] words.
    pub fn edit(self, net: i64, prose: i64, history: bool) -> Tally {
        let mut next = Tally { net: self.net + net, ..self };
        if history {
            return next;
        }
        if prose == -1 {
            next.retyping = (self.retyping + 1).min(MAX_RETYPED);
        } else if prose < 0 {
            next.retyping = 0;
        } else {
            let again = prose.min(self.retyping);
            next.retyping -= again;
            next.added += (prose - again) as u64;
        }
        next
    }
}

// ── In words ─────────────────────────────────────────────────────────────────

/// `n` with commas: "1,240".
pub fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Where the goal stands, one part for each period it has: "312 of 500 today",
/// "1,240 of 3,000 this week".
pub fn progress_parts(goal: &WordGoal, at: Progress) -> Vec<String> {
    let part = |n: u64, of: Option<u64>, when: &str| of.map(|of| format!("{} of {} {when}", grouped(n), grouped(of)));
    [part(at.today, goal.daily, "today"), part(at.week, goal.weekly, "this week")].into_iter().flatten().collect()
}

/// The goal itself: "500 words a day and 3,000 a week, counting words added only".
pub fn goal_text(goal: &WordGoal) -> String {
    let counts = match goal.counting {
        Counting::Net => "counting net words",
        Counting::Added => "counting words added only",
    };
    match (goal.daily, goal.weekly) {
        (Some(d), Some(w)) => format!("{} words a day and {} a week, {counts}", grouped(d), grouped(w)),
        (Some(d), None) => format!("{} words a day, {counts}", grouped(d)),
        (None, Some(w)) => format!("{} words a week, {counts}", grouped(w)),
        (None, None) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> Day {
        Day::parse(text).unwrap()
    }

    fn entries(list: &[(&str, &str, i64, u64)]) -> Entries {
        list.iter()
            .map(|(d, w, net, added)| ((day(d), w.to_string()), DayWords { rev: 1, net: *net, added: *added }))
            .collect()
    }

    #[test]
    fn days_read_back_and_weeks_start_on_monday() {
        for d in -1_000_000..1_000_000 {
            if d % 97 == 0 {
                let (y, m, dd) = Day(d).civil();
                assert_eq!(Day::from_civil(y as i32, m, dd), Day(d));
            }
        }
        assert_eq!(Day(0).to_string(), "1970-01-01");
        // 2026-12-21 is a Monday.
        assert_eq!(day("2026-12-21").week_start(), day("2026-12-21"));
        assert_eq!(day("2026-12-27").week_start(), day("2026-12-21"));
        assert_eq!(day("2026-12-28").week_start(), day("2026-12-28"));
        assert_eq!(day("2027-01-02").week_start(), day("2026-12-28"), "across the year");
        assert_eq!(day("2028-02-29").0 + 1, day("2028-03-01").0);
        for bad in ["2026-02-30", "2026-13-01", "2026-1-01", "26-01-01", "2026-12-21 ", "2026-00-10", "+026-01-01", ""] {
            assert_eq!(Day::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn progress_is_the_sum_over_writers_and_never_below_zero() {
        let all = entries(&[
            ("2026-12-20", "a", 900, 900), // Sunday: last week's.
            ("2026-12-21", "a", 100, 150),
            ("2026-12-21", "b", 40, 40),
            ("2026-12-22", "a", -60, 10),
            ("2026-12-22", "b", 20, 25),
            ("2026-12-28", "a", 7, 7), // Next Monday.
        ]);
        let on = |d: &str, c| progress(&all, day(d), c);
        assert_eq!(on("2026-12-21", Counting::Net), Progress { today: 140, week: 100 });
        assert_eq!(on("2026-12-22", Counting::Net), Progress { today: 0, week: 100 }, "cut more than written");
        assert_eq!(on("2026-12-22", Counting::Added), Progress { today: 35, week: 225 });
        assert_eq!(on("2026-12-28", Counting::Net), Progress { today: 7, week: 7 });
        assert_eq!(on("2026-12-23", Counting::Added), Progress { today: 0, week: 225 }, "a new day starts at none");
    }

    #[test]
    fn an_entry_reads_back_and_the_later_copy_wins() {
        let w = DayWords { rev: 3, net: -12, added: 40 };
        assert_eq!(w.to_json(), "[3,-12,40]");
        assert_eq!(DayWords::from_json("[3,-12,40]"), Some(w));
        for bad in ["[0,1,1]", "[1,1]", "[1,1,-1]", "[1,1.5,2]", "[1,200000000,1]", "[1,1,200000000]", "{}", "", "[1,1,1,1]"] {
            assert_eq!(DayWords::from_json(bad), None, "{bad}");
        }
        let newer = DayWords { rev: 4, net: -20, added: 41 };
        assert_eq!(w.later(newer), newer);
        assert_eq!(newer.later(w), newer);
        assert!(is_writer("0a9f") && !is_writer("") && !is_writer("A") && !is_writer("a:b") && !is_writer(&"a".repeat(33)));
    }

    #[test]
    fn deletions_lower_net_and_never_added() {
        let t = Tally::default().edit(120, 120, false).edit(-50, -50, false);
        assert_eq!((t.net, t.added), (70, 120));
        // What is cut is written again when pasted elsewhere; replacing by paste counts
        // what is longer.
        let t = t.edit(50, 50, false).edit(20, 20, false);
        assert_eq!((t.net, t.added), (140, 190));
        // Formatting half a word is one more word to the word counts, and no writing.
        let t = t.edit(1, 0, false);
        assert_eq!((t.net, t.added), (141, 190));
    }

    #[test]
    fn undo_and_redo_move_net_alone() {
        let t = Tally::default().edit(10, 10, false).edit(-10, -10, true).edit(10, 10, true);
        assert_eq!((t.net, t.added), (10, 10));
    }

    #[test]
    fn a_word_typed_again_after_a_slip_counts_once() {
        // "t", Backspace, "the".
        let t = Tally::default().edit(1, 1, false).edit(-1, -1, false).edit(1, 1, false);
        assert_eq!((t.net, t.added), (1, 1));
        // A passage backspaced away and written anew counts, less the last few words.
        let mut t = Tally::default();
        for _ in 0..100 {
            t = t.edit(-1, -1, false);
        }
        for _ in 0..100 {
            t = t.edit(1, 1, false);
        }
        assert_eq!((t.net, t.added), (0, 95));
        // A selection deleted whole owes nothing.
        let t = Tally::default().edit(-1, -1, false).edit(-30, -30, false).edit(1, 1, false);
        assert_eq!(t.added, 1);
    }

    #[test]
    fn goals_are_read_and_said_plainly() {
        assert_eq!(parse_goal(""), Ok(None));
        assert_eq!(parse_goal(" 0 "), Ok(None));
        assert_eq!(parse_goal("1,500"), Ok(Some(1500)));
        assert_eq!(parse_goal("1 500"), Ok(Some(1500)));
        assert!(parse_goal("lots").is_err() && parse_goal("-5").is_err() && parse_goal("1000001").is_err());
        assert!(parse_goal("99999999999999999999999").is_err());
        let both = WordGoal { daily: Some(500), weekly: Some(3000), counting: Counting::Added };
        assert_eq!(progress_parts(&both, Progress { today: 312, week: 1240 }), ["312 of 500 today", "1,240 of 3,000 this week"]);
        assert_eq!(goal_text(&both), "500 words a day and 3,000 a week, counting words added only");
        let weekly = WordGoal { weekly: Some(3000), ..Default::default() };
        assert_eq!(progress_parts(&weekly, Progress { today: 5, week: 0 }), ["0 of 3,000 this week"]);
        assert!(progress_parts(&WordGoal::default(), Progress::default()).is_empty() && !WordGoal::default().is_set());
        assert_eq!((grouped(0), grouped(999), grouped(1_000_000)), ("0".into(), "999".into(), "1,000,000".into()));
    }
}
