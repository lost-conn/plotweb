//! What the desktop app keeps of a sign-in with "Remember me" between launches: one file in
//! its data folder, `session.json`.
//!
//! It holds the account ([`User`]) and the session cookie the server set, so a launch goes on
//! with that session: the same cookie as in a browser, no other kind of token. Its value is
//! a secret: it is never logged, sent only to the server the file names ([`cookie_to_send`],
//! asked by `api::ours` alone), and never over plain http to another machine.
//!
//! The file names the server it is for, and counts for nothing with another (`PLOTWEB_SERVER`). It
//! is replaced whole (written beside it, then renamed) and only the user may read it (0600
//! from the moment it exists, on unix). One that does not read is the same as none: signed
//! out. When it is written and removed: `crate::session`. A sign-in without "Remember me"
//! writes none and removes an earlier one; a sign-out removes it as it is asked for.
//!
//! In memory, the app's own cookie jar (rinch-http's, lost with the process) holds the
//! session of a sign-in made in this launch. The kept cookie is sent beside it only while
//! the jar has none ([`Cookies`]).

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use plotweb_common::User;
use serde::{Deserialize, Serialize};

// No `Debug`: it holds the cookie.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Kept {
    /// The server this is a session of.
    server: String,
    pub user: User,
    /// The session cookie, `name=value`.
    #[serde(default)]
    cookie: Option<String>,
}

/// The name of the server's session cookie (tower-sessions' own).
const COOKIE: &str = "id=";

/// The session cookies this launch knows of, each `id=…`.
#[derive(Default)]
struct Cookies {
    /// The last one the server set, which the cookie jar holds and sends by itself.
    jar: Option<String>,
    /// The one kept from an earlier launch, while the jar has none.
    kept: Option<String>,
}

impl Cookies {
    /// The session requests are made under.
    fn current(&self) -> Option<&String> {
        self.jar.as_ref().or(self.kept.as_ref())
    }

    /// The server's answer set a cookie (`header`, its `Set-Cookie`): the jar has taken it.
    /// Says the one it replaced, if this set or removed the session's.
    fn heard(&mut self, header: &str) -> Option<Option<String>> {
        let mut parts = header.split(';').map(str::trim);
        let pair = parts.next().filter(|pair| pair.starts_with(COOKIE))?;
        let removed = pair.len() == COOKIE.len() || parts.any(|p| p.eq_ignore_ascii_case("max-age=0"));
        let before = self.current().cloned();
        *self = Cookies { jar: (!removed).then(|| pair.to_string()), kept: None };
        Some(before)
    }
}

/// Changed on the main thread alone; a picture's own thread reads it too ([`cookie_to_send`]).
static COOKIES: Mutex<Cookies> = Mutex::new(Cookies { jar: None, kept: None });

fn cookies() -> MutexGuard<'static, Cookies> {
    COOKIES.lock().unwrap_or_else(|e| e.into_inner())
}

/// The app starts: go on with the session kept from the last launch, if one is.
pub(crate) fn resume() {
    let kept = read().and_then(|kept| kept.cookie);
    *cookies() = Cookies { jar: None, kept };
}

/// The `Cookie` a request to our server has to carry itself: none once the jar has its own.
pub(crate) fn cookie_to_send() -> Option<String> {
    let cookies = cookies();
    cookies.kept.clone().filter(|_| cookies.jar.is_none())
}

/// An answer of our server's came with `header` as its `Set-Cookie`.
pub(crate) fn heard(header: &str) {
    let replaced = cookies().heard(header);
    let Some(before) = replaced else { return };
    let held = cookies().jar.is_some();
    // The session goes on under another name: so does the kept one.
    if let (Some(before), Some(kept)) = (before, read())
        && kept.cookie == Some(before)
        && held
    {
        keep(&kept.user);
    }
}

/// The session is over, or nobody is to hold it: nothing is sent under it from here on.
pub(crate) fn let_go() {
    *cookies() = Cookies::default();
    rinch_http::clear_cookies();
}

/// The server refused the session this launch had: it is forgotten, but not one another
/// copy of the app has kept since.
pub(crate) fn refused() {
    let current = cookies().current().cloned();
    if read().is_none_or(|kept| kept.cookie.is_none() || kept.cookie == current) {
        forget();
    }
    let_go();
}

/// Whether a cookie marked `Secure`, as the session's is, may go to `server`: as the cookie
/// jar has it, over https, or to this machine.
fn may_carry(server: &str) -> bool {
    let Some(rest) = server.strip_prefix("http://") else { return server.starts_with("https://") };
    let host = rest.split('/').next().unwrap_or_default();
    let host = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    };
    host == "localhost" || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

fn path() -> Option<PathBuf> {
    Some(crate::platform::native_data_dir()?.join("session.json"))
}

/// What is kept for the server this app talks to.
pub(crate) fn read() -> Option<Kept> {
    read_at(&path()?, &crate::api::server_origin())
}

/// `user` signed in, to be remembered.
pub(crate) fn keep(user: &User) {
    let server = crate::api::server_origin();
    let cookie = cookies().current().cloned().filter(|_| may_carry(&server));
    let kept = Kept { server, user: user.clone(), cookie };
    let done = path().ok_or_else(|| io::Error::other("no data folder")).and_then(|p| write_at(&p, &kept));
    if let Err(e) = done {
        log::warn!("session: could not be kept for the next launch: {e}");
        // Never an earlier one in its place.
        forget();
    }
}

/// `user` is signed in still: written again if it is what is kept, and has changed.
pub(crate) fn refresh(user: &User) {
    if let Some(kept) = read()
        && kept.user.id == user.id
        && (&kept.user.username, &kept.user.email) != (&user.username, &user.email)
    {
        keep(user);
    }
}

