//! A stored document this build cannot open is never the last copy to go
//! ([`keep_unopened`]), and a text that takes no typing any more says so
//! ([`check_editable`]).

use super::*;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use yrs::updates::decoder::Decode;
use yrs::{Any, Array, Map, Out, ReadTxn, StateVector, Text, Transact};

const REST: &str = r#"{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"Hello wide world."}]}]}"#;
const MORE: &str = r#"{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"Hello wide world. UNSENT."}]}]}"#;

fn block_on<F: Future>(fut: F) -> F::Output {
    let mut fut = Box::pin(fut);
    match fut.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(v) => v,
        Poll::Pending => panic!("a native store never waits"),
    }
}

fn load(blobs: &[&[u8]]) -> yrs::Doc {
    let doc = yrs::Doc::new();
    for blob in blobs.iter().filter(|b| !b.is_empty()) {
        doc.transact_mut().apply_update(yrs::Update::decode_v1(blob).unwrap()).unwrap();
    }
    doc
}

fn full(doc: &yrs::Doc) -> Vec<u8> {
    doc.transact().encode_state_as_update_v1(&StateVector::default())
}

/// The text of a stored document and the names of the marks in it, read with yrs alone.
fn said(doc: &PersistedDoc) -> String {
    let mut blobs = vec![doc.snapshot.as_slice()];
    blobs.extend(doc.deltas.iter().map(Vec::as_slice));
    let doc = load(&blobs);
    let content = doc.get_or_insert_array("content");
    let txn = doc.transact();
    let mut out = String::new();
    for block in content.iter(&txn) {
        let Out::YMap(block) = block else { continue };
        let Some(Out::YText(text)) = block.get(&txn, "text") else { continue };
        for piece in text.diff(&txn, |_| ()) {
            if let Out::Any(Any::String(s)) = piece.insert {
                out += &s;
            }
            for name in piece.attributes.iter().flat_map(|a| a.keys()) {
                out += &format!("<{name}>");
            }
        }
    }
    out
}

/// "Hello wide world.", then what a newer build did to it: a mark this one does not know,
/// and a sentence.
struct Newer {
    plain: Vec<u8>,
    delta: Vec<u8>,
    whole: Vec<u8>,
}

const HELD: &str = "Hello<font_family> wide world. UNSENT.";

fn newer() -> Newer {
    let kind = plotweb_crdt::BodyKind::Chapter;
    let plain = plotweb_crdt::project_body(REST, kind).unwrap();
    let more = plotweb_crdt::apply_content(&plain, MORE, kind).unwrap();
    let doc = load(&[&plain, &more]);
    let before = load(&[&plain]).transact().state_vector();
    {
        let content = doc.get_or_insert_array("content");
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(block)) = content.get(&txn, 0) else { panic!() };
        let Some(Out::YText(text)) = block.get(&txn, "text") else { panic!() };
        let family = Any::Map(Arc::new([("family".to_string(), Any::String("Lora".into()))].into()));
        text.format(&mut txn, 0, 5, yrs::types::Attrs::from([("font_family".into(), family)]));
    }
    let delta = doc.transact().encode_diff_v1(&before);
    Newer { plain, delta, whole: full(&doc) }
}

struct Device {
    _dir: tempfile::TempDir,
    disk: Rc<dyn Store>,
    doc: &'static str,
    surface: SurfaceId,
}

