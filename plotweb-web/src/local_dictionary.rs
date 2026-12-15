//! Local-first mirror of the account's custom spellcheck dictionary.
//!
//! The same shape as [`crate::local_user`] — a per-account copy kept in
//! [`rinch_storage`] and reconciled with the server — but far simpler, because the
//! thing being synced is a **set of strings** rather than a document with structure
//! and order. A set needs no CRDT: the merge is a union.
//!
//! # The merge is a union, always
//!
//! On entry the local list and the server list are unioned, and the result is written
//! to both sides. Nothing is ever dropped, on either side, for one reason: a word in
//! this list means *"an author looked at a squiggle and said that word is fine"*. The
//! cost of keeping a word too long is a typo that stays unflagged; the cost of
//! dropping one is that a name the author already dismissed starts being underlined
//! again on every page. Only one of those is worth a device's guess about which copy
//! is newer.
//!
//! Removal is therefore deliberately not expressible here. When the UI grows a
//! "remove word" affordance it will need a tombstone, and that is a different design
//! (see `plotweb_phase2_localfirst` for the same argument about books).
//!
//! # Where the words end up
//!
//! Three places, in this order: the [`AppStore::user_dictionary`] signal (so the UI
//! is right immediately), local storage (so a reload offline is right), and the
//! server (fire-and-forget; the local copy is what the next run reads). If a live
//! [`Speller`](crate::spell::Speller) has already been loaded it is updated too, so a
//! word added mid-session stops being flagged without reloading 79,000 others.

use std::cell::RefCell;
use std::collections::BTreeSet;

use crate::local_store::{backend, spawn};
use crate::store::AppStore;

