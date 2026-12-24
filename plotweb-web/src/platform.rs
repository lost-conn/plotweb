//! Platform seam for browser-only APIs.
//!
//! `web_sys::window()` does **not** return `None` off-wasm — it panics ("cannot
//! access imported statics on non-wasm targets"). Since most call sites already
//! treat the window/document as optional (`if let Some(w)`, `.and_then(..)`),
//! routing them through these accessors makes the whole web-only branch collapse
//! into a graceful no-op on desktop instead of a crash.
//!
//! Use `platform::window()` / `platform::document()` everywhere instead of
//! `web_sys::window()`. Anything nested *inside* the resulting `Some(..)` branch
//! (timers, DOM queries) is then simply never reached on native.
//!
//! # `Closure` is the exception — a runtime guard cannot save you
//!
//! Constructing a [`wasm_bindgen::closure::Closure`] is **itself** a wasm-bindgen
//! call that panics off-wasm ("function not implemented on non-wasm32 targets"),
//! and it is a `#[track_caller]` abort — not an unwind, so nothing catches it.
//! A `window()`/`document()` check placed *after* the construction is dead weight:
//!
//! ```ignore
//! let cb = Closure::wrap(..);                  // ← aborts on native, right here
//! if let Some(doc) = platform::document() {    // ← never gets a chance to help
//!     doc.add_event_listener_with_callback("keydown", ..).ok();
//! }
//! ```
//!
//! So a `Closure` must be *compiled out*, not guarded. Wrap the whole block in
//! [`web_only!`], which is a no-op statement off-wasm. Only put a `Closure`
//! outside `web_only!` when it is already lexically inside a
//! `platform::window()`/`document()` `Some(..)` branch (that branch is genuinely
//! unreachable on native) — when in doubt, use `web_only!`.
//!
//! This is a *safety* seam, not a feature port: web-only affordances (DOM
//! measurement, `set_inner_html`, document listeners) stay inert on desktop. The
//! follow-up is to rebuild those declaratively in `rsx!` (rinch Rule 0) so they
//! work on both targets.

/// Runs a block **only on wasm32**; expands to nothing at all on native.
///
/// Unlike a `platform::window()` / `platform::document()` check — which is a
/// *runtime* guard, and therefore useless against code that panics as it is
/// *constructed* — this removes the block from the native build entirely. That
/// makes it the only safe home for `Closure::wrap` / `Closure::once` /
/// `Closure::new`, plus anything else that only exists in a browser
/// (`setTimeout`, `requestAnimationFrame`, document listeners, `<input
/// type=file>`).
///
/// The block is a statement and must evaluate to `()`, since on native there is
/// nothing left to evaluate. If the surrounding code needs a value out of it,
/// compute a sane native default *outside* the macro first — do not let the
/// native path fall through with a bogus one.
///
/// ```ignore
/// web_only! {
///     let cb = Closure::wrap(Box::new(move |e: web_sys::Event| { .. }) as Box<dyn FnMut(_)>);
///     if let Some(doc) = crate::platform::document() {
///         doc.add_event_listener_with_callback("keydown", cb.as_ref().unchecked_ref()).ok();
///     }
///     cb.forget();
/// }
/// ```
#[macro_export]
macro_rules! web_only {
    ($($body:tt)*) => {
        #[cfg(target_arch = "wasm32")]
        {
            $($body)*
        }
    };
}

/// The browser window, or `None` on native.
#[cfg(target_arch = "wasm32")]
pub fn window() -> Option<web_sys::Window> {
    web_sys::window()
}

/// Always `None` on native — there is no browser window.
#[cfg(not(target_arch = "wasm32"))]
pub fn window() -> Option<web_sys::Window> {
    None
}

/// The browser document, or `None` on native.
#[cfg(target_arch = "wasm32")]
pub fn document() -> Option<web_sys::Document> {
    web_sys::window().and_then(|w| w.document())
}

/// Always `None` on native — there is no browser document.
#[cfg(not(target_arch = "wasm32"))]
pub fn document() -> Option<web_sys::Document> {
    None
}

