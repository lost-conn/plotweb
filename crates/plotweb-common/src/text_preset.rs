//! Text presets: a font and a size the author gives a name ("Letter", "Ship's log"), and the
//! passages that use it. What is stored, and what is shown of it.
//!
//! The manuscript's Typography says how its text looks. A passage that is to look otherwise
//! says **which preset** it is of, never a font or a size, so that changing the preset changes
//! every passage that uses it and no text at all.
//!
//! # What is stored
//!
//! **Frozen format** (client schema 7, [`crate::client::PRESET_SCHEMA`]):
//!
//! - In a text, one mark, at most one on any character, independent of bold and the rest:
//!   `pw_preset { id }`. An id is 1 to 40 of `a`-`z`, `0`-`9` and `-` ([`is_id`]).
//! - In the project, the list, for its manuscripts and its notes alike: one key per preset on
//!   the project's `meta` map, `preset:{id}`, holding the JSON
//!   `{"name", "font"?, "size"?, "order"}` ([`Preset::write`], held to by [`check`]).
//!   `font` is a family name ([`is_family`]), `size` a named step ([`STEPS`]) in proportion to
//!   the text around it, never points or pixels, so it follows the manuscript's text, a heading
//!   and a reader's text size. Either may be missing: that one is as the text around it.
//!   Presets are listed by `order`, then id.
//!
//! # A preset
//!
//! | the list says | a passage that names it is shown |
//! | --- | --- |
//! | nothing (never made, deleted, or not here yet) | as normal text, the mark kept |
//! | a font and a size | in both |
//! | a font or a size this build refuses or does not know | in the other one, if it has it |
//! | something that does not read at all | as normal text, the mark kept |
//!
//! Two devices that edit different presets both land; one preset edited on both reads as the
//! winner of the two on every device; one deleted here and edited there stays, as edited. A
//! passage and the preset it names come in different documents, in either order. A mark whose
//! id is not one ([`is_id`]) names nothing. None of these is an error, and nothing that
//! is not checked here ever reaches a style sheet or an attribute.
//!
//! # What is shown
//!
//! The mark is a class made of the id ([`class`]); each surface has a small style sheet made
//! of the list ([`css`]). A reader is given only what the text they may read uses, without
//! names ([`used`]).
//!
//! Pure strings and JSON: the editor schema that holds the mark is `plotweb-text`'s, the
//! project's keys are `plotweb_crdt::project::presets`'s.

pub mod list;

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The mark of a passage in a preset, and its one attribute.
pub const MARK: &str = "pw_preset";
pub const ATTR: &str = "id";

/// What comes before the id in the project's key, and in the class.
pub const KEY_PREFIX: &str = "preset:";
const CLASS_PREFIX: &str = "pw-preset-";

/// The variable holding the family of the text around a passage, which stands in for the
/// preset's while that is not there (offline, not loaded yet, no such font). Set beside each
/// rule that gives text its font.
pub const AROUND_VAR: &str = "--pw-text-font";

pub const MAX_ID: usize = 40;
/// The longest family name taken, in characters (Google's longest is under 40).
pub const MAX_FAMILY: usize = 64;
/// The longest name an author can give a preset, in characters.
pub const MAX_NAME: usize = 60;
pub const MAX_ORDER: u64 = 1_000_000;
/// The most presets a project can be given.
pub const MOST: usize = 100;
/// The most a push may leave it with: two devices can each come to [`MOST`] apart, and
/// neither did wrong.
pub const MOST_AFTER_A_PUSH: usize = 2 * MOST;
/// No stored preset within the other bounds is longer (a name of 60 characters, each escaped).
const MAX_JSON: usize = 1_024;

/// One size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    /// What is stored.
    pub key: &'static str,
    /// Hundredths of the size of the text around it.
    pub percent: u32,
}

/// Every size, smallest first. A step may be added; a key and what it stands for never change.
pub const STEPS: [Step; 4] = [
    Step { key: "small", percent: 80 },
    Step { key: "large", percent: 130 },
    Step { key: "larger", percent: 170 },
    Step { key: "huge", percent: 240 },
];

/// How a preset's text looks. As stored or received: what it holds is checked where it is used
/// ([`Look::family`], [`Look::step`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Look {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<String>,
}