impl Device {
    /// A device's store, holding `whole` as its body `doc`, which shares the server's history.
    fn new(doc: &'static str, surface: SurfaceId) -> Self {
        editable_for_test("book");
        let dir = tempfile::tempdir().expect("tempdir");
        let disk: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        use_test_backend(disk.clone());
        let device = Device { _dir: dir, disk, doc, surface };
        device.put(BODY_STORE_VERSION_KEY, BODY_STORE_VERSION);
        device.put(&origin_key(doc), b"synced");
        device
    }
    fn put(&self, key: &str, bytes: &[u8]) {
        block_on(self.disk.put(key, bytes)).unwrap();
    }
    fn store(&self) -> DocStore {
        DocStore::with_backend(self.disk.clone(), self.doc)
    }
    fn holds(&self, snapshot: &[u8], deltas: &[&[u8]]) {
        let (generation, _) = block_on(self.store().replace_unlocked(snapshot)).unwrap();
        for (seq, delta) in deltas.iter().enumerate() {
            // Another tab's.
            self.put(&format!("{}/{generation}/delta/{seq:010}-another-tab0", self.doc), delta);
        }
    }
    fn unsent(&self) {
        self.put(&unsent_key(self.doc), b"book");
    }
    fn attach(&self, handle: &EditorHandle) -> StorageResult<Option<Rc<OutboundSink>>> {
        assert!(claim_surface(self.surface, self.doc));
        block_on(attach_body_inner(self.surface, handle, self.doc, REST, BodyKind::Chapter))
    }
    /// Open it, and leave it again.
    fn open_once(&self) -> String {
        let handle = crate::rinch_backend::create_editor();
        assert!(self.attach(&handle).unwrap().is_some());
        assert!(!handle.is_collaboration_poisoned() && !handle.is_read_only());
        let shown = crate::find::doc::doc_text(&handle.doc());
        detach(self.surface, &handle);
        shown
    }
    fn stored(&self) -> String {
        match block_on(self.store().load_whole()).unwrap() {
            Stored::Whole(doc) => said(&doc),
            Stored::Absent => "absent".into(),
            Stored::Torn => "torn".into(),
        }
    }
    fn rescues(&self) -> Vec<PersistedDoc> {
        let copies = block_on(rescued_copies_in(&self.disk)).unwrap();
        copies.iter().map(|(doc, slot)| block_on(read_rescued_copy_in(&self.disk, doc, slot)).unwrap().unwrap()).collect()
    }
    fn everything(&self) -> Vec<(String, Vec<u8>)> {
        let keys = block_on(self.disk.list("")).unwrap();
        let mut all: Vec<_> =
            keys.into_iter().map(|k| (k.clone(), block_on(self.disk.get(&k)).unwrap().unwrap())).collect();
        all.sort();
        all
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        release_surface(self.surface);
        crate::sync::forget_unsent_label(self.doc);
        crate::sync::settle_for_test(self.doc);
    }
}

/// A newer build shares this device's store (another tab, an app updated and gone back
/// from): text it had not sent, in a document this one cannot open, is kept byte for byte
/// before the server's text takes its place, whether it was compacted or lies in the log.
#[test]
fn an_unsent_text_this_build_cannot_open_is_kept_before_it_is_replaced() {
    let new = newer();
    for (compacted, surface) in [(true, 9101), (false, 9102)] {
        let device = Device::new("chapter:unopened", surface);
        if compacted {
            device.holds(&new.whole, &[]);
        } else {
            device.holds(&new.plain, &[&new.delta]);
        }
        device.put(&seed_key(device.doc), b"its seed");
        let line = block_on(device.store().read_line()).unwrap().unwrap();
        device.unsent();
        assert_eq!(device.stored(), HELD);

        let handle = crate::rinch_backend::create_editor();
        assert!(device.attach(&handle).unwrap().is_some(), "compacted {compacted}");
        assert!(!handle.is_collaboration_poisoned());
        assert_eq!(device.stored(), "Hello wide world.");

        let kept = device.rescues();
        assert_eq!(kept.len(), 1);
        assert_eq!(said(&kept[0]), HELD);
        assert_eq!(kept[0].deltas.len(), usize::from(!compacted));
        let beside = |name: &str| block_on(device.disk.get(&format!("_rescue/{}/r0001/{name}", device.doc))).unwrap();
        assert_eq!(beside("line"), Some(line.into_bytes()));
        assert_eq!(beside("seed").as_deref(), Some(b"its seed".as_slice()));
        assert_eq!(beside("unsent").as_deref(), Some(b"book".as_slice()));

        // Said to be what it is.
        assert_eq!(block_on(rescued_copies_of_in(&device.disk, None)).unwrap().len(), 1);
        assert!(rescue_does_not_open(device.doc, "r0001"));
        let shown = block_on(materialize_rescued_copy(device.doc, "r0001")).unwrap();
        assert_eq!(shown.is_some_and(|json| json.contains("Hello wide world.")), !compacted, "the text up to it");

        // What is typed now has a document again.
        assert!(handle.insert_text("Typed. "));
        assert!(device.stored().contains("Typed. "), "{}", device.stored());
        detach(surface, &handle);

        // Nothing more is kept the next times it is opened.
        device.open_once();
        device.open_once();
        assert_eq!(device.rescues().len(), 1);
        assert!(device.stored().contains("Typed. "));

        // The same document there once more (put back, or a replacement that failed halfway).
        if compacted {
            device.holds(&new.whole, &[]);
            assert_eq!(device.open_once(), "Hello wide world.");
            assert_eq!(device.rescues().len(), 1, "it is kept already");
        }
    }
}

