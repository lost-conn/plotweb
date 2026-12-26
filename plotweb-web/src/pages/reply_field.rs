//! The field a reply to a comment is written in, the author's and the reader's: Enter makes
//! a new line, Ctrl+Enter (Cmd on a Mac) or the button sends. It grows with its text up to
//! the `max-height` its page gives it.

use rinch::prelude::*;
use rinch_core::Effect;
use rinch_tabler_icons::{TablerIcon, TablerIconStyle, render_tabler_icon};

use crate::platform;

/// Whether this key sends what is written. `ctrl` is Cmd on a Mac on both backends.
pub fn sends(e: &KeyEventData) -> bool {
    e.key == "Enter" && (e.ctrl || e.meta)
}

fn chord(mac: bool) -> &'static str {
    if mac { "\u{2318}+Enter" } else { "Ctrl+Enter" }
}

/// The keys that send, as they are written on this computer; none on a device worked by
/// touch, whose keyboard has no such key.
fn keys() -> Option<&'static str> {
    let mac = cfg!(target_os = "macos") || platform::user_agent().is_some_and(|agent| agent.contains("Mac"));
    (!platform::touch_first()).then(|| chord(mac))
}

/// What a button that sends says it does ("Send (Ctrl+Enter)").
pub fn send_title(what: &str) -> String {
    keys().map_or_else(|| what.to_string(), |keys| format!("{what} ({keys})"))
}

/// The words beside a field with something in it.
pub fn hint() -> Option<String> {
    keys().map(|keys| format!("{keys} to send"))
}

/// Rows for `text`, by its own line breaks: a browser that sizes the field by its content
/// (`field-sizing`) counts the wrapped lines too, the others at least these.
fn rows(text: &str) -> usize {
    (text.split('\n').count()).min(12)
}

pub fn reply_field(
    __scope: &mut RenderScope,
    field_id: String,
    text: impl Fn() -> String + Copy + 'static,
    typed: impl Fn(String) + Copy + 'static,
    sending: impl Fn() -> bool + Copy + 'static,
    send: impl Fn() + Copy + 'static,
) -> NodeHandle {
    let written = Memo::new(move || !text().trim().is_empty());
    let hint = hint();
    let has_hint = hint.is_some();
    let field = rsx! {
        div {
            onkeydown: move |e: &KeyEventData| sends(e) && { send(); true },
            div { class: "feedback-reply-input",
                textarea {
                    id: field_id,
                    placeholder: "Reply...",
                    aria-label: "Reply",
                    style: "field-sizing: content;",
                    rows: {move || rows(&text()).to_string()},
                    value: {move || text()},
                    oninput: move |v: String| typed(v),
                }
                ActionIcon {
                    variant: "subtle",
                    size: "xs",
                    title: send_title("Send"),
                    aria_label: "Send",
                    onclick: move || send(),
                    {render_tabler_icon(__scope, TablerIcon::Send, TablerIconStyle::Outline)}
                }
            }
            if has_hint && written.get() {
                div { style: "margin-top: 2px; font-size: 11px; color: var(--rinch-color-dimmed);",
                    {hint.clone().unwrap_or_default()}
                }
            }
        }
    };
    if let Some(area) = field.query_selector("textarea") {
        let _ = Effect::new(move || {
            if sending() {
                area.set_attribute("readonly", "");
            } else {
                area.remove_attribute("readonly");
            }
        });
    }
    field
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_has_a_row_for_each_line_up_to_a_height() {
        assert_eq!(["", "one", "one\n", "a\n\nb"].map(rows), [1, 1, 2, 3]);
        assert_eq!(rows(&"\n".repeat(40)), 12);
    }

    #[test]
    fn the_keys_are_named_as_the_computer_names_them() {
        assert_eq!((chord(false), chord(true)), ("Ctrl+Enter", "\u{2318}+Enter"));
    }
}
