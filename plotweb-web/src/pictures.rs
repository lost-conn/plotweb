//! Where the pictures of a project come from: covers, and the ones in its texts.
//!
//! A stored address is relative (`/api/books/{id}/images/{file}`) and stays so: a browser
//! asks its page's server for it, with the session. The desktop has no page, and rinch reads
//! an address with no scheme as a file's name. So there a picture is *shown* under an
//! address of its own ([`shown`], `plotweb-server:/api/…`), which [`install`]'s loader asks
//! our server for as `api::ours` asks for anything. Nothing stored ever holds that address:
//! an editor's document keeps its `src` (`rinch::editor::set_image_source`), and
//! `editor_utils::html_to_show` writes it into markup made only to be looked at.
//!
//! A picture elsewhere (`https://…`) is fetched as the web build's browser does, but with
//! nothing of ours: no session, no cookies, no client header. No address in a text is ever
//! read as a file of this computer.
//!
//! A picture that did not come is empty, and rinch does not ask for it again by itself.
//! What there was no answer for (offline, a server in trouble) is asked for again once our
//! server answers something, each time after a longer wait ([`server_answered`]).

/// The address an `<img>` is given for the stored address `src`.
#[cfg(target_arch = "wasm32")]
pub(crate) fn shown(src: &str) -> String {
    src.to_string()
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use native::{install, server_answered, shown};

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex, MutexGuard};
    use std::time::{Duration, Instant};

    use rinch::image::{ImageLoadResult, register_image_scheme, reload_image};
    use rinch_http::{Credentials, HttpError, Request, Response};

    /// The scheme our server's pictures are shown under.
    const OURS: &str = "plotweb-server";

    pub(crate) fn shown(src: &str) -> String {
        shown_at(src, &crate::api::server_origin())
    }

    fn shown_at(src: &str, origin: &str) -> String {
        let src = src.trim();
        // One written in full is ours all the same, as it is for the browser.
        let path = src.strip_prefix(origin).filter(|rest| rest.starts_with('/')).unwrap_or(src);
        let scheme = path.split_once(':').map(|(scheme, _)| scheme.to_ascii_lowercase());
        if path.is_empty() || matches!(scheme.as_deref(), Some("http" | "https" | "data")) {
            return path.to_string();
        }
        if path.starts_with("//") {
            let scheme = origin.split_once("//").map_or("https:", |(scheme, _)| scheme);
            return format!("{scheme}{path}");
        }
        // Whatever else it says: the loader takes only what names something of the server's.
        format!("{OURS}:{path}")
    }

    /// The app starts: these answer for every picture that is not one of the app's own files.
    pub(crate) fn install() {
        register_image_scheme(OURS, |src: &str| {
            // Only what `shown` made: `/api/…`, so nothing in a text can name another host.
            let path = src.strip_prefix(OURS).and_then(|rest| rest.strip_prefix(':'));
            let Some(path) = path.filter(|path| path.starts_with("/api/")) else {
                return ImageLoadResult::Failed("not a picture of the server's".into());
            };
            answered(src, crate::api::fetch_picture(path))
        });
        for scheme in ["http", "https"] {
            register_image_scheme(scheme, |src: &str| {
                let request = Request::get(src).credentials(Credentials::Omit);
                answered(src, rinch_http::fetch_blocking(request))
            });
        }
        rinch::editor::set_image_source(|attrs| attrs.get_str("src").map(shown));
    }

    fn answered(src: &str, answer: Result<Response, HttpError>) -> ImageLoadResult {
        let (failed, again) = match answer {
            Ok(res) if res.ok() => {
                missing().remove(src);
                return ImageLoadResult::Loaded(res.body);
            }
            // Signed out, too many at once, or a server that could not look; anything else
            // (no such picture, not theirs to see) is an answer.
            Ok(res) => (format!("HTTP {}", res.status), matches!(res.status, 401 | 408 | 425 | 429 | 500..)),
            Err(HttpError::InvalidRequest(e)) => (e, false),
            Err(e) => (e.to_string(), true),
        };
        let mut missing = missing();
        if again {
            let tries = missing.get(src).map_or(0, |m| m.tries + 1);
            missing.insert(src.to_string(), Missing { tries, since: Instant::now() });
        } else {
            missing.remove(src);
        }
        ImageLoadResult::Failed(failed)
    }

    /// A picture there was no answer for.
    struct Missing {
        /// How often it was asked for again.
        tries: u32,
        since: Instant,
    }

    impl Missing {
        /// Almost at once the first time (the server may answer once and then be asked for
        /// nothing); then after 30 seconds, and twice as long each time, to 16 minutes.
        fn is_due(&self, now: Instant) -> bool {
            let wait = self.tries.checked_sub(1).map_or(2, |again| 30 << again.min(5));
            now.saturating_duration_since(self.since) >= Duration::from_secs(wait)
        }
    }

    fn missing() -> MutexGuard<'static, HashMap<String, Missing>> {
        static MISSING: LazyLock<Mutex<HashMap<String, Missing>>> = LazyLock::new(Mutex::default);
        MISSING.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Our server answered a request: what did not come while it was away is asked for again.
    pub(crate) fn server_answered() {
        let now = Instant::now();
        let mut due = Vec::new();
        for (src, m) in missing().iter_mut().filter(|(_, m)| m.is_due(now)) {
            // Not again before this one's own answer.
            m.since = now;
            due.push(src.clone());
        }
        for src in due {
            reload_image(&src);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_picture_of_ours_is_shown_under_our_own_scheme() {
            let at = |src| shown_at(src, "https://pw.example");
            let ours = "plotweb-server:/api/books/b/images/a.png";
            assert_eq!(at("/api/books/b/images/a.png"), ours);
            assert_eq!(at("https://pw.example/api/books/b/images/a.png"), ours);
            // Elsewhere, and what holds the picture itself: as they are.
            for src in ["https://pw.example.net/a.png", "HTTP://x.example/api/a.png", "data:image/png;base64,AA==", ""] {
                assert_eq!(at(src), src);
            }
            assert_eq!(at("//x.example/a.png"), "https://x.example/a.png");
            // Never a file's name, and never taken for ours.
            for src in ["/etc/a.png", "a.png", "C:\\a.png", "file:///a.png", "plotweb-server:/api/a.png"] {
                assert_eq!(at(src), format!("plotweb-server:{src}"));
            }
        }

        #[test]
        fn only_what_had_no_answer_is_asked_for_again_and_ever_less_often() {
            let answer = |status| Ok(Response { status, headers: vec![], body: vec![1] });
            let src = "plotweb-server:/api/test/retry.png";
            let tries = || missing().get(src).map(|m| m.tries);
            answered(src, Err(HttpError::Network("refused".into())));
            assert_eq!(tries(), Some(0));
            answered(src, answer(503));
            assert_eq!(tries(), Some(1));
            answered(src, answer(404));
            assert_eq!(tries(), None);
            answered(src, answer(500));
            answered(src, answer(200));
            assert_eq!(tries(), None);

            let since = Instant::now();
            let due = |tries, secs| Missing { tries, since }.is_due(since + Duration::from_secs(secs));
            assert!(!due(0, 1) && due(0, 2));
            assert!(!due(1, 29) && due(1, 30));
            assert!(!due(2, 59) && due(2, 60));
            assert!(!due(99, 959) && due(99, 960));
        }
    }
}
