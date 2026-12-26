//! Where a reader is: the contents they turn through, one page's markup, and places in
//! it that survive the text around them changing.
//!
//! A page (`plotweb_common::ReaderPage`) is a chapter with its scenes, or a part's title
//! page; the reader cuts it into screens. A place is kept as **a section and a screen
//! counted from where that section starts** ([`Place`]), which is what reading progress
//! and bookmarks store. So a place saved before pages were composed (a scene's id and
//! the screen it was on when it stood alone) is found inside the chapter that holds the
//! scene now, and one saved today holds when scenes are added before it.
//!
//! Pure code, host-tested; `pages/reader.rs` measures and draws.

use plotweb_common::tree::{Opening, PageKind};
use plotweb_common::{BetaReaderView, ReaderChapter, ReaderPage, ReaderPageContent, ReaderPageSection};

/// The pages of `view`: the server's, or a page a chapter when it sent none (a flat
/// book, a copy pinned before pages existed, an older server).
pub fn pages_of(view: &BetaReaderView) -> Vec<ReaderPage> {
    view.pages.clone().unwrap_or_else(|| {
        view.chapters
            .iter()
            .map(|c| ReaderPage {
                id: c.id.clone(),
                title: c.title.clone(),
                kind: PageKind::Text,
                depth: 0,
                sections: vec![c.id.clone()],
            })
            .collect()
    })
}

/// The page section `id` is on.
pub fn page_holding<'a>(pages: &'a [ReaderPage], id: &str) -> Option<&'a ReaderPage> {
    pages.iter().find(|p| p.sections.iter().any(|s| s == id))
}

/// A chapter served on its own, as the page it makes.
pub fn single(ReaderChapter { chapter, places }: ReaderChapter) -> ReaderPageContent {
    ReaderPageContent {
        id: chapter.id.clone(),
        title: chapter.title,
        kind: PageKind::Text,
        sections: vec![ReaderPageSection {
            id: chapter.id,
            opening: Opening::Plain,
            title: None,
            level: 0,
            content: chapter.content,
        }],
        places,
    }
}

// ── Markup ───────────────────────────────────────────────────────────────────

/// A page's HTML. `text` renders one section's stored content and must return safe
/// HTML: it goes in as it is, in a `div.rd-section` of its own, which is where marks,
/// selections and places find the section (`data-section` is its index on the page).
/// What the composition adds (a break, a title) stands between those, never inside one.
pub fn page_html(page: &ReaderPageContent, text: impl Fn(&str) -> String) -> String {
    let mut out = String::new();
    let title_page = page.kind == PageKind::Title;
    if title_page {
        out.push_str(&format!("<div class=\"rd-title-page\"><h1>{}</h1></div>", escape(&page.title)));
    } else if page.sections.iter().all(|s| s.content.is_empty()) {
        // The placeholder is in no section, so nobody can comment on it.
        out.push_str("<p><em>This chapter is empty.</em></p>");
    }
    for (i, section) in page.sections.iter().enumerate() {
        match section.opening {
            Opening::Plain => {}
            Opening::Break => out.push_str("<hr class=\"rd-break\">"),
            Opening::Title => {
                // The page's own title is in the header, so its scenes start at h2.
                let n = (section.level.max(1) + 1).min(6);
                let title = escape(section.title.as_deref().unwrap_or_default());
                out.push_str(&format!("<h{n} class=\"rd-scene-title\">{title}</h{n}>"));
            }
        }
        let html = if section.content.is_empty() { String::new() } else { text(&section.content) };
        out.push_str(&format!("<div class=\"rd-section\" data-section=\"{i}\">{html}</div>"));
    }
    out
}

