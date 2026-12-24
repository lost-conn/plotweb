//! Where the caret goes in a text laid out in columns: Up and Down, Home and End, Page Up
//! and Page Down.
//!
//! The engine finds these by looking half a line above or below the caret, and tells lines
//! apart by their height on the screen alone. In columns both are wrong at a column's edge:
//! below its last line there is nothing (so Down skipped the rest of the paragraph, which
//! goes on at the top of the next column), and a line of the next column stands *higher*
//! than the caret's (so End ran on past it). Here a line is a column and a height, and lines
//! are in the order they are read.
//!
//! Pure: `columns.rs` measures. Every position's place comes from [`Text::spot`], asked a
//! few dozen times a key (the lines are found by halving).

use std::cmp::Ordering;

/// Which side of a soft wrap a caret is drawn on: the same position is the end of the upper
/// line and the start of the lower.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Up,
    Down,
}

/// Where a caret is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub column: i32,
    /// From its column's left edge.
    pub x: f64,
    pub top: f64,
    pub height: f64,
}

pub trait Text {
    /// The text's hard lines in order (a paragraph, or a piece of one between line breaks):
    /// the first and last caret position of each.
    fn lines(&self) -> &[(usize, usize)];
    fn spot(&self, pos: usize, side: Side) -> Option<Spot>;
}

/// A caret position and the side of a wrap it is on.
pub type Place = (usize, Side);

/// The order two spots' visual lines are read in; `Equal` on one line (they share more than
/// half the smaller one's height: a line mixes sizes).
fn by_line(a: &Spot, b: &Spot) -> Ordering {
    if a.column != b.column {
        return a.column.cmp(&b.column);
    }
    let shared = (a.top + a.height).min(b.top + b.height) - a.top.max(b.top);
    if shared > 0.5 * a.height.min(b.height) {
        return Ordering::Equal;
    }
    (a.top + a.height / 2.0).total_cmp(&(b.top + b.height / 2.0))
}

/// The first position in `lo..=hi` that `is` holds for, where it holds for every later one
/// too. `Err` when a position has no place to measure.
fn first(lo: usize, hi: usize, is: impl Fn(usize) -> Option<bool>) -> Result<Option<usize>, ()> {
    let (mut from, mut to) = (lo, hi + 1);
    while from < to {
        let mid = from + (to - from) / 2;
        if is(mid).ok_or(())? { to = mid } else { from = mid + 1 }
    }
    Ok((from <= hi).then_some(from))
}

/// The hard line holding `pos`.
fn hard_line(text: &impl Text, pos: usize) -> Option<usize> {
    let lines = text.lines();
    let at = lines.partition_point(|l| l.1 < pos);
    lines.get(at).filter(|l| l.0 <= pos).map(|_| at)
}

/// The first and last position of the visual line at `on`, in hard line `at`.
fn visual_line(text: &impl Text, at: usize, on: &Spot) -> Option<(usize, usize)> {
    let (lo, hi) = *text.lines().get(at)?;
    let start = first(lo, hi, |p| Some(by_line(&text.spot(p, Side::Down)?, on) != Ordering::Less)).ok()?;
    let after = first(lo, hi, |p| Some(by_line(&text.spot(p, Side::Up)?, on) == Ordering::Greater)).ok()?;
    let start = start.unwrap_or(hi);
    Some((start, after.map_or(hi, |p| p.saturating_sub(1)).max(start)))
}

/// `pos`, the last position of a visual line, on that line's side of the wrap.
fn at_end(text: &impl Text, pos: usize, on: &Spot) -> Option<Place> {
    let wraps = by_line(&text.spot(pos, Side::Down)?, on) == Ordering::Greater;
    Some((pos, if wraps { Side::Up } else { Side::Down }))
}

/// The position nearest `x` on the visual line at `on`, in hard line `at`.
fn nearest(text: &impl Text, at: usize, on: &Spot, x: f64) -> Option<Place> {
    let (start, end) = visual_line(text, at, on)?;
    let x_of = |p: usize| text.spot(p, if p == start { Side::Down } else { Side::Up }).map(|s| s.x);
    let pos = match first(start, end, |p| Some(x_of(p)? >= x)).ok()? {
        None => end,
        Some(p) if p > start && x - x_of(p - 1)? < x_of(p)? - x => p - 1,
        Some(p) => p,
    };
    if pos == end && end > start { at_end(text, pos, on) } else { Some((pos, Side::Down)) }
}

