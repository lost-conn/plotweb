//! Native (desktop) pagination for the reader.
//!
//! The web reader paginates with CSS multi-column layout: `#reader-content` gets
//! a `column-width` of one page, the browser flows the chapter into columns,
//! `scroll_width` counts them and a `translateX` shows one. rinch's native
//! renderer (rinch-dom) has no multi-column layout, so on desktop those styles
//! do nothing and the chapter would run on past the bottom of the frame as one
//! tall column.
//!
//! Desktop therefore pages that single column **vertically**. Once rinch has
//! laid the chapter out, [`pages`] reads where every block landed
//! (`NodeHandle::get_layout_bounds`), [`page_ranges`] cuts the column into
//! page-tall slices — only ever between lines or between blocks, never through
//! a line — and [`show_page`] clips `#reader-content` to one slice and scrolls
//! it there. Nothing here is compiled for wasm32.

use rinch::prelude::NodeHandle;

use plotweb_common::feedback_place::VisibleText;

use crate::pages::quote_match::Found;
use crate::pages::reader_place::Span;

/// Slack for layout rounding when comparing positions (px).
const EPS: f64 = 0.5;

/// One block of the laid-out chapter, in `#reader-content`'s coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlowBlock {
    pub top: f64,
    pub bottom: f64,
    /// A block of text, which may be cut between lines; not one that moves as a whole (a
    /// heading, an image, a rule).
    pub lines: bool,
}

/// How tall the text of a page can be: `frame` is the height of `.reader-page-frame` with
/// its padding (`client_height`), `above` where the text starts in it. The frame keeps as
/// much clear below the text, and what is drawn there is drawn all the same: a page as tall
/// as the frame ended in its padding, or past its edge, through a line.
pub fn page_height(frame: f64, above: f64) -> f64 {
    (frame - 2.0 * above.max(0.0)).max(0.0)
}

/// Where the last whole line of a block that ends at or above `limit` ends, or `0.0` when
/// not even the first does. `line` is the top and bottom of the line that holds a byte of the
/// block's `len`; lines need not be of one height (inline code, a larger preset).
pub fn last_line_end(len: usize, limit: f64, line: impl Fn(usize) -> Option<(f64, f64)>) -> f64 {
    let ends = |byte: usize| line(byte).map(|(_, bottom)| bottom).filter(|bottom| *bottom <= limit + EPS);
    let (mut fits, mut over, mut end) = (0, len, 0.0);
    while fits < over {
        let mid = fits + (over - fits) / 2;
        match ends(mid) {
            Some(bottom) => {
                end = bottom;
                fits = mid + 1;
            }
            None => over = mid,
        }
    }
    end
}

/// The visible slice `[start, end)` of the column for each page, in order.
///
/// A page ends where the next one starts, except that a page break landing in
/// the gap between two blocks starts the next page at the next block, so a
/// page never opens on a paragraph's bottom margin (CSS fragmentation drops it
/// the same way at a column break). Always at least one page.
///
/// `cut(i, y)`: how far down `blocks[i]`, a block of text, its last whole line ends that is
/// no lower than `y`, both from the block's top ([`last_line_end`]).
pub fn page_ranges(blocks: &[FlowBlock], page_h: f64, cut: impl Fn(usize, f64) -> f64) -> Vec<(f64, f64)> {
    let end = blocks.iter().fold(0.0_f64, |m, b| m.max(b.bottom));
    if page_h <= 1.0 || end <= page_h + EPS {
        return vec![(0.0, end.max(0.0))];
    }
    let mut order: Vec<usize> = (0..blocks.len()).collect();
    order.sort_by(|a, b| blocks[*a].top.total_cmp(&blocks[*b].top));

    let mut pages = Vec::new();
    let mut start = 0.0_f64;
    // Every pass advances `start` by at least a line or a whole page, so this
    // only bounds a pathological input (a NaN, a zero line pitch).
    for _ in 0..100_000 {
        if end - start <= page_h + EPS {
            break;
        }
        let limit = start + page_h;
        let crossing = order
            .iter()
            .find(|i| blocks[**i].top < limit - EPS && blocks[**i].bottom > limit + EPS);
        let (page_end, next_start) = match crossing {
            // The limit falls between blocks: cut there, and start the next
            // page at the next block's top.
            None => {
                let next = blocks
                    .iter()
                    .map(|b| b.top)
                    .filter(|&t| t >= limit - EPS)
                    .fold(f64::INFINITY, f64::min);
                (limit, if next.is_finite() { next.max(limit) } else { end })
            }
            Some(&i) => {
                let b = &blocks[i];
                // After the last whole line that fits; before a block that moves whole.
                let cut = if b.lines { b.top + cut(i, limit - b.top) } else { b.top };
                // Nothing fit — a line or an image taller than the remaining
                // page at its very top. Cut through it rather than loop.
                let cut = if cut <= start + EPS { limit } else { cut };
                (cut, cut)
            }
        };
        pages.push((start, page_end));
        if next_start <= start + EPS {
            break;
        }
        start = next_start;
    }
    pages.push((start, end));
    pages
}

