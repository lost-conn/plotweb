//! Follow mode (phase P, P10c; `docs/phase-p10-panes.md` §3.3): a pane showing something
//! taken from the card of the scene being written, changing as that scene does: its POV
//! note, its setting, or the timeline at its time.
//!
//! **A pane is never retargeted under what is being typed in it.** Three things hold that:
//! the first edit in a follow pane stops it following before anything else happens to the
//! edit ([`pin`], called by every path that means "the author typed here",
//! [`super::stage::author_typed`]); the pane the author is in is not retargeted at all; and
//! a retarget goes through [`surface::move_view`](super::surface::move_view), which writes
//! the pane out first and refuses while its text cannot be. While the next note is on its
//! way its editor takes no typing (`local_store::hold_for_text`), and a title typed
//! meanwhile is that note's, and pins the pane to it.
//!
//! Nothing here writes to the project or the server.

use rinch::prelude::*;
use rinch_core::untracked;

use crate::panes_model::{Follow, Opened, PaneId, View};
use crate::scene_card_model::{self as model, Field, Named};
use crate::store::AppStore;

use super::stage;
use super::state::{BookState, PaneState};
use super::surface::{self, Move};

/// What pane `id` follows. Reactive.
pub(super) fn of(state: BookState, id: PaneId) -> Option<Follow> {
    state.layout.with(|l| l.pane(id).and_then(|p| p.follow))
}

/// The pane whose scene is followed, and that scene: the one the author was last in while
/// it showed a scene (`Layout::source`), else the first that shows one. A pane that
/// follows something is never what is followed.
pub(super) fn source(state: BookState) -> Option<(PaneState, String)> {
    let (source, order) = state.layout.with(|l| {
        let order: Vec<PaneId> = l.panes().filter(|p| p.follow.is_none()).map(|p| p.id).collect();
        (l.source, order)
    });
    let scene_in = |id: PaneId| state.pane(id).and_then(|p| p.scene().map(|scene| (p, scene)));
    source.filter(|id| order.contains(id)).and_then(scene_in).or_else(|| order.into_iter().find_map(scene_in))
}

/// Whether `pane` can follow: any pane but the one being followed.
pub(super) fn may_follow(state: BookState, pane: PaneState) -> bool {
    source(state).is_none_or(|(source, _)| source.id != pane.id)
}

/// What a follow pane should show now.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Target {
    /// No pane shows a scene.
    NoScene,
    /// The scene's card does not say.
    Unset,
    /// The note the card names is in the trash, or gone from the project.
    Gone(String),
    View(View),
}

/// What `follow` comes to for a scene whose card is `card`; `dated`: the scene has a place
/// on the timeline. Pure, for the host tests.
pub(super) fn target(follow: Follow, card: Option<&model::CardView>, dated: bool) -> Target {
    let chip = match follow {
        Follow::When => return if dated { Target::View(View::Timeline) } else { Target::Unset },
        Follow::Pov => card.and_then(|c| c.pov.as_ref()),
        Follow::Setting => card.and_then(|c| c.setting.as_ref()),
    };
    match chip {
        None => Target::Unset,
        Some(chip) => match &chip.named {
            Named::Live(_) => Target::View(View::Node(chip.id.clone())),
            Named::Trashed(_) | Named::Missing => Target::Gone(chip.shown()),
        },
    }
}

fn target_now(state: BookState, store: AppStore, follow: Follow) -> Target {
    let Some((_, scene)) = source(state) else { return Target::NoScene };
    let bid = state.bid_signal.get();
    let card = store.binder.with(|b| b.as_ref().filter(|v| v.book_id == bid).and_then(|v| model::view(v, &scene)));
    let dated = follow == Follow::When && super::scene_nav::tick_place(state, store, &scene).is_some();
    target(follow, card.as_ref(), dated)
}