/// Looks by preset id.
pub type Looks = BTreeMap<String, Look>;

impl Look {
    /// Its font, if it has one that may be used.
    pub fn family(&self) -> Option<&str> {
        self.font.as_deref().filter(|f| is_family(f))
    }

    /// Its size, if it has one this build knows.
    pub fn step(&self) -> Option<&'static Step> {
        self.size.as_deref().and_then(step)
    }
}

/// One preset of a project's list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preset {
    pub id: String,
    pub name: String,
    pub look: Look,
    pub order: u64,
}

impl Preset {
    /// The preset stored as `json` under `id`; `None` for what does not read. Lenient: a font
    /// or a size this build does not know stays as it is stored, and is not shown.
    pub fn read(id: &str, json: &str) -> Option<Preset> {
        let value: Value = serde_json::from_str(json).ok()?;
        let fields = value.as_object().filter(|_| is_id(id))?;
        let text = |key: &str| fields.get(key).and_then(Value::as_str).map(str::to_string);
        Some(Preset {
            id: id.to_string(),
            name: text("name").unwrap_or_default(),
            look: Look { font: text("font"), size: text("size") },
            order: fields.get("order").and_then(Value::as_u64).unwrap_or(0),
        })
    }

    /// The value stored for it.
    pub fn write(&self) -> String {
        let mut value = json!({ "name": self.name, "order": self.order });
        for (key, held) in [("font", &self.look.font), ("size", &self.look.size)] {
            if let Some(held) = held {
                value[key] = json!(held);
            }
        }
        value.to_string()
    }
}

/// Whether `json` may be stored for the preset `id`: exactly the format, in its bounds.
pub fn check(id: &str, json: &str) -> Result<(), &'static str> {
    if !is_id(id) {
        return Err("its id is not one");
    }
    let value = Some(json).filter(|j| j.len() <= MAX_JSON).and_then(|j| serde_json::from_str::<Value>(j).ok());
    let Some(fields) = value.as_ref().and_then(Value::as_object) else {
        return Err("it does not read");
    };
    if fields.keys().any(|k| !matches!(k.as_str(), "name" | "font" | "size" | "order")) {
        return Err("it holds something no preset has");
    }
    let named = fields.get("name").and_then(Value::as_str).is_some_and(|name| {
        !name.trim().is_empty() && name.chars().count() <= MAX_NAME && !name.chars().any(char::is_control)
    });
    if !named {
        return Err("it needs a name of at most 60 characters");
    }
    if fields.get("font").is_some_and(|f| !f.as_str().is_some_and(is_family)) {
        return Err("its font is not a font's name");
    }
    if fields.get("size").is_some_and(|s| s.as_str().and_then(step).is_none()) {
        return Err("its size is not one of the sizes");
    }
    if !fields.get("order").and_then(Value::as_u64).is_some_and(|n| n <= MAX_ORDER) {
        return Err("its order is not a number");
    }
    Ok(())
}

/// Whether `id` may be a preset's: it goes into a class and a project's key as it is.
pub fn is_id(id: &str) -> bool {
    (1..=MAX_ID).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Whether `name` may be a font family: ASCII letters, digits, single spaces and hyphens,
/// beginning and ending with a letter or digit. Every Google font passes; nothing that
/// could end a quoted name, a declaration or an attribute does.
pub fn is_family(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_FAMILY
        && bytes.iter().all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'-'))
        && bytes[0].is_ascii_alphanumeric()
        && bytes[bytes.len() - 1].is_ascii_alphanumeric()
        && !name.contains("  ")
}

fn step(key: &str) -> Option<&'static Step> {
    STEPS.iter().find(|s| s.key == key)
}

/// The class of a passage in the preset `id`; `None` for what is not an id.
pub fn class(id: &str) -> Option<String> {
    is_id(id).then(|| format!("{CLASS_PREFIX}{id}"))
}

/// The preset of a class written by [`class`]. Anything else is none.
pub fn id_of_class(class: &str) -> Option<&str> {
    class.strip_prefix(CLASS_PREFIX).filter(|id| is_id(id))
}

/// The style sheet that shows `looks` inside `scope` (a selector of ours) in the app.
pub fn css(looks: &Looks, scope: &str) -> String {
    rules(looks, &format!("{scope} "), |family| format!("'{family}',var({AROUND_VAR},serif)"))
}

