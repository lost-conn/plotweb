//! The experimental two-column scene editor (`crate::editor_columns_settings`; off by
//! default, web only).
//!
//! With the switch on, a pane with room for it lays its scene out in columns as tall as the
//! pane, two at a time, and **turns** them instead of scrolling: a long scene is read down
//! the left column, down the right, and over, never up and down a pair of columns as tall as
//! the book. A pane without the room keeps the one scrolling column.
//!
//! The columns are the browser's: `[data-pm-editor]` is a multi-column box as tall as
//! `.editor-content`, which shows two columns of it and scrolls sideways. rinch draws the
//! caret and the selection against that box, places a click by the browser's own hit test
//! and shows the caret by `scrollIntoView`, so all of that holds in columns as it is. What
//! this adds:
//!
//! - **whole spreads**: whatever scrolls the text (the caret, Find, a comment's quote) stops
//!   on a spread, put right in the `scroll` event, before anything is painted;
//! - **the keys that move by lines** ([`key`]; `columns_motion`), which rinch works out from
//!   heights on the screen alone;
//! - the wheel, a swipe and the footer's arrows, which turn;
//! - **the place in the text** is kept when the pane changes size, or crosses the width that
//!   decides.
//!
//! Nothing here runs, listens or is drawn while the switch is off.

use rinch::prelude::NodeHandle;

/// The rules of the mode. The switch (`.keeps-size` on the workspace) also stops the chrome
/// from changing the editor's size as the author begins to write: a column a line taller
/// moves every word after it.
pub(super) const COLUMNS_CSS: &str = r#"
.editor-scroll[data-columns] { overflow: hidden; }
.editor-scroll[data-columns] > .editor-content {
    box-sizing: border-box; min-height: 0; height: 100%; max-width: none;
    padding: 28px 0 12px; overflow: hidden; touch-action: pinch-zoom;
}
.editor-scroll[data-columns] > #editor-main > [data-pm-editor] {
    height: 100%; padding: 0 24px;
    column-count: 2; column-gap: 48px; column-fill: auto; orphans: 1; widows: 1;
}
/* An odd last column still needs a whole spread to scroll to: a column more, and the
   margin past it, which what overflows does not count. */
.editor-scroll[data-columns] > #editor-main > [data-pm-editor]::after {
    content: ""; display: block; height: 1px; width: calc(100% + 24px); break-before: column;
}
.editor-scroll[data-columns] > #editor-main > [data-pm-editor] img { max-height: var(--pw-column-height); }
/* The scene's card and the footer as wide as the spread, which is never wider than this. */
.editor-layout:has(.editor-scroll[data-columns]) :is(.scene-card, .editor-footer) {
    max-width: calc(2 * (var(--pw-measure) - 48px)); padding-left: 24px; padding-right: 24px;
}
.columns-pager { display: flex; align-items: center; gap: 2px; font-size: 12px; color: var(--rinch-color-dimmed); }
.columns-pager span { min-width: 76px; text-align: center; font-variant-numeric: tabular-nums; }
.columns-pager button {
    font: inherit; font-size: 16px; line-height: 1; color: inherit; background: none; border: none;
    padding: 2px 8px; border-radius: 4px; cursor: pointer;
}
.columns-pager button:hover { background: var(--pw-hairline); }
.columns-pager button:disabled { opacity: .3; cursor: default; background: none; }
.keeps-size.is-writing:not(.keeps-bars) .editor-topbar,
.keeps-size.is-writing:not(.keeps-bars) .toolbar,
.keeps-size.is-writing:not(.keeps-bars) .chapter-backlinks,
.keeps-size.is-writing:not(.keeps-bars) .scene-card { opacity: 0; pointer-events: none; }
@media (min-width: 769px) {
    .keeps-size.is-writing:not(.keeps-bars) .editor-feedback-sidebar { opacity: 0; pointer-events: none; }
    .book-workspace.keeps-size.is-writing .book-sidebar { width: 276px; min-width: 276px; border-right-width: 1px; }
    /* Not the binder opened as a sheet, as in STAGE_CSS. */
    .keeps-size.is-writing .book-sidebar:not(.is-sheet) { opacity: 0; pointer-events: none; }
}
"#;

