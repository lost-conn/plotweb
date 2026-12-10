//! Whole-repository bundles, for the backup taken before git is frozen (phase F, F6).
//!
//! A bundle is git's own single-file transport: `git clone repo.bundle` and
//! `git bundle verify repo.bundle` both read it. The format (v2) is a text header —
//! `# v2 git bundle`, one `<oid> <refname>` line per ref, a blank line — followed by
//! an ordinary packfile holding every object those refs reach. This writes exactly
//! that with libgit2 (`PackBuilder`), because the server's runtime image is not
//! guaranteed to have a `git` binary, and reads it back the same way to verify it:
//! the pack is indexed into a scratch repository (which checks every object's
//! checksum) and every ref is walked to its last blob (which proves the bundle is
//! complete, not merely well-formed). That is what `git bundle verify` would tell us,
//! and more: `verify` checks the header and prerequisites, not the objects.

use std::collections::HashSet;
use std::io::Write;
use std::path::Path;

use git2::{Indexer, ObjectType, Oid, Repository, TreeWalkMode, TreeWalkResult};

use crate::error::{GitStoreError, Result};

const HEADER: &[u8] = b"# v2 git bundle\n";

/// What a bundle holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleReport {
    /// `(refname, oid)`, in the order written. `HEAD` included when it resolves.
    pub refs: Vec<(String, String)>,
    /// Objects in the pack.
    pub objects: usize,
    /// Size of the bundle file.
    pub bytes: u64,
}

/// Every ref of `repo` that resolves to an object, plus `HEAD`, sorted by name (so a
/// bundle of an unchanged repository is byte-for-byte reproducible in its header).
pub fn repo_refs(repo: &Repository) -> Result<Vec<(String, Oid)>> {
    let mut refs: Vec<(String, Oid)> = Vec::new();
    for r in repo.references()? {
        let r = r?;
        let Some(name) = r.name().map(str::to_string) else {
            continue;
        };
        let oid = match r.target() {
            Some(oid) => oid,
            None => match r.resolve().ok().and_then(|r| r.target()) {
                Some(oid) => oid,
                None => continue,
            },
        };
        refs.push((name, oid));
    }
    refs.sort();
    if let Ok(head) = repo.head()
        && let Some(oid) = head.target()
    {
        refs.push(("HEAD".to_string(), oid));
    }
    Ok(refs)
}

/// Write a bundle of every ref in the repository at `repo_dir` to `out`.
///
/// `Ok(None)` for a repository with no refs at all (nothing to bundle; git itself
/// refuses an empty bundle). The file is fsynced before this returns.
pub fn create_bundle(repo_dir: &Path, out: &Path) -> Result<Option<BundleReport>> {
    let repo = Repository::open(repo_dir)?;
    let refs = repo_refs(&repo)?;
    if refs.is_empty() {
        return Ok(None);
    }

    let mut pack = repo.packbuilder()?;
    let mut walk = repo.revwalk()?;
    let mut pushed = HashSet::new();
    for (_, oid) in &refs {
        let obj = repo.find_object(*oid, None)?;
        match obj.kind() {
            Some(ObjectType::Commit) => {
                if pushed.insert(*oid) {
                    walk.push(*oid)?;
                }
            }
            Some(ObjectType::Tag) => {
                pack.insert_object(*oid, None)?;
                match obj.peel(ObjectType::Commit) {
                    Ok(commit) => {
                        if pushed.insert(commit.id()) {
                            walk.push(commit.id())?;
                        }
                    }
                    Err(_) => {
                        let target = obj.peel(ObjectType::Any)?;
                        insert_non_commit(&mut pack, &target)?;
                    }
                }
            }
            _ => insert_non_commit(&mut pack, &obj)?,
        }
    }
    pack.insert_walk(&mut walk)?;
    let mut buf = git2::Buf::new();
    pack.write_buf(&mut buf)?;
    let objects = pack.object_count();

    let mut file = std::fs::File::create(out)?;
    file.write_all(HEADER)?;
    for (name, oid) in &refs {
        file.write_all(format!("{oid} {name}\n").as_bytes())?;
    }
    file.write_all(b"\n")?;
    file.write_all(&buf)?;
    file.sync_all()?;
    let bytes = file.metadata()?.len();

    Ok(Some(BundleReport {
        refs: refs
            .into_iter()
            .map(|(name, oid)| (name, oid.to_string()))
            .collect(),
        objects,
        bytes,
    }))
}

fn insert_non_commit(pack: &mut git2::PackBuilder<'_>, obj: &git2::Object<'_>) -> Result<()> {
    match obj.kind() {
        Some(ObjectType::Tree) => pack.insert_tree(obj.id())?,
        _ => pack.insert_object(obj.id(), None)?,
    }
    Ok(())
}