// ── Clock ────────────────────────────────────────────────────────────────────

/// Current time as UTC seconds since the epoch. `updated_at` timestamps are
/// always `chrono::Utc::now()`-formatted server-side, so relative-time display
/// (dashboard "edited N minutes ago") compares against this rather than a local
/// wall clock that might be in a different timezone.
///
/// wasm has no `SystemTime::now()` (it panics — no clock syscall in the
/// sandbox), so this reaches for `js_sys::Date::now()` there instead.
#[cfg(target_arch = "wasm32")]
pub fn now_epoch_secs() -> i64 {
    (js_sys::Date::now() / 1000.0) as i64
}

/// Native: the real wall clock via `SystemTime`.
#[cfg(not(target_arch = "wasm32"))]
pub fn now_epoch_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ── Bundled assets ───────────────────────────────────────────────────────────

/// Resolve a `/assets/...` reference into something the active image loader can read.
///
/// On the web these are URLs, served out of `dist/assets/` (trunk's `copy-dir`).
/// On desktop there is no origin to resolve them against, and rinch's default
/// `FileImageLoader` reads `src` straight off the **filesystem**, relative to the
/// process working directory — so a bare `/assets/logo.png` is looked up at the
/// filesystem root and fails (`No such file or directory`). Every native launch
/// logged that warning and rendered the login/dashboard logo as a broken image.
///
/// Native resolution order:
/// 1. `<data dir>/assets/<name>`. The images are compiled into the binary
///    ([`EMBEDDED_ASSETS`]) and written there on first use, so a downloaded build
///    shows its logo with no installer, no checkout and no network.
/// 2. The source tree the binary was built from — only reached for an asset that
///    is not embedded, or when the data dir cannot be written.
///
/// Deliberately a **local file** rather than `{server}/assets/...`: the logo has to
/// render on a device that started with no network, which an HTTP fetch would not.
pub fn asset_src(path: &str) -> String {
    #[cfg(target_arch = "wasm32")]
    {
        path.to_string()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let name = path.trim_start_matches('/').trim_start_matches("assets/");

        if let Some(dir) = native_asset_dir() {
            let installed = dir.join(name);
            if let Some((_, bytes)) = EMBEDDED_ASSETS.iter().find(|(n, _)| *n == name) {
                // Rewrite when the size differs, so a newer build's image replaces
                // an older one's. A failed write falls through to the checkout path.
                let current = std::fs::metadata(&installed).map(|m| m.len()).ok();
                if current != Some(bytes.len() as u64) {
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = std::fs::write(&installed, bytes);
                }
            }
            if installed.is_file() {
                return installed.to_string_lossy().into_owned();
            }
        }
        // Fall back to the checkout this binary was built from. Absent on any other
        // machine, where the image simply fails to load exactly as it does today.
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join(name)
            .to_string_lossy()
            .into_owned()
    }
}

/// Whether this build runs in a browser (as opposed to the desktop shell).
pub const fn is_web() -> bool {
    cfg!(target_arch = "wasm32")
}

/// Whether the browser says it has no network (`navigator.onLine` false). Natively
/// never: the desktop app learns it from a request that gets no answer.
pub fn is_offline() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        window().is_some_and(|w| !w.navigator().on_line())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        false
    }
}

/// Whether this device is worked by touch first (a phone, a tablet): giving a text the
/// keyboard brings one up on the screen there.
pub fn touch_first() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        window()
            .and_then(|w| w.match_media("(hover: none) and (pointer: coarse)").ok().flatten())
            .is_some_and(|m| m.matches())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        false
    }
}