fn escape(text: &str) -> String {
    plotweb_common::markdown::decode_entities(text)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

// ── Spreads ──────────────────────────────────────────────────────────────────
//
// Where the window has room, two screens are shown side by side, each exactly the column
// a narrower window shows by itself. So a **screen stays one column**, whatever shows it:
// the number in a stored place, a bookmark or the folio names the same text in both
// layouts, and only turning (two at a time) and which screen stands on the left know
// about spreads.

/// Between the two columns of a spread (px).
pub const GUTTER: f64 = 56.0;

/// Kept clear at either edge of the window: the margins that turn the page
/// (`.reader-turn`).
const TURN_MARGIN: f64 = 64.0;

/// How wide two pages side by side are, if they fit in `room`: `page` is one page's width
/// with its `pad` either side. Where a page is as wide as the window (a phone), they never
/// do.
pub fn spread_width(room: f64, page: f64, pad: f64) -> Option<f64> {
    let width = 2.0 * (page - 2.0 * pad) + GUTTER + 2.0 * pad;
    (page > 1.0 && width + 2.0 * TURN_MARGIN <= room).then_some(width)
}

/// The first screen shown when `screen` is, `columns` at a time.
pub fn spread_of(screen: i32, columns: i32) -> i32 {
    let screen = screen.max(0);
    screen - screen % columns.max(1)
}

/// The number (from 1) of the last screen shown with `first`.
pub fn last_shown(first: i32, columns: i32, total: i32) -> i32 {
    (first + columns.max(1)).min(total.max(1))
}

/// "3 / 9", or "3–4 / 9" on a spread.
pub fn folio(first: i32, columns: i32, total: i32) -> String {
    let (from, to) = (first + 1, last_shown(first, columns, total));
    if to > from { format!("{from}\u{2013}{to} / {total}") } else { format!("{from} / {total}") }
}

// ── Places ───────────────────────────────────────────────────────────────────

/// Where to open a page, or where the reader is in it.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    /// `screen` screens after the start of `section`.
    Section { section: String, screen: i32 },
    /// The page's last screen (turning back from the next page).
    End,
}

impl Place {
    pub fn start_of(section: &str) -> Place {
        Place::Section { section: section.to_string(), screen: 0 }
    }
}

/// The screens a section was laid out on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub first: i32,
    pub last: i32,
    /// It takes no room: it has no text.
    pub empty: bool,
}

/// The screens section `i` is on. The page's first starts where the page does: what
/// stands above its text (a part's title, which can fill a short screen by itself) is
/// part of it, and opening the page shows that.
fn span_of(spans: &[Span], i: usize) -> Option<Span> {
    let span = *spans.get(i)?;
    Some(match (i, span.empty) {
        (0, true) => Span { first: 0, last: 0, ..span },
        (0, false) => Span { first: 0, ..span },
        _ => span,
    })
}

/// The screen `place` is on, among `total`.
pub fn screen_of(place: &Place, page: &ReaderPageContent, spans: &[Span], total: i32) -> i32 {
    let end = (total - 1).max(0);
    let Place::Section { section, screen } = place else { return end };
    let screen = (*screen).max(0);
    // A page of one section is a chapter as it always was: the nearest screen to the
    // one asked for.
    if page.sections.len() <= 1 {
        return screen.min(end);
    }
    let Some(span) =
        page.sections.iter().position(|s| &s.id == section).and_then(|i| span_of(spans, i))
    else {
        return 0;
    };
    // Past the section's end (it was read on a smaller screen, or was longer then): its
    // last screen, as for a chapter.
    span.first.saturating_add(screen).min(span.last).clamp(0, end)
}