/// Nothing is kept for this server any more. (What is there for another one stays.)
pub(crate) fn forget() {
    if let Some(path) = path() {
        forget_at(&path, &crate::api::server_origin());
    }
}

fn read_at(path: &Path, server: &str) -> Option<Kept> {
    let bytes = std::fs::read(path).ok()?;
    match serde_json::from_slice::<Kept>(&bytes) {
        Ok(kept) => (kept.server == server && (kept.cookie.is_none() || may_carry(server))).then_some(kept),
        // Not the error itself: it can quote what it could not read.
        Err(_) => {
            log::warn!("session: what was kept does not read; signed out");
            None
        }
    }
}

fn write_at(path: &Path, kept: &Kept) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Two copies of the app never write one file at once.
    let part = path.with_extension(format!("json.{}", std::process::id()));
    // One left by a crash: made anew, so with the mode below.
    let _ = std::fs::remove_file(&part);
    let written = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&part)?;
        file.write_all(&serde_json::to_vec(kept)?)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&part, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    written
}

fn forget_at(path: &Path, server: &str) {
    let anothers = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Kept>(&bytes).ok())
        .is_some_and(|kept| kept.server != server);
    if anothers {
        return;
    }
    if let Err(e) = std::fs::remove_file(path)
        && e.kind() != io::ErrorKind::NotFound
    {
        log::warn!("session: what was kept could not be removed: {e}");
        // Emptied, then: that reads as signed out.
        let _ = std::fs::write(path, b"");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: &str = "http://127.0.0.1:3999";

    fn kept(server: &str) -> Kept {
        let user = User { id: "u1".into(), username: "ann".into(), email: String::new(), created_at: String::new() };
        Kept { server: server.into(), user, cookie: Some("id=abc".into()) }
    }

    #[test]
    fn it_is_read_back_for_its_own_server_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data/session.json");
        assert!(read_at(&path, HERE).is_none(), "nothing kept");
        write_at(&path, &kept(HERE)).unwrap();
        let back = read_at(&path, HERE).unwrap();
        assert_eq!((back.user.id.as_str(), back.cookie.as_deref()), ("u1", Some("id=abc")));
        assert!(read_at(&path, "https://elsewhere.example").is_none());
        // Written over, and nothing left beside it.
        write_at(&path, &kept("https://elsewhere.example")).unwrap();
        assert!(read_at(&path, HERE).is_none());
        assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn only_the_user_may_read_it() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        // Even in place of one that anybody could.
        std::fs::write(&path, b"{}").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_at(&path, &kept(HERE)).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn one_that_does_not_read_is_signed_out() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        for bytes in [&b""[..], b"{\"server\":", b"\xff\xfe\x00", b"[]"] {
            std::fs::write(&path, bytes).unwrap();
            assert!(read_at(&path, HERE).is_none());
        }
    }

    #[test]
    fn forgetting_removes_it_and_may_be_done_twice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        write_at(&path, &kept(HERE)).unwrap();
        forget_at(&path, HERE);
        assert!(!path.exists());
        forget_at(&path, HERE);
        // One that does not read goes too; another server's is not this one's to remove.
        std::fs::write(&path, b"{").unwrap();
        forget_at(&path, HERE);
        assert!(!path.exists());
        write_at(&path, &kept("https://elsewhere.example")).unwrap();
        forget_at(&path, HERE);
        assert!(path.exists());
    }

    #[test]
    fn the_kept_cookie_is_sent_until_the_server_sets_another() {
        let mut cookies = Cookies { jar: None, kept: Some("id=old".into()) };
        assert_eq!(cookies.current().unwrap(), "id=old");
        // Somebody else's (a proxy's) says nothing.
        assert!(cookies.heard("lb=7; Path=/").is_none());
        assert!(cookies.heard("idle=7; Path=/").is_none());
        assert_eq!(cookies.current().unwrap(), "id=old");
        // A sign-in: the jar has it now, and the old one is never sent beside it.
        let before = cookies.heard("id=new; HttpOnly; SameSite=Lax; Secure; Path=/; Max-Age=2592000");
        assert_eq!(before, Some(Some("id=old".into())));
        assert_eq!(cookies.current().unwrap(), "id=new");
        assert!(cookies.kept.is_none());
        // Renewed under its own name, the day after or from a launch's kept one: `heard`
        // then writes it to the file again.
        let renewed = "id=new; HttpOnly; SameSite=Lax; Secure; Path=/; Max-Age=2592000";
        assert_eq!(cookies.heard(renewed), Some(Some("id=new".into())));
        let mut launched = Cookies { jar: None, kept: Some("id=new".into()) };
        assert_eq!(launched.heard(renewed), Some(Some("id=new".into())));
        assert_eq!(launched.current().unwrap(), "id=new");
        assert!(launched.kept.is_none(), "it is the jar's now");
        // Signed out.
        assert_eq!(cookies.heard("id=; HttpOnly; Path=/; Max-Age=0"), Some(Some("id=new".into())));
        assert!(cookies.current().is_none());
    }

    #[test]
    fn it_is_sent_only_over_https_or_to_this_machine() {
        for server in ["https://pw.example", "http://127.0.0.1:3000", "http://localhost:3000", "http://[::1]:3000", "http://localhost"] {
            assert!(may_carry(server), "{server}");
        }
        for server in ["http://pw.example", "http://192.168.1.4:3000", "http://localhost.example:3000", "http://127.0.0.1.example", "ftp://localhost", ""] {
            assert!(!may_carry(server), "{server}");
        }
        // Nor read back from a file that says otherwise.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        write_at(&path, &kept("http://pw.example")).unwrap();
        assert!(read_at(&path, "http://pw.example").is_none());
    }
}