thread_local! {
    /// The account whose words are in [`AppStore::user_dictionary`] and the spell plugin
    /// now (`None`: nobody's, e.g. right after a sign-out). A list is only ever sent to
    /// the account it was loaded for: the server takes it as that account's whole list.
    static OWNER: RefCell<Option<String>> = const { RefCell::new(None) };
    /// The account whose list on the server has been merged into the one shown, this
    /// session. Until then the list shown is only what this device knew, and sending it
    /// would replace the server's (`PUT` takes the whole list) and drop the words other
    /// devices added.
    static HEARD: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Whether `user_id` is still the account signed in, in this tab and in the browser: an
/// answer that arrives for another is dropped. Another tab signing in as someone else
/// changes the session every request carries before this tab hears of it, so the
/// browser's record is read too (`account::writes_allowed`).
fn still_signed_in(user_id: &str) -> bool {
    crate::account::current().as_deref() == Some(user_id) && crate::account::writes_allowed()
}

/// Whether the server's list for `user_id` has been merged into the one shown.
fn heard(user_id: &str) -> bool {
    HEARD.with(|h| h.borrow().as_deref() == Some(user_id))
}

/// Whether the list shown now was loaded for `user_id`.
fn shown_for(user_id: &str) -> bool {
    OWNER.with(|o| o.borrow().as_deref() == Some(user_id))
}

/// The account signed out, or another signed in (`account::forget`): its words leave the
/// signal and the spellchecker, so the next account neither sees them as its own nor
/// sends them to its own list.
pub(crate) fn forget_account(store: AppStore) {
    OWNER.with(|o| *o.borrow_mut() = None);
    HEARD.with(|h| *h.borrow_mut() = None);
    crate::spell::plugin::shared().set_user_words(Vec::new());
    rinch_core::untracked(|| store.user_dictionary.set(Vec::new()));
}

/// The per-account cache key. Versioned like the bundled dictionary's, so a future
/// change of shape is a new key rather than a migration.
fn key(user_id: &str) -> String {
    format!("dict/user/v1/{user_id}/words")
}

/// Read this account's locally cached words.
async fn read_local(user_id: &str) -> Vec<String> {
    let Ok(store) = backend().await else {
        return Vec::new();
    };
    match store.get(&key(user_id)).await {
        Ok(Some(bytes)) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Ok(None) => Vec::new(),
        Err(e) => {
            log::warn!("spell: could not read the local dictionary: {e}");
            Vec::new()
        }
    }
}

/// Replace this account's locally cached words.
async fn write_local(user_id: &str, words: &[String]) {
    let Ok(store) = backend().await else { return };
    let Ok(bytes) = serde_json::to_vec(words) else {
        return;
    };
    if let Err(e) = store.put(&key(user_id), &bytes).await {
        log::warn!("spell: could not save the local dictionary: {e}");
    }
}

/// Sorted union of two word lists.
fn union(a: &[String], b: &[String]) -> Vec<String> {
    let set: BTreeSet<&str> = a
        .iter()
        .chain(b.iter())
        .map(|w| w.trim())
        .filter(|w| !w.is_empty())
        .collect();
    set.into_iter().map(str::to_string).collect()
}

/// Publish `words` to the spellchecker and then to the signal.
///
/// That order is load-bearing. Rinch runs effects synchronously on `set`, and the
/// editor watches this signal to know its squiggles are stale
/// (`spell::plugin::user_words_changed`): it repaints from the plugin's cache.
/// Setting the signal first would repaint against a speller that had not been told
/// about the new word yet, and refill the cache with the very verdict the author
/// just overruled.
///
/// The words go to `spell::plugin::shared()` rather than straight into the
/// `Speller`, because on a cold start this list is ready long before the 860 KB
/// dictionary is; the plugin holds it until there is a speller to put it in.
fn install(words: Vec<String>, user_id: &str, store: AppStore) {
    OWNER.with(|o| *o.borrow_mut() = Some(user_id.to_string()));
    crate::spell::plugin::shared().set_user_words(words.clone());
    store.user_dictionary.set(words);
}

/// Bring this account's dictionary up: local copy first (so the UI and the speller
/// are right without the network), then the server's, unioned into both.
///
/// Safe to call more than once — everything it does is idempotent.
pub fn enter_user(user_id: String, store: AppStore) {
    spawn(async move {
        let local = read_local(&user_id).await;
        // Signed out, or in as someone else, while it was read: not theirs to see.
        if !still_signed_in(&user_id) {
            return;
        }
        if !local.is_empty() {
            install(local.clone(), &user_id, store);
        }

        // The pull is callback-based like the rest of `api`, so the local half above
        // is deliberately finished first: a device that is offline still ends up with
        // its own words rather than nothing.
        crate::api::get_user_dictionary(move |result| {
            let Ok(server) = result else {
                // Offline or signed out. The local copy already stands.
                return;
            };
            // The answer is the session's account's: if that is no longer `user_id`, it
            // may be someone else's list, and `local` is not theirs to be sent.
            if !still_signed_in(&user_id) {
                return;
            }
            take_server_list(&user_id, &local, &server.words, store);
        });
    });
}

/// The server's list for `user_id` has arrived: union it with what this device knows
/// (its stored copy as read, `local`, and the list shown now if it is this account's: a
/// word added since the read), show and store the result, and send it back if the server
/// lacks any of it. Nothing either side knows is dropped. The caller has checked that
/// `user_id` is still signed in.
fn take_server_list(user_id: &str, local: &[String], server: &[String], store: AppStore) {
    let shown = if shown_for(user_id) { store.user_dictionary.get() } else { Vec::new() };
    let merged = union(&union(local, &shown), server);
    // Only push when this device actually knows something the server does not:
    // otherwise every app start writes the same list back.
    let server_lacks = merged != union(server, &[]);
    install(merged.clone(), user_id, store);
    HEARD.with(|h| *h.borrow_mut() = Some(user_id.to_string()));

    let uid = user_id.to_string();
    let to_save = merged.clone();
    spawn(async move { write_local(&uid, &to_save).await });

    if server_lacks {
        crate::api::put_user_dictionary(&merged, |result| {
            if let Err(e) = result {
                log::warn!("spell: could not push the custom dictionary: {}", e.message);
            }
        });
    }
}

/// Add one word to this account's dictionary, everywhere it lives.
///
/// It is shown and stored at once. It goes to the server with the server's own list:
/// if that has not been merged in yet this session (it is still on its way, or could not
/// be fetched), it is fetched first, because the server takes the list sent as the
/// account's whole list. If the server cannot be reached the stored copy keeps the word,
/// and the union on the next entry sends it.
pub fn add_word(user_id: &str, word: &str, store: AppStore) {
    let word = word.trim().to_string();
    if word.is_empty() {
        return;
    }
    let user_id = user_id.to_string();
    if shown_for(&user_id) {
        add_to(store.user_dictionary.get(), &user_id, word, store);
        return;
    }
    // The list shown is not this account's (another account's, or none yet): this
    // account's own stored copy is what the word is added to, never what is shown.
    spawn(async move {
        let local = read_local(&user_id).await;
        if still_signed_in(&user_id) {
            add_to(local, &user_id, word, store);
        }
    });
}

/// Add `word` to `words`, `user_id`'s list: show it, store it, and send it.
fn add_to(mut words: Vec<String>, user_id: &str, word: String, store: AppStore) {
    if words.iter().any(|w| w == &word) {
        return;
    }
    words.push(word);
    words.sort();

    install(words.clone(), user_id, store);

    let uid = user_id.to_string();
    let to_save = words.clone();
    spawn(async move { write_local(&uid, &to_save).await });

    if heard(user_id) {
        // The list shown holds the server's: sending it drops nothing.
        crate::api::put_user_dictionary(&words, |result| {
            if let Err(e) = result {
                log::warn!("spell: could not push the custom dictionary: {}", e.message);
            }
        });
        return;
    }
    let user_id = user_id.to_string();
    crate::api::get_user_dictionary(move |result| {
        let Ok(server) = result else {
            // Stored on this device: the next entry's union sends it.
            return;
        };
        if !still_signed_in(&user_id) {
            return;
        }
        take_server_list(&user_id, &[], &server.words, store);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn union_merges_sorts_and_drops_blanks() {
        let a = vec!["Elowen".to_string(), "  ".to_string(), "aeth".to_string()];
        let b = vec!["Corvane".to_string(), "Elowen".to_string()];
        assert_eq!(union(&a, &b), ["Corvane", "Elowen", "aeth"]);
    }

    #[test]
    fn union_never_drops_a_word_either_side_knows() {
        let local = vec!["OnlyHere".to_string()];
        let server = vec!["OnlyThere".to_string()];
        let merged = union(&local, &server);
        assert!(merged.contains(&"OnlyHere".to_string()));
        assert!(merged.contains(&"OnlyThere".to_string()));
    }

    #[test]
    fn a_list_is_only_ever_the_account_it_was_loaded_for() {
        OWNER.with(|o| *o.borrow_mut() = Some("a".to_string()));
        assert!(shown_for("a"));
        assert!(!shown_for("b"), "B adding a word must not send A's list");
        crate::account::sign_in_for_test(Some("a"));
        assert!(still_signed_in("a"));
        assert!(!still_signed_in("b"), "an answer for B arriving under A is dropped");
        crate::account::sign_in_for_test(None);
        assert!(!still_signed_in("a"), "signed out: nobody's");
    }

    #[test]
    fn an_answer_is_dropped_once_another_tab_has_signed_in_as_someone_else() {
        crate::account::take_account_for_test(Some("a"));
        assert!(still_signed_in("a"));
        // Another tab signs in as B: its cookie is the one this tab's requests carry now,
        // before this tab has heard of it.
        crate::account::other_tab_for_test(Some("b"));
        assert_eq!(crate::account::current().as_deref(), Some("a"), "this tab has not heard yet");
        assert!(!still_signed_in("a"), "an answer for A may be B's: nothing is merged or sent");
    }

    #[test]
    fn union_of_identical_lists_changes_nothing() {
        let a = vec!["Elowen".to_string()];
        assert_eq!(union(&a, &a), a);
    }
}
