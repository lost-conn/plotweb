//! Where a beta link's reader has to stop: the field that says it, and under it the
//! manuscript's outline to choose from ("Whole manuscript", then every part, chapter and
//! scene its readers see, numbered as in the binder). Used by a link's two sheets and by
//! what new links start from (`beta_links`).
//!
//! It opens in the flow of the form, not over it: a sheet scrolls, and keeps the keyboard
//! to itself. In the list the arrows, Home and End go from place to place, Enter or Space
//! takes one, Escape closes it; the keyboard is then back on the field.

use rinch::prelude::*;

use crate::binder_model::StopRow;

/// The most rows a list has before it gets a field to find one by.
const SHORT: usize = 12;

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum LinkStop {
    #[default]
    All,
    /// The first so many of the top level, as its `max_chapter_index`: only ever one that
    /// was there already.
    First(i64),
    /// Up to and including a chapter or scene.
    UpTo(String),
    /// Nothing: what it was is gone, and the author has to say.
    Ask,
}

/// What there is to choose from.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Stops {
    pub rows: Vec<StopRow>,
    /// Why there are none.
    pub note: Option<&'static str>,
}

#[derive(Clone, Copy)]
pub(super) struct StopPicker {
    pub open: Signal<bool>,
    find: Signal<String>,
    /// The place the keyboard is on.
    at: Signal<String>,
}

impl StopPicker {
    pub fn new() -> StopPicker {
        StopPicker { open: Signal::new(false), find: Signal::new(String::new()), at: Signal::new(WHOLE.to_string()) }
    }

    pub fn close(self) {
        self.open.set(false);
        self.find.set(String::new());
    }
}

/// "Whole manuscript", among the rows' ids.
const WHOLE: &str = "";

fn stop_of(id: &str) -> LinkStop {
    if id == WHOLE { LinkStop::All } else { LinkStop::UpTo(id.to_string()) }
}

/// The rows `find` leaves: every one with a word of it in its title, or its number.
fn found(rows: &[StopRow], find: &str) -> Vec<StopRow> {
    let find = find.trim().to_lowercase();
    let whole = StopRow { id: WHOLE.to_string(), numeral: None, title: "Whole manuscript".to_string(), depth: 1 };
    let hit = |r: &&StopRow| {
        r.title.to_lowercase().contains(&find) || r.numeral.is_some_and(|n| n.to_string() == find)
    };
    let whole = find.is_empty().then_some(whole);
    whole.into_iter().chain(rows.iter().filter(hit).cloned()).collect()
}

/// `id`: the field's. `said`: what it reads; `chosen`: the place that is; `stops`: what
/// there is to choose from, asked once the list is open.
#[allow(clippy::too_many_arguments)]
pub(super) fn render(
    __scope: &mut RenderScope,
    picker: StopPicker,
    id: &'static str,
    label: &'static str,
    said: impl Fn() -> String + Copy + 'static,
    chosen: impl Fn() -> LinkStop + Copy + 'static,
    stops: impl Fn() -> Stops + Copy + 'static,
    choose: impl Fn(LinkStop) + Copy + 'static,
) -> NodeHandle {
    let StopPicker { open, find, at } = picker;
    let drawn = Signal::new(None::<NodeHandle>);
    // Once drawn; the press that asked for it is over by then.
    let focus = move |what: String| {
        rinch_core::reactive::unowned(|| {
            rinch_core::set_timeout(0, move || {
                if let Some(el) = drawn.get().and_then(|d| d.query_selector(&what)) {
                    el.focus();
                    // A browser brings what it focuses into sight; the desktop does not.
                    if !cfg!(target_arch = "wasm32") {
                        el.scroll_into_view();
                    }
                }
            })
        });
    };
    let place = |id: &str| format!("[data-stop=\"{id}\"]");
    let rows = Memo::new(move || if open.get() { found(&stops().rows, &find.get()) } else { Vec::new() });
    let note = move || stops().note.filter(|_| open.get());
    let finds = move || open.get() && stops().rows.len() > SHORT;
    let close = move || {
        picker.close();
        focus(".link-stop-field".to_string());
    };
    let toggle = move || {
        if open.get() {
            return close();
        }
        open.set(true);
        let now = match chosen() {
            LinkStop::UpTo(id) if stops().rows.iter().any(|r| r.id == id) => id,
            _ => WHOLE.to_string(),
        };
        at.set(now.clone());
        focus(place(&now));
    };
    let go = move |to: &dyn Fn(usize, usize) -> usize| {
        let rows = rows.get();
        let Some(last) = rows.len().checked_sub(1) else { return };
        let now = rows.iter().position(|r| r.id == at.get()).unwrap_or(0);
        let next = rows[to(now, last).min(last)].id.clone();
        at.set(next.clone());
        focus(place(&next));
    };
    let take = move |id: &str| {
        choose(stop_of(id));
        close();
    };
    let draw = move |__scope: &mut RenderScope, row: StopRow| -> NodeHandle {
        let StopRow { id, numeral, title, depth } = row;
        let stop = stop_of(&id);
        let on = Memo::new(move || chosen() == stop);
        let (here, press) = (id.clone(), id.clone());
        let key = move |e: &KeyEventData| {
            match e.key.as_str() {
                "ArrowDown" => go(&|now, _| now + 1),
                "ArrowUp" => go(&|now, _| now.saturating_sub(1)),
                "Home" => go(&|_, _| 0),
                "End" => go(&|_, last| last),
                // The place the arrows are at: the focus follows a moment later.
                _ if e.key == "Enter" || e.is_space() => take(&at.get()),
                _ => return false,
            }
            true
        };
        let indent = format!("padding-left: {}px;", 10 + depth.saturating_sub(1) * 16);
        let numeral = numeral.map(|n| n.to_string()).unwrap_or_default();
        rsx! {
            div {
                class: {move || if on.get() { "link-stop-row on" } else { "link-stop-row" }},
                role: "option",
                data-stop: id,
                tabindex: {move || if at.get() == here { "0" } else { "-1" }},
                aria-selected: {move || if on.get() { "true" } else { "false" }},
                style: indent,
                onclick: move || take(&press),
                onkeydown: key,
                span { class: "link-stop-num", {numeral} }
                span { class: "link-stop-title", {title} }
            }
        }
    };
    let holder: NodeHandle = rsx! {
        div {
            class: "link-stop",
            // Before the sheet hears it, which would close.
            onkeydown: move |e: &KeyEventData| {
                if e.key == "Escape" && open.get() {
                    close();
                    return true;
                }
                false
            },
            button {
                id: id,
                class: "link-stop-field",
                r#type: "button",
                aria-haspopup: "listbox",
                aria-expanded: {move || if open.get() { "true" } else { "false" }},
                aria-label: {move || format!("{label}: {}", said())},
                onclick: toggle,
                span { class: "link-stop-said", {move || said()} }
                span { class: "link-stop-mark", aria-hidden: "true", {move || if open.get() { "\u{25b4}" } else { "\u{25be}" }} }
            }
            if finds() {
                input {
                    class: "link-stop-find",
                    placeholder: "Find a chapter or scene",
                    aria-label: "Find a chapter or scene",
                    value: {move || find.get()},
                    oninput: move |v: String| find.set(v),
                    onkeydown: move |e: &KeyEventData| match e.key.as_str() {
                        "ArrowDown" | "Enter" => {
                            go(&|_, _| 0);
                            true
                        }
                        _ => false,
                    },
                }
            }
            if note().is_some() {
                div { class: "link-stop-note", role: "status", {move || note().unwrap_or_default()} }
            }
            if open.get() {
                div { class: "link-stop-list", role: "listbox", aria-label: label,
                    for row in rows.get() {
                        div { key: format!("{row:?}"), {draw(__scope, row.clone())} }
                    }
                    if rows.get().is_empty() {
                        div { class: "link-stop-note", "Nothing by that name." }
                    }
                }
            }
        }
    };
    drawn.set(Some(holder.clone()));
    holder
}