/// Read a bundle back and prove it complete: parse the header, index the pack into a
/// scratch repository under `scratch_parent` (libgit2 checks every object as it goes),
/// then walk every ref through all its history, trees and blobs. The scratch
/// repository is removed afterwards, whatever the outcome.
pub fn verify_bundle(bundle: &Path, scratch_parent: &Path) -> Result<BundleReport> {
    let data = std::fs::read(bundle)?;
    let bad = |why: &str| GitStoreError::Bundle(format!("{}: {why}", bundle.display()));
    if !data.starts_with(HEADER) {
        return Err(bad("not a v2 git bundle"));
    }
    let mut pos = HEADER.len();
    let mut refs: Vec<(String, String)> = Vec::new();
    loop {
        let Some(end) = data[pos..].iter().position(|b| *b == b'\n') else {
            return Err(bad("header is not terminated"));
        };
        let line = std::str::from_utf8(&data[pos..pos + end]).map_err(|_| bad("header is not text"))?;
        pos += end + 1;
        if line.is_empty() {
            break;
        }
        if line.starts_with('-') {
            return Err(bad("has prerequisites (not a whole-repository bundle)"));
        }
        let (oid, name) = line.split_once(' ').ok_or_else(|| bad("malformed ref line"))?;
        Oid::from_str(oid).map_err(|_| bad("malformed object id"))?;
        refs.push((name.to_string(), oid.to_string()));
    }
    if refs.is_empty() {
        return Err(bad("lists no refs"));
    }
    let pack = &data[pos..];
    if !pack.starts_with(b"PACK") {
        return Err(bad("pack is missing"));
    }

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let scratch = scratch_parent.join(format!(".verify-{}-{nanos}", std::process::id()));
    let result = (|| -> Result<usize> {
        Repository::init_bare(&scratch)?;
        let pack_dir = scratch.join("objects").join("pack");
        std::fs::create_dir_all(&pack_dir)?;
        let mut indexer = Indexer::new(None, &pack_dir, 0o644, false)?;
        indexer
            .write_all(pack)
            .map_err(|e| bad(&format!("pack does not index: {e}")))?;
        indexer.commit()?;

        let repo = Repository::open_bare(&scratch)?;
        let odb = repo.odb()?;
        let mut seen: HashSet<Oid> = HashSet::new();
        let mut walk = repo.revwalk()?;
        for (name, oid) in &refs {
            let oid = Oid::from_str(oid)?;
            let obj = repo
                .find_object(oid, None)
                .map_err(|_| bad(&format!("{name} points at a missing object")))?;
            seen.insert(oid);
            match obj.peel(ObjectType::Commit) {
                Ok(commit) => walk.push(commit.id())?,
                Err(_) => {
                    if let Ok(tree) = obj.peel_to_tree() {
                        walk_tree(&repo, &odb, &tree, &mut seen).map_err(|e| bad(&e))?;
                    }
                }
            }
        }
        for oid in walk {
            let oid = oid.map_err(|e| bad(&format!("history is incomplete: {e}")))?;
            let commit = repo
                .find_commit(oid)
                .map_err(|_| bad(&format!("commit {oid} is missing")))?;
            seen.insert(oid);
            let tree = commit
                .tree()
                .map_err(|_| bad(&format!("tree of {oid} is missing")))?;
            walk_tree(&repo, &odb, &tree, &mut seen).map_err(|e| bad(&e))?;
        }
        Ok(seen.len())
    })();
    let _ = std::fs::remove_dir_all(&scratch);
    let objects = result?;
    let bytes = data.len() as u64;
    Ok(BundleReport { refs, objects, bytes })
}

fn walk_tree(
    repo: &Repository,
    odb: &git2::Odb<'_>,
    tree: &git2::Tree<'_>,
    seen: &mut HashSet<Oid>,
) -> std::result::Result<(), String> {
    if !seen.insert(tree.id()) {
        return Ok(());
    }
    let mut missing: Option<String> = None;
    tree.walk(TreeWalkMode::PreOrder, |root, entry| {
        let id = entry.id();
        if seen.insert(id) {
            // Subtrees are opened by the walk itself (it errors on a missing one);
            // blobs are checked here. Submodule entries (commits) are not ours.
            if entry.kind() == Some(ObjectType::Blob) && !odb.exists(id) {
                missing = Some(format!("blob {id} ({root}{}) is missing", entry.name().unwrap_or("?")));
                return TreeWalkResult::Abort;
            }
        }
        TreeWalkResult::Ok
    })
    .map_err(|e| missing.clone().unwrap_or_else(|| format!("tree {} is incomplete: {e}", tree.id())))?;
    let _ = repo;
    match missing {
        Some(m) => Err(m),
        None => Ok(()),
    }
}

