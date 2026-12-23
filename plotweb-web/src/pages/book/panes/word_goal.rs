//! A manuscript's word count goal, as the page shows it (`crate::word_goals` counts):
//! where it stands beside the word count of a scene's footer ([`footer`]) and of the
//! manuscript view ([`stats`]), and the one place it is set, changed and removed, a
//! section of the manuscript view ([`render`]). With no goal the first two are nothing
//! at all and the section is one quiet line.

use rinch::prelude::*;

use plotweb_common::word_goal::{Counting, WordGoal, goal_text, parse_goal};

use super::super::BookPane;
use super::super::state::{BookState, PaneState};
use crate::store::AppStore;
use crate::word_goals::{Shown, shown_for};

/// Beside a scene's word count: "312 of 500 today", "1,240 of 3,000 this week". Only while
/// the scene counts toward a manuscript with a goal.
pub(super) fn footer(__scope: &mut RenderScope, store: AppStore, pane: PaneState) -> NodeHandle {
    let shown = Memo::new(move || match pane.view.get() {
        BookPane::Editor(id) => shown_for(store, &id),
        _ => None,
    });
    line(__scope, shown, "editor-goal")
}

/// The same beside the manuscript view's words.
pub(super) fn stats(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    let shown = Memo::new(move || {
        let root = super::super::open_ms::current(state, store)?;
        store.word_goals.with(|g| g.get(&root).cloned())
    });
    line(__scope, shown, "mv-goal")
}

fn line(__scope: &mut RenderScope, shown: Memo<Option<Shown>>, class: &'static str) -> NodeHandle {
    let parts = Memo::new(move || shown.get().map(|s| s.parts()).unwrap_or_default());
    // No `Fragment`: that is an element of its own, there with no goal too.
    rsx! {
        if !parts.get().is_empty() {
            div { class: class,
                for (i, part) in parts.get().into_iter().enumerate() {
                    span { key: format!("{i}{part}"), class: "goal-part", {part.clone()} }
                }
            }
        }
    }
}

/// The goal being set, for the manuscript it was opened on.
#[derive(Clone, Debug, PartialEq)]
struct Draft {
    root: String,
    daily: String,
    weekly: String,
    counting: Counting,
    error: Option<&'static str>,
}

impl Draft {
    fn of(root: String, goal: &WordGoal) -> Draft {
        let text = |n: Option<u64>| n.map(|n| n.to_string()).unwrap_or_default();
        Draft { root, daily: text(goal.daily), weekly: text(goal.weekly), counting: goal.counting, error: None }
    }

    /// The goal it says; with both fields empty (or 0), none.
    fn goal(&self) -> Result<WordGoal, &'static str> {
        Ok(WordGoal { daily: parse_goal(&self.daily)?, weekly: parse_goal(&self.weekly)?, counting: self.counting })
    }
}