pub(super) const CSS: &str = r#"
.link-stop { display: flex; flex-direction: column; gap: 6px; min-width: 0; width: 100%; max-width: 420px; }
.link-stop-field {
    display: flex; align-items: center; gap: 8px; width: 100%; box-sizing: border-box; padding: 7px 10px;
    border: 1px solid var(--rinch-color-border); border-radius: 6px; background: var(--rinch-color-surface);
    color: var(--rinch-color-text); font: inherit; font-size: 13px; text-align: left; cursor: pointer;
}
.link-stop-said { flex: 1 1 0; min-width: 0; overflow-wrap: anywhere; }
.link-stop-mark { flex: none; opacity: .6; }
.link-stop-field:focus-visible, .link-stop-row:focus-visible, .link-stop-find:focus-visible { box-shadow: var(--pw-focus-ring); outline: none; }
.link-stop-find {
    width: 100%; box-sizing: border-box; padding: 7px 10px; font: inherit; font-size: 13px;
    border: 1px solid var(--rinch-color-border); border-radius: 6px;
    background: var(--rinch-color-surface); color: var(--rinch-color-text);
}
.link-stop-list {
    max-height: 300px; overflow-y: auto; overscroll-behavior: contain; padding: 4px;
    border: 1px solid var(--rinch-color-border); border-radius: 6px; background: var(--rinch-color-body);
}
.link-stop-row { display: flex; align-items: baseline; gap: 8px; padding: 6px 10px; border-radius: 5px; font-size: 13px; cursor: pointer; }
.link-stop-row:hover { background: var(--pw-hover, rgba(127,127,127,.1)); }
.link-stop-row.on { font-weight: 600; background: var(--rinch-color-teal-light, rgba(32,201,151,.15)); }
.link-stop-num { flex: none; opacity: .6; font-variant-numeric: tabular-nums; }
.link-stop-num:empty { display: none; }
.link-stop-title { min-width: 0; overflow-wrap: anywhere; }
.link-stop-note { padding: 6px 10px; font-size: 13px; color: var(--rinch-color-placeholder); }
.beta-link-gone { margin-top: 8px; padding: 8px 10px; border: 1px dashed var(--rinch-color-border); border-radius: 6px; font-size: 13px; overflow-wrap: anywhere; }
@media (max-width: 768px) {
    .link-stop { max-width: none; }
    .link-stop-field, .link-stop-find { min-height: 44px; font-size: 16px; }
    .link-stop-row { padding: 11px 10px; font-size: 15px; }
    .link-stop-list { max-height: 45vh; }
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_found_by_its_title_or_its_number() {
        let row = |id: &str, numeral, title: &str| StopRow { id: id.into(), numeral, title: title.into(), depth: 1 };
        let rows = [row("a", Some(1), "Harbour"), row("b", Some(12), "The road"), row("c", None, "At sea")];
        let ids = |find: &str| found(&rows, find).into_iter().map(|r| r.id).collect::<Vec<_>>();
        assert_eq!(ids(" "), ["", "a", "b", "c"], "the whole manuscript first");
        assert_eq!(ids("ROAD"), ["b"]);
        assert_eq!(ids("1"), ["a"]);
        assert_eq!(ids("zz"), Vec::<String>::new());
    }
}