/// The server has all of it: no copy, nothing to tell. Not known to be the server's: kept.
#[test]
fn a_text_the_server_has_is_not_kept() {
    let new = newer();
    for (synced, copies) in [(true, 0), (false, 1)] {
        let device = Device::new("chapter:unopened-sent", 9111);
        device.holds(&new.whole, &[]);
        if !synced {
            block_on(device.disk.delete(&origin_key(device.doc))).unwrap();
        }
        assert_eq!(device.open_once(), "Hello wide world.");
        assert_eq!(device.rescues().len(), copies, "synced: {synced}");
    }
}

/// With no text to put in its place (offline, or the server cannot read it) nothing is
/// written, and the text up to what cannot be shown is still there to read.
#[test]
fn with_nothing_to_put_in_its_place_it_stays() {
    let new = newer();
    for (compacted, surface) in [(true, 9116), (false, 9117)] {
        let device = Device::new("chapter:unopened-offline", surface);
        if compacted {
            device.holds(&new.whole, &[]);
        } else {
            device.holds(&new.plain, &[&new.delta]);
        }
        device.unsent();
        let before = device.everything();
        let handle = crate::rinch_backend::create_editor();
        attach_body(surface, handle.clone(), "book".into(), device.doc.into(), None, BodyKind::Chapter);
        assert_eq!(device.everything(), before);
        assert!(handle.is_read_only());
        assert_eq!((no_text(surface), cannot_edit(surface)), (compacted, !compacted));
        assert_eq!(crate::find::doc::doc_text(&handle.doc()).contains("Hello wide world."), !compacted);
    }
}

/// A copy damaged on this device: its manifest names a snapshot that is gone, or nothing at
/// all. What is left of it is kept, and the document made in its place does not take over
/// the old one's deltas.
#[test]
fn what_is_left_of_a_torn_copy_is_kept() {
    let new = newer();
    let typed = plotweb_crdt::apply_content(&new.plain, MORE, plotweb_crdt::BodyKind::Chapter).unwrap();
    for manifest in [b"g9".as_slice(), b"\xff\xfe", b"nothing", b"gone"] {
        let device = Device::new("chapter:torn", 9121);
        device.holds(&new.plain, &[&typed]);
        device.put("chapter:torn/manifest", manifest);
        device.unsent();
        assert_eq!(device.stored(), "torn", "{manifest:?}");
        assert_eq!(device.open_once(), "Hello wide world.");
        assert_eq!(device.stored(), "Hello wide world.", "{manifest:?}");
        assert_eq!(device.rescues().iter().map(said).collect::<Vec<_>>(), ["Hello wide world. UNSENT."]);
    }
    // Not even a snapshot: the deltas alone.
    let typed = {
        let before = load(&[&new.plain]).transact().state_vector();
        load(&[&typed]).transact().encode_diff_v1(&before)
    };
    let device = Device::new("chapter:torn", 9121);
    device.holds(&new.plain, &[&typed]);
    block_on(device.disk.delete("chapter:torn/g0/snapshot")).unwrap();
    device.unsent();
    device.open_once();
    let kept = device.rescues();
    assert_eq!((kept.len(), kept[0].snapshot.len(), &kept[0].deltas), (1, 0, &vec![typed]));
    block_on(rescued_copies_of_in(&device.disk, None)).unwrap();
    assert!(rescue_does_not_open(device.doc, "r0001"));
    assert_eq!(block_on(materialize_rescued_copy(device.doc, "r0001")).unwrap(), None);
}