/// Point a lightweight tag `name` at the repository's `HEAD` commit, moving it if it
/// already exists. Returns the commit it now names.
pub fn tag_head(repo_dir: &Path, name: &str) -> Result<String> {
    let repo = Repository::open(repo_dir)?;
    let head = repo.head()?.peel(ObjectType::Commit)?;
    repo.tag_lightweight(name, &head, true)?;
    Ok(head.id().to_string())
}

/// The commit HEAD points at, if the repository has one.
pub fn head_commit(repo_dir: &Path) -> Option<String> {
    let repo = Repository::open(repo_dir).ok()?;
    let head = repo.head().ok()?.peel(ObjectType::Commit).ok()?;
    Some(head.id().to_string())
}

/// Tag `commit` as `name` (annotated, with `message`), replacing any tag of that name,
/// so the commit stays reachable — and inside any bundle made afterwards — whatever
/// later commits do (an amend included).
pub fn tag_commit(repo_dir: &Path, name: &str, commit: &str, message: &str) -> Result<()> {
    let repo = Repository::open(repo_dir)?;
    let target = repo.find_object(Oid::from_str(commit)?, Some(ObjectType::Commit))?;
    let sig = git2::Signature::now("PlotWeb", "plotweb@local")?;
    repo.tag(name, &target, &sig, message, true)?;
    Ok(())
}

/// Record a commit with no file changes on top of HEAD, carrying `message`: a note in
/// the history that something happened here.
pub fn commit_note(repo_dir: &Path, message: &str) -> Result<String> {
    let repo = Repository::open(repo_dir)?;
    let parent = repo.head()?.peel_to_commit()?;
    let tree = parent.tree()?;
    let sig = git2::Signature::now("PlotWeb", "plotweb@local")?;
    let oid = repo.commit(Some("HEAD"), &sig, &sig, message, &tree, &[&parent])?;
    Ok(oid.to_string())
}

/// Whether the repository at `repo_dir` has a tag called `name`.
pub fn has_tag(repo_dir: &Path, name: &str) -> bool {
    Repository::open(repo_dir)
        .map(|r| r.find_reference(&format!("refs/tags/{name}")).is_ok())
        .unwrap_or(false)
}

/// Remove the tag `name`, if present.
pub fn delete_tag(repo_dir: &Path, name: &str) -> Result<()> {
    let repo = Repository::open(repo_dir)?;
    match repo.tag_delete(name) {
        Ok(()) => Ok(()),
        Err(e) if e.code() == git2::ErrorCode::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Whether `dir` is the working directory of a git repository.
pub fn is_repo(dir: &Path) -> bool {
    dir.join(".git").exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("pw-bundle-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_bundle_round_trips_and_verifies() {
        let dir = tmp();
        let repo_dir = dir.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let repo = crate::repo::init_repo(&repo_dir).unwrap();
        std::fs::create_dir_all(repo_dir.join("chapters")).unwrap();
        std::fs::write(repo_dir.join("chapters/a.md"), "The keeper climbed.").unwrap();
        crate::repo::commit_all(&repo, "one").unwrap();
        std::fs::write(repo_dir.join("chapters/a.md"), "The keeper climbed the stairs.").unwrap();
        crate::repo::commit_all(&repo, "two").unwrap();
        tag_head(&repo_dir, "pre-f6").unwrap();

        let out = dir.join("repo.bundle");
        let made = create_bundle(&repo_dir, &out).unwrap().expect("refs");
        assert!(made.refs.iter().any(|(n, _)| n == "refs/tags/pre-f6"));
        assert!(made.refs.iter().any(|(n, _)| n == "HEAD"));
        let checked = verify_bundle(&out, &dir).unwrap();
        assert_eq!(checked.refs, made.refs);
        // 3 commits (initial + two), their trees, the chapters subtree versions, 2 blobs + .gitignore.
        assert!(checked.objects >= 8, "{checked:?}");

        // A truncated bundle is refused.
        let bytes = std::fs::read(&out).unwrap();
        let cut = dir.join("cut.bundle");
        std::fs::write(&cut, &bytes[..bytes.len() - 30]).unwrap();
        assert!(verify_bundle(&cut, &dir).is_err());
        // No scratch repositories left behind.
        assert!(
            std::fs::read_dir(&dir)
                .unwrap()
                .filter_map(|e| e.ok())
                .all(|e| !e.file_name().to_string_lossy().starts_with(".verify-"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