/// Up or Down from `head`, drawn at `on`, aiming at `x` in the line it reaches. `None` on
/// the first (last) line.
pub fn vertical(text: &impl Text, head: usize, on: &Spot, down: bool, x: f64) -> Option<Place> {
    let at = hard_line(text, head)?;
    let (lo, hi) = text.lines()[at];
    if down {
        let next =
            first(lo, hi, |p| Some(by_line(&text.spot(p, Side::Down)?, on) == Ordering::Greater)).ok()?;
        return match next {
            Some(p) => nearest(text, at, &text.spot(p, Side::Down)?, x),
            None => nearest(text, at + 1, &text.spot(text.lines().get(at + 1)?.0, Side::Down)?, x),
        };
    }
    let here = first(lo, hi, |p| Some(by_line(&text.spot(p, Side::Up)?, on) != Ordering::Less)).ok()?;
    match here.unwrap_or(hi).checked_sub(1).filter(|p| *p >= lo) {
        Some(p) => nearest(text, at, &text.spot(p, Side::Up)?, x),
        None => {
            let above = at.checked_sub(1)?;
            nearest(text, above, &text.spot(text.lines()[above].1, Side::Up)?, x)
        }
    }
}

/// Home or End from `head`, drawn at `on`.
pub fn line_edge(text: &impl Text, head: usize, on: &Spot, end: bool) -> Option<Place> {
    let (from, to) = visual_line(text, hard_line(text, head)?, on)?;
    if end { at_end(text, to, on) } else { Some((from, Side::Down)) }
}