/// A piece of the log that does not even decode: the rest opens as before, and the piece is
/// kept before the log is swept.
#[test]
fn a_piece_that_does_not_read_is_kept_before_the_log_is_swept() {
    let new = newer();
    let typed = plotweb_crdt::apply_content(&new.plain, MORE, plotweb_crdt::BodyKind::Chapter).unwrap();
    let device = Device::new("chapter:garbled", 9126);
    device.holds(&new.plain, &[&typed, b"garbled"]);
    device.unsent();
    assert_eq!(device.open_once(), "Hello wide world. UNSENT.");
    assert_eq!(device.stored(), "Hello wide world. UNSENT.");
    let kept = device.rescues();
    assert_eq!((kept.len(), &kept[0].deltas), (1, &vec![typed, b"garbled".to_vec()]));
    device.open_once();
    assert_eq!(device.rescues().len(), 1);
}

/// A store with no room for a copy.
struct NoRoom {
    inner: Rc<dyn Store>,
    puts_left: Cell<u32>,
}

impl Store for NoRoom {
    fn get(&self, key: &str) -> rinch_storage::StorageFuture<Option<Vec<u8>>> {
        self.inner.get(key)
    }
    fn put(&self, key: &str, value: &[u8]) -> rinch_storage::StorageFuture<()> {
        if key.starts_with(RESCUE_PREFIX) {
            let left = self.puts_left.get();
            if left == 0 {
                return Box::pin(async { Err(rinch_storage::StorageError::Backend("full".into())) });
            }
            self.puts_left.set(left - 1);
        }
        self.inner.put(key, value)
    }
    fn delete(&self, key: &str) -> rinch_storage::StorageFuture<()> {
        self.inner.delete(key)
    }
    fn list(&self, prefix: &str) -> rinch_storage::StorageFuture<Vec<String>> {
        self.inner.list(prefix)
    }
}

/// The copy cannot be kept: nothing stored is touched, nothing is left of the attempt, and
/// the page says that what is typed there is not saved.
#[test]
fn with_no_room_for_the_copy_nothing_is_replaced_and_the_author_is_told() {
    let new = newer();
    for puts_left in 0..4 {
        for (compacted, surface) in [(true, 9131), (false, 9132)] {
            let device = Device::new("chapter:full", surface);
            if compacted {
                device.holds(&new.whole, &[]);
            } else {
                device.holds(&new.plain, &[&new.delta]);
            }
            device.unsent();
            let before = device.everything();
            use_test_backend(Rc::new(NoRoom { inner: device.disk.clone(), puts_left: Cell::new(puts_left) }));
            let handle = crate::rinch_backend::create_editor();
            attach_body(surface, handle.clone(), "book".into(), device.doc.into(), Some(REST.into()), BodyKind::Chapter);
            assert_eq!(device.everything(), before, "after {puts_left} puts");
            assert!(could_not_open(surface));
            assert!(matches!(seed_stall(surface), Some(NotAttached::NotOpened(_))));
            // Room again: kept, and opened.
            use_test_backend(device.disk.clone());
            assert_eq!(device.open_once(), "Hello wide world.");
            assert_eq!(device.rescues().iter().map(said).collect::<Vec<_>>(), [HELD]);
        }
    }
}

/// Two tabs of one browser, the other one newer. What it writes into the text open here
/// cannot be shown: the editor takes no typing from then on and says so, what was typed
/// before is stored, and nothing the other tab stored is swept. Opened again, the document
/// is kept whole, once, whichever tab opens it.
#[test]
fn a_change_from_a_newer_tab_shuts_the_editor_and_loses_nothing() {
    let new = newer();
    let device = Device::new("chapter:two-tabs", 9141);
    device.holds(&new.plain, &[]);
    let handle = crate::rinch_backend::create_editor();
    attach_body(9141, handle.clone(), "book".into(), device.doc.into(), Some(REST.into()), BodyKind::Chapter);
    assert!(handle.insert_text("Mine. "));
    assert!(!cannot_edit(9141));

    let generation = block_on(device.store().read_manifest()).unwrap().unwrap();
    device.put(&format!("{}/{generation}/delta/0000000000-another-tab0", device.doc), &new.delta);
    device.unsent();
    let before = device.everything();
    block_on(republish_body(device.doc)).unwrap();
    assert!(handle.is_collaboration_poisoned() && cannot_edit(9141));
    assert!(!handle.insert_text("Lost?"), "no typing that would go nowhere");
    assert_eq!(device.everything(), before);
    // However often it is asked.
    block_on(republish_body(device.doc)).unwrap();
    change_received(device.doc);
    assert!(cannot_edit(9141) && handle.is_read_only());
    assert_eq!(device.everything(), before);
    detach(9141, &handle);
    assert!(!cannot_edit(9141));

    assert_eq!(device.open_once(), "Hello wide world.");
    let kept = device.rescues();
    assert_eq!(kept.iter().map(said).collect::<Vec<_>>(), [format!("Mine. {HELD}")]);
    // The other tab, of this build, opens it next: nothing to keep.
    device.open_once();
    assert_eq!(device.rescues().len(), 1);
}