/// The manuscript view's section: what the goal is, and setting it.
pub(super) fn render(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState) -> NodeHandle {
    let draft = Signal::new(None::<Draft>);
    let root = move || super::super::open_ms::current(state, store);
    let goal = move || {
        let root = root()?;
        store.word_goals.with(|g| g.get(&root).map(|s| s.goal))
    };
    // The form is of the manuscript it was opened on: never another's, opened meanwhile.
    let editing = Memo::new(move || draft.with(|d| d.as_ref().map(|d| d.root.clone())).is_some_and(|r| root() == Some(r)));
    let open = move || {
        let Some(root) = root() else { return };
        draft.set(Some(Draft::of(root, &goal().unwrap_or_default())));
        super::super::scene_nav::focus_once_drawn(state, move || focus_first(pane));
    };
    let write = move |root: String, goal: WordGoal| {
        if crate::local_project::set_word_goal(&state.bid_signal.get(), &root, &goal) {
            draft.set(None);
        }
    };
    let save = move || {
        let Some(d) = draft.get() else { return };
        match d.goal() {
            Ok(goal) => write(d.root, goal),
            Err(why) => draft.update(|d| {
                if let Some(d) = d {
                    d.error = Some(why);
                }
            }),
        }
    };
    let remove = move || {
        if let Some(root) = root() {
            write(root, WordGoal::default());
        }
    };
    let set = move |f: &dyn Fn(&mut Draft)| {
        draft.update(|d| {
            if let Some(d) = d {
                f(d);
                d.error = None;
            }
        });
    };
    let keys = move |e: &rinch::prelude::KeyEventData| match e.key.as_str() {
        "Enter" => {
            save();
            true
        }
        "Escape" => {
            draft.set(None);
            true
        }
        _ => false,
    };
    let field = move |f: fn(&Draft) -> &String| draft.with(|d| d.as_ref().map(|d| f(d).clone()).unwrap_or_default());
    let counts = move |c: Counting| draft.with(|d| d.as_ref().is_some_and(|d| d.counting == c));
    let error = move || draft.with(|d| d.as_ref().and_then(|d| d.error));
    rsx! {
        div { class: "mv-group", id: "word-goal",
            h4 { class: "mv-group-title", "Word goals" }
            if !editing.get() && goal().is_none() {
                button { class: "mv-link", id: "word-goal-open", onclick: open, "Set a word goal" }
            }
            if !editing.get() && goal().is_some() {
                div { class: "mv-goal-set",
                    span { id: "word-goal-text", {move || goal().map(|g| goal_text(&g)).unwrap_or_default()} }
                    button { class: "mv-link", id: "word-goal-change", onclick: open, "Change" }
                    button { class: "mv-link", id: "word-goal-remove", onclick: remove, "Remove" }
                }
            }
            if editing.get() {
                div { class: "mv-goal-form", id: "word-goal-form",
                    div { class: "mv-goal-fields",
                        label { class: "mv-goal-field",
                            input {
                                id: "word-goal-day",
                                class: "mv-input",
                                inputmode: "numeric",
                                maxlength: "9",
                                aria-label: "Words a day",
                                value: {move || field(|d| &d.daily)},
                                oninput: move |v: String| set(&|d| d.daily = v.clone()),
                                onkeydown: keys,
                            }
                            span { "words a day" }
                        }
                        label { class: "mv-goal-field",
                            input {
                                id: "word-goal-week",
                                class: "mv-input",
                                inputmode: "numeric",
                                maxlength: "9",
                                aria-label: "Words a week",
                                value: {move || field(|d| &d.weekly)},
                                oninput: move |v: String| set(&|d| d.weekly = v.clone()),
                                onkeydown: keys,
                            }
                            span { "words a week" }
                        }
                    }
                    div { class: "mv-radio", id: "word-goal-count", role: "radiogroup", aria-label: "What counts",
                        for (c, label) in [(Counting::Net, "Net words"), (Counting::Added, "Words added only")] {
                            button {
                                key: label,
                                class: {move || if counts(c) { "mv-opt on" } else { "mv-opt" }},
                                role: "radio",
                                aria-checked: {move || if counts(c) { "true" } else { "false" }},
                                onclick: move || set(&|d| d.counting = c),
                                {label}
                            }
                        }
                    }
                    div { class: "mv-help",
                        "Fill in either or both. Net words go down when you cut; words added only never do. Counting starts when you set the goal, a week starts on Monday, and every device you write on counts together."
                    }
                    if error().is_some() {
                        div { class: "mv-hint", id: "word-goal-error", role: "alert", {move || error().unwrap_or_default()} }
                    }
                    div { class: "mv-goal-acts",
                        Button { size: "xs", variant: "light", onclick: save, "Save goal" }
                        Button { size: "xs", variant: "subtle", color: "gray", onclick: move || draft.set(None), "Cancel" }
                    }
                }
            }
        }
    }
}

/// Give the keyboard to the form's first field in `pane`. Whether it is there.
fn focus_first(pane: PaneState) -> bool {
    let Some(input) = pane.root.get().and_then(|root| root.query_selector("#word-goal-day")) else { return false };
    input.focus();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_says_the_goal_it_was_opened_on_and_empty_is_none() {
        let goal = WordGoal { daily: Some(500), weekly: None, counting: Counting::Added };
        let mut d = Draft::of("m".into(), &goal);
        assert_eq!((d.daily.as_str(), d.weekly.as_str()), ("500", ""));
        assert_eq!(d.goal(), Ok(goal));
        d.daily = "0".into();
        assert!(!d.goal().unwrap().is_set());
        d.weekly = "many".into();
        assert!(d.goal().is_err());
    }
}