/// The follow panes' effect: each shows what the scene being written says it should,
/// whenever the scene, its card, or what the other panes show changes.
pub(super) fn install(__scope: &mut RenderScope, state: BookState, store: AppStore) {
    // Where each timeline was last scrolled for: again only for another scene.
    let revealed: Signal<Option<String>> = Signal::new(None);
    __scope.create_effect(move || {
        let following: Vec<(PaneId, Follow)> =
            state.layout.with(|l| l.panes().filter_map(|p| p.follow.map(|f| (p.id, f))).collect());
        if following.is_empty() {
            return;
        }
        // The pane the author is in is left alone: its turn comes when they leave it.
        let focus = state.layout.with(|l| l.focus);
        let due: Vec<(PaneId, Follow, Target)> = following
            .into_iter()
            .filter(|(id, _)| *id != focus)
            .map(|(id, f)| (id, f, target_now(state, store, f)))
            .collect();
        let scene = source(state).map(|(_, scene)| scene);
        untracked(|| {
            for (id, follow, target) in due {
                let Some(pane) = state.pane(id) else { continue };
                retarget(state, store, pane, &target);
                if follow == Follow::When
                    && let Some(scene) = scene.clone()
                    && pane.view.get() == super::BookPane::Timeline
                    && revealed.get().as_ref() != Some(&scene)
                {
                    revealed.set(Some(scene.clone()));
                    super::scene_nav::reveal(state, store, &scene);
                }
            }
        });
    });
}

/// Show `target` in follow pane `pane`, unless it does, another pane does (§8: that one
/// keeps it, and the badge points there), or there is none (it keeps what it showed).
fn retarget(state: BookState, store: AppStore, pane: PaneState, target: &Target) {
    let Target::View(view) = target else { return };
    if state.layout.with(|l| l.find(view)).is_some() {
        return;
    }
    if stage::cannot_leave(state, store, pane) {
        return;
    }
    if let Opened::Refused = stage::show_view(state, store, pane, view, Move::Quiet) {
        log::info!("panes: pane {} could not follow to {view:?}", pane.id);
    }
}

/// The author chose what `pane` follows (its ⋯ menu), or nothing.
pub(super) fn set(state: BookState, store: AppStore, pane: PaneState, follow: Option<Follow>) {
    let was = of(state, pane.id);
    state.layout.update(|l| {
        l.set_follow(pane.id, follow);
    });
    super::panes_store::save_soon(state);
    // At once, though the author is in it: they just asked for it.
    if let Some(follow) = follow.filter(|f| was != Some(*f)) {
        let target = target_now(state, store, follow);
        retarget(state, store, pane, &target);
        if follow == Follow::When
            && let Some((_, scene)) = source(state)
            && pane.view.get() == super::BookPane::Timeline
        {
            super::scene_nav::reveal(state, store, &scene);
        }
    }
}

/// The author typed in `pane`: it stops following, and says so.
pub(super) fn pin(state: BookState, store: AppStore, pane: PaneState) {
    if of(state, pane.id).is_none() {
        return;
    }
    state.layout.update(|l| {
        l.set_follow(pane.id, None);
    });
    super::panes_store::save_soon(state);
    let what = pane.node().map(|id| stage::node_title(state, store, &id)).unwrap_or_default();
    let doing = if what.is_empty() { String::new() } else { format!(": you\u{2019}re editing {what}") };
    stage::say(state, format!("Stopped following{doing}. Follow again from the pane’s menu."));
}

fn field_name(follow: Follow) -> &'static str {
    match follow {
        Follow::Pov => "POV",
        Follow::Setting => "setting",
        Follow::When => "time",
    }
}

/// What a follow pane's badge says, what a press on it does (focus a pane), and the field
/// its "+" fills, when the scene has none.
#[derive(Clone, Debug, PartialEq)]
struct Badge {
    text: String,
    to: Option<PaneId>,
    add: Option<Follow>,
}

fn badge(state: BookState, store: AppStore, pane: PaneState) -> Option<Badge> {
    let follow = of(state, pane.id)?;
    let field = field_name(follow);
    let scene = source(state).map(|(_, id)| stage::node_title(state, store, &id)).unwrap_or_default();
    let plain = |text: String| Some(Badge { text, to: None, add: None });
    match target_now(state, store, follow) {
        Target::NoScene => plain(format!("Following {field}")),
        Target::Unset => Some(Badge { text: format!("{scene} has no {field}"), to: None, add: Some(follow) }),
        Target::Gone(name) => plain(format!("{field} of {scene}: {name}")),
        Target::View(view) => match state.layout.with(|l| l.find(&view)) {
            Some(other) if other != pane.id => {
                let place = state.layout.with(|l| stage::place_name(l, other));
                let what = match view {
                    View::Timeline => "The timeline".to_string(),
                    view => format!("{} {}", capital(field), stage::view_title(state, store, &view)),
                };
                Some(Badge { text: format!("{what} is open in the {place} column"), to: Some(other), add: None })
            }
            _ => plain(format!("Following {field} of {scene}")),
        },
    }
}