/// The same from the server's side, and a later change that puts it right.
#[test]
fn a_change_from_the_server_that_does_not_read_is_said_at_once() {
    let new = newer();
    let device = Device::new("chapter:from-server", 9146);
    device.holds(&new.plain, &[]);
    let handle = crate::rinch_backend::create_editor();
    attach_body(9146, handle.clone(), "book".into(), device.doc.into(), Some(REST.into()), BodyKind::Chapter);
    assert!(!handle.collab_receive(&new.delta));
    change_received(device.doc);
    assert!(cannot_edit(9146) && !handle.insert_text("Lost?"));

    // The newer build takes the mark off again.
    let doc = load(&[&new.whole]);
    let had = doc.transact().state_vector();
    {
        let content = doc.get_or_insert_array("content");
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(block)) = content.get(&txn, 0) else { panic!() };
        let Some(Out::YText(text)) = block.get(&txn, "text") else { panic!() };
        text.format(&mut txn, 0, 5, yrs::types::Attrs::from([("font_family".into(), Any::Null)]));
    }
    let cure = doc.transact().encode_diff_v1(&had);
    assert!(handle.collab_receive(&cure));
    change_received(device.doc);
    assert!(!cannot_edit(9146) && handle.insert_text("Found. "));
}

/// Another tab put a document this build cannot open in place of the one open here: this
/// tab's copy is kept, once, and its editor shut.
#[test]
fn a_replacement_that_does_not_open_shuts_the_editor() {
    let new = newer();
    let device = Device::new("chapter:replaced", 9151);
    device.holds(&new.plain, &[]);
    let handle = crate::rinch_backend::create_editor();
    attach_body(9151, handle.clone(), "book".into(), device.doc.into(), Some(REST.into()), BodyKind::Chapter);
    assert!(handle.insert_text("Mine. "));
    device.holds(&new.whole, &[]);
    let _ = block_on(republish_body(device.doc));
    let _ = block_on(republish_body(device.doc));
    assert!(cannot_edit(9151) && !handle.insert_text("Lost?"));
    assert_eq!(device.stored(), HELD);
    assert_eq!(device.rescues().iter().map(said).collect::<Vec<_>>(), ["Mine. Hello wide world."]);
}

/// The sweep that fetches closed bodies: the server's copy takes the place of one that does
/// not open only if the server has all of it.
#[test]
fn a_fetched_copy_does_not_replace_one_that_does_not_open() {
    let new = newer();
    for (unsent, did) in [(true, HeadlessInstall::Unreadable), (false, HeadlessInstall::Installed)] {
        for torn in [true, false] {
            let device = Device::new("chapter:fetched", 9156);
            device.holds(if torn { &new.plain } else { b"not a document" }, &[]);
            if torn {
                block_on(device.disk.delete("chapter:fetched/g0/snapshot")).unwrap();
                device.put("chapter:fetched/g0/delta/0000000000-x", &new.delta);
            }
            if unsent {
                device.unsent();
            }
            let before = device.everything();
            assert_eq!(block_on(install_headless_body(device.doc, &new.plain, "f")).unwrap(), did, "torn {torn}");
            if unsent {
                assert_eq!(device.everything(), before);
            } else {
                assert_eq!(device.stored(), "Hello wide world.");
            }
            assert!(device.rescues().is_empty());
        }
    }
}

