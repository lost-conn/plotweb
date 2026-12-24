//! What the desktop app keeps of a sign-in with "Remember me" between launches: one file in
//! its data folder, `session.json`.
//!
//! It names the server it is for, and counts for nothing with another (`PLOTWEB_SERVER`). It
//! is replaced whole (written beside it, then renamed) and only the user may read it (0600
//! from the moment it exists, on unix). One that does not read is the same as none: signed
//! out. When it is written and removed: `crate::session`.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use plotweb_common::User;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Kept {
    /// The server this is a session of.
    server: String,
    pub user: User,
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
    let kept = Kept { server: crate::api::server_origin(), user: user.clone() };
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
        Ok(kept) => (kept.server == server).then_some(kept),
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
        Kept { server: server.into(), user }
    }

    #[test]
    fn it_is_read_back_for_its_own_server_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data/session.json");
        assert!(read_at(&path, HERE).is_none(), "nothing kept");
        write_at(&path, &kept(HERE)).unwrap();
        assert_eq!(read_at(&path, HERE).unwrap().user.id, "u1");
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
}