/// Inline elements, which flow inside their block's lines rather than
/// stacking as blocks of their own.
fn is_inline(tag: &str) -> bool {
    matches!(
        tag,
        "a" | "abbr" | "b" | "bdi" | "bdo" | "br" | "cite" | "code" | "del" | "dfn" | "em" | "i"
            | "ins" | "kbd" | "mark" | "q" | "s" | "samp" | "small" | "span" | "strong" | "sub"
            | "sup" | "time" | "u" | "var" | "wbr" | "font"
    )
}

/// Blocks that move to the next page whole rather than split between lines.
fn is_atomic(tag: &str) -> bool {
    matches!(
        tag,
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "img" | "hr" | "table" | "figure" | "svg"
            | "video" | "iframe"
    )
}

/// Cut the laid-out column `el` into pages `page_h` tall ([`page_ranges`]).
pub fn pages(el: &NodeHandle, page_h: f64) -> Vec<(f64, f64)> {
    let mut els = Vec::new();
    let mut blocks = Vec::new();
    leaves(el, 0.0, 0, &mut |block, tag, top, h| {
        let atomic = is_atomic(tag) || block.query_selector("img").is_some();
        blocks.push(FlowBlock { top, bottom: top + h, lines: !atomic });
        els.push(block.clone());
    });
    if blocks.is_empty() {
        // Bare text straight in the column.
        blocks.push(FlowBlock { top: 0.0, bottom: el.scroll_height(), lines: true });
        els.push(el.clone());
    }
    page_ranges(&blocks, page_h, |i, limit| {
        let len = els[i].text_content().map_or(0, |text| text.len());
        last_line_end(len, limit, |byte| {
            els[i].query_glyph_bounds(byte).map(|line| (line.y as f64, (line.y + line.height) as f64))
        })
    })
}

/// Every leaf block under `parent` with its tag, top and height.
fn leaves(parent: &NodeHandle, origin_y: f64, depth: usize, each: &mut dyn FnMut(&NodeHandle, &str, f64, f64)) {
    if depth > 32 {
        return;
    }
    for child in parent.children() {
        let Some(tag) = child.tag_name().map(|t| t.to_ascii_lowercase()) else {
            continue; // text / comment nodes between blocks
        };
        if is_inline(&tag) || tag == "style" || tag == "script" {
            continue;
        }
        let Some((_, y, _, h)) = child.get_layout_bounds() else { continue };
        let (top, h) = (origin_y + y as f64, h as f64);
        if h <= 0.0 {
            continue;
        }
        let has_block_child = !is_atomic(&tag)
            && child.children().iter().any(|c| {
                c.tag_name()
                    .map(|t| t.to_ascii_lowercase())
                    .is_some_and(|t| !is_inline(&t))
            });
        if has_block_child {
            leaves(&child, top, depth + 1, each);
        } else {
            each(&child, &tag, top, h);
        }
    }
}

/// The wrapper of the open page's `i`th section.
fn section_el(el: &NodeHandle, i: usize) -> Option<NodeHandle> {
    el.children().into_iter().filter(|c| c.get_attribute("data-section").is_some()).nth(i)
}

/// Where a comment's passage begins in the open page's `section`th section (`find` finds it in
/// the section's text): which of its leaf blocks holds it, and how far down the column its
/// first line is.
pub fn passage_place(
    el: &NodeHandle,
    section: usize,
    find: impl FnOnce(&VisibleText) -> Option<Found>,
) -> Option<(usize, f64)> {
    let section = section_el(el, section)?;
    let origin = section.get_layout_bounds()?.1 as f64;
    let mut text = String::new();
    let mut blocks = Vec::new();
    leaves(&section, origin, 0, &mut |block, _, top, _| {
        if !text.is_empty() {
            text.push(' ');
        }
        blocks.push((text.len(), block.clone(), top));
        text.push_str(&block.text_content().unwrap_or_default());
    });
    let at = find(&VisibleText::of(text))?.start;
    let i = blocks.iter().rposition(|(from, ..)| *from <= at)?;
    let (from, block, top) = &blocks[i];
    let line = block
        .query_glyph_bounds(at - from)
        .zip(block.query_glyph_bounds(0))
        .map_or(0.0, |(here, first)| (here.y - first.y) as f64);
    Some((i, top + line.max(0.0)))
}

