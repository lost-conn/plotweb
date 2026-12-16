//! One writer at a time per stored document, across every tab of the browser.
//!
//! Every tab of a browser shares one store ([`crate::local_store`]). A document is stored
//! as a generation (snapshot plus deltas) that a publish replaces whole and then sweeps,
//! and a publish is several separate reads and writes. Two tabs publishing one document
//! at once used to interleave: each read the generation, each wrote its own, and the
//! later one swept what the other had just stored. A tab that published its whole
//! in-memory copy dropped whatever another tab had stored and it had never read (a note
//! made in a tab closed before its push, gone from the device and from the server).
//!
//! So every write that replaces or extends a stored document's generation runs inside
//! [`locked`]: the read of what is stored, the merge into what this tab holds, and the
//! publish happen as one step that no other tab can split.
//!
//! - **Web**: the Web Locks API (`navigator.locks.request`), one lock per document,
//!   released when the step ends or when its tab goes away (a closed tab never holds
//!   one). Called through `js_sys` (web-sys keeps the API behind an unstable flag). A
//!   browser without it (an insecure context) runs the step unlocked, as before, and says
//!   so once.
//! - **Native**: one process owns the store, and its storage futures complete on their
//!   first poll ([`crate::local_store::spawn`]), so a step already runs start to finish
//!   with nothing interleaved. Nothing to take.
//!
//! The lock is **not re-entrant**: a step must never call anything that takes the same
//! document's lock again (it would wait for itself). The functions that take it say so;
//! everything they call inside is the unlocked primitive.

use std::future::Future;

/// Run `step` holding `doc_id`'s store lock.
#[cfg(target_arch = "wasm32")]
pub(crate) async fn locked<T>(doc_id: &str, step: impl Future<Output = T>) -> T {
    match web::acquire(doc_id).await {
        Some(held) => {
            let out = step.await;
            drop(held);
            out
        }
        None => step.await,
    }
}

/// Run `step` holding `doc_id`'s store lock (natively there is nothing to take: see the
/// module docs).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn locked<T>(_doc_id: &str, step: impl Future<Output = T>) -> T {
    step.await
}

#[cfg(target_arch = "wasm32")]
mod web {
    use std::cell::Cell;

    use wasm_bindgen::JsCast;
    use wasm_bindgen::JsValue;
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen_futures::JsFuture;

    thread_local! {
        /// Said once a session: this browser has no Web Locks.
        static TOLD: Cell<bool> = const { Cell::new(false) };
    }

    /// A held lock: released when dropped (the promise the lock waits on resolves).
    pub(super) struct Held {
        release: js_sys::Function,
    }

    impl Drop for Held {
        fn drop(&mut self) {
            let _ = self.release.call0(&JsValue::NULL);
        }
    }

    fn lock_manager() -> Option<JsValue> {
        let navigator = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("navigator")).ok()?;
        let locks = js_sys::Reflect::get(&navigator, &JsValue::from_str("locks")).ok()?;
        (!locks.is_undefined() && !locks.is_null()).then_some(locks)
    }

    fn unlocked(why: &str) -> Option<Held> {
        if !TOLD.with(|t| t.replace(true)) {
            log::warn!("local-first: stored documents are written without a cross-tab lock: {why}");
        }
        None
    }

    /// Wait for `doc_id`'s lock. `None`: none can be had here; the caller goes on unlocked.
    pub(super) async fn acquire(doc_id: &str) -> Option<Held> {
        let Some(locks) = lock_manager() else {
            return unlocked("this browser has no Web Locks");
        };
        let Ok(request) = js_sys::Reflect::get(&locks, &JsValue::from_str("request")) else {
            return unlocked("navigator.locks.request is missing");
        };
        let Some(request) = request.dyn_ref::<js_sys::Function>() else {
            return unlocked("navigator.locks.request is not a function");
        };

        // Resolved by us when the step ends; the lock is held until then.
        let mut release: Option<js_sys::Function> = None;
        let until_released = js_sys::Promise::new(&mut |resolve, _| release = Some(resolve));
        let release = release.expect("a promise's executor runs at once");
        // Resolved by the browser's callback once the lock is ours.
        let mut granted: Option<js_sys::Function> = None;
        let on_grant = js_sys::Promise::new(&mut |resolve, _| granted = Some(resolve));
        let granted = granted.expect("a promise's executor runs at once");

        let hold = until_released.clone();
        let callback = Closure::once_into_js(move |_lock: JsValue| -> JsValue {
            let _ = granted.call0(&JsValue::NULL);
            hold.into()
        });
        let name = JsValue::from_str(&format!("plotweb-store/{doc_id}"));
        let asked = match request.call2(&locks, &name, &callback) {
            Ok(asked) => asked,
            Err(e) => return unlocked(&format!("the lock request failed: {e:?}")),
        };
        // The request's own promise settles only after we release, unless it is refused
        // (then it rejects first): never wait on a grant that will not come.
        let asked: js_sys::Promise = asked.unchecked_into();
        let first = js_sys::Promise::race(&js_sys::Array::of2(&on_grant, &asked));
        match JsFuture::from(first).await {
            Ok(_) => Some(Held { release }),
            Err(e) => {
                let _ = release.call0(&JsValue::NULL);
                unlocked(&format!("the lock was refused: {e:?}"))
            }
        }
    }
}
