//! Beta Readers pane: every link of the project (`beta_links`) and the all-feedback
//! overview.

use rinch::prelude::*;

use crate::store::AppStore;

use super::super::passages::Passage;
use super::super::BookPane;
use super::super::beta_links;
use super::super::feedback::overview_feedback_item;
use super::super::state::{BookState, PaneState};

/// Render the Beta Readers pane (CSS toggle).
#[allow(clippy::too_many_arguments)]
pub(in crate::pages::book) fn render<AR, RF, DF, NF, ARO, RFO, DFO, NFO>(
    __scope: &mut RenderScope,
    state: BookState,
    store: AppStore,
    pane: PaneState,
    author_reply: AR,
    resolve_feedback: RF,
    delete_feedback: DF,
    navigate_to_feedback: NF,
) -> NodeHandle
where
    AR: Fn(String) -> ARO + 'static + Copy,
    RF: Fn(String) -> RFO + 'static + Copy,
    DF: Fn(String) -> DFO + 'static + Copy,
    NF: Fn(String, Passage) -> NFO + 'static + Copy,
    ARO: Fn() + 'static,
    RFO: Fn() + 'static,
    DFO: Fn() + 'static,
    NFO: Fn() + 'static,
{
    let active_pane = pane.view;
    let BookState { beta_feedback, reply_drafts, .. } = state;
    rsx! {
        div {
            class: "book-main-scroll",
            style: {move || if matches!(active_pane.get(), BookPane::BetaReaders) { "" } else { "display:none;" }},

            div { class: "chapters-pane",
                div { class: "chapters-pane-header",
                    Title { order: 3, "Beta Readers" }
                    Button { size: "sm", onclick: move || beta_links::open_new(state, store), "Create Link" }
                }

                Space { h: "sm" }
                Text { size: "sm", color: "dimmed",
                    "Share these links with your beta readers. They can read and leave feedback without needing an account."
                }
                // Which manuscript a new link reads, once there are several (P9c).
                if store.binder.with(|b| b.as_ref().is_some_and(|v| v.several())) {
                    Space { h: "xs" }
                    div { class: "beta-links-for", id: "beta-links-for",
                        Text { size: "sm",
                            {move || {
                                let root = super::super::open_ms::current(state, store).unwrap_or_default();
                                let title = store.binder.with(|b| b.as_ref().and_then(|v| v.manuscript_title(&root))).unwrap_or_default();
                                format!("A new link reads {title}.")
                            }}
                        }
                    }
                }
                Space { h: "md" }

                {beta_links::render_list(__scope, state, store, || None)}

                // Feedback overview section
                if !beta_feedback.get().is_empty() {
                    Space { h: "lg" }
                    Title { order: 4, "All Feedback" }
                    Space { h: "sm" }

                    div { class: "beta-feedback-overview",
                        for fb in beta_feedback.get().into_iter().map(|fb| {
                            let ch_title = store.chapters.get().iter()
                                .find(|c| c.id == fb.chapter_id)
                                .map(|c| c.title.clone())
                                .unwrap_or_else(|| String::from("Unknown"));
                            (fb, ch_title)
                        }) {
                            {overview_feedback_item(__scope, fb.0, fb.1, reply_drafts, author_reply, resolve_feedback, delete_feedback, navigate_to_feedback)}
                        }
                    }
                }
            }
        }
    }
}