/// The page the line at `y` is on.
pub fn page_at(ranges: &[(f64, f64)], y: f64) -> i32 {
    span_of(y, y, ranges).first
}

/// Light up a section's `block`th leaf block for a moment.
pub fn point_out(el: &NodeHandle, section: usize, block: usize) {
    let Some(section) = section_el(el, section) else { return };
    let mut at = 0;
    leaves(&section, 0.0, 0, &mut |el, _, _, _| {
        if at == block {
            el.set_styles(&[("background-color", "rgba(9, 146, 104, 0.35)")]);
            let el = el.clone();
            rinch_core::set_timeout(2000, move || el.remove_style("background-color"));
        }
        at += 1;
    });
}

/// The pages each section of the open chapter is on (its `.rd-section` wrappers, direct
/// children of the column), given the column's `ranges`.
pub fn section_spans(el: &NodeHandle, ranges: &[(f64, f64)]) -> Vec<Span> {
    el.children()
        .iter()
        .filter(|c| c.get_attribute("data-section").is_some())
        .map(|c| {
            let (top, h) = c.get_layout_bounds().map_or((0.0, 0.0), |(_, y, _, h)| (y as f64, h as f64));
            span_of(top, top + h, ranges)
        })
        .collect()
}

/// How tall the open page's text is laid out, whatever part of it is shown.
pub fn text_height(el: &NodeHandle) -> f64 {
    el.children().iter().filter_map(|c| c.get_layout_bounds()).map(|(_, _, _, h)| h as f64).sum()
}

/// The pages the slice `[top, bottom)` of the column is on.
pub fn span_of(top: f64, bottom: f64, ranges: &[(f64, f64)]) -> Span {
    // A page starts where its first block does, so the last one starting at or above a
    // point holds it.
    let holding = |y: f64| ranges.iter().rposition(|r| r.0 <= y).unwrap_or(0) as i32;
    let first = holding(top + EPS);
    Span { first, last: holding((bottom - EPS).max(top + EPS)).max(first), empty: bottom - top <= EPS }
}