/// Where a scene is scrolled to, as [`go_to_place`] takes it: how far into the text the top
/// of the pane is, in px. In columns that is the columns before the one at the left, each as
/// tall as the pane.
pub(super) fn place_of(scroller: &NodeHandle) -> f64 {
    match spread(scroller) {
        Some((content, width, height)) => content.scroll_left() / (width / 2.0) * height,
        None => scroller.scroll_top(),
    }
}

/// Show the place `top` ([`place_of`]) again.
pub(super) fn go_to_place(scroller: &NodeHandle, top: f64) {
    match spread(scroller) {
        Some((content, width, height)) => {
            let column = (top / height + 0.01).floor().max(0.0);
            content.set_scroll_left((column / 2.0).floor() * width);
        }
        None => scroller.set_scroll_top(top),
    }
}

/// Whether the place `top` is shown (its text may not all be there yet).
pub(super) fn shows_place(scroller: &NodeHandle, top: f64) -> bool {
    let within = if let Some((_, _, height)) = spread(scroller) { 2.0 * height } else { 2.0 };
    let past = top - place_of(scroller);
    past > -2.0 && past < within
}

/// The box that turns its columns, its width and a column's height, while `scroller` shows
/// columns.
fn spread(scroller: &NodeHandle) -> Option<(NodeHandle, f64, f64)> {
    let height = scroller.get_attribute("data-columns")?.parse().ok()?;
    let content = scroller.query_selector(".editor-content")?;
    let width = content.client_width();
    (width > 1.0 && height > 1.0).then_some((content, width, height))
}

#[cfg(target_arch = "wasm32")]
pub(super) use web::{attach, detach, key, reveal, turn};

#[cfg(target_arch = "wasm32")]
mod web {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::rc::Rc;

    use rinch::prelude::*;
    use rinch_editor_core::{Pos, Selection};
    use wasm_bindgen::JsCast;
    use wasm_bindgen::closure::Closure;

    use super::super::columns_motion::{self as motion, Side, Spot, Text};
    use super::super::state::PaneState;
    use crate::panes_model::PaneId;
    use rinch_web::{CaretAffinity, EditorKey};

    /// Between the two columns, and what stands either side of them: half of it, so that a
    /// spread is exactly the box's width. As in `COLUMNS_CSS`.
    const GAP: f64 = 48.0;
    /// The narrowest column worth reading, some 52 characters of the editor's text.
    const NARROWEST: f64 = 400.0;
    /// `.editor-content`'s padding in one column, which its measure includes.
    const MEASURE_PADDING: f64 = 96.0;
    /// In a pane shorter than this (it folds, `STAGE_CSS`) a column is a few lines.
    const SHORTEST: f64 = 260.0;
    /// A wheel or a finger moved this far turns.
    const TURNS_AT: f64 = 45.0;
    /// One flick of a trackpad goes on for a while: one turn in this long.
    const TURN_EVERY_MS: f64 = 260.0;

    thread_local! {
        static VIEWS: RefCell<HashMap<PaneId, Rc<View>>> = RefCell::new(HashMap::new());
    }

    /// One pane's scene editor while the switch is on.
    struct View {
        pane: PaneState,
        /// `(first column shown, columns)`, for the footer; `None` in one column.
        pages: Signal<Option<(i32, i32)>>,
        /// `.editor-scroll`, and `.editor-content` in it.
        scroll: web_sys::HtmlElement,
        content: web_sys::HtmlElement,
        /// `--pw-measure`, in px.
        measure: f64,
        /// The spread shown.
        shown: Cell<i32>,
        /// The text at the top of what is shown, and whether the caret was in sight: what a
        /// new layout comes back to.
        top: RefCell<Option<web_sys::Range>>,
        caret_seen: Cell<bool>,
        /// The x Up and Down aim at, with the caret they left.
        aim: Cell<Option<(usize, f64)>>,
        /// A recount is owed at the next frame.
        counting: Cell<bool>,
        wheel: Cell<(f64, f64)>,
        turned_at: Cell<f64>,
        finger: Cell<Option<(f64, f64)>>,
        stop: RefCell<Vec<Box<dyn FnOnce()>>>,
    }