/// The server's copy installed over an open body whose stored one is torn, and one this
/// build cannot show, which replaces nothing and leaves no pile of copies.
#[test]
fn installing_the_servers_copy_keeps_what_does_not_read() {
    let new = newer();
    let server = plotweb_crdt::project_body(MORE, plotweb_crdt::BodyKind::Chapter).unwrap();
    let device = Device::new("chapter:install", 9161);
    let handle = crate::rinch_backend::create_editor();
    attach_body(9161, handle.clone(), "book".into(), device.doc.into(), Some(REST.into()), BodyKind::Chapter);
    assert!(handle.insert_text("Mine. "));
    let before = device.everything();
    for _ in 0..3 {
        assert!(!block_on(install_server_body(device.doc, "book", &new.whole)).unwrap());
    }
    assert_eq!(device.everything(), before);

    let generation = block_on(device.store().read_manifest()).unwrap().unwrap();
    block_on(device.disk.delete(&format!("{}/{generation}/snapshot", device.doc))).unwrap();
    device.put(&format!("{}/{generation}/delta/0000000000-another-tab0", device.doc), &new.delta);
    device.unsent();
    assert!(block_on(install_server_body(device.doc, "book", &server)).unwrap());
    // (One paragraph, changed on both sides: not carried, so the editor's copy is kept as ever.)
    assert_eq!(crate::find::doc::doc_text(&handle.doc()), "Hello wide world. UNSENT.");
    assert!(device.rescues().iter().any(|copy| copy.deltas.is_empty() && said(copy).starts_with("Mine. ")));
    assert!(device.rescues().iter().any(|copy| copy.deltas.contains(&new.delta)));
}

/// The one-time sweep of old bodies: text the server may not have is kept first, and a
/// store a newer build has written is left alone.
#[test]
fn the_sweep_of_old_bodies_keeps_what_was_not_sent() {
    let new = newer();
    for (version, there, copies) in [(None, false, 1), (Some(b"2"), false, 1), (Some(b"4"), true, 0)] {
        let device = Device::new("chapter:old", 9166);
        device.holds(&new.whole, &[]);
        device.unsent();
        device.put("note:sent/origin", b"synced");
        device.put("note:sent/manifest", b"g0");
        device.put("note:sent/g0/snapshot", &new.plain);
        match version {
            Some(version) => device.put(BODY_STORE_VERSION_KEY, version),
            None => block_on(device.disk.delete(BODY_STORE_VERSION_KEY)).unwrap(),
        }
        BODY_RECOVERY.with(|r| r.set(Recovery::NotStarted));
        block_on(body_docs_swept(&device.disk)).unwrap();
        assert_eq!(device.stored(), if there { HELD } else { "absent" }, "{version:?}");
        assert_eq!(device.rescues().len(), copies);
        // No room to keep it: nothing is deleted.
        if !there {
            device.holds(&new.plain, &[]);
            block_on(device.disk.delete(BODY_STORE_VERSION_KEY)).unwrap();
            BODY_RECOVERY.with(|r| r.set(Recovery::NotStarted));
            let full: Rc<dyn Store> = Rc::new(NoRoom { inner: device.disk.clone(), puts_left: Cell::new(0) });
            assert!(block_on(body_docs_swept(&full)).is_err());
            assert_eq!(device.stored(), "Hello wide world.");
        }
    }
    BODY_RECOVERY.with(|r| r.set(Recovery::NotStarted));
}

/// A structure document that does not open is kept as it is before one is published over it,
/// once; and if it cannot be, nothing is published.
#[test]
fn a_structure_that_does_not_open_is_kept_before_a_publish() {
    let device = Device::new("project:unopened", 9171);
    device.holds(b"not a document", &[b"nor this"]);
    device.unsent();
    let publish = |store: DocStore| {
        block_on(store.publish_with(None, |_| Publish { bytes: Some(b"ours".to_vec()), keep: Vec::new(), keep_stored: true }))
    };
    let before = device.everything();
    let full: Rc<dyn Store> = Rc::new(NoRoom { inner: device.disk.clone(), puts_left: Cell::new(1) });
    assert!(publish(DocStore::with_backend(full, device.doc)).is_err());
    assert_eq!(device.everything(), before);
    assert_eq!(publish(device.store()).unwrap().kept, 1);
    let kept = device.rescues();
    assert_eq!((kept.len(), kept[0].snapshot.as_slice(), &kept[0].deltas), (1, b"not a document".as_slice(), &vec![b"nor this".to_vec()]));
    assert_eq!(block_on(rescued_copies_of_in(&device.disk, None)).unwrap().len(), 1);
    assert!(rescue_does_not_open(device.doc, "r0001"));
    assert_eq!(block_on(materialize_rescued_copy(device.doc, "r0001")).unwrap(), None);
}
