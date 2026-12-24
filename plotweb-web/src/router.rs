//! App-level routing. `store.current_route` (a signal) is the single source of
//! truth on every platform; [`navigate`] sets it. On web we additionally mirror
//! the route into the browser History (URL bar + back/forward); those calls are
//! `#[cfg(target_arch = "wasm32")]` and become no-ops on native.

use crate::store::{AppStore, Route};
use rinch_core::use_store;

/// The page's path and query, as [`Route::from_path`] reads them.
#[cfg(target_arch = "wasm32")]
pub fn address(window: &web_sys::Window) -> Option<String> {
    let location = window.location();
    Some(location.pathname().ok()? + &location.search().unwrap_or_default())
}

/// Push the route's path onto the browser History (web URL sync). No-op on native.
#[cfg(target_arch = "wasm32")]
pub fn push_state(route: &Route) {
    if let Some(window) = web_sys::window() {
        if let Ok(history) = window.history() {
            let path = route.to_path();
            let _ = history.push_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&path));
        }
    }
}

/// No-op on native (no browser History).
#[cfg(not(target_arch = "wasm32"))]
pub fn push_state(_route: &Route) {}

/// Replace the current browser History entry with the route's path. No-op on native.
#[cfg(target_arch = "wasm32")]
pub fn replace_state(route: &Route) {
    if let Some(window) = web_sys::window() {
        if let Ok(history) = window.history() {
            let path = route.to_path();
            let _ = history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&path));
        }
    }
}

/// No-op on native (no browser History).
#[cfg(not(target_arch = "wasm32"))]
pub fn replace_state(_route: &Route) {}

/// Navigate to `route`: mirror it into browser History (web) and set the route
/// signal (all platforms — this is what actually re-renders the app).
pub fn navigate(route: Route) {
    let store = use_store::<AppStore>();
    let route = guard(store, route);
    push_state(&route);
    store.current_route.set(route);
}

/// The route to show for `route`: the sign-in page in place of an account's own pages
/// while nobody is signed in, or a sign-out is still owed to the server
/// ([`crate::logout`]). The server may still hold the session of the account signed out of,
/// and the tab may still hold its URLs (Back, a retry, a link), so leaving its pages is not
/// enough: they are never shown, and nothing is fetched for them, until someone signs in.
/// Nothing stored is touched.
pub fn guard(store: AppStore, route: Route) -> Route {
    if route.needs_account() && !signed_in(store) {
        Route::Login
    } else {
        route
    }
}

/// Whether someone is signed in in this tab and no sign-out is owed. Untracked: the guard
/// is asked when the route changes, and every sign-out goes to the sign-in page itself.
pub fn signed_in(store: AppStore) -> bool {
    rinch_core::untracked(|| store.current_user.get().is_some()) && !crate::logout::pending()
}