fn capital(s: &str) -> String {
    let mut chars = s.chars();
    chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}

/// The badge's "+ POV": the scene's own card, its picker open, in the scene's pane.
fn add_field(state: BookState, store: AppStore, follow: Follow) {
    let Some((pane, scene)) = source(state) else { return };
    let field = match follow {
        Follow::Pov => Field::Pov,
        Follow::Setting => Field::Setting,
        Follow::When => Field::When,
    };
    surface::focus(state, pane.id);
    super::scene_card::open_picker(state.at(pane), store, &scene, field);
}

/// A follow pane's badge, for its strip.
pub(super) fn render_badge(__scope: &mut RenderScope, state: BookState, store: AppStore, pane: PaneState) -> NodeHandle {
    let now = Memo::new(move || badge(state, store, pane));
    let press = move || {
        if let Some(to) = untracked(|| now.get()).and_then(|b| b.to) {
            stage::shown_there(state, to);
        }
    };
    let add = move || {
        if let Some(follow) = untracked(|| now.get()).and_then(|b| b.add) {
            add_field(state, store, follow);
        }
    };
    let keys = |e: &KeyEventData| e.key == "Enter" || e.is_space();
    rsx! {
        Fragment {
            if now.get().is_some() {
                span {
                    class: {move || if now.get().is_some_and(|b| b.to.is_some()) { "pane-badge is-follow is-link" } else { "pane-badge is-follow" }},
                    role: {move || if now.get().is_some_and(|b| b.to.is_some()) { "button" } else { "note" }},
                    tabindex: {move || if now.get().is_some_and(|b| b.to.is_some()) { "0" } else { "-1" }},
                    title: {move || now.get().map(|b| b.text).unwrap_or_default()},
                    onclick: press,
                    onkeydown: move |e: &KeyEventData| keys(e) && { press(); true },
                    {move || now.get().map(|b| b.text).unwrap_or_default()}
                }
            }
            if now.get().is_some_and(|b| b.add.is_some()) {
                span {
                    class: "pane-badge-add", role: "button", tabindex: "0",
                    onclick: add,
                    onkeydown: move |e: &KeyEventData| keys(e) && { add(); true },
                    {move || now.get().and_then(|b| b.add).map(|f| format!("+ {}", if f == Follow::Pov { "POV".to_string() } else { capital(field_name(f)) })).unwrap_or_default()}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene_card_model::{CardData, CardView, Chip};

    fn card(pov: Option<Named>, setting: Option<Named>) -> CardView {
        let chip = |id: &str, named: Option<Named>| named.map(|named| Chip { id: id.into(), named });
        CardView {
            id: "s".into(),
            editable: true,
            pov: chip("ines", pov),
            setting: chip("ford", setting),
            cast: Vec::new(),
            status: None,
            synopsis: None,
            also: Vec::new(),
            data: CardData::default(),
        }
    }

    #[test]
    fn a_follow_pane_shows_what_the_scenes_card_names() {
        let c = card(Some(Named::Live("Ines Varga".into())), Some(Named::Trashed("The ford".into())));
        assert_eq!(target(Follow::Pov, Some(&c), false), Target::View(View::Node("ines".into())));
        assert_eq!(target(Follow::Setting, Some(&c), false), Target::Gone("The ford (in the trash)".into()));
        assert_eq!(target(Follow::When, Some(&c), true), Target::View(View::Timeline));
    }

    #[test]
    fn a_field_the_scene_does_not_have_is_no_target() {
        let c = card(None, Some(Named::Missing));
        assert_eq!(target(Follow::Pov, Some(&c), true), Target::Unset);
        assert!(matches!(target(Follow::Setting, Some(&c), true), Target::Gone(_)));
        assert_eq!(target(Follow::When, Some(&c), false), Target::Unset);
        assert_eq!(target(Follow::Pov, None, true), Target::Unset);
    }
}