/// Where the reader is on `screen`: in the section at the top of it. On the screen with
/// a part's title that is the part, even when it has no text and a scene starts below.
pub fn place_at(screen: i32, page: &ReaderPageContent, spans: &[Span]) -> Option<Place> {
    if page.kind == PageKind::Title && screen <= 0 {
        return page.sections.first().map(|s| Place::start_of(&s.id));
    }
    let spans: Vec<Span> = (0..spans.len()).filter_map(|i| span_of(spans, i)).collect();
    let at = spans
        .iter()
        .position(|s| !s.empty && s.first <= screen && screen <= s.last)
        .or_else(|| spans.iter().rposition(|s| s.first <= screen))
        .unwrap_or(0);
    let section = page.sections.get(at)?.id.clone();
    let first = if page.sections.len() <= 1 { 0 } else { spans.get(at).map_or(0, |s| s.first) };
    Some(Place::Section { section, screen: (screen - first).max(0) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(id: &str, kind: PageKind, depth: usize, sections: &[&str]) -> ReaderPage {
        ReaderPage {
            id: id.into(),
            title: id.to_uppercase(),
            kind,
            depth,
            sections: sections.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn content(kind: PageKind, sections: &[(&str, Opening, &str)]) -> ReaderPageContent {
        ReaderPageContent {
            id: sections[0].0.into(),
            title: "A <b>title</b>".into(),
            kind,
            sections: sections
                .iter()
                .map(|(id, opening, text)| ReaderPageSection {
                    id: id.to_string(),
                    opening: *opening,
                    title: (*opening == Opening::Title).then(|| format!("{id} & co")),
                    level: 1,
                    content: text.to_string(),
                })
                .collect(),
            places: Default::default(),
        }
    }

    fn at(section: &str, screen: i32) -> Place {
        Place::Section { section: section.into(), screen }
    }

    fn span(first: i32, last: i32) -> Span {
        Span { first, last, empty: false }
    }

    #[test]
    fn a_view_without_pages_is_a_page_a_chapter() {
        let mut view: BetaReaderView = serde_json::from_value(serde_json::json!({
            "book_title": "B", "book_description": "", "reader_name": "R",
            "chapters": [
                { "id": "c1", "title": "C1", "sort_order": 0 },
                { "id": "c2", "title": "C2", "sort_order": 1 }
            ]
        }))
        .expect("what an older server sends");
        let pages = pages_of(&view);
        assert_eq!(pages, [page("c1", PageKind::Text, 0, &["c1"]), page("c2", PageKind::Text, 0, &["c2"])]);
        assert_eq!(page_holding(&pages, "c2").map(|p| p.id.as_str()), Some("c2"));
        assert!(page_holding(&pages, "gone").is_none());
        view.pages = Some(vec![page("c1", PageKind::Text, 0, &["c1", "c2"])]);
        assert_eq!(pages_of(&view).len(), 1);
    }

    #[test]
    fn a_part_opens_on_its_title() {
        // On a short screen the title fills the first by itself, so everything in a
        // section is on later ones. With and without text of the part's own.
        let page = content(PageKind::Title, &[("p", Opening::Plain, "a"), ("s", Opening::Break, "b")]);
        let full = [span(1, 2), span(2, 4)];
        let bare = [Span { first: 1, last: 1, empty: true }, span(1, 4)];
        for (spans, places) in [
            (full, [at("p", 0), at("p", 1), at("p", 2), at("s", 1), at("s", 2)]),
            (bare, [at("p", 0), at("s", 0), at("s", 1), at("s", 2), at("s", 3)]),
        ] {
            for (screen, place) in places.into_iter().enumerate() {
                assert_eq!(screen_of(&place, &page, &spans, 5), screen as i32);
                assert_eq!(place_at(screen as i32, &page, &spans), Some(place));
            }
            // The page it had to itself before its scenes flowed onto it.
            assert!(screen_of(&at("p", 9), &page, &spans, 5) <= 2);
        }
        // With room for both, the screen with the title is also where the scene starts,
        // but a reader there is at the part: on a narrower one the title stays.
        let spans = [Span { first: 0, last: 0, empty: true }, span(0, 1)];
        assert_eq!(place_at(0, &page, &spans), Some(at("p", 0)));
        assert_eq!(place_at(1, &page, &spans), Some(at("s", 1)));
        assert_eq!(screen_of(&at("s", 0), &page, &spans, 2), 0);
    }

    #[test]
    fn each_section_is_wrapped_and_the_marks_between_stand_outside() {
        let html = page_html(
            &content(
                PageKind::Text,
                &[("c", Opening::Plain, "a"), ("s", Opening::Break, "b"), ("t", Opening::Title, "c")],
            ),
            |t| format!("<p>{t}</p>"),
        );
        assert_eq!(
            html,
            "<div class=\"rd-section\" data-section=\"0\"><p>a</p></div>\
             <hr class=\"rd-break\">\
             <div class=\"rd-section\" data-section=\"1\"><p>b</p></div>\
             <h2 class=\"rd-scene-title\">t &amp; co</h2>\
             <div class=\"rd-section\" data-section=\"2\"><p>c</p></div>"
        );
    }

    #[test]
    fn a_title_page_shows_its_title_and_never_says_it_is_empty() {
        let html = page_html(&content(PageKind::Title, &[("p", Opening::Plain, "")]), |_| unreachable!());
        assert!(html.contains("<h1>A &lt;b&gt;title&lt;/b&gt;</h1>"), "{html}");
        assert!(!html.contains("empty"), "{html}");
        let html = page_html(&content(PageKind::Text, &[("c", Opening::Plain, "")]), |_| unreachable!());
        assert!(html.contains("This chapter is empty."), "{html}");
        // A chapter whose text is all in its scenes is not empty.
        let full = content(PageKind::Text, &[("c", Opening::Plain, ""), ("s", Opening::Plain, "b")]);
        assert!(!page_html(&full, str::to_string).contains("empty"));
    }

    #[test]
    fn a_place_is_found_from_its_sections_start() {
        let page = content(
            PageKind::Text,
            &[("c", Opening::Plain, "a"), ("s1", Opening::Break, "b"), ("s2", Opening::Break, "c")],
        );
        // c on screens 0-2, s1 from the foot of 2 to 5, s2 on 5-6.
        let spans = [span(0, 2), span(2, 5), span(5, 6)];
        let go = |p: Place| screen_of(&p, &page, &spans, 7);
        assert_eq!(go(at("c", 0)), 0);
        assert_eq!(go(at("s1", 0)), 2);
        assert_eq!(go(at("s1", 2)), 4);
        assert_eq!(go(at("s1", 9)), 5, "saved on a smaller screen: the section's end");
        assert_eq!(go(at("s2", i32::MAX)), 6);
        assert_eq!(go(at("c", 9)), 2);
        assert_eq!(go(at("gone", 3)), 0);
        assert_eq!(go(Place::End), 6);
        assert_eq!(go(at("s1", -4)), 2);
        // Back: the section at the top of the screen, and the same screen again.
        for screen in 0..7 {
            let place = place_at(screen, &page, &spans).unwrap();
            assert_eq!(go(place), screen);
        }
        assert_eq!(place_at(2, &page, &spans), Some(at("c", 2)));
        assert_eq!(place_at(3, &page, &spans), Some(at("s1", 1)));
    }

    #[test]
    fn a_section_without_text_holds_no_place_of_its_own() {
        let page = content(PageKind::Text, &[("c", Opening::Plain, ""), ("s", Opening::Plain, "b")]);
        let spans = [Span { first: 0, last: 0, empty: true }, span(0, 3)];
        assert_eq!(place_at(0, &page, &spans), Some(at("s", 0)));
        assert_eq!(place_at(2, &page, &spans), Some(at("s", 2)));
        // Nothing measured (or a part with only a title): still somewhere.
        assert_eq!(place_at(0, &page, &[]), Some(at("c", 0)));
        assert_eq!(screen_of(&at("s", 1), &page, &[], 1), 0);
    }

    #[test]
    fn a_spread_needs_room_for_two_whole_pages() {
        // Two columns as wide as the one, the gutter, the margins and the page turns.
        assert_eq!(spread_width(1332.0, 592.0, 18.0), Some(1204.0));
        assert_eq!(spread_width(1331.0, 592.0, 18.0), None);
        // A window no wider than its page: a phone, or anything before it is laid out.
        assert_eq!(spread_width(375.0, 375.0, 18.0), None);
        assert_eq!(spread_width(1440.0, 0.0, 18.0), None);
    }

    #[test]
    fn a_stored_place_is_the_same_text_in_both_layouts() {
        let page = content(
            PageKind::Text,
            &[("c", Opening::Plain, "a"), ("s1", Opening::Break, "b"), ("s2", Opening::Break, "c")],
        );
        let (spans, total) = ([span(0, 2), span(2, 5), span(5, 6)], 7);
        let shows = |columns: i32, place: &Place| {
            let first = spread_of(screen_of(place, &page, &spans, total), columns);
            first..first + columns
        };
        for screen in 0..total {
            // Saved in one column: the spread that opens there shows that screen.
            let saved = place_at(screen, &page, &spans).unwrap();
            assert_eq!(shows(1, &saved), screen..screen + 1);
            assert!(shows(2, &saved).contains(&screen), "{saved:?}");
            // Saved on a spread (its left screen): opens as its left screen, and on it again.
            let left = spread_of(screen, 2);
            let saved = place_at(left, &page, &spans).unwrap();
            assert_eq!(shows(1, &saved), left..left + 1);
            assert_eq!(shows(2, &saved), left..left + 2);
        }
        // The end of an odd number of screens: a spread with its left one filled.
        assert_eq!(shows(2, &Place::End), 6..8);
    }

    #[test]
    fn the_folio_counts_screens_not_spreads() {
        assert_eq!(folio(2, 1, 7), "3 / 7");
        assert_eq!(folio(2, 2, 7), "3\u{2013}4 / 7");
        assert_eq!(folio(6, 2, 7), "7 / 7");
        assert_eq!(folio(0, 2, 1), "1 / 1");
        assert_eq!((last_shown(6, 2, 7), last_shown(0, 2, 7), last_shown(3, 1, 7)), (7, 2, 4));
        assert_eq!((spread_of(5, 1), spread_of(5, 2), spread_of(4, 2), spread_of(-3, 2)), (5, 4, 4, 0));
    }

    #[test]
    fn a_page_of_one_section_keeps_the_nearest_screen() {
        let page = content(PageKind::Text, &[("c", Opening::Plain, "a")]);
        let spans = [span(0, 3)];
        assert_eq!(screen_of(&at("c", 2), &page, &spans, 4), 2);
        assert_eq!(screen_of(&at("c", 99), &page, &spans, 4), 3);
        assert_eq!(place_at(3, &page, &spans), Some(at("c", 3)));
    }
}