/// Show one page: clip `#reader-content` to the page's slice of the column and
/// scroll it to the slice's top. `overflow: hidden` still scrolls when told to
/// (as in a browser), and keeps the next page's first line out of view.
pub fn show_page(el: &NodeHandle, range: (f64, f64)) {
    let (start, end) = range;
    el.set_styles(&[
        ("height", &format!("{}px", (end - start).max(0.0))),
        ("overflow", "hidden"),
    ]);
    el.set_scroll_top(start);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(top: f64, lines: usize, lh: f64) -> FlowBlock {
        FlowBlock { top, bottom: top + lines as f64 * lh, lines: true }
    }

    /// [`super::page_ranges`] of text in lines all `lh` tall, ten bytes each.
    fn page_ranges(blocks: &[FlowBlock], page_h: f64, lh: f64) -> Vec<(f64, f64)> {
        super::page_ranges(blocks, page_h, |i, limit| {
            let lines = ((blocks[i].bottom - blocks[i].top) / lh).round() as usize;
            last_line_end(lines * 10, limit, |byte| {
                let line = (byte / 10) as f64;
                Some((line * lh, (line + 1.0) * lh))
            })
        })
    }

    #[test]
    fn a_page_is_what_the_frame_leaves_between_its_padding() {
        assert_eq!(page_height(677.0, 48.0), 581.0);
        assert_eq!(page_height(677.0, 0.0), 677.0);
        // A window with no room for any text, and a frame not laid out yet.
        assert_eq!(page_height(80.0, 48.0), 0.0);
        assert_eq!(page_height(0.0, 0.0), 0.0);
    }

    #[test]
    fn lines_of_any_height_are_never_cut_through() {
        // Four lines, the third with something large in it.
        let ends = [30.0, 60.0, 120.0, 150.0];
        let line = |byte: usize| {
            let i = (byte / 7).min(3);
            Some((if i == 0 { 0.0 } else { ends[i - 1] }, ends[i]))
        };
        for (limit, end) in [(20.0, 0.0), (30.0, 30.0), (59.0, 30.0), (100.0, 60.0), (119.8, 120.0), (149.0, 120.0), (400.0, 150.0)] {
            assert_eq!(last_line_end(25, limit, line), end, "{limit}");
        }
        assert_eq!(last_line_end(0, 100.0, line), 0.0);
        assert_eq!(last_line_end(25, 100.0, |_| None), 0.0);
        let block = FlowBlock { top: 10.0, bottom: 160.0, lines: true };
        let pages = super::page_ranges(&[block], 100.0, |_, limit| last_line_end(25, limit, line));
        assert_eq!(pages, [(0.0, 70.0), (70.0, 160.0)]);
    }

    #[test]
    fn sections_are_placed_on_the_pages_that_show_them() {
        let pages = [(0.0, 90.0), (106.0, 196.0), (196.0, 250.0)];
        assert_eq!(span_of(0.0, 90.0, &pages), Span { first: 0, last: 0, empty: false });
        assert_eq!(span_of(106.0, 250.0, &pages), Span { first: 1, last: 2, empty: false });
        assert_eq!(span_of(40.0, 196.0, &pages), Span { first: 0, last: 1, empty: false });
        assert_eq!(span_of(106.0, 106.0, &pages), Span { first: 1, last: 1, empty: true });
    }

    #[test]
    fn a_line_is_on_the_page_that_shows_it() {
        let pages = [(0.0, 90.0), (106.0, 196.0), (196.0, 250.0)];
        assert_eq!([0.0, 89.0, 106.0, 195.0, 196.0, 240.0].map(|y| page_at(&pages, y)), [0, 0, 1, 1, 2, 2]);
    }

    #[test]
    fn short_chapter_is_one_page() {
        let blocks = [text(0.0, 3, 30.0), text(106.0, 2, 30.0)];
        assert_eq!(page_ranges(&blocks, 500.0, 30.0), vec![(0.0, 166.0)]);
    }

    #[test]
    fn empty_chapter_is_one_page() {
        assert_eq!(page_ranges(&[], 500.0, 30.0), vec![(0.0, 0.0)]);
    }

    #[test]
    fn cuts_between_lines_never_through_one() {
        // One long paragraph of 30px lines; a 100px page holds 3 whole lines.
        let blocks = [text(0.0, 10, 30.0)];
        let pages = page_ranges(&blocks, 100.0, 30.0);
        assert_eq!(pages, vec![(0.0, 90.0), (90.0, 180.0), (180.0, 270.0), (270.0, 300.0)]);
        for (s, e) in &pages {
            assert!(e - s <= 100.0);
            assert_eq!(s % 30.0, 0.0, "page starts on a line");
        }
    }

    #[test]
    fn break_in_a_margin_starts_next_page_at_next_block() {
        // Paragraph ends at 90, next starts at 106; the page limit (100) falls
        // in the margin.
        let blocks = [text(0.0, 3, 30.0), text(106.0, 3, 30.0)];
        assert_eq!(page_ranges(&blocks, 100.0, 30.0), vec![(0.0, 100.0), (106.0, 196.0)]);
    }

    #[test]
    fn heading_moves_whole_to_next_page() {
        let blocks = [
            text(0.0, 2, 30.0),
            FlowBlock { top: 70.0, bottom: 120.0, lines: false },
            text(140.0, 2, 30.0),
        ];
        let pages = page_ranges(&blocks, 100.0, 30.0);
        assert_eq!(pages[0], (0.0, 70.0));
        assert_eq!(pages[1].0, 70.0);
    }

    #[test]
    fn image_taller_than_a_page_is_cut_rather_than_looping() {
        let blocks = [FlowBlock { top: 0.0, bottom: 250.0, lines: false }];
        let pages = page_ranges(&blocks, 100.0, 30.0);
        assert_eq!(pages, vec![(0.0, 100.0), (100.0, 200.0), (200.0, 250.0)]);
    }

    #[test]
    fn every_page_fits_and_pages_cover_the_text_in_order() {
        let lh = 17.0 * 1.85;
        let mut blocks = Vec::new();
        let mut y = 0.0;
        for i in 0..40 {
            let b = text(y, 1 + (i * 7) % 9, lh);
            y = b.bottom + 8.0;
            blocks.push(b);
        }
        let page_h = 611.0;
        let pages = page_ranges(&blocks, page_h, lh);
        assert!(pages.len() > 1);
        for w in pages.windows(2) {
            assert!(w[0].1 <= w[1].0 + 1e-9, "pages overlap: {w:?}");
        }
        for (s, e) in &pages {
            assert!(e - s <= page_h + EPS, "page too tall: {s}..{e}");
            // A page edge never falls strictly inside a line.
            for b in &blocks {
                for edge in [*s, *e] {
                    if edge > b.top + EPS && edge < b.bottom - EPS {
                        let into = (edge - b.top) / lh;
                        assert!((into - into.round()).abs() < 1e-6, "cut through a line at {edge}");
                    }
                }
            }
        }
        assert_eq!(pages.last().unwrap().1, blocks.last().unwrap().bottom);
    }
}