/// The calendar date `(year, month, day)` at `epoch_secs` (UTC seconds) where this
/// device is: the browser's time zone, or natively the system's.
/// `None` where it cannot be told (the caller shows the UTC date).
pub fn local_date(epoch_secs: i64) -> Option<(i32, u32, u32)> {
    #[cfg(target_arch = "wasm32")]
    {
        let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(epoch_secs as f64 * 1000.0));
        let year = d.get_full_year();
        if d.get_time().is_nan() {
            return None;
        }
        Some((year as i32, d.get_month() + 1, d.get_date()))
    }
    #[cfg(all(unix, not(target_arch = "wasm32")))]
    {
        let t: libc::time_t = epoch_secs.try_into().ok()?;
        // SAFETY: `localtime_r` writes only into `tm`, which outlives the call.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        let got = unsafe { libc::localtime_r(&t, &mut tm) };
        if got.is_null() {
            return None;
        }
        Some((tm.tm_year + 1900, (tm.tm_mon + 1) as u32, tm.tm_mday as u32))
    }
    #[cfg(windows)]
    {
        windows_local_date(epoch_secs)
    }
    #[cfg(not(any(unix, windows, target_arch = "wasm32")))]
    {
        let _ = epoch_secs;
        None
    }
}

/// [`local_date`] by the system's current time zone and its rules for that date.
#[cfg(windows)]
fn windows_local_date(epoch_secs: i64) -> Option<(i32, u32, u32)> {
    /// `SYSTEMTIME`: year, month, day of the week, day, hour, minute, second, ms.
    type SystemTime = [u16; 8];
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FileTimeToSystemTime(file: *const [u32; 2], system: *mut SystemTime) -> i32;
        fn SystemTimeToTzSpecificLocalTime(
            zone: *const std::ffi::c_void,
            utc: *const SystemTime,
            local: *mut SystemTime,
        ) -> i32;
    }
    // A `FILETIME`: 100 ns since 1601-01-01, as its low and high halves.
    let ticks = u64::try_from(epoch_secs.checked_add(11_644_473_600)?).ok()?.checked_mul(10_000_000)?;
    let file = [ticks as u32, (ticks >> 32) as u32];
    let (mut utc, mut local) = ([0u16; 8], [0u16; 8]);
    // SAFETY: both functions only read and write the values passed, which outlive the
    // calls and have the layouts they expect; a null zone means the current one.
    let ok = unsafe {
        FileTimeToSystemTime(&file, &mut utc) != 0
            && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) != 0
    };
    ok.then(|| (i32::from(local[0]), u32::from(local[1]), u32::from(local[3])))
}

/// The browser's `navigator.userAgent`; `None` natively or if unreadable.
pub fn user_agent() -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    {
        window()?.navigator().user_agent().ok()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        None
    }
}

/// Images `asset_src` can hand out natively, compiled in. rinch's image loader
/// reads `src` off the filesystem, so these are materialised under the data dir
/// rather than served from memory.
#[cfg(not(target_arch = "wasm32"))]
const EMBEDDED_ASSETS: &[(&str, &[u8])] = &[
    ("logo.png", include_bytes!("../assets/logo.png")),
    ("icon.png", include_bytes!("../assets/icon.png")),
];

/// The per-user directory holding installed assets, mirroring `local_store`'s
/// document dir (`$XDG_DATA_HOME/plotweb/...`, else `$HOME/.local/share/plotweb/...`).
#[cfg(not(target_arch = "wasm32"))]
fn native_asset_dir() -> Option<std::path::PathBuf> {
    native_data_dir().map(|d| d.join("assets"))
}

/// PlotWeb's per-user data directory on desktop: `$XDG_DATA_HOME/plotweb`, then
/// (Windows) `%LOCALAPPDATA%\PlotWeb`, then `$HOME/.local/share/plotweb`. `None`
/// with none of them set.
///
/// Windows has no `HOME`, so before `LOCALAPPDATA` was consulted every path built
/// from this came back `None` — and `local_store` fell through to the *temp* dir,
/// where Windows' storage cleanup would eventually delete the offline copy.
/// `LOCAL` rather than roaming `APPDATA`: the document store is this device's
/// copy, and roaming profiles copying it between machines would be wrong.
#[cfg(not(target_arch = "wasm32"))]
pub fn native_data_dir() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    if let Some(xdg) = var("XDG_DATA_HOME") {
        return Some(PathBuf::from(xdg).join("plotweb"));
    }
    if cfg!(windows) {
        if let Some(local) = var("LOCALAPPDATA") {
            return Some(PathBuf::from(local).join("PlotWeb"));
        }
    }
    var("HOME").map(|home| PathBuf::from(home).join(".local/share/plotweb"))
}