/// Page Up or Page Down: `columns` columns on (or back), at the same height, aiming at `x`.
/// The end (start) of the text where there is no such column.
pub fn page(text: &impl Text, on: &Spot, columns: i32, x: f64) -> Option<Place> {
    let lines = text.lines();
    let target = Spot { column: on.column + columns, ..*on };
    if target.column < 0 {
        return Some((lines.first()?.0, Side::Down));
    }
    let not_after = |p: usize| Some(by_line(&text.spot(p, Side::Down)?, &target) != Ordering::Greater);
    // The last hard line that has begun by then, and the last position of it that has.
    let begun = first(0, lines.len().checked_sub(1)?, |i| not_after(lines[i].0).map(|b| !b)).ok()?;
    let at = begun.unwrap_or(lines.len()).checked_sub(1)?;
    let (lo, hi) = lines[at];
    let after = first(lo, hi, |p| not_after(p).map(|b| !b)).ok()?;
    let spot = text.spot(after.map_or(hi, |p| p.saturating_sub(1)).max(lo), Side::Down)?;
    if by_line(&spot, on) == Ordering::Equal {
        // Nothing further on: the text ends in this spread.
        return (columns > 0).then_some((lines.last()?.1, Side::Down));
    }
    nearest(text, at, &spot, x)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Paragraphs of characters 10 wide and 20 high, wrapped every `wide` of them, in
    /// columns `tall` lines high. A line's positions include the wrap point at its end.
    struct Page {
        lines: Vec<(usize, usize)>,
        wide: usize,
        tall: usize,
    }

    impl Page {
        fn new(lengths: &[usize], wide: usize, tall: usize) -> Page {
            let mut at = 1;
            let lines = lengths
                .iter()
                .map(|n| {
                    let line = (at, at + n);
                    at += n + 2;
                    line
                })
                .collect();
            Page { lines, wide, tall }
        }
        /// How many visual lines stand above hard line `i`.
        fn above(&self, i: usize) -> usize {
            self.lines[..i].iter().map(|(a, b)| (b - a).div_ceil(self.wide).max(1)).sum()
        }
        fn place(&self, (pos, side): Place) -> (i32, usize, usize) {
            let s = self.spot(pos, side).unwrap();
            (s.column, (s.top / 20.0) as usize, (s.x / 10.0) as usize)
        }
        fn spot_of(&self, place: Place) -> Spot {
            self.spot(place.0, place.1).unwrap()
        }
    }

    impl Text for Page {
        fn lines(&self) -> &[(usize, usize)] {
            &self.lines
        }
        fn spot(&self, pos: usize, side: Side) -> Option<Spot> {
            let i = self.lines.iter().position(|l| l.0 <= pos && pos <= l.1)?;
            let (lo, hi) = self.lines[i];
            let off = pos - lo;
            let (mut row, mut col) = (off / self.wide, off % self.wide);
            // A wrap point, or the end of a full last line.
            if col == 0 && off > 0 && (side == Side::Up || pos == hi) {
                (row, col) = (row - 1, self.wide);
            }
            let row = self.above(i) + row;
            Some(Spot {
                column: (row / self.tall) as i32,
                x: col as f64 * 10.0,
                top: (row % self.tall) as f64 * 20.0,
                height: 18.0,
            })
        }
    }

    // One paragraph of 5 lines of 10 and one of 2, in columns of 3 lines:
    //   column 0: a0 a1 a2 | column 1: a3 a4 b0 | column 2: b1
    fn page_of_two() -> Page {
        Page::new(&[45, 15], 10, 3)
    }

    #[test]
    fn down_goes_on_at_the_top_of_the_next_column() {
        let text = page_of_two();
        // The last line of column 0 (positions 21..=31), four characters in.
        let on = text.spot_of((25, Side::Down));
        assert_eq!(text.place((25, Side::Down)), (0, 2, 4));
        let to = vertical(&text, 25, &on, true, on.x).unwrap();
        assert_eq!(text.place(to), (1, 0, 4), "the paragraph's next line, not the next paragraph");
        // And back.
        let back = vertical(&text, to.0, &text.spot_of(to), false, on.x).unwrap();
        assert_eq!(back, (25, Side::Down));
    }

    #[test]
    fn up_and_down_walk_every_line_in_reading_order() {
        let text = page_of_two();
        let mut at = (1, Side::Down);
        let mut seen = vec![text.place(at)];
        while let Some(to) = vertical(&text, at.0, &text.spot_of(at), true, 0.0) {
            at = to;
            seen.push(text.place(at));
        }
        assert_eq!(seen, [(0, 0, 0), (0, 1, 0), (0, 2, 0), (1, 0, 0), (1, 1, 0), (1, 2, 0), (2, 0, 0)]);
        while let Some(to) = vertical(&text, at.0, &text.spot_of(at), false, 0.0) {
            at = to;
            assert_eq!(seen.pop().map(|_| *seen.last().unwrap()), Some(text.place(at)));
        }
        assert_eq!(seen.len(), 1);
    }

    #[test]
    fn a_short_line_is_left_at_its_end_and_the_aim_is_kept() {
        let text = page_of_two();
        // From a3, eight in, to a4 (five long), to b0.
        let on = text.spot_of((39, Side::Down));
        let a4 = vertical(&text, 39, &on, true, 80.0).unwrap();
        assert_eq!(text.place(a4), (1, 1, 5));
        let b0 = vertical(&text, a4.0, &text.spot_of(a4), true, 80.0).unwrap();
        assert_eq!(text.place(b0), (1, 2, 8));
        // Aiming past a wrapped line's end lands on that line, not on the next.
        let past = vertical(&text, 1, &text.spot_of((1, Side::Down)), true, 500.0).unwrap();
        assert_eq!((past, text.place(past)), ((21, Side::Up), (0, 1, 10)));
    }

    #[test]
    fn home_and_end_stay_on_the_line_at_a_columns_foot() {
        let text = page_of_two();
        let on = text.spot_of((25, Side::Down));
        assert_eq!(line_edge(&text, 25, &on, false), Some((21, Side::Down)));
        // The wrap to the next column, drawn at the foot of this one.
        assert_eq!(line_edge(&text, 25, &on, true), Some((31, Side::Up)));
        // Again from there: still this line.
        let on = text.spot_of((31, Side::Up));
        assert_eq!(line_edge(&text, 31, &on, true), Some((31, Side::Up)));
        assert_eq!(line_edge(&text, 31, &on, false), Some((21, Side::Down)));
        // At the head of the next column.
        let on = text.spot_of((33, Side::Down));
        assert_eq!(line_edge(&text, 33, &on, false), Some((31, Side::Down)));
        assert_eq!(line_edge(&text, 33, &on, true), Some((41, Side::Up)));
        // A paragraph's last line.
        let on = text.spot_of((43, Side::Down));
        assert_eq!(line_edge(&text, 43, &on, true), Some((46, Side::Down)));
    }

    #[test]
    fn a_page_is_two_columns_on() {
        let text = Page::new(&[45, 15, 0, 95], 10, 3);
        let on = text.spot_of((13, Side::Down));
        assert_eq!(text.place((13, Side::Down)), (0, 1, 2));
        let next = page(&text, &on, 2, on.x).unwrap();
        // The empty paragraph is there: its one place.
        assert_eq!(text.place(next), (2, 1, 0));
        let further = page(&text, &text.spot_of(next), 2, on.x).unwrap();
        assert_eq!(text.place(further), (4, 1, 2));
        let back = page(&text, &text.spot_of(further), -2, on.x).unwrap();
        assert_eq!(back, next);
        // Before the first column, and past the last.
        assert_eq!(page(&text, &on, -2, on.x), Some((1, Side::Down)));
        let end = text.lines.last().unwrap().1;
        let last = page(&text, &text.spot_of(further), 2, on.x).unwrap();
        assert_eq!(text.place(last).0, 5, "the text ends in the spread's left column");
        assert_eq!(page(&text, &text.spot_of(last), 2, on.x), Some((end, Side::Down)));
    }

    #[test]
    fn the_first_and_last_lines_have_nothing_past_them() {
        let text = page_of_two();
        assert_eq!(vertical(&text, 1, &text.spot_of((1, Side::Down)), false, 0.0), None);
        let (_, end) = text.lines[1];
        assert_eq!(vertical(&text, end, &text.spot_of((end, Side::Down)), true, 0.0), None);
        // A place that cannot be measured is no answer, not a wrong one.
        assert_eq!(vertical(&text, 47, &text.spot_of((1, Side::Down)), true, 0.0), None);
    }
}
