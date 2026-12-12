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
use plotweb_common::{BetaReaderView, Chapter, ReaderPage, ReaderPageContent, ReaderPageSection};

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

/// The number a page goes by in the contents: its place among the chapters. A part's
/// title page has none.
pub fn chapter_number(pages: &[ReaderPage], id: &str) -> Option<usize> {
    let at = pages.iter().position(|p| p.id == id && p.kind == PageKind::Text)?;
    Some(pages[..=at].iter().filter(|p| p.kind == PageKind::Text).count())
}

pub fn chapter_total(pages: &[ReaderPage]) -> usize {
    pages.iter().filter(|p| p.kind == PageKind::Text).count()
}

/// A chapter served on its own, as the page it makes.
pub fn single(chapter: Chapter) -> ReaderPageContent {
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
        page.sections.iter().position(|s| &s.id == section).and_then(|i| spans.get(i))
    else {
        return 0;
    };
    let at = span.first.saturating_add(screen);
    // Past the section's end the number means nothing here (it was saved when the
    // section was longer, or on a smaller screen): its start.
    (if at <= span.last { at } else { span.first }).clamp(0, end)
}

/// Where the reader is on `screen`: in the section at the top of it.
pub fn place_at(screen: i32, page: &ReaderPageContent, spans: &[Span]) -> Option<Place> {
    let holds = |s: &Span| s.first <= screen && screen <= s.last;
    let at = spans
        .iter()
        .position(|s| !s.empty && holds(s))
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
        assert_eq!((chapter_number(&pages, "c2"), chapter_total(&pages)), (Some(2), 2));
        view.pages = Some(vec![page("c1", PageKind::Text, 0, &["c1", "c2"])]);
        assert_eq!(pages_of(&view).len(), 1);
    }

    #[test]
    fn title_pages_are_listed_but_not_counted() {
        let pages = [
            page("p1", PageKind::Title, 0, &["p1"]),
            page("c1", PageKind::Text, 1, &["c1", "s1"]),
            page("p2", PageKind::Title, 0, &["p2"]),
            page("c2", PageKind::Text, 1, &["c2"]),
        ];
        assert_eq!(chapter_number(&pages, "p1"), None);
        assert_eq!(chapter_number(&pages, "c1"), Some(1));
        assert_eq!(chapter_number(&pages, "c2"), Some(2));
        assert_eq!(chapter_total(&pages), 2);
        assert_eq!(page_holding(&pages, "s1").map(|p| p.id.as_str()), Some("c1"));
        assert!(page_holding(&pages, "gone").is_none());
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
        assert_eq!(go(at("s1", 9)), 2, "a number from before: the section's start");
        assert_eq!(go(at("s2", i32::MAX)), 5);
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
    fn a_page_of_one_section_keeps_the_nearest_screen() {
        let page = content(PageKind::Text, &[("c", Opening::Plain, "a")]);
        let spans = [span(0, 3)];
        assert_eq!(screen_of(&at("c", 2), &page, &spans, 4), 2);
        assert_eq!(screen_of(&at("c", 99), &page, &spans, 4), 3);
        assert_eq!(place_at(3, &page, &spans), Some(at("c", 3)));
    }
}