/// The user's Downloads folder on desktop: the one named in the XDG user directories
/// (`user-dirs.dirs`, which a translated desktop points at its own name for it), else
/// `Downloads` in the home folder.
#[cfg(not(target_arch = "wasm32"))]
pub fn native_downloads_dir() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let home = PathBuf::from(var(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?);
    let config = var("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
    let named = std::fs::read_to_string(config.join("user-dirs.dirs")).ok().and_then(|dirs| {
        let value = dirs.lines().find_map(|l| l.trim().strip_prefix("XDG_DOWNLOAD_DIR="))?;
        let value = value.trim_matches('"');
        match value.strip_prefix("$HOME/") {
            Some(rest) => Some(home.join(rest)),
            None => Some(PathBuf::from(value)).filter(|p| p.is_absolute()),
        }
    });
    Some(named.unwrap_or_else(|| home.join("Downloads")))
}

/// Where the desktop app writes its log file: `$XDG_STATE_HOME/plotweb`, then
/// (Windows) `%LOCALAPPDATA%\PlotWeb\logs`, then `$HOME/.local/state/plotweb`.
/// The Linux paths are the ones `scripts/plotweb-desktop.sh` used to tee into.
#[cfg(not(target_arch = "wasm32"))]
pub fn native_log_dir() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    if let Some(xdg) = var("XDG_STATE_HOME") {
        return Some(PathBuf::from(xdg).join("plotweb"));
    }
    if cfg!(windows) {
        if let Some(local) = var("LOCALAPPDATA") {
            return Some(PathBuf::from(local).join("PlotWeb").join("logs"));
        }
    }
    var("HOME").map(|home| PathBuf::from(home).join(".local/state/plotweb"))
}

// ── Clipboard ────────────────────────────────────────────────────────────────

/// Put `text` on the system clipboard. `done` is told, on the UI thread, whether it got
/// there: only once the write has been answered, so it may run after this returns. When it
/// is told `false` the caller shows the text to be copied by hand.
#[cfg(target_arch = "wasm32")]
pub fn copy_text(text: &str, done: impl FnOnce(bool) + 'static) {
    use wasm_bindgen::JsCast;
    let clipboard = window()
        .and_then(|window| js_sys::Reflect::get(&window.navigator(), &"clipboard".into()).ok())
        // Absent on an insecure origin.
        .filter(|clipboard| !clipboard.is_undefined() && !clipboard.is_null());
    let Some(clipboard) = clipboard else {
        return done(false);
    };
    // Written now, inside the press that asked; only the answer is waited for.
    let write = clipboard.unchecked_into::<web_sys::Clipboard>().write_text(text);
    wasm_bindgen_futures::spawn_local(async move {
        done(wasm_bindgen_futures::JsFuture::from(write).await.is_ok());
    });
}

/// Native: rinch's clipboard, which writes on its own thread so a stalled one never holds
/// up the window.
#[cfg(not(target_arch = "wasm32"))]
pub fn copy_text(text: &str, done: impl FnOnce(bool) + 'static) {
    let id = rinch_core::park_main_callback::<bool>(done);
    rinch::clipboard::copy_text_then(text, move |written| {
        let ok = written.is_ok();
        rinch_core::run_on_main_thread(move || rinch_core::resume_main_callback(id, ok));
    });
}

#[cfg(all(test, unix, not(target_arch = "wasm32")))]
mod tests {
    /// The local date is the UTC date give or take a day, whatever the machine's zone.
    #[test]
    fn the_local_date_is_within_a_day_of_utc() {
        // 2026-12-16T12:00:00Z: noon UTC is the 16th from UTC-11 to UTC+11.
        let (y, m, d) = super::local_date(1_797_422_400).expect("a local date");
        assert_eq!((y, m), (2026, 12));
        assert!((15..=17).contains(&d), "{d}");
    }
}
