//! The REST and MCP structure writes as tree operations (phase P, P7a;
//! `docs/phase-p7-binder.md` §2.2).
//!
//! The ops themselves live in [`plotweb_crdt::project::native`] since P7b, so the client
//! (which makes the same edits on its own copy of the project) and the server run the
//! very same code; see that module for what each op means and the flat-parity tests.
//! Each runs inside the one change [`crate::projects::edit_native`] opens, under the
//! project's lock. This module re-exports them and adapts the server's facet patch.

pub use plotweb_crdt::project::native::*;

/// The git-era note facet patch (what the REST and MCP routes parse) as the native
/// ops' [`FacetPatch`]. The same fields, the same `None` = leave alone, `Some(None)` =
/// clear.
pub fn facet_patch(patch: plotweb_git::note::NoteFacetPatch) -> FacetPatch {
    let plotweb_git::note::NoteFacetPatch { span, relative, is_entity, event_parent, pinned } = patch;
    FacetPatch { span, relative, is_entity, event_parent, pinned }
}