    /// Lay `pane`'s scenes out in columns where they fit, from now on. Its editor must be in
    /// the page.
    pub(in crate::pages::book) fn attach(pane: PaneState, pages: Signal<Option<(i32, i32)>>) {
        detach(pane.id);
        let Some(document) = crate::platform::document() else { return };
        let Some(scroll) = document
            .query_selector(&format!("[data-pane=\"{}\"] .editor-scroll", pane.id))
            .ok()
            .flatten()
            .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok())
        else {
            return;
        };
        let Some(content) = scroll
            .query_selector(".editor-content")
            .ok()
            .flatten()
            .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok())
        else {
            return;
        };
        let measure = crate::platform::window()
            .and_then(|w| w.get_computed_style(&content).ok().flatten())
            .and_then(|s| s.get_property_value("max-width").ok())
            .and_then(|w| w.trim_end_matches("px").parse::<f64>().ok())
            .unwrap_or(592.0);
        let view = Rc::new(View {
            pane,
            pages,
            scroll,
            content,
            measure,
            shown: Cell::new(0),
            top: RefCell::new(None),
            caret_seen: Cell::new(false),
            aim: Cell::new(None),
            counting: Cell::new(false),
            wheel: Cell::new((0.0, 0.0)),
            turned_at: Cell::new(0.0),
            finger: Cell::new(None),
            stop: RefCell::new(Vec::new()),
        });
        VIEWS.with(|v| v.borrow_mut().insert(pane.id, view.clone()));
        view.remember();
        view.listen();
        view.lay_out();
    }

    /// The pane is closed, or the page left.
    pub(in crate::pages::book) fn detach(pane: PaneId) {
        let Some(view) = VIEWS.with(|v| v.borrow_mut().remove(&pane)) else { return };
        for stop in view.stop.take() {
            stop();
        }
    }

    /// Turn `pane`'s spread by `by`, if it shows columns.
    pub(in crate::pages::book) fn turn(pane: PaneId, by: i32) {
        if let Some(view) = view_of(pane) {
            view.show(view.shown.get() + by);
        }
    }

    /// Show the spread `el` is on. `false` where there are no columns: the caller scrolls.
    pub(in crate::pages::book) fn reveal(pane: PaneId, el: &web_sys::Element) -> bool {
        let Some(view) = view_of(pane).filter(|v| v.on()) else { return false };
        view.show(view.column_at(el.get_bounding_client_rect().left()) / 2);
        true
    }

    /// The keys that move by lines, in columns. `true`: taken.
    pub(in crate::pages::book) fn key(pane: PaneId, key: &EditorKey<'_>) -> bool {
        let Some(view) = view_of(pane).filter(|v| v.on()) else { return false };
        let step = match key.key {
            _ if key.ctrl || key.meta || key.alt => return false,
            "ArrowUp" => Step::Line(false),
            "ArrowDown" => Step::Line(true),
            "Home" => Step::Edge(false),
            "End" => Step::Edge(true),
            "PageUp" => Step::Page(-2),
            "PageDown" => Step::Page(2),
            _ => return false,
        };
        view.step(step, key.shift)
    }

    #[derive(Clone, Copy)]
    enum Step {
        Line(bool),
        Edge(bool),
        Page(i32),
    }

    fn view_of(pane: PaneId) -> Option<Rc<View>> {
        VIEWS.with(|v| v.borrow().get(&pane).cloned())
    }

    impl View {
        fn on(&self) -> bool {
            // Not while the pane shows a note: its editor is the same one.
            self.scroll.has_attribute("data-columns") && self.scroll.offset_width() > 0
        }

        /// A spread's width.
        fn width(&self) -> f64 {
            (self.content.client_width() as f64).max(1.0)
        }

        /// The left edge of the first column, on the screen.
        fn origin(&self) -> f64 {
            self.content.get_bounding_client_rect().left() - scroll_left(&self.content) + GAP / 2.0
        }

        /// The column `x` (on the screen) is in.
        fn column_at(&self, x: f64) -> i32 {
            ((x - self.origin() + GAP / 2.0) / (self.width() / 2.0)).floor().max(0.0) as i32
        }

        /// One column or two, for the pane's size now; the text shown stays.
        fn lay_out(&self) {
            let (room, height) = (self.scroll.offset_width() as f64, self.scroll.offset_height() as f64);
            if room < 1.0 || height < 1.0 {
                return; // not shown: the pane shows a note, or a tab hides it
            }
            if room < 2.0 * (NARROWEST + GAP) || height < SHORTEST {
                if self.on() {
                    self.one_column();
                    self.come_back();
                }
                self.count();
                return;
            }
            // Columns no wider than the one column is. A whole and even width, so that every
            // spread starts on a whole pixel.
            let widest = 2.0 * (self.measure - MEASURE_PADDING + GAP);
            let width = (room.min(widest) / 2.0).floor() * 2.0;
            let style = self.content.style();
            let _ = style.set_property("width", &format!("{width}px"));
            let _ = self.scroll.set_attribute("data-columns", "1");
            let tall = self.editor().map_or(height, |el| el.client_height() as f64).max(1.0);
            let _ = self.scroll.set_attribute("data-columns", &tall.to_string());
            let _ = style.set_property("--pw-column-height", &format!("{}px", tall - 40.0));
            self.come_back();
            self.count();
        }

        fn one_column(&self) {
            let _ = self.scroll.remove_attribute("data-columns");
            let _ = self.content.style().remove_property("width");
            let _ = self.content.style().remove_property("--pw-column-height");
            self.content.set_scroll_left(0);
            self.shown.set(0);
        }

        fn editor(&self) -> Option<web_sys::Element> {
            self.content.query_selector("[data-pm-editor]").ok().flatten()
        }

        /// After the layout changed: what was shown is shown again. The caret, if it was in
        /// sight (the author is writing there), else the text that was at the top.
        fn come_back(&self) {
            let caret = self.caret_seen.get().then(|| self.head_rect()).flatten();
            let at = caret.map(|r| (r.x as f64, r.y as f64)).or_else(|| self.top_rect());
            if let Some((x, y)) = at {
                if self.on() {
                    self.shown.set(self.column_at(x) / 2);
                } else {
                    // The caret a third of the way down; the top line at the top.
                    let edge = self.scroll.get_bounding_client_rect().top();
                    let down = if caret.is_some() { self.scroll.client_height() as f64 / 3.0 } else { 8.0 };
                    self.scroll.set_scroll_top(self.scroll.scroll_top() + (y - edge - down) as i32);
                }
            }
            if self.on() {
                self.show(self.shown.get());
            } else {
                self.remember();
            }
        }

        /// Where the text that was at the top is now.
        fn top_rect(&self) -> Option<(f64, f64)> {
            let top = self.top.borrow();
            let range = top.as_ref()?;
            let node = range.start_container().ok()?;
            if !node.is_connected() || !self.content.contains(Some(&node)) {
                return None;
            }
            // The last piece: a character after a wrap has an empty one at the end of the
            // line before, which can be a column away.
            let rect = match range.get_client_rects().and_then(|r| r.item(r.length().checked_sub(1)?)) {
                Some(rect) => rect,
                None => node.dyn_ref::<web_sys::Element>().cloned().or_else(|| node.parent_element())?.get_bounding_client_rect(),
            };
            Some((rect.left(), rect.top()))
        }

        fn head_rect(&self) -> Option<rinch_core::reactive::ElementBounds> {
            let handle = self.pane.handle.try_get()?;
            handle.caret_rect(handle.selection().head())
        }

        /// Note what is shown, to come back to it ([`Self::come_back`]).
        fn remember(&self) {
            let shown = self.content.get_bounding_client_rect();
            let pane = self.scroll.get_bounding_client_rect();
            self.caret_seen.set(self.head_rect().is_some_and(|r| {
                let (x, y) = (r.x as f64, r.y as f64);
                x >= shown.left() && x <= shown.right() && y >= pane.top() && y <= pane.bottom()
            }));
            // A little inside the first line, wherever its paragraph's margin ends.
            let x = shown.left() + if self.on() { GAP / 2.0 } else { MEASURE_PADDING / 2.0 } + 2.0;
            let top = (1..12).find_map(|i| {
                let range = range_at(x, pane.top().max(0.0) + f64::from(i) * 12.0)?;
                let node = range.start_container().ok()?;
                self.editor()?.contains(Some(&node)).then_some(range)
            });
            if top.is_some() {
                *self.top.borrow_mut() = top;
            }
        }

        /// Show spread `spread`, or the last there is.
        fn show(&self, spread: i32) {
            if !self.on() {
                return;
            }
            let spread = spread.clamp(0, (self.columns() - 1).max(0) / 2);
            self.shown.set(spread);
            set_scroll_left(&self.content, f64::from(spread) * self.width());
            self.remember();
            self.count();
        }

        /// How many columns the text fills: all that there are to scroll to but the empty
        /// one after them (`::after` in `COLUMNS_CSS`).
        fn columns(&self) -> i32 {
            let all = f64::from(self.content.scroll_width()) / (self.width() / 2.0);
            (all.round() as i32 - 1).max(1)
        }

        fn count(&self) {
            let pages = self.on().then(|| (self.shown.get() * 2, self.columns()));
            if self.pages.try_get().is_some_and(|was| was != pages) {
                self.pages.set(pages);
            }
        }

        /// Something scrolled the text: on to the spread it was going to.
        fn scrolled(&self) {
            if !self.on() {
                self.remember();
                return;
            }
            // The columns are as tall as the box; only something sticking out scrolls it down.
            if self.content.scroll_top() != 0 {
                self.content.set_scroll_top(0);
            }
            let (left, width) = (scroll_left(&self.content), self.width());
            let shown = f64::from(self.shown.get());
            let off = left - shown * width;
            if off.abs() < 1.0 {
                return;
            }
            // Brought just into view at one edge, what is wanted is on the spread that edge
            // came from; a place set outright is a spread already.
            let to = left / width;
            let spread = if (to - to.round()).abs() * width < 1.0 {
                to.round()
            } else if off > 0.0 {
                to.ceil()
            } else {
                to.floor()
            };
            self.show(spread as i32);
        }

        /// The wheel or a finger went `by` px: a turn, if that is far enough and the last
        /// one is over.
        fn moved(&self, by: f64, now: f64) {
            if by.abs() < TURNS_AT || now - self.turned_at.get() < TURN_EVERY_MS {
                return;
            }
            self.turned_at.set(now);
            self.wheel.set((0.0, now));
            self.show(self.shown.get() + if by > 0.0 { 1 } else { -1 });
        }

        fn step(&self, step: Step, extend: bool) -> bool {
            let Some(handle) = self.pane.handle.try_get() else { return false };
            // A table's cells stand side by side; rinch knows its way about them.
            if handle.in_node_type("table") {
                return false;
            }
            let selection = handle.selection();
            let head = selection.head();
            let text = Laid { view: self, handle: &handle, lines: hard_lines(&handle.doc()) };
            let Some(on) = handle.caret_rect(head).map(|r| self.spot(&r)) else { return false };
            let aim = self.aim.get().filter(|(pos, _)| *pos == head.0).map_or(on.x, |(_, x)| x);
            let to = match step {
                Step::Line(down) => motion::vertical(&text, head.0, &on, down, aim),
                Step::Edge(end) => motion::line_edge(&text, head.0, &on, end),
                Step::Page(columns) => motion::page(&text, &on, columns, aim),
            };
            let Some((pos, side)) = to else { return false };
            self.aim.set((!matches!(step, Step::Edge(_))).then_some((pos, aim)));
            let to = if extend { Selection::text(selection.anchor(), Pos(pos)) } else { Selection::cursor(Pos(pos)) };
            handle.set_selection_with_affinity(to, affinity(side));
            if extend {
                // rinch shows a caret it moved, never the end of a selection; here it can
                // be a whole spread away.
                handle.scroll_into_view(Pos(pos), Pos(pos));
            }
            true
        }

        fn spot(&self, rect: &rinch_core::reactive::ElementBounds) -> Spot {
            let column = self.column_at(rect.x as f64);
            Spot {
                column,
                x: rect.x as f64 - self.origin() - f64::from(column) * self.width() / 2.0,
                top: rect.y as f64,
                height: rect.height as f64,
            }
        }

        fn listen(self: &Rc<Self>) {
            let mut stop = self.stop.borrow_mut();
            let mut on = |target: &web_sys::EventTarget, name: &'static str, f: Box<dyn Fn(&View, web_sys::Event)>| {
                let view = Rc::downgrade(self);
                let hear = Closure::<dyn FnMut(web_sys::Event)>::new(move |event| {
                    if let Some(view) = view.upgrade().filter(|v| v.pane.handle.is_alive()) {
                        f(&view, event);
                    }
                });
                let options = web_sys::AddEventListenerOptions::new();
                options.set_passive(false);
                target
                    .add_event_listener_with_callback_and_add_event_listener_options(
                        name,
                        hear.as_ref().unchecked_ref(),
                        &options,
                    )
                    .ok();
                let target = target.clone();
                stop.push(Box::new(move || {
                    target.remove_event_listener_with_callback(name, hear.as_ref().unchecked_ref()).ok();
                }));
            };
            on(&self.content, "scroll", Box::new(|view, _| view.scrolled()));
            on(&self.scroll, "scroll", Box::new(|view, _| view.scrolled()));
            on(&self.scroll, "wheel", Box::new(|view, event| {
                let Some(event) = event.dyn_ref::<web_sys::WheelEvent>() else { return };
                if !view.on() || event.ctrl_key() {
                    return;
                }
                event.prevent_default();
                let (x, y) = (event.delta_x(), event.delta_y());
                let by = if y.abs() >= x.abs() { y } else { x };
                // Lines, or pages.
                let by = by * [1.0, 24.0, 400.0][(event.delta_mode() as usize).min(2)];
                let now = event.time_stamp();
                let (so_far, last) = view.wheel.get();
                let so_far = if now - last > TURN_EVERY_MS || so_far * by < 0.0 { by } else { so_far + by };
                view.wheel.set((so_far, now));
                view.moved(so_far, now);
            }));
            on(&self.scroll, "touchstart", Box::new(|view, event| {
                let event = event.dyn_ref::<web_sys::TouchEvent>();
                view.finger.set(event.filter(|e| e.touches().length() == 1).and_then(|e| touch_at(&e.touches())));
            }));
            on(&self.scroll, "touchend", Box::new(|view, event| {
                let (Some(from), Some(event)) = (view.finger.take(), event.dyn_ref::<web_sys::TouchEvent>()) else {
                    return;
                };
                let Some(to) = touch_at(&event.changed_touches()).filter(|_| view.on()) else { return };
                let (x, y) = (from.0 - to.0, from.1 - to.1);
                view.moved(if y.abs() >= x.abs() { y } else { x }, event.time_stamp());
            }));

            // The pane's size: a window, a divider, a rail opening.
            let view = Rc::downgrade(self);
            let resized = Closure::<dyn FnMut()>::new(move || {
                if let Some(view) = view.upgrade().filter(|v| v.pane.handle.is_alive()) {
                    view.lay_out();
                }
            });
            if let Ok(observer) = web_sys::ResizeObserver::new(resized.as_ref().unchecked_ref()) {
                observer.observe(&self.scroll);
                stop.push(Box::new(move || {
                    observer.disconnect();
                    drop(resized);
                }));
            }
            // The text: typed, synced in, another scene opened. Counted once a frame.
            let view = Rc::downgrade(self);
            let edited = Closure::<dyn FnMut()>::new(move || {
                let Some(owed) = view.upgrade().filter(|v| v.pane.handle.is_alive() && !v.counting.replace(true)) else {
                    return;
                };
                let frame = Closure::once_into_js(move || {
                    owed.counting.set(false);
                    if owed.pane.handle.is_alive() {
                        // Fewer columns than were shown: the last there are.
                        let last = (owed.columns() - 1).max(0) / 2;
                        if owed.on() && owed.shown.get() > last {
                            owed.show(last);
                        }
                        owed.count();
                    }
                });
                if let Some(window) = crate::platform::window() {
                    window.request_animation_frame(frame.unchecked_ref()).ok();
                }
            });
            if let Ok(observer) = web_sys::MutationObserver::new(edited.as_ref().unchecked_ref()) {
                let what = web_sys::MutationObserverInit::new();
                what.set_child_list(true);
                what.set_character_data(true);
                what.set_subtree(true);
                observer.observe_with_options(&self.content, &what).ok();
                stop.push(Box::new(move || {
                    observer.disconnect();
                    drop(edited);
                }));
            }
        }
    }

    /// A scene as laid out: what `columns_motion` measures.
    struct Laid<'a> {
        view: &'a View,
        handle: &'a crate::rinch_backend::EditorHandle,
        lines: Vec<(usize, usize)>,
    }

    impl Text for Laid<'_> {
        fn lines(&self) -> &[(usize, usize)] {
            &self.lines
        }
        fn spot(&self, pos: usize, side: Side) -> Option<Spot> {
            self.handle.caret_rect_with_affinity(Pos(pos), affinity(side)).map(|r| self.view.spot(&r))
        }
    }

    fn affinity(side: Side) -> CaretAffinity {
        match side {
            Side::Up => CaretAffinity::Upstream,
            Side::Down => CaretAffinity::Downstream,
        }
    }

    /// The first and last caret position of every hard line: each paragraph, cut at its line
    /// breaks.
    fn hard_lines(doc: &rinch_editor_core::Node) -> Vec<(usize, usize)> {
        let mut lines = Vec::new();
        doc.nodes_between(0, doc.content_size(), &mut |node, pos, _| {
            if !node.is_textblock() {
                return true;
            }
            let (mut start, mut at) = (pos + 1, pos + 1);
            for i in 0..node.child_count() {
                let child = node.child(i);
                if child.type_name() == "hard_break" {
                    lines.push((start, at));
                    start = at + child.node_size();
                }
                at += child.node_size();
            }
            lines.push((start, at));
            false
        });
        lines
    }

    /// The character under a point on the screen (`caretPositionFromPoint`, or the older
    /// call where a browser lacks it). Not the bare boundary before it: at a line's start
    /// that is also the end of the line above.
    fn range_at(x: f64, y: f64) -> Option<web_sys::Range> {
        let document = crate::platform::document()?;
        let call = |name: &str| {
            let f = js_sys::Reflect::get(&document, &name.into()).ok()?.dyn_into::<js_sys::Function>().ok()?;
            f.call2(&document, &x.into(), &y.into()).ok().filter(|v| !v.is_null() && !v.is_undefined())
        };
        if let Some(at) = call("caretPositionFromPoint") {
            let node = js_sys::Reflect::get(&at, &"offsetNode".into()).ok()?.dyn_into::<web_sys::Node>().ok()?;
            let offset = js_sys::Reflect::get(&at, &"offset".into()).ok()?.as_f64()? as u32;
            let range = document.create_range().ok()?;
            range.set_start(&node, offset).ok()?;
            range.set_end(&node, offset).ok()?;
            return Some(with_a_character(range));
        }
        call("caretRangeFromPoint")?.dyn_into().ok().map(with_a_character)
    }

    fn with_a_character(range: web_sys::Range) -> web_sys::Range {
        if let (Ok(node), Ok(offset)) = (range.start_container(), range.start_offset())
            && node.dyn_ref::<web_sys::Text>().is_some_and(|t| offset < t.length())
        {
            let _ = range.set_end(&node, offset + 1);
        }
        range
    }

    fn touch_at(touches: &web_sys::TouchList) -> Option<(f64, f64)> {
        touches.get(0).map(|t| (t.client_x() as f64, t.client_y() as f64))
    }

    // web-sys reads and writes these in whole pixels; a browser zoomed in has parts of one.
    fn scroll_left(el: &web_sys::Element) -> f64 {
        js_sys::Reflect::get(el, &"scrollLeft".into()).ok().and_then(|v| v.as_f64()).unwrap_or(0.0)
    }

    fn set_scroll_left(el: &web_sys::Element, left: f64) {
        let _ = js_sys::Reflect::set(el, &"scrollLeft".into(), &left.into());
    }
}