/// [`css`] for a file that leaves PlotWeb (an EPUB): the family alone, since a reading app may
/// not know variables and would drop the whole of it. Where the family is not there the app's
/// own text font stands in, which is what the text around it has.
pub fn css_in_print(looks: &Looks) -> String {
    rules(looks, "", |family| format!("'{family}'"))
}

fn rules(looks: &Looks, scope: &str, family: impl Fn(&str) -> String) -> String {
    let mut out = String::new();
    for (id, look) in looks {
        let Some(class) = class(id) else { continue };
        let mut says = String::new();
        if let Some(name) = look.family() {
            says.push_str(&format!("font-family:{};", family(name)));
        }
        if let Some(step) = look.step() {
            says.push_str(&format!("font-size:{}em;", f64::from(step.percent) / 100.0));
        }
        if !says.is_empty() {
            out.push_str(&format!("{scope}.{class}{{{says}}}\n"));
        }
    }
    out
}

/// Whether `bytes` may hold the mark: a stored document, an update to one, or JSON. Only
/// looks for its name, which nothing else has; a text that lost its last mark, or that
/// says "pw_preset" in so many words, still counts.
pub fn mentions(bytes: &[u8]) -> bool {
    bytes.windows(MARK.len()).any(|w| w[0] == b'p' && w == MARK.as_bytes())
}

/// The presets the text `content` (a stored body) names.
pub fn named_in(content: &str) -> BTreeSet<String> {
    fn walk(node: &Value, out: &mut BTreeSet<String>) {
        for mark in node["marks"].as_array().into_iter().flatten().filter(|m| m["type"] == MARK) {
            out.extend(mark["attrs"][ATTR].as_str().filter(|id| is_id(id)).map(str::to_string));
        }
        for child in node["content"].as_array().into_iter().flatten() {
            walk(child, out);
        }
    }
    let mut out = BTreeSet::new();
    if mentions(content.as_bytes())
        && let Ok(doc) = serde_json::from_str::<Value>(content)
    {
        walk(&doc, &mut out);
    }
    out
}

/// The looks of `all` that `texts` use: what may leave with them.
pub fn used<'a>(all: &Looks, texts: impl IntoIterator<Item = &'a str>) -> Looks {
    if all.is_empty() {
        return Looks::new();
    }
    let named: BTreeSet<String> = texts.into_iter().flat_map(named_in).collect();
    all.iter().filter(|(id, _)| named.contains(*id)).map(|(id, look)| (id.clone(), look.clone())).collect()
}

