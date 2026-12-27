//! The project's text presets in the app, the pure half: the words said of them. The format
//! and the rules are `plotweb_common::text_preset`'s, the writes `local_project`'s.

use plotweb_common::text_preset::list::{Clash, Field};
use plotweb_common::text_preset::{MAX_NAME, MOST};
use plotweb_crdt::project::{Project, presets};

/// The edits made here to the list carried onto the server's copy, in the rescue after a
/// refusal (`local_book::rescue`): one line each for what the server's side is kept of.
pub fn carry(base: &Project, ours: &Project, fresh: &mut Project) -> Vec<String> {
    match presets::carry(base, ours, fresh) {
        Ok(clashes) => clashes.iter().map(clash_line).collect(),
        Err(e) => {
            log::warn!("local-first: rescue: the text presets were not carried: {e}");
            vec!["the changes made here to the text presets".to_string()]
        }
    }
}

fn clash_line(clash: &Clash) -> String {
    match clash {
        Clash::Changed { theirs, field } => {
            let what = match field {
                Field::Name => "name",
                Field::Font => "font",
                Field::Size => "size",
            };
            format!("the {what} of the text preset \"{theirs}\" (it was changed on the server too; the server's is kept)")
        }
        Clash::DeletedHere { theirs } => {
            format!("deleting the text preset \"{theirs}\" (it was changed on the server, so it stays)")
        }
        Clash::DeletedThere { ours } => {
            format!("the changes to the text preset \"{ours}\" (it was deleted on the server)")
        }
        Clash::TooMany { ours } => {
            format!("the text preset \"{ours}\" (the project has as many as it can hold)")
        }
        Clash::Order => {
            "the order of the text presets (it was changed on the server too; the server's is kept)".to_string()
        }
    }
}

/// The sizes offered: what is stored ("" for none) and what it is called.
pub const SIZES: [(&str, &str); 5] =
    [("small", "Small"), ("", "Normal"), ("large", "Large"), ("larger", "Larger"), ("huge", "Huge")];

pub const NAMELESS: &str = "Give the preset a name first.";
/// What an edit of a preset deleted meanwhile says.
pub const GONE: &str = "Not kept: this preset was deleted on another device.";

/// A name as it is kept: no space round it, and nothing a line of text cannot hold.
pub fn clean_name(typed: &str) -> String {
    let line: String = typed.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    line.trim().to_string()
}

/// What the author is told for an edit the project refused (`presets::set`).
pub fn refusal_text(why: &str) -> String {
    if why.contains("at most 60 characters") {
        format!("Not kept: a preset's name can have at most {MAX_NAME} characters.")
    } else if why.contains("has at most") {
        format!("Not added: a project can have at most {MOST} presets.")
    } else {
        log::warn!("text presets: {why}");
        "Not kept: this preset was made by a newer PlotWeb, or holds something that cannot be stored.".to_string()
    }
}

pub fn deleted_text(name: &str) -> String {
    format!("\u{201c}{name}\u{201d} is deleted. Text that was in it now shows as normal text.")
}

/// The rows to draw: the presets listed, and the one being typed in (`held`) where it was
/// among those `shown`, should it be gone from the list.
pub fn rows(listed: &[String], shown: &[String], held: Option<&str>) -> Vec<String> {
    let mut out = listed.to_vec();
    if let Some(held) = held.filter(|held| !listed.iter().any(|id| id == held))
        && let Some(at) = shown.iter().position(|id| id == held)
    {
        out.insert(at.min(out.len()), held.to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use plotweb_common::text_preset::{Preset, STEPS, check};

    #[test]
    fn every_size_there_is_can_be_chosen() {
        let mut offered: Vec<&str> = SIZES.iter().map(|s| s.0).filter(|s| !s.is_empty()).collect();
        let mut all: Vec<&str> = STEPS.iter().map(|s| s.key).collect();
        offered.sort();
        all.sort();
        assert_eq!(offered, all);
    }

    #[test]
    fn a_name_typed_is_one_that_can_be_kept_or_says_why() {
        let stored = |typed: &str| {
            let p = Preset { id: "a".into(), name: clean_name(typed), look: Default::default(), order: 0 };
            check(&p.id, &p.write())
        };
        assert_eq!(stored(" Ship's\tlog\n"), Ok(()));
        assert_eq!(clean_name(" Ship's\tlog\n"), "Ship's log");
        let long = stored(&"n".repeat(MAX_NAME + 1)).unwrap_err();
        assert!(refusal_text(&format!("this preset cannot be kept: {long}")).contains("at most 60"));
        // An id made here is one.
        assert!(plotweb_common::text_preset::is_id(&uuid::Uuid::new_v4().to_string()));
    }

    #[test]
    fn a_row_being_typed_in_stays_when_its_preset_goes() {
        let ids = |s: &str| s.chars().map(String::from).collect::<Vec<_>>();
        assert_eq!(rows(&ids("ac"), &ids("abc"), Some("b")), ids("abc"));
        assert_eq!(rows(&ids("ac"), &ids("abc"), None), ids("ac"));
        assert_eq!(rows(&ids("cab"), &ids("abc"), Some("b")), ids("cab"));
        assert_eq!(rows(&[], &ids("abc"), Some("c")), ids("c"));
        assert_eq!(rows(&ids("a"), &ids("a"), Some("z")), ids("a"));
    }
}