/// `answer` (JSON) with no mark left in any body it carries, whether as a string of JSON
/// (every REST answer) or as the document itself: what a client from before the mark is
/// given, since it can show no text that has it. `None` when there is none in it.
pub fn without_marks(answer: &[u8]) -> Option<Vec<u8>> {
    fn strip(value: &mut Value) -> bool {
        match value {
            Value::String(text) => {
                if !text.trim_start().starts_with('{') || !mentions(text.as_bytes()) {
                    return false;
                }
                let Ok(mut inner) = serde_json::from_str::<Value>(text) else { return false };
                let moved = strip(&mut inner);
                if moved {
                    *text = inner.to_string();
                }
                moved
            }
            // Never short-circuits: every one of them is to go.
            Value::Array(items) => items.iter_mut().fold(false, |moved, v| strip(v) | moved),
            Value::Object(fields) => {
                let mut moved = false;
                if let Some(Value::Array(marks)) = fields.get_mut("marks") {
                    let before = marks.len();
                    marks.retain(|m| m["type"] != MARK);
                    moved = marks.len() != before;
                    if marks.is_empty() {
                        fields.remove("marks");
                    }
                }
                fields.values_mut().fold(moved, |moved, v| strip(v) | moved)
            }
            _ => false,
        }
    }
    if !mentions(answer) {
        return None;
    }
    let mut value: Value = serde_json::from_slice(answer).ok()?;
    strip(&mut value).then(|| value.to_string().into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(font: Option<&str>, size: Option<&str>) -> Look {
        Look { font: font.map(str::to_string), size: size.map(str::to_string) }
    }

    #[test]
    fn a_family_is_a_plain_name() {
        for good in ["Lora", "M PLUS 1p", "Source Sans 3", "Noto Sans JP", "IM Fell DW Pica SC", "Foo-Bar"] {
            assert!(is_family(good), "{good}");
        }
        let long = "a".repeat(MAX_FAMILY + 1);
        for bad in [
            "", " Lora", "Lora ", "Lo  ra", "-x", "Lora'", "Lora\"", "Lora;color:red", "url(x)", "Lora,serif",
            "Lora\\", "Lo\nra", "Lo\tra", "Löra", "<b>", "a/*", "var(--x)", "{}", long.as_str(),
        ] {
            assert!(!is_family(bad), "{bad:?}");
        }
        assert!(is_family(&long[..MAX_FAMILY]));
    }

    #[test]
    fn an_id_goes_into_a_class_as_it_is() {
        for good in ["a", "7", "ships-log", "0b9f7a52-66b1-4f0e-9d0e-2f1c1c1d6a11", &"a".repeat(MAX_ID)] {
            assert!(is_id(good), "{good}");
            assert_eq!(id_of_class(&class(good).unwrap()), Some(good));
        }
        for bad in ["", "A", "a b", "a.b", "a{", "a\"", "a_b", "é", "a:b", "a\n", &"a".repeat(MAX_ID + 1)] {
            assert_eq!(class(bad), None, "{bad:?}");
            assert_eq!(id_of_class(&format!("{CLASS_PREFIX}{bad}")), None, "{bad:?}");
        }
        assert_eq!(id_of_class("reader-content"), None);
        assert_eq!(id_of_class("pw-preset-a other"), None);
    }

    #[test]
    fn the_format_is_frozen() {
        assert_eq!((MARK, ATTR, KEY_PREFIX), ("pw_preset", "id", "preset:"));
        let steps: Vec<_> = STEPS.iter().map(|s| (s.key, s.percent)).collect();
        assert_eq!(steps, [("small", 80), ("large", 130), ("larger", 170), ("huge", 240)]);
        let stored = r#"{"name":"Letter","font":"Lora","size":"large","order":3}"#;
        let preset = Preset {
            id: "letter".into(),
            name: "Letter".into(),
            look: look(Some("Lora"), Some("large")),
            order: 3,
        };
        assert_eq!(Preset::read("letter", stored), Some(preset.clone()));
        let written: Value = serde_json::from_str(&preset.write()).unwrap();
        assert_eq!(written, serde_json::from_str::<Value>(stored).unwrap());
        assert_eq!(check("letter", &preset.write()), Ok(()));
        let bare = Preset { look: Look::default(), ..preset };
        assert_eq!(serde_json::from_str::<Value>(&bare.write()).unwrap(), json!({"name": "Letter", "order": 3}));
        assert_eq!(check("letter", &bare.write()), Ok(()));
    }

    #[test]
    fn only_the_format_may_be_stored() {
        let long = "n".repeat(MAX_NAME + 1);
        for bad in [
            json!([]), json!("x"), json!({}), json!({"name": "", "order": 0}), json!({"name": " ", "order": 0}),
            json!({"name": long, "order": 0}), json!({"name": "a\nb", "order": 0}), json!({"name": 7, "order": 0}),
            json!({"name": "a"}), json!({"name": "a", "order": -1}), json!({"name": "a", "order": 0.5}),
            json!({"name": "a", "order": MAX_ORDER + 1}), json!({"name": "a", "order": 0, "font": "x';"}),
            json!({"name": "a", "order": 0, "font": null}), json!({"name": "a", "order": 0, "size": "gigantic"}),
            json!({"name": "a", "order": 0, "size": 12}), json!({"name": "a", "order": 0, "color": "red"}),
        ] {
            assert!(check("a", &bad.to_string()).is_err(), "{bad}");
        }
        assert!(check("a", "{").is_err());
        assert!(check("a", &format!(r#"{{"name":"a",{}"order":0}}"#, " ".repeat(MAX_JSON))).is_err());
        assert!(check("A", r#"{"name":"a","order":0}"#).is_err());
        // The longest name there can be fits.
        let name = "\"".repeat(MAX_NAME);
        assert_eq!(check("a", &json!({"name": name, "order": 0, "font": "a".repeat(MAX_FAMILY)}).to_string()), Ok(()));
        let name = "🖋".repeat(MAX_NAME);
        assert_eq!(check("a", &json!({"name": name, "order": 0}).to_string()), Ok(()));
    }

    #[test]
    fn what_is_not_known_is_read_and_not_shown() {
        let later = Preset::read("a", r#"{"name":"A","font":"Lora","size":"gigantic","color":"red"}"#).unwrap();
        assert_eq!((later.look.family(), later.look.step(), later.order), (Some("Lora"), None, 0));
        for nothing in ["", "[]", "7", "{"] {
            assert_eq!(Preset::read("a", nothing), None);
        }
        assert_eq!(Preset::read("A b", r#"{"name":"A"}"#), None);
    }

    #[test]
    fn nothing_unchecked_reaches_a_style_sheet() {
        let looks = Looks::from([
            ("both".into(), look(Some("M PLUS 1p"), Some("huge"))),
            ("font".into(), look(Some("Lora"), Some("9em;color:red"))),
            ("size".into(), look(Some("x';}*{display:none"), Some("small"))),
            ("none".into(), look(None, None)),
            ("worse".into(), look(Some("a}b"), Some("gigantic"))),
            ("x{}*".into(), look(Some("Lora"), None)),
        ]);
        assert_eq!(
            css(&looks, ".here"),
            ".here .pw-preset-both{font-family:'M PLUS 1p',var(--pw-text-font,serif);font-size:2.4em;}\n\
             .here .pw-preset-font{font-family:'Lora',var(--pw-text-font,serif);}\n\
             .here .pw-preset-size{font-size:0.8em;}\n"
        );
        assert!(css_in_print(&looks).starts_with(".pw-preset-both{font-family:'M PLUS 1p';font-size:2.4em;}\n"));
    }

    fn body(marks: Value) -> String {
        json!({"type": "doc", "content": [{"type": "paragraph", "content": [
            {"type": "text", "text": "One", "marks": marks}, {"type": "text", "text": " two"}]}]})
        .to_string()
    }

    #[test]
    fn only_what_a_text_uses_goes_with_it() {
        let all = Looks::from(["a", "b", "c"].map(|id| (id.to_string(), look(Some("Lora"), None))));
        let of = |id: Value| body(json!([{"type": "bold"}, {"type": "pw_preset", "attrs": {"id": id}}]));
        let texts = [of(json!("a")), of(json!("gone")), of(json!(7)), of(json!("C")), "pw_preset b".to_string()];
        assert_eq!(used(&all, texts.iter().map(String::as_str)).into_keys().collect::<Vec<_>>(), ["a"]);
        assert_eq!(named_in(&texts[1]), BTreeSet::from(["gone".to_string()]));
        assert!(named_in(&texts[3]).is_empty());
    }

    #[test]
    fn an_older_client_is_given_the_text_without_it() {
        let marked = body(json!([{"type": "pw_preset", "attrs": {"id": "a"}}, {"type": "bold"}]));
        let only = body(json!([{"type": "pw_preset", "attrs": {"id": "later"}}]));
        let answer = json!([{"id": "a", "content": marked}, {"id": "b", "content": only}, {"page": {"sections": [marked]}}]);
        let given: Value = serde_json::from_slice(&without_marks(answer.to_string().as_bytes()).unwrap()).unwrap();
        let bold: Value = serde_json::from_str(given[0]["content"].as_str().unwrap()).unwrap();
        assert_eq!(bold["content"][0]["content"][0], json!({"type": "text", "text": "One", "marks": [{"type": "bold"}]}));
        let plain: Value = serde_json::from_str(given[1]["content"].as_str().unwrap()).unwrap();
        assert_eq!(plain["content"][0]["content"][0], json!({"type": "text", "text": "One"}));
        assert!(!mentions(given.to_string().as_bytes()));
        // Nothing to take out: the answer is sent as it is, prose that names it included.
        assert_eq!(without_marks(json!({"content": body(json!([{"type": "bold"}]))}).to_string().as_bytes()), None);
        assert_eq!(without_marks(json!({"content": "the word pw_preset"}).to_string().as_bytes()), None);
        assert_eq!(without_marks(b"not json pw_preset"), None);
    }
}
