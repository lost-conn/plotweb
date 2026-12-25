//! CSS for the book workspace: typography settings, the binder, and overall layout.
//! Extracted verbatim from the pre-split `book.rs` — no visual changes.

/// CSS for the typography settings section.
pub(super) const TYPOGRAPHY_CSS: &str = r#"
.typography-section {
    padding: 16px 0;
}

.font-selector-grid {
    display: grid;
    grid-template-columns: 120px 1fr;
    gap: 8px 16px;
    align-items: center;
}

.font-selector-label {
    font-size: 13px;
    color: var(--rinch-color-dimmed);
    text-align: right;
}

.font-picker {
    position: relative;
}

.font-picker input {
    width: 100%;
    box-sizing: border-box;
    padding: 6px 10px;
    border: 1px solid var(--rinch-color-border);
    border-radius: var(--rinch-radius-sm);
    background: var(--rinch-color-surface);
    color: var(--rinch-color-text);
    font-size: 13px;
    outline: none;
    transition: border-color 0.15s;
}
.font-picker input:focus {
    border-color: var(--rinch-color-teal-6);
}
.font-picker input::placeholder {
    color: var(--rinch-color-dimmed);
    opacity: 0.7;
}

.font-picker .font-dropdown {
    display: none;
    position: absolute;
    top: 100%;
    left: 0;
    right: 0;
    max-height: 240px;
    overflow-y: auto;
    background: var(--rinch-color-surface);
    border: 1px solid var(--rinch-color-border);
    border-top: none;
    border-radius: 0 0 var(--rinch-radius-sm) var(--rinch-radius-sm);
    z-index: 100;
    box-shadow: 0 4px 12px rgba(0, 0, 0, 0.3);
}
.font-picker .font-dropdown.open {
    display: block;
}

.font-dropdown .font-option {
    padding: 6px 10px;
    font-size: 13px;
    cursor: pointer;
    display: flex;
    justify-content: space-between;
    align-items: center;
    color: var(--rinch-color-text);
}
.font-dropdown .font-option:hover,
.font-dropdown .font-option.active {
    background: var(--rinch-color-teal-9);
}
.font-dropdown .font-option .font-category {
    font-size: 11px;
    color: var(--rinch-color-dimmed);
    margin-left: 8px;
    flex-shrink: 0;
}
.font-dropdown .font-option-default {
    padding: 6px 10px;
    font-size: 13px;
    cursor: pointer;
    color: var(--rinch-color-dimmed);
    font-style: italic;
    border-bottom: 1px solid var(--rinch-color-border);
}
.font-dropdown .font-option-default:hover {
    background: var(--rinch-color-teal-9);
}
.font-dropdown .font-empty {
    padding: 12px 10px;
    font-size: 13px;
    color: var(--rinch-color-dimmed);
    text-align: center;
}
.font-dropdown .font-loading {
    padding: 12px 10px;
    font-size: 13px;
    color: var(--rinch-color-dimmed);
    text-align: center;
}

.pw-typo-select {
    width: 100%;
    box-sizing: border-box;
    padding: 6px 10px;
    border: 1px solid var(--rinch-color-border);
    border-radius: var(--rinch-radius-sm);
    background: var(--rinch-color-surface);
    color: var(--rinch-color-text);
    font-size: 13px;
    outline: none;
    cursor: pointer;
    transition: border-color 0.15s;
}
.pw-typo-select:focus {
    border-color: var(--rinch-color-teal-6);
}

.font-preview-box {
    margin-top: 16px;
    padding: 20px;
    border: 1px solid var(--rinch-color-border);
    border-radius: var(--rinch-radius-sm);
    background: var(--rinch-color-body);
}

.font-preview-box h3 {
    font-size: 1.5em;
    margin: 0 0 8px 0;
    font-weight: 700;
}

.font-preview-box h4 {
    font-size: 1.15em;
    margin: 0 0 8px 0;
    font-weight: 600;
    color: var(--rinch-color-dimmed);
}

.font-preview-box .preview-body {
    margin: 0 0 8px 0;
    line-height: 1.7;
}

.font-preview-box blockquote {
    border-left: 3px solid var(--rinch-color-teal-8);
    padding-left: 12px;
    margin: 8px 0;
    color: var(--rinch-color-dimmed);
}

.font-preview-box code {
    background: var(--rinch-color-surface);
    border: 1px solid var(--rinch-color-border);
    padding: 2px 5px;
    border-radius: 3px;
    font-size: 0.9em;
}
"#;

/// CSS for the notes surface — the outline, the view tabs and the filter bar.
///
/// `design/04-notes-wireframes.html` take E: a vertical outline rather than the
/// horizontal card tree this replaces. Facet is a one-character gutter glyph on the
/// left, the span sits in a right-aligned gutter, and the rest of the row is title.
/// Metadata (span, chips, counts) is set in a monospace face, which is the wireframe's
/// voice for anything the author did not write themselves.
pub(super) const NOTES_CSS: &str = r#"
.notes-pane {
    padding: 0;
    overflow-y: auto;
    overflow-x: hidden;
    height: 100%;
    display: flex;
    flex-direction: column;
}
.notes-pane-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: var(--pw-space-lg) var(--pw-space-lg) 0 var(--pw-space-lg);
    flex-shrink: 0;
}

/* ── Filter bar ──
   The binder's Notes and the timeline share it. A chip cycles off -> must -> any of -> without -> off. */
.notes-filter {
    display: flex;
    flex-direction: column;
    gap: var(--pw-space-2xs);
    padding: var(--pw-space-sm) var(--pw-space-lg) 0 var(--pw-space-lg);
    flex-shrink: 0;
}
.notes-filter-chips {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--pw-space-2xs);
}
.fchip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: var(--pw-text-2xs);
    line-height: 1.4;
    padding: 3px 9px;
    border: 1px solid var(--rinch-color-border);
    border-radius: var(--pw-radius-sm);
    background: var(--rinch-color-surface);
    color: var(--rinch-color-dimmed);
    cursor: pointer;
    user-select: none;
    transition: border-color var(--pw-dur-fast) var(--pw-ease),
                color var(--pw-dur-fast) var(--pw-ease);
}
.fchip:hover {
    border-color: var(--rinch-color-placeholder);
    color: var(--rinch-color-text);
}
.fchip .op {
    width: 8px;
    text-align: center;
    font-weight: 700;
}
.fchip[data-state="must"] {
    border-color: var(--rinch-color-teal-6);
    color: var(--rinch-color-teal-6);
}
/* Dashed for the OR group: the members belong together and none of them is
   individually required, which a solid border would imply. */
.fchip[data-state="any"] {
    border-style: dashed;
    border-color: var(--rinch-color-teal-6);
    color: var(--rinch-color-teal-6);
}
.fchip[data-state="without"] {
    border-color: var(--rinch-color-red-6);
    color: var(--rinch-color-red-6);
    text-decoration: line-through;
}
.notes-filter-clear {
    font-size: var(--pw-text-2xs);
    color: var(--rinch-color-dimmed);
    padding: 3px 4px;
    cursor: pointer;
}
.notes-filter-clear:hover {
    color: var(--rinch-color-text);
}
.notes-filter-status, .ms-filter-said {
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: var(--pw-text-2xs);
    color: var(--rinch-color-dimmed);
}

.notes-empty {
    display: flex;
    align-items: center;
    justify-content: center;
    padding: var(--pw-space-2xl) var(--pw-space-lg);
}
.note-editor-pane {
    display: flex;
    flex-direction: column;
    height: 100%;
}
.note-editor-topbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 8px 16px;
    border-bottom: 1px solid var(--rinch-color-border);
    flex-shrink: 0;
}
.note-editor-topbar-left {
    display: flex;
    align-items: center;
    gap: 8px;
}
/* "Notes here" — the `@` edges pointing at the open chapter, read from the
   manuscript side. Shrinks to zero height (like the topbar/toolbar in
   EDITOR_CSS) and fades with the rest of the chrome while typing, so it is
   reference material between sessions rather than something beside the prose.
   `overflow: hidden` + a fixed `max-height` (comfortably above a few wrapped
   rows of chips — the row's *width* never changes during the collapse, so
   whatever wrap arrangement the chips already settled into at rest is stable
   through the whole animation, only clipped) give `max-height` something
   numeric to animate to/from 0; see EDITOR_CSS's "Chrome collapse while
   typing" note for why `none` doesn't work for this. */
.chapter-backlinks {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px;
    padding: 4px 20px 8px;
    flex-shrink: 0;
    overflow: hidden;
    max-height: 120px;
    transition: opacity var(--pw-dur-slow, 320ms) var(--pw-ease, ease),
        max-height var(--pw-dur-slow, 320ms) var(--pw-ease, ease),
        padding var(--pw-dur-slow, 320ms) var(--pw-ease, ease);
}
.editor-layout.is-writing .chapter-backlinks {
    opacity: 0;
    pointer-events: none;
}
@media (min-width: 769px) {
    .editor-layout.is-writing .chapter-backlinks {
        max-height: 0;
        padding-top: 0;
        padding-bottom: 0;
    }
}
.chapter-backlinks-label {
    font-size: 11px;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--rinch-color-dimmed);
}
.chapter-backlink {
    background: transparent;
    border: 1px solid var(--rinch-color-border);
    border-radius: 999px;
    padding: 1px 9px;
    font: inherit;
    font-size: 12px;
    color: var(--rinch-color-text);
    cursor: pointer;
}
.chapter-backlink:hover {
    border-color: var(--rinch-color-teal-6);
}

.note-editor-split {
    flex: 1;
    display: flex;
    align-items: stretch;
    min-height: 0;
}
.note-editor-body {
    flex: 1;
    overflow-y: auto;
    padding: 24px;
    min-width: 0;
}

/* ── Facet strip ──────────────────────────────────────────────────────────
   Event and entity are not exclusive, so they read as two independent marks
   rather than a segmented control, which would imply picking one. */
.note-facets {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-bottom: 16px;
    flex-wrap: wrap;
}
.note-facet {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 3px 10px;
    border-radius: 999px;
    border: 1px solid var(--rinch-color-border);
    font-size: 12px;
    color: var(--rinch-color-dimmed);
    background: transparent;
    user-select: none;
}
.note-facet.is-button {
    cursor: pointer;
}
.note-facet.is-button:hover {
    border-color: var(--rinch-color-teal-6);
}
.note-facet.is-on {
    color: var(--rinch-color-text);
    border-color: var(--rinch-color-teal-6);
    background: color-mix(in srgb, var(--rinch-color-teal-6) 12%, transparent);
}
.note-facet-glyph {
    font-size: 11px;
    line-height: 1;
}
.note-facet-span {
    font-size: 12px;
    color: var(--rinch-color-dimmed);
    margin-left: auto;
}

/* ── Context rail ─────────────────────────────────────────────────────────
   Beside the prose, not over it: the rail is reference material, and a panel
   that covered what was being written would read as a dialog. */
.note-rail {
    width: 240px;
    flex-shrink: 0;
    overflow-y: auto;
    padding: 24px 16px;
    border-left: 1px solid var(--rinch-color-border);
    font-size: 13px;
}
.note-rail-group {
    margin-bottom: 20px;
}
.note-rail-heading {
    font-size: 11px;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--rinch-color-dimmed);
    margin-bottom: 6px;
}
.note-rail-empty {
    color: var(--rinch-color-dimmed);
    font-size: 12px;
    font-style: italic;
}
.note-rail-row {
    display: flex;
    align-items: baseline;
    gap: 6px;
    padding: 3px 6px;
    margin: 0 -6px;
    border-radius: var(--rinch-radius-sm);
}
.note-rail-row.is-openable {
    cursor: pointer;
}
.note-rail-row.is-openable:hover {
    background: var(--rinch-color-surface-hover, rgba(127, 127, 127, 0.12));
}
.note-rail-glyph {
    color: var(--rinch-color-dimmed);
    font-size: 11px;
    flex-shrink: 0;
}
.note-rail-label {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
}
.note-rail-missing {
    font-size: 11px;
    color: var(--rinch-color-dimmed);
    font-style: italic;
    margin-left: auto;
    flex-shrink: 0;
}
.note-rail-tags {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
}
.note-rail-tag {
    padding: 1px 7px;
    border-radius: 999px;
    border: 1px solid var(--rinch-color-border);
    font-size: 11px;
    color: var(--rinch-color-dimmed);
}

/* ── Sigil completion menu ────────────────────────────────────────────────
   Fixed, so it is placed from the caret's viewport coordinates without caring
   which scroll container the editor sits in. */
.sigil-menu {
    position: fixed;
    left: 0;
    top: 0;
    z-index: 9000;
    /* `sigil_menu_place` (note_editor.rs) counts on these widths. */
    box-sizing: border-box;
    min-width: 200px;
    max-width: 320px;
    padding: 4px;
    border-radius: var(--rinch-radius-sm);
    border: 1px solid var(--rinch-color-border);
    background: var(--rinch-color-body, var(--rinch-color-surface));
    box-shadow: var(--pw-shadow-3, 0 8px 24px rgba(0, 0, 0, 0.18));
}
.sigil-row {
    display: flex;
    align-items: baseline;
    gap: 8px;
    padding: 5px 8px;
    border-radius: var(--rinch-radius-sm);
    cursor: pointer;
    /* rinch fires onclick on pointerdown, so a finger that drifts a pixel must
       not start a text selection instead of choosing the row. */
    user-select: none;
    touch-action: manipulation;
}
.sigil-row:hover,
.sigil-row.selected {
    background: color-mix(in srgb, var(--rinch-color-teal-6) 16%, transparent);
}
.sigil-row-glyph {
    color: var(--rinch-color-dimmed);
    font-size: 11px;
    width: 12px;
    flex-shrink: 0;
}
.sigil-row-label {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
}
.sigil-row-kind {
    font-size: 11px;
    color: var(--rinch-color-dimmed);
    flex-shrink: 0;
}

/* Phone: the rail stacks under the prose rather than squeezing it to nothing,
   and the menu never grows wider than the window. */
@media (max-width: 900px) {
    .note-editor-split {
        flex-direction: column;
    }
    .note-rail {
        width: auto;
        border-left: none;
        border-top: 1px solid var(--rinch-color-border);
        padding: 16px 24px;
    }
    .sigil-menu {
        max-width: min(320px, calc(100vw - 32px));
    }
}
.note-color-picker {
    display: flex;
    gap: 6px;
    align-items: center;
}
.note-color-dot {
    width: 20px;
    height: 20px;
    border-radius: 50%;
    cursor: pointer;
    border: 2px solid transparent;
    transition: border-color 0.15s, transform 0.15s;
}
.note-color-dot:hover {
    transform: scale(1.15);
}
.note-color-dot.selected {
    border-color: var(--rinch-color-text);
}
.note-save-indicator {
    font-size: 12px;
    color: var(--rinch-color-dimmed);
}
/* Mirrors `.save-indicator.unsupported` in editor_utils.rs. */
.note-save-indicator.unsupported,
.note-save-indicator.not-opened,
.note-save-indicator.not-stored,
.note-save-indicator.not-read,
.note-save-indicator.heading-refused {
    color: var(--rinch-color-red-6, #e03131);
    font-weight: 600;
}
.note-drag-ghost {
    display: none;
    position: fixed;
    left: 0;
    top: 0;
    transform: translate(-50%, -50%) rotate(-2deg);
    z-index: 9999;
    pointer-events: none;
    max-width: 320px;
    padding: 8px 10px;
    border-radius: var(--rinch-radius-sm);
    background: var(--rinch-color-surface);
    border: 1px solid var(--rinch-color-border);
    border-left: 3px solid var(--note-color, var(--rinch-color-teal-6));
    box-shadow: 0 6px 18px rgba(0,0,0,0.3);
    opacity: 0.9;
    font-size: 13px;
    font-weight: 600;
    color: var(--rinch-color-text);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
}

/* ── Phone ── */
@media (max-width: 768px) {
    .notes-pane-header,
    .notes-filter {
        padding-left: var(--pw-space-md);
        padding-right: var(--pw-space-md);
    }
}
/* ── Time and the calendar (notes card 4) ─────────────────────────────────
   The time field opens under the facet strip, in the flow of the note rather
   than over it; the calendar is a pane of its own, one card per unit. */
.notes-pane-header-actions {
    display: flex;
    align-items: center;
    gap: var(--pw-space-xs);
}
.note-facets-block {
    margin-bottom: 16px;
}
.note-facets-block .note-facets {
    margin-bottom: 0;
}
.note-facet-span {
    cursor: pointer;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-variant-numeric: tabular-nums;
    border-bottom: 1px dashed transparent;
}
.note-facet-span:hover {
    color: var(--rinch-color-text);
    border-bottom-color: var(--rinch-color-teal-6);
}
.note-time-editor {
    margin-top: 10px;
    padding: 10px 12px;
    border: 1px solid var(--rinch-color-border);
    border-radius: var(--rinch-radius-sm);
    background: color-mix(in srgb, var(--rinch-color-teal-6) 5%, transparent);
}
.note-time-row {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
}
.note-time-input {
    flex: 1 1 240px;
    min-width: 0;
}
.note-time-input input {
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
}
.note-time-preview {
    margin-top: 6px;
    font-size: 12px;
    color: var(--rinch-color-teal-7);
}
.note-time-preview.is-error {
    color: var(--rinch-color-red-7);
}
.note-time-help {
    display: flex;
    justify-content: space-between;
    gap: 8px;
    flex-wrap: wrap;
    margin-top: 4px;
    font-size: 11px;
    color: var(--rinch-color-dimmed);
}
.note-time-calendar {
    cursor: pointer;
    color: var(--rinch-color-teal-7);
}
.note-time-calendar:hover {
    text-decoration: underline;
}

.calendar-pane {
    padding-bottom: var(--pw-space-xl);
}
.calendar-head {
    display: flex;
    align-items: center;
    gap: var(--pw-space-xs);
}
.calendar-lede,
.calendar-note {
    font-size: var(--pw-text-sm);
    color: var(--rinch-color-dimmed);
    max-width: 60ch;
    margin: var(--pw-space-xs) 0 var(--pw-space-md) 0;
}
.cal-field {
    display: flex;
    flex-direction: column;
    gap: 3px;
    min-width: 0;
}
.cal-field-label {
    font-size: 11px;
    color: var(--rinch-color-dimmed);
    letter-spacing: 0.02em;
}
.cal-field input {
    font: inherit;
    font-size: 13px;
    padding: 5px 8px;
    border: 1px solid var(--rinch-color-border);
    border-radius: var(--rinch-radius-sm);
    background: var(--rinch-color-body);
    color: var(--rinch-color-text);
    min-width: 0;
    width: 100%;
    box-sizing: border-box;
}
.cal-field input:focus {
    outline: none;
    border-color: var(--rinch-color-teal-6);
}
.calendar-name {
    max-width: 320px;
    margin-bottom: var(--pw-space-md);
}
.cal-rows {
    display: flex;
    flex-direction: column;
    gap: var(--pw-space-sm);
}
.cal-row {
    border: 1px solid var(--pw-hairline);
    border-radius: var(--rinch-radius-sm);
    padding: 10px 12px 12px;
}
.cal-row-head {
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.06em;
    color: var(--rinch-color-dimmed);
    margin-bottom: 6px;
}
.cal-row-fields {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 8px 12px;
}
.cal-row-actions,
.calendar-actions {
    display: flex;
    align-items: center;
    gap: var(--pw-space-xs);
    flex-wrap: wrap;
    margin-top: var(--pw-space-sm);
}
.calendar-preview {
    margin-top: var(--pw-space-md);
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: 13px;
    color: var(--rinch-color-text);
}
.calendar-preview.is-error {
    font-family: inherit;
    color: var(--rinch-color-red-7);
}
.span-rule {
    display: flex;
    flex-direction: column;
    gap: var(--pw-space-xs);
    margin-top: var(--pw-space-lg);
    padding-top: var(--pw-space-md);
    border-top: 1px solid var(--pw-hairline);
}
.span-rule-options {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(180px, 1fr));
    gap: var(--pw-space-xs);
}
.span-rule-option {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: var(--pw-space-sm);
    border: 1px solid var(--rinch-color-border);
    border-radius: var(--pw-radius-sm);
    background: var(--rinch-color-surface);
    cursor: pointer;
    user-select: none;
}
.span-rule-option:hover {
    border-color: var(--rinch-color-placeholder);
}
.span-rule-option.is-on {
    border-color: var(--rinch-color-teal-6);
    background: color-mix(in srgb, var(--rinch-color-teal-6) 10%, var(--rinch-color-surface));
}
.span-rule-name {
    font-size: var(--pw-text-sm);
    font-weight: 600;
    color: var(--rinch-color-text);
}
.span-rule-says {
    font-size: var(--pw-text-xs);
    color: var(--rinch-color-dimmed);
}
.calendar-status,
.span-rule-status,
.typography-status {
    font-size: 12px;
    color: var(--rinch-color-dimmed);
}
@media (max-width: 768px) {
    .cal-row-fields {
        grid-template-columns: repeat(2, minmax(0, 1fr));
    }
}
@media (max-width: 420px) {
    .cal-row-fields {
        grid-template-columns: minmax(0, 1fr);
    }
}

/* ── The timeline (design/07-timeline-mockup.html) ──
   Rows of HTML on one axis that zooms. Everything inside a plot is placed in pixels by
   `timeline_rows` through `panes::timeline`: `.tl-name`'s widths below are its
   `gutter()`, and the row heights its own, so neither changes here alone. Colours are
   spelled out per tone: the desktop build does not resolve a custom property set on an
   element. */
.tl {
    padding: 0 18px;
    min-width: 0;
    flex: 1;
    outline: none;
    display: flex;
    flex-direction: column;
}
.tl:focus-visible {
    box-shadow: inset 0 0 0 2px var(--rinch-color-teal-6);
}
.tl-header {
    position: relative;
    z-index: 12;
    flex-wrap: wrap;
    justify-content: flex-start;
    gap: 8px 10px;
    padding: 14px 18px 10px;
}
.tl-title {
    font-family: var(--pw-font-display);
    font-weight: 400;
    font-size: 28px;
    line-height: 1;
    margin: 0;
    color: var(--rinch-color-text);
}
.tl-gap { flex: 1; }
.tl-seg {
    display: flex;
    border: 1px solid var(--rinch-color-border);
    border-radius: 6px;
    overflow: hidden;
}
.tl-seg button {
    border: 0;
    background: var(--rinch-color-surface);
    color: var(--rinch-color-dimmed);
    padding: 5px 11px;
    font: inherit;
    font-size: 14px;
    max-width: 150px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    cursor: pointer;
}
.tl-seg button + button { border-left: 1px solid var(--rinch-color-border); }
.tl-seg button:hover { color: var(--rinch-color-text); }
.tl-btn {
    border: 1px solid var(--rinch-color-border);
    border-radius: 6px;
    background: var(--rinch-color-surface);
    color: var(--rinch-color-dimmed);
    padding: 5px 11px;
    font: inherit;
    font-size: 14px;
    cursor: pointer;
}
.tl-btn:hover { color: var(--rinch-color-text); }
.tl-seg button.is-on, .tl-btn.is-on, .spine-preset.is-on {
    background: var(--pw-wash);
    color: var(--rinch-color-teal-text, var(--rinch-color-teal-6));
}
.tl-seg button:focus-visible, .tl-btn:focus-visible { outline: 2px solid var(--rinch-color-teal-6); outline-offset: -2px; }
.tl-pop:focus { outline: none; }
.tl-pop {
    position: absolute;
    right: 18px;
    top: 100%;
    z-index: 20;
    width: 290px;
    max-width: calc(100% - 24px);
    max-height: 70vh;
    overflow-y: auto;
    background: var(--rinch-color-surface);
    border: 1px solid var(--rinch-color-border);
    border-radius: 10px;
    box-shadow: var(--pw-shadow-2);
    padding: 12px 14px;
    font-size: 14px;
    color: var(--rinch-color-text);
}
.tl-pop-h { font-size: 13px; font-weight: 600; color: var(--rinch-color-dimmed); margin: 12px 0 6px; }
.tl-pop-h:first-child { margin-top: 0; }
.tl-pop-q { font-size: 13px; color: var(--rinch-color-dimmed); margin-bottom: 4px; }
.tl-check { display: flex; align-items: center; gap: 8px; padding: 5px 0; cursor: pointer; }
.tl-box {
    width: 16px;
    height: 16px;
    flex: none;
    border: 1px solid var(--rinch-color-border);
    border-radius: 3px;
    font-size: 12px;
    line-height: 14px;
    text-align: center;
}
.tl-check[aria-checked="true"] .tl-box { background: var(--rinch-color-teal-6); border-color: var(--rinch-color-teal-6); color: #fff; }
.tl-link {
    border: 0;
    background: none;
    color: var(--rinch-color-teal-6);
    font: inherit;
    font-size: 14px;
    padding: 6px 0 0;
    cursor: pointer;
}

/* Rows. */
.tl-rows { position: relative; }
.tl-row {
    display: flex;
    position: relative;
    border-bottom: 1px solid var(--pw-hairline);
}
.tl-name {
    width: 148px;
    flex: none;
    box-sizing: border-box;
    display: flex;
    align-items: center;
    align-self: flex-start;
    gap: 6px;
    min-height: 32px;
    padding-right: 10px;
    font-size: 13.5px;
    color: var(--rinch-color-dimmed);
}
.tl.is-mid .tl-name { width: 128px; }
.tl.is-compact .tl-row { flex-direction: column; }
.tl.is-compact .tl-name { width: 100%; min-height: 22px; padding-top: 3px; }
.tl.is-compact .tl-name:empty, .tl.is-compact .tl-axis .tl-name, .tl.is-compact .tl-overview .tl-name { display: none; }
.tl.is-compact .tl-plot { width: 100%; flex: none; }
.tl-name-b { display: flex; align-items: center; gap: 6px; min-width: 0; cursor: pointer; border-radius: 3px; }
.tl-name-t { min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.tl-name-b:hover { color: var(--rinch-color-text); text-decoration: underline; text-underline-offset: 3px; }
.tl-row.is-muted .tl-name { opacity: 0.6; }
.tl-dot { width: 9px; height: 9px; border-radius: 50%; flex: none; }
.tl-follow { width: 20px; height: 20px; flex: none; display: flex; align-items: center; justify-content: center; cursor: pointer; border-radius: 50%; }
.tl-follow-o { width: 9px; height: 9px; box-sizing: border-box; border-radius: 50%; border: 1.5px solid var(--rinch-color-dimmed); opacity: 0.6; }
.tl-follow:hover .tl-follow-o { opacity: 1; border-color: var(--rinch-color-teal-6); }
.tl-follow[aria-pressed="true"] .tl-follow-o { opacity: 1; background: var(--rinch-color-teal-6); border-color: var(--rinch-color-teal-6); }
.tl-head {
    display: flex;
    align-items: center;
    gap: 6px;
    margin-top: 12px;
    padding: 2px 0;
    font-size: 13.5px;
    color: var(--rinch-color-text);
    cursor: pointer;
    user-select: none;
}
.tl-fold { width: 10px; font-size: 10px; color: var(--rinch-color-dimmed); }
.tl-head-t { font-weight: 600; }
.tl-status { color: var(--rinch-color-dimmed); }
.tl-plot {
    position: relative;
    flex: 1;
    min-width: 0;
    overflow: hidden;
    cursor: grab;
    /* A finger still scrolls the page; the drag that pans is sideways. */
    touch-action: pan-y;
}
.tl-line { position: absolute; top: 0; bottom: 0; width: 1px; background: var(--pw-hairline); }
.tl-line.is-major { background: var(--rinch-color-border); }
.tl-axis { position: sticky; top: 0; z-index: 8; background: var(--rinch-color-body); }
.tl-axis .tl-plot { height: 28px; }
.tl-axis .tl-name { min-height: 28px; }
.tl-tick { position: absolute; top: 5px; padding-left: 5px; font-size: 12.5px; color: var(--rinch-color-dimmed); white-space: nowrap; font-variant-numeric: tabular-nums; }
.tl-tick.is-major { color: var(--rinch-color-text); font-weight: 600; }
.tl-overview { border-bottom: 0; padding: 2px 0 6px; }
.tl-overview .tl-name { min-height: 34px; }
.tl-overview .tl-plot {
    height: 34px;
    background: var(--pw-color-deep);
    box-shadow: inset 0 0 0 1px var(--rinch-color-border);
    border-radius: 6px;
    cursor: pointer;
    touch-action: none;
}
.tl-mini { position: absolute; min-width: 2px; border-radius: 1px; }
.tl-win {
    position: absolute;
    top: 0;
    bottom: 0;
    min-width: 14px;
    box-sizing: border-box;
    border: 1.5px solid var(--rinch-color-teal-6);
    border-radius: 5px;
    background: var(--pw-wash);
    cursor: grab;
}
.tl-win-edge { position: absolute; top: 0; bottom: 0; width: 12px; cursor: ew-resize; }
.tl-win-edge.is-left { left: -2px; }
.tl-win-edge.is-right { right: -2px; }

/* What is drawn. */
.tl-item { position: absolute; box-sizing: border-box; font-size: 13px; line-height: 1; white-space: nowrap; color: var(--rinch-color-text); cursor: pointer; user-select: none; }
.tl-item.is-dim { opacity: 0.2; }
.tl-item.is-muted { opacity: 0.5; }
.tl-lbl { position: absolute; }
.tl-in { position: absolute; box-sizing: border-box; }
.tl-contain {
    border-radius: 7px;
    background: color-mix(in srgb, var(--rinch-color-orange-6) 6%, transparent);
    border: 1px solid color-mix(in srgb, var(--rinch-color-orange-6) 20%, transparent);
    pointer-events: none;
}
.tl-event { border-radius: 4px; background: var(--pw-event); }
.tl-event:hover { background: var(--pw-event-hover); }
.tl-event .tl-lbl { top: 0; left: 7px; overflow: hidden; text-overflow: ellipsis; line-height: 21px; }
.tl-event.lbl-right .tl-lbl { left: 100%; margin-left: 6px; }
.tl-event.lbl-left .tl-lbl { left: auto; right: 100%; margin-right: 6px; }
.tl-event.is-fuzzy { background: transparent; border: 1.5px dashed var(--rinch-color-orange-6); }
.tl-event.is-fuzzy .tl-lbl { top: -1.5px; }
.tl-event.is-derived { background: transparent; border: 1px solid var(--rinch-color-orange-6); }
.tl-event.is-pinned { border: 1px solid var(--rinch-color-orange-6); }
.tl-event.is-open { border-top-right-radius: 0; border-bottom-right-radius: 0; }
.tl-event.clip-start { border-left: 3px double var(--rinch-color-orange-6); }
.tl-event.clip-end { border-right: 3px double var(--rinch-color-orange-6); }
.tl-event.escape-start { border-left: 3px solid var(--rinch-color-red-6); }
.tl-event.escape-end { border-right: 3px solid var(--rinch-color-red-6); }
.tl-event.is-on { outline: 2px solid var(--rinch-color-text); outline-offset: 1px; }
.tl-event.is-drop-into { outline: 2px solid var(--rinch-color-teal-6); outline-offset: 2px; }
.tl-event.is-drop-refused { outline: 2px solid var(--rinch-color-red-6); outline-offset: 2px; cursor: not-allowed; }
.tl-row.is-drop-out .tl-plot { background: var(--pw-wash); }
.tl-band { border-radius: 4px; opacity: 0.13; pointer-events: none; }
/* A tick is 4px; its item is wider, to be pressed. */
.tl-hit-scene .tl-in { left: 7px; right: 7px; top: 0; bottom: 0; border-radius: 2px; }
.tl-hit-scene:hover .tl-in { left: 6px; right: 6px; }
.tl-hit-scene .tl-lbl { top: 6px; left: 100%; margin-left: -2px; }
.tl-hit-scene.lbl-left .tl-lbl { left: auto; right: 100%; margin-left: 0; margin-right: -2px; }
.tl-hit-scene.is-bar .tl-in { opacity: 0.55; }
.tl-hit-scene.is-fuzzy .tl-in, .tl-hit-scene.is-excluded .tl-in, .tl-hit-scene.is-cut .tl-in { background: var(--rinch-color-body); }
.tl-hit-scene.is-fuzzy .tl-in { border-style: dashed; }
.tl-hit-scene.is-cut { opacity: 0.75; }
.tl-hit-scene.is-on .tl-in { left: 6px; right: 6px; outline: 2px solid var(--rinch-color-text); outline-offset: 1.5px; }
.tl-hit-scene.is-on .tl-lbl { font-weight: 600; }
.tl-count { border-radius: 5px; color: #fff; font-weight: 600; font-variant-numeric: tabular-nums; }
.tl-count .tl-lbl { left: 0; right: 0; top: 6px; text-align: center; }
.tl-count:hover { opacity: 0.85; }
.tl-count.is-cut { background: var(--rinch-color-dimmed); color: var(--rinch-color-body); }
.tl-life { border-radius: 4px; background: var(--pw-life); pointer-events: none; }
.tl-life.is-open { border-top-right-radius: 0; border-bottom-right-radius: 0; }
.tl-mark.is-scene .tl-in { left: 3.5px; right: 3.5px; top: 3.5px; bottom: 3.5px; border-radius: 5px; }
.tl-mark.is-scene:hover .tl-in { left: 2px; right: 2px; top: 2px; bottom: 2px; border-radius: 7px; }
.tl-mark.is-event .tl-in { left: 3px; right: 3px; top: 3px; bottom: 3px; border-radius: 2px; background: var(--rinch-color-orange-6); }
.tl-mark.is-event:hover .tl-in { left: 2px; right: 2px; top: 2px; bottom: 2px; }
.tl-mark.is-cast .tl-in { background: var(--rinch-color-body); border-width: 2px; }
.tl-item:focus-visible, .tl-name-b:focus-visible, .tl-follow:focus-visible, .tl-head:focus-visible, .tl-held:focus-visible,
.tl-check:focus-visible, .tl-link:focus-visible, .tl-back:focus-visible, .spine-item:focus-visible, .spine-preset:focus-visible,
.spine-loose-chip:focus-visible, .note-scene:focus-visible, .tl-more-item:focus-visible, .tl-more-x:focus-visible {
    outline: 2px solid var(--rinch-color-teal-6);
    outline-offset: 1px;
}
.tl-item:focus-visible { z-index: 5; }
.tl-bare { position: absolute; left: 4px; top: 8px; font-size: 13px; font-style: italic; color: var(--rinch-color-dimmed); pointer-events: none; }
.tl-now { position: absolute; top: 0; bottom: 0; width: 1.5px; background: var(--rinch-color-teal-6); opacity: 0.55; pointer-events: none; }
.tl-cross { position: absolute; top: 0; bottom: 0; width: 1px; background: var(--rinch-color-placeholder); pointer-events: none; z-index: 9; }
.tl-cross-d {
    position: sticky;
    top: 4px;
    display: inline-block;
    transform: translateX(-50%);
    background: var(--rinch-color-text);
    color: var(--rinch-color-body);
    font-size: 12.5px;
    line-height: 19px;
    border-radius: 4px;
    padding: 0 7px;
    white-space: nowrap;
}
.tl-age {
    position: absolute;
    top: 7px;
    z-index: 4;
    font-size: 12.5px;
    line-height: 17px;
    padding: 0 5px;
    border: 1px solid var(--rinch-color-border);
    border-radius: 4px;
    background: var(--rinch-color-surface);
    color: var(--rinch-color-text);
    white-space: nowrap;
    pointer-events: none;
}
.tl-nothing { height: 120px; }
.tl-hint { margin: 0; padding: 36px 12px; text-align: center; font-size: 14px; color: var(--rinch-color-dimmed); position: relative; }

/* The tray, and the line it is dropped on. */
.tl-tray {
    position: sticky;
    bottom: 0;
    z-index: 10;
    margin: auto -18px 0;
    padding: 9px 18px;
    border-top: 1px solid var(--rinch-color-border);
    background: var(--pw-color-deep);
    font-size: 13.5px;
}
.tl-tray-h { display: flex; gap: 8px; align-items: baseline; margin-bottom: 6px; }
.tl-tray-t { font-weight: 600; color: var(--rinch-color-text); }
.tl-tray-q { font-size: 13px; color: var(--rinch-color-dimmed); }
.tl.is-compact .tl-tray-q { display: none; }
.tl-tray-items { display: flex; flex-wrap: wrap; gap: 6px 8px; max-height: 98px; overflow-y: auto; }
.tl-held {
    display: flex;
    gap: 6px;
    max-width: 100%;
    box-sizing: border-box;
    padding: 4px 10px;
    border: 1px solid var(--rinch-color-border);
    border-left-width: 4px;
    border-radius: 5px;
    background: var(--rinch-color-surface);
    color: var(--rinch-color-text);
    cursor: grab;
    user-select: none;
    /* A long-press drag has to own the finger from the first contact: a chip that allowed
       panning would have its drag cancelled by the first move after the hold. */
    touch-action: none;
}
.tl-held:hover { background: var(--rinch-color-body); }
.tl-held-title { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.tl-held-why, .spine-loose-why { color: var(--rinch-color-dimmed); white-space: nowrap; }
.tl-drop { position: absolute; top: 0; right: 0; bottom: 0; z-index: 7; }
.tl-drop-guide { position: absolute; top: 0; bottom: 0; width: 2px; background: var(--rinch-color-teal-6); pointer-events: none; }

/* What floats. */
.tl-tip {
    position: fixed;
    z-index: var(--pw-z-popover);
    max-width: 290px;
    box-sizing: border-box;
    padding: 9px 12px;
    border: 1px solid var(--rinch-color-border);
    border-radius: 8px;
    background: var(--rinch-color-surface);
    box-shadow: var(--pw-shadow-2);
    font-size: 13.5px;
    line-height: 1.4;
    color: var(--rinch-color-text);
    pointer-events: none;
}
.tl-tip b { display: block; font-size: 14.5px; }
.tl-tip-q { color: var(--rinch-color-dimmed); }
.tl-tip-b { margin-top: 4px; }
.tl-more-backdrop { position: fixed; top: 0; right: 0; bottom: 0; left: 0; z-index: 19; }
.tl-more-list {
    position: fixed;
    z-index: 20;
    box-sizing: border-box;
    width: 260px;
    max-height: 320px;
    overflow-y: auto;
    background: var(--rinch-color-surface);
    border: 1px solid var(--rinch-color-border);
    border-radius: 8px;
    box-shadow: var(--pw-shadow-2);
    padding: 6px;
    font-size: 14px;
}
.tl-more-head { display: flex; align-items: center; justify-content: space-between; padding: 2px 8px 4px; font-size: 13px; color: var(--rinch-color-dimmed); }
.tl-more-x { background: none; border: 0; color: inherit; cursor: pointer; padding: 2px 4px; }
.tl-more-items { list-style: none; margin: 0; padding: 0; }
.tl-more-item {
    display: block;
    width: 100%;
    text-align: left;
    background: none;
    border: 0;
    border-radius: 4px;
    padding: 7px 10px;
    color: var(--rinch-color-text);
    font: inherit;
    cursor: pointer;
}
.tl-more-item:hover { background: var(--pw-hairline); }
.tl-back {
    width: 100%;
    font-size: 13px;
    color: var(--rinch-color-teal-6);
    cursor: pointer;
    user-select: none;
}

/* The phone's list: the same story, read down the page. */
.tl-spine { display: none; flex-direction: column; padding: 0 14px 32px 0; min-width: 0; }
.spine-presets { display: flex; gap: 6px; padding: 0 0 10px 16px; overflow-x: auto; border-bottom: 1px solid var(--rinch-color-border); }
.spine-preset {
    flex: none;
    min-height: 36px;
    padding: 0 13px;
    border: 1px solid var(--rinch-color-border);
    border-radius: 999px;
    background: var(--rinch-color-surface);
    color: var(--rinch-color-dimmed);
    font: inherit;
    font-size: 14px;
}
.spine-preset.is-on { border-color: var(--rinch-color-teal-6); }
.spine { display: flex; flex-direction: column; min-width: 0; }
.spine-year {
    position: sticky;
    top: 0;
    z-index: 3;
    margin: 0;
    padding: 9px 0 5px 16px;
    background: var(--rinch-color-body);
    color: var(--rinch-color-text);
    font-size: 15px;
    font-weight: 600;
}
.spine-gap { margin-left: 32px; padding: 7px 0 7px 18px; border-left: 2px dotted var(--rinch-color-border); font-size: 13.5px; font-style: italic; color: var(--rinch-color-dimmed); }
.spine-item {
    position: relative;
    min-height: 46px;
    box-sizing: border-box;
    margin-left: 32px;
    padding: 7px 0 7px 18px;
    border-left: 2px solid var(--rinch-color-border);
    cursor: pointer;
}
/* The mark on the line. */
.spine-item::before { content: ""; position: absolute; left: -4px; top: 13px; width: 6px; height: 18px; border-radius: 3px; background: var(--rinch-color-orange-6); }
.spine-card-title { font-size: 15.5px; font-weight: 500; line-height: 1.3; color: var(--rinch-color-text); }
.spine-card-when, .spine-card-badge { font-size: 13.5px; color: var(--rinch-color-dimmed); }
.spine-card-badge { font-style: italic; }
.spine-card { padding: 9px 10px 9px 28px; }
.spine-card::after { content: ""; position: absolute; left: 14px; right: 0; top: 3px; bottom: 3px; border-radius: 7px; background: color-mix(in srgb, var(--rinch-color-orange-6) 10%, transparent); pointer-events: none; }
.spine-card.depth-1 { padding-left: 46px; }
.spine-card.depth-1::after { left: 32px; }
.spine-card.depth-2, .spine-card.depth-3 { padding-left: 64px; }
.spine-card.depth-2::after, .spine-card.depth-3::after { left: 50px; }
.spine-card.is-fuzzy::after { background: transparent; border: 1px dashed color-mix(in srgb, var(--rinch-color-orange-6) 50%, transparent); }
.spine-item.is-muted { opacity: 0.5; }
.spine-item.is-excluded, .spine-item.is-cut { opacity: 0.75; }
.spine-item.is-on .spine-card-title { font-weight: 700; }
.spine-item.is-on::before { box-shadow: 0 0 0 2px var(--rinch-color-body), 0 0 0 4px var(--rinch-color-text); }
.spine-loose { display: flex; flex-direction: column; align-items: flex-start; gap: 8px; margin: 20px 0 0 16px; padding-top: 12px; border-top: 1px solid var(--rinch-color-border); }
.spine-loose-heading { font-size: 13.5px; font-weight: 600; color: var(--rinch-color-text); }
.spine-loose-chip {
    display: flex;
    gap: 8px;
    max-width: 100%;
    min-height: 40px;
    align-items: center;
    padding: 4px 12px;
    border: 1px solid var(--rinch-color-border);
    border-left-width: 4px;
    border-radius: 5px;
    background: var(--rinch-color-surface);
    color: var(--rinch-color-text);
    font: inherit;
    font-size: 14px;
}
.spine-loose-title { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }

/* A manuscript's colour, everywhere the timeline and a note's "Appears in" show it. */
.tl-dot.tone-0, .tl-mini.tone-0, .tl-band.tone-0, .spine-scene.tone-0::before, .note-scenes-ms.tone-0 .note-scenes-dot { background: var(--rinch-color-teal-6); }
.tl-count.tone-0 { background: var(--rinch-color-teal-7); }
.tl-hit-scene.tone-0 .tl-in, .tl-mark.tone-0 .tl-in { background: var(--rinch-color-teal-6); border: 0 solid var(--rinch-color-teal-6); }
.tl-hit-scene.tone-0.is-fuzzy .tl-in, .tl-hit-scene.tone-0.is-excluded .tl-in, .tl-mark.tone-0.is-cast .tl-in { background: var(--rinch-color-body); border-width: 1.5px; }
.tl-held.tone-0, .spine-loose-chip.tone-0 { border-left-color: var(--rinch-color-teal-6); }
.tl-dot.tone-1, .tl-mini.tone-1, .tl-band.tone-1, .spine-scene.tone-1::before, .note-scenes-ms.tone-1 .note-scenes-dot { background: var(--rinch-color-violet-6); }
.tl-count.tone-1 { background: var(--rinch-color-violet-7); }
.tl-hit-scene.tone-1 .tl-in, .tl-mark.tone-1 .tl-in { background: var(--rinch-color-violet-6); border: 0 solid var(--rinch-color-violet-6); }
.tl-hit-scene.tone-1.is-fuzzy .tl-in, .tl-hit-scene.tone-1.is-excluded .tl-in, .tl-mark.tone-1.is-cast .tl-in { background: var(--rinch-color-body); border-width: 1.5px; }
.tl-held.tone-1, .spine-loose-chip.tone-1 { border-left-color: var(--rinch-color-violet-6); }
.tl-dot.tone-2, .tl-mini.tone-2, .tl-band.tone-2, .spine-scene.tone-2::before, .note-scenes-ms.tone-2 .note-scenes-dot { background: var(--rinch-color-blue-6); }
.tl-count.tone-2 { background: var(--rinch-color-blue-7); }
.tl-hit-scene.tone-2 .tl-in, .tl-mark.tone-2 .tl-in { background: var(--rinch-color-blue-6); border: 0 solid var(--rinch-color-blue-6); }
.tl-hit-scene.tone-2.is-fuzzy .tl-in, .tl-hit-scene.tone-2.is-excluded .tl-in, .tl-mark.tone-2.is-cast .tl-in { background: var(--rinch-color-body); border-width: 1.5px; }
.tl-held.tone-2, .spine-loose-chip.tone-2 { border-left-color: var(--rinch-color-blue-6); }
.tl-dot.tone-3, .tl-mini.tone-3, .tl-band.tone-3, .spine-scene.tone-3::before, .note-scenes-ms.tone-3 .note-scenes-dot { background: var(--rinch-color-pink-6); }
.tl-count.tone-3 { background: var(--rinch-color-pink-7); }
.tl-hit-scene.tone-3 .tl-in, .tl-mark.tone-3 .tl-in { background: var(--rinch-color-pink-6); border: 0 solid var(--rinch-color-pink-6); }
.tl-hit-scene.tone-3.is-fuzzy .tl-in, .tl-hit-scene.tone-3.is-excluded .tl-in, .tl-mark.tone-3.is-cast .tl-in { background: var(--rinch-color-body); border-width: 1.5px; }
.tl-held.tone-3, .spine-loose-chip.tone-3 { border-left-color: var(--rinch-color-pink-6); }
.tl-mini.is-event { background: var(--rinch-color-orange-6); }
.tl-held.is-note, .spine-loose-chip.is-note { border-left-color: var(--rinch-color-orange-6); }
.is-cut .tl-in, .tl-mark.is-cut .tl-in { border: 1px dashed var(--rinch-color-dimmed); }
.spine-scene.is-cut::before { background: var(--rinch-color-dimmed); }
.tl-held.is-cut, .spine-loose-chip.is-cut { border-left-color: var(--rinch-color-dimmed); }

/* A note's "Appears in" and "Scenes during this event" (P8c, §4). */
.note-scenes-ms {
    display: flex;
    align-items: center;
    gap: 6px;
    font-weight: 600;
    font-size: 12px;
    margin: 8px 0 2px;
}
.note-scenes-dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    flex-shrink: 0;
}
.note-scenes-ms.is-cut .note-scenes-dot {
    background: none;
    border: 1px dashed var(--rinch-color-dimmed);
}
.note-scene {
    flex-wrap: wrap;
}
.note-scene-detail {
    margin-left: auto;
    color: var(--rinch-color-dimmed);
    font-size: 11.5px;
}
.note-scene.is-unread .note-rail-label {
    color: var(--rinch-color-dimmed);
}

@media (hover: none) {
    .tl-tip, .tl-cross, .tl-age { display: none; }
}
/* A phone reads the list instead of the wide drawing. Both are always mounted
   (`panes/notes.rs`) and this is the only place the choice is made, so the native desktop
   build, which has no media queries, always keeps `.tl`. */
@media (max-width: 768px) {
    .tl, .tl-wide-only { display: none; }
    .tl-spine { display: flex; }
    .tl-header { padding: 14px 16px 10px; }
    .tl-title { font-size: 24px; }
    .tl-btn { min-height: 36px; }
    .tl-check { min-height: 40px; }
}
"#;

/// The Connections view (`panes/connections.rs`, `design/08-graph-mockup.html`). Its forms are
/// classes the pane gets from its own drawn width (`connections_layout::form`), never a
/// media query; everything the lines end at has its place worked out in Rust.
pub(super) const CONNECTIONS_CSS: &str = r#"
.cn { font-family: var(--pw-font-ui); display: flex; flex-direction: column; height: 100%; min-height: 0; min-width: 0; flex: 1; }
.cn-header { flex: none; }
.cn .tl-seg { flex: none; }
.cn .tl-seg button { flex: none; max-width: none; }
.cn .tl-btn[disabled] { opacity: .45; cursor: default; }
.cn-go { position: relative; z-index: 20; width: 180px; }
.cn-go input {
    width: 100%;
    box-sizing: border-box;
    font: inherit;
    font-size: 14px;
    padding: 5px 10px;
    color: var(--rinch-color-text);
    background: var(--rinch-color-surface);
    border: 1px solid var(--rinch-color-border);
    border-radius: 6px;
}
.cn-go input::placeholder { color: var(--rinch-color-dimmed); opacity: 1; }
.cn-go input:focus { outline: 2px solid var(--rinch-color-teal-6); outline-offset: -1px; }
.cn-res {
    position: absolute;
    top: 38px;
    left: 0;
    width: 250px;
    box-sizing: border-box;
    padding: 5px;
    background: var(--rinch-color-surface);
    border: 1px solid var(--rinch-color-border);
    border-radius: 8px;
    box-shadow: var(--pw-shadow-2);
}
.cn-res button {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    border: 0;
    background: none;
    color: var(--rinch-color-text);
    padding: 6px 9px;
    border-radius: 4px;
    font: inherit;
    font-size: 14px;
    text-align: left;
    cursor: pointer;
}
.cn-res button:hover { background: var(--pw-hairline); }
.cn-pop-q { margin-top: 10px; font-size: 13px; line-height: 1.4; color: var(--rinch-color-dimmed); }
.cn-body { display: flex; flex: 1; min-height: 0; min-width: 0; }
.cn-scroll { flex: 1; min-width: 0; min-height: 0; overflow: auto; padding: 0 18px 18px; box-sizing: border-box; }
.cn-one { position: relative; margin: 0 auto; }
.cn-col { position: absolute; top: 0; }

/* The marks: the shape says what a note is, the colour is its own. */
.cn-g { flex: none; display: inline-flex; align-items: center; justify-content: center; width: 14px; height: 14px; }
.cn-g::before { content: ""; display: block; box-sizing: border-box; width: 10px; height: 10px; border-radius: 50%; background: currentColor; }
.cn-g.is-both::before { width: 14px; border-radius: 5px; }
.cn-g.is-ev::before { width: 14px; height: 6px; border-radius: 2px; }
.cn-g.is-lo::before { background: none; border-radius: 2px; border: 2px solid currentColor; }
.cn-g.is-no::before { width: 12px; height: 12px; background: none; border: 1.5px dashed currentColor; }
.cn-c-none { color: var(--rinch-color-dimmed); }
.cn-g.is-ev { color: var(--rinch-color-orange-6); }
.cn-c-teal { color: var(--rinch-color-teal-6); }
.cn-c-blue { color: var(--rinch-color-blue-6); }
.cn-c-violet { color: var(--rinch-color-violet-6); }
.cn-c-pink { color: var(--rinch-color-pink-6); }
.cn-c-red { color: var(--rinch-color-red-6); }
.cn-c-orange { color: var(--rinch-color-orange-6); }
.cn-c-yellow { color: var(--rinch-color-yellow-6); }
.cn-c-green { color: var(--rinch-color-green-6); }
.cn-c-gray { color: var(--rinch-color-gray-6); }

/* A name: its mark, how it is joined, and what else it is joined to. */
.book-workspace .cn h2, .book-workspace .cn h3 { font-family: var(--pw-font-ui); }
.cn-h, .cn-loose-h { font-size: 13px; font-weight: 600; line-height: 20px; color: var(--rinch-color-text); white-space: nowrap; }
.cn-h { box-sizing: border-box; padding: 12px 6px 0; }
.cn-num { font-weight: 400; color: var(--rinch-color-dimmed); margin-left: 5px; }
.cn-row { display: flex; align-items: center; min-width: 0; height: 30px; }
.cn-col .cn-row, .cn-col .cn-h { position: absolute; left: 0; right: 0; }
.cn-n {
    display: flex;
    align-items: center;
    gap: 8px;
    flex: 0 1 auto;
    min-width: 0;
    height: 28px;
    padding: 0 6px;
    border: 0;
    border-radius: 5px;
    background: none;
    color: var(--rinch-color-text);
    font: inherit;
    font-size: 14.5px;
    text-align: left;
    cursor: pointer;
}
.cn-t { min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.cn-m { flex: none; overflow: hidden; text-overflow: ellipsis; font-size: 13px; font-weight: 400; white-space: nowrap; color: var(--rinch-color-dimmed); }
/* "after The survey is sold" gives way before the name does. */
.cn-m.is-long { flex: 0 8 auto; min-width: 48px; max-width: none; }
.cn-n:hover, .cn-more:hover, .cn-s:hover { background: var(--pw-hairline); }
.cn-row.is-on .cn-n { background: var(--pw-wash); color: var(--rinch-color-teal-text, var(--rinch-color-teal-6)); font-weight: 600; }
.cn-row.is-away { opacity: .4; }
.cn-more {
    flex: none;
    display: flex;
    align-items: center;
    justify-content: center;
    width: 40px;
    height: 26px;
    border: 0;
    border-radius: 5px;
    background: none;
    color: var(--rinch-color-dimmed);
    font: inherit;
    font-size: 13px;
    cursor: pointer;
}
.cn-row.is-under { box-sizing: border-box; margin-left: 13px; padding-left: 12px; border-left: 1.5px solid var(--rinch-color-border); }
.cn-row.is-under .cn-n { height: 25px; font-size: 13.5px; color: var(--rinch-color-dimmed); }
.cn-row.is-under .cn-n:hover { color: var(--rinch-color-text); }
.cn-link {
    border: 0;
    border-radius: 5px;
    background: none;
    color: var(--rinch-color-dimmed);
    font: inherit;
    font-size: 14px;
    min-width: 0;
    padding: 3px 6px;
    text-align: left;
    cursor: pointer;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
}
.cn-link:hover { color: var(--rinch-color-text); text-decoration: underline; }
.cn-col.is-left .cn-h { text-align: right; }
.cn-col.is-left .cn-row, .cn-col.is-left .cn-n { flex-direction: row-reverse; }
.cn-col.is-left .cn-n { text-align: right; }
.cn-col.is-left .cn-row.is-under { margin-left: 0; padding-left: 0; border-left: 0; margin-right: 13px; padding-right: 12px; border-right: 1.5px solid var(--rinch-color-border); }
.cn-n:focus-visible, .cn-more:focus-visible, .cn-s:focus-visible, .cn-link:focus-visible, .cn-res button:focus-visible {
    outline: 2px solid var(--rinch-color-teal-6);
    outline-offset: -2px;
}

/* The lines: thicker with every scene and event together, thin for $, dotted for @. */
.cn-edges { position: absolute; left: 0; top: 0; pointer-events: none; }
.cn-edges path, .cn-bar path { fill: none; stroke: var(--pw-join); stroke-linecap: round; }
.cn path.cn-t3 { stroke-width: 5px; }
.cn path.cn-t2 { stroke-width: 3.2px; }
.cn path.cn-t1 { stroke-width: 1.9px; }
.cn path.cn-rf { stroke-width: 1.1px; }
.cn path.cn-mn { stroke-width: 1.5px; stroke-dasharray: 0.1px 5px; }
.cn-edges path.is-hot { stroke: var(--rinch-color-teal-6); }
.cn-edges path.is-away { opacity: .3; }
.cn-bar { flex: none; width: 26px; height: 8px; }

/* The middle note, and what is said under it. */
.cn-me {
    box-sizing: border-box;
    padding: 10px 14px 11px;
    border: 1.5px solid var(--rinch-color-border);
    border-radius: 10px;
    background: var(--rinch-color-surface);
    text-align: center;
}
.cn-me.is-no { border-style: dashed; }
.cn-me-t { font-family: var(--pw-font-display); font-size: 23px; line-height: 1.15; margin-top: 3px; overflow-wrap: anywhere; }
.cn-me-k { font-size: 13px; color: var(--rinch-color-dimmed); }
.cn-dt { padding: 14px 2px 0; font-size: 14px; }
.cn-dt-h { margin: 0 0 8px; font-size: 14.5px; font-weight: 600; line-height: 1.3; overflow-wrap: anywhere; }
.cn-dt-s { margin: 12px 0 2px; font-size: 13px; font-weight: 600; color: var(--rinch-color-dimmed); }
.cn-dt-p { margin: 8px 0 0; font-size: 14px; line-height: 1.4; color: var(--rinch-color-dimmed); overflow-wrap: anywhere; }
.cn-acts { display: flex; flex-wrap: wrap; gap: 6px; }
.cn-acts .tl-btn { flex: none; white-space: nowrap; }
.cn-s {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    box-sizing: border-box;
    border: 0;
    border-radius: 4px;
    background: none;
    color: var(--rinch-color-text);
    padding: 3px 4px;
    font: inherit;
    font-size: 14px;
    line-height: 1.35;
    text-align: left;
    cursor: pointer;
}
.cn-s.is-aside { color: var(--rinch-color-dimmed); }
.cn-tick { flex: none; width: 4px; height: 14px; border-radius: 2px; }
.cn-tick.tone-0 { background: var(--rinch-color-teal-6); }
.cn-tick.tone-1 { background: var(--rinch-color-violet-6); }
.cn-tick.tone-2 { background: var(--rinch-color-blue-6); }
.cn-tick.tone-3 { background: var(--rinch-color-pink-6); }
.cn-tick.is-cut { background: var(--rinch-color-dimmed); }
.cn-tick.is-event { width: 10px; height: 5px; margin: 0 -3px; background: var(--rinch-color-orange-6); }
.cn-key { display: flex; flex-wrap: wrap; flex: none; gap: 4px 18px; padding: 8px 18px; border-top: 1px solid var(--pw-hairline); font-size: 13px; color: var(--rinch-color-dimmed); }
.cn-key > span { display: inline-flex; align-items: center; gap: 7px; }

/* Loose ends. */
.cn-loose { display: flex; flex-wrap: wrap; gap: 0 34px; align-items: flex-start; }
.cn-loose-col { flex: 1 1 28%; min-width: 0; }
.cn.is-side .cn-loose-col { flex: 0 0 45%; }
.cn-loose-h { margin: 12px 0 0; }
.cn-why { margin: 2px 0 8px; font-size: 13.5px; line-height: 1.45; color: var(--rinch-color-dimmed); }
.cn-none { margin: 0; padding: 8px 0; font-size: 14px; color: var(--rinch-color-dimmed); }
.cn-res .cn-none { padding: 6px 9px; }

/* The map. */
.cn-map { position: relative; margin: 0 auto; }
.cn-dot {
    position: absolute;
    display: flex;
    align-items: center;
    justify-content: center;
    width: 20px;
    height: 20px;
    padding: 0;
    border: 0;
    border-radius: 6px;
    background: none;
    cursor: pointer;
}
.cn-lb {
    position: absolute;
    box-sizing: border-box;
    padding: 0 2px;
    font-size: 12.5px;
    line-height: 16px;
    text-align: center;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    border-radius: 3px;
    background: var(--rinch-color-body);
    color: var(--rinch-color-text);
}
.cn-dot.is-middle { box-shadow: 0 0 0 2px var(--rinch-color-teal-6); border-radius: 50%; }
.cn-dot.is-on { z-index: 4; }
.cn-dot.is-on .cn-lb { color: var(--rinch-color-teal-text, var(--rinch-color-teal-6)); }
.cn-dot.is-away { opacity: .16; }
.cn-dot:focus-visible { outline: 2px solid var(--rinch-color-teal-6); outline-offset: 1px; }
.cn-edges.is-map path.cn-t3 { stroke-width: 3.1px; }
.cn-edges.is-map path.cn-t2 { stroke-width: 2px; }
.cn-edges.is-map path.cn-t1 { stroke-width: 1.2px; }
.cn-edges.is-map path.cn-rf { stroke-width: .7px; }
.cn-edges.is-map path.cn-mn { stroke-width: 1px; }
.cn-edges.is-map path { opacity: .55; }
.cn-edges.is-map.is-lit path { opacity: .12; }
.cn-edges.is-map path.is-hot, .cn-edges.is-map.is-lit path.is-hot { opacity: 1; }
.cn-panel { flex: none; width: 250px; box-sizing: border-box; padding: 0 16px 16px; overflow-y: auto; border-left: 1px solid var(--pw-hairline); }
.cn.is-side .cn-body { flex-direction: column; }
.cn.is-side .cn-panel { width: 100%; height: 170px; border-left: 0; border-top: 1px solid var(--pw-hairline); }

/* The one-sided form, and the list a narrow pane and a phone read. */
.cn.is-side .cn-go { width: 138px; }
.cn.is-list .tl-title { flex: 1 0 100%; font-size: 24px; }
.cn.is-list .tl-gap { display: none; }
.cn.is-list .cn-header { padding: 12px 14px 8px; }
.cn.is-list .cn-go { flex: 1 1 120px; width: auto; }
.cn.is-list .cn-go input { min-height: 38px; }
.cn.is-list .tl-btn { min-height: 38px; }
/* Said outright: the desktop leaves the text of a taller button at its top. */
.cn .tl-btn, .cn .tl-seg button { display: inline-flex; align-items: center; justify-content: center; }
.cn.is-list .tl-seg { flex: 1 1 100%; order: 2; }
.cn.is-list .tl-seg button { flex: 1; max-width: none; min-height: 38px; }
.cn.is-list .cn-scroll { padding: 0 14px 24px; }
.cn.is-list .cn-one { width: auto; }
.cn.is-list .cn-col, .cn.is-list .cn-col .cn-row, .cn.is-list .cn-col .cn-h { position: static; }
.cn.is-list .cn-col.is-left { display: none; }
.cn.is-list .cn-me { margin-top: 4px; }
.cn.is-list .cn-h { padding: 18px 4px 4px; }
.cn.is-list .cn-row { height: auto; min-height: 44px; border-bottom: 1px solid var(--pw-hairline); }
.cn.is-list .cn-n { flex: 1; height: auto; min-height: 42px; padding: 4px; font-size: 15.5px; }
.cn.is-list .cn-t { flex: 1; white-space: normal; line-height: 1.25; }
.cn.is-list .cn-more { width: 46px; height: 42px; }
.cn.is-list .cn-row.is-under { min-height: 40px; border-bottom: 0; }
.cn.is-list .cn-row.is-under .cn-n { height: auto; min-height: 38px; font-size: 15px; }
.cn.is-list .cn-link { min-height: 40px; }
.cn.is-list .cn-in { padding: 0 4px 14px 24px; border-bottom: 1px solid var(--pw-hairline); }
.cn.is-list .cn-s { min-height: 40px; }
.cn.is-list .cn-res button { min-height: 40px; }
.cn.is-list .tl-pop { right: 14px; }
"#;

/// CSS for the book workspace layout.
///
/// Stage 4b (`design/02-screens.html` `#chapters`): content up, tools down.
/// The sidebar's `.ws-*` classes are the mockup's own names. What it lists is the
/// binder, styled by [`BINDER_CSS`].
pub(super) const BOOK_WORKSPACE_CSS: &str = r#"
.book-workspace {
    display: flex;
    height: 100%;
}

.book-sidebar {
    width: 276px;
    min-width: 276px;
    background: var(--pw-color-deep);
    border-right: 1px solid var(--rinch-color-border);
    display: flex;
    flex-direction: column;
    overflow: hidden;
}

/* ── Book header: mini jacket + title + word count ──── */

.ws-book {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: var(--pw-space-sm);
    border-bottom: 1px solid var(--pw-hairline);
    cursor: pointer;
    flex-shrink: 0;
}

/* Same trap as the dashboard jacket: the gradient ends at --pw-color-deepest,
   which is darker than the sidebar it sits on, and a 0.4-alpha black shadow is
   invisible on #1A1714. Without the hairline this reads as a stray vertical
   line rather than a book. */
.ws-book-mini {
    width: 26px;
    height: 36px;
    min-width: 26px;
    border-radius: 1px var(--pw-radius-sm) var(--pw-radius-sm) 1px;
    background: linear-gradient(150deg, var(--rinch-color-surface), var(--pw-color-deepest));
    border: 1px solid var(--rinch-color-border);
    border-left: 3px solid var(--rinch-color-teal-7);
    box-shadow: var(--pw-shadow-1);
}

.ws-book-title {
    font-family: var(--pw-font-display);
    font-size: var(--pw-text-md);
    line-height: 1.15;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
}

.ws-book .bsec-add { align-self: flex-start; padding: 4px; margin: -2px 0 0; font-size: 16px; color: var(--rinch-color-placeholder); }

.ws-book-words {
    font-size: var(--pw-text-2xs);
    color: var(--rinch-color-placeholder);
    margin-top: 2px;
}

/* ── Tools footer strip ──────────────────────────────── */

.ws-tools {
    border-top: 1px solid var(--pw-hairline);
    padding: var(--pw-space-xs) var(--pw-space-sm);
    display: flex;
    align-items: center;
    gap: 2px;
    flex-shrink: 0;
}

.ws-tools .sp {
    flex: 1;
}

.tool {
    position: relative;
    padding: 6px;
    border-radius: var(--pw-radius-sm);
    color: var(--rinch-color-dimmed);
    cursor: pointer;
    display: flex;
    transition: background var(--pw-dur-fast) var(--pw-ease), color var(--pw-dur-fast) var(--pw-ease);
}

.tool:hover {
    background: var(--pw-hairline);
    color: var(--rinch-color-text);
}

.tool[data-tip]:hover::after {
    content: attr(data-tip);
    position: absolute;
    bottom: calc(100% + 6px);
    left: 50%;
    transform: translateX(-50%);
    background: var(--rinch-color-surface);
    border: 1px solid var(--rinch-color-border);
    border-radius: var(--pw-radius-sm);
    box-shadow: var(--pw-shadow-2);
    padding: 3px 7px;
    font-size: var(--pw-text-2xs);
    white-space: nowrap;
    color: var(--rinch-color-text);
    z-index: var(--pw-z-popover);
}

.tool:focus-visible { outline: none; box-shadow: var(--pw-focus-ring); }

.bact .badge {
    position: absolute;
    top: 1px;
    right: 1px;
    min-width: 13px;
    height: 13px;
    border-radius: 999px;
    background: var(--rinch-color-teal-7);
    color: #fff;
    font-size: 9px;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 0 3px;
}

.book-main-pane {
    flex: 1;
    overflow: hidden;
    display: flex;
    flex-direction: column;
    background: var(--rinch-color-body);
}

.book-main-scroll {
    flex: 1;
    overflow-y: auto;
    padding: var(--pw-space-xl) var(--pw-space-2xl);
}

/* ── Chrome collapse while typing (editor pane) ────────────────────────
   `.book-workspace.is-writing` is set for as long as the author is actively
   typing in the chapter editor (see `editor_writing` in book/mod.rs). On
   desktop the sidebar now collapses all the way to zero width instead of
   just dimming in place — width/min-width/border-right animate together
   with opacity so the prose column visibly slides over to the viewport
   center as the chrome clears. Scoped to `@media (min-width: 769px)`: the
   ≤768px sidebar is an off-canvas overlay (see the mobile block below) that
   this collapse must not touch. `.book-sidebar > div` gets a min-width floor
   matching the resting sidebar width so its content can't reflow or wrap
   mid-collapse — `overflow: hidden` on the sidebar itself just clips the
   now-too-wide children as the box shrinks around them. The editor's own
   header/toolbar/footer/rail fade the same way; see EDITOR_CSS for those
   rules (the footer stays visible throughout — word count and save state are
   exactly what you still want mid-sentence). */
@media (min-width: 769px) {
    .book-sidebar {
        transition: width var(--pw-dur-slow) var(--pw-ease),
            min-width var(--pw-dur-slow) var(--pw-ease),
            border-right-width var(--pw-dur-slow) var(--pw-ease),
            opacity var(--pw-dur-slow) var(--pw-ease);
    }
    .book-sidebar > div {
        min-width: 276px;
        flex-shrink: 0;
    }
    .book-workspace.is-writing .book-sidebar {
        width: 0;
        min-width: 0;
        border-right-width: 0;
        opacity: 0;
        pointer-events: none;
    }
}

/* ── Typography, calendar and the like: one centred column ── */

.chapters-pane {
    max-width: var(--pw-pane-max);
    margin: 0 auto;
}

/* A binder row's title while it is being named or renamed. */
.crow-edit-input {
    font: inherit;
    color: inherit;
    background: var(--rinch-color-surface);
    border: 1px solid var(--rinch-color-teal-7);
    border-radius: var(--pw-radius-sm);
    padding: 1px 6px;
    box-shadow: var(--pw-focus-ring);
}

.crow-edit-input:focus {
    outline: none;
}

/* ── Mobile hamburger bar ──────────────────────────── */

.mobile-topbar {
    display: none;
    align-items: center;
    justify-content: space-between;
    padding: 8px 16px;
    border-bottom: 1px solid var(--rinch-color-border);
    background: var(--pw-color-deep);
    flex-shrink: 0;
}

.sidebar-backdrop {
    display: none;
}

.editor-feedback-backdrop {
    display: none;
}

@media (max-width: 768px) {
    /* A bottom sheet over the open document (phase P, P7c), opened from the topbar's
       menu button. */
    .book-sidebar {
        display: none;
        position: fixed;
        left: 0;
        right: 0;
        bottom: 0;
        z-index: 200;
        width: 100%;
        min-width: 100%;
        height: 72%;
        border-radius: 18px 18px 0 0;
        border-right: none;
        border-top: 1px solid var(--rinch-color-border);
        box-shadow: 0 -8px 30px rgba(0, 0, 0, .3);
    }
    .book-sidebar.open {
        display: flex;
    }
    .sidebar-backdrop {
        display: none;
        position: fixed;
        top: 0;
        left: 0;
        right: 0;
        bottom: 0;
        background: rgba(0, 0, 0, 0.5);
        z-index: 199;
    }
    .sidebar-backdrop.open {
        display: block;
    }
    .mobile-topbar {
        display: flex;
    }
    .book-main-scroll {
        padding: 24px 16px;
    }

    /* Editor feedback bottom sheet */
    .editor-feedback-sidebar {
        position: fixed; bottom: 0; left: 0; right: 0;
        height: 60vh; z-index: 200;
        width: 100% !important; min-width: 100% !important;
        border-radius: 12px 12px 0 0;
        border-top: 1px solid var(--rinch-color-border);
        border-left: none;
    }
    .editor-feedback-sidebar.hidden { display: none !important; }
    .editor-feedback-sidebar.visible { display: flex !important; }
    .editor-feedback-backdrop.open {
        display: block;
        position: fixed; top: 0; left: 0; right: 0; bottom: 0;
        background: rgba(0,0,0,0.3); z-index: 199;
    }
}

/* ── Beta Reader Cards ────────────────────────────── */

.beta-link-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
}

.beta-link-card {
    background: var(--rinch-color-surface);
    border-radius: var(--rinch-radius-sm);
    box-shadow: var(--rinch-shadow-xs);
    padding: 12px 14px;
    transition: opacity 0.2s;
}

.beta-link-card.inactive .beta-link-who,
.beta-link-card.inactive .beta-link-meta {
    opacity: 0.55;
}

.beta-link-header {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 8px;
}
.beta-link-who { display: flex; align-items: flex-start; gap: 8px; min-width: 0; }
.beta-link-who > svg { flex: none; margin-top: 4px; }
.beta-link-title { display: flex; align-items: center; flex-wrap: wrap; gap: 4px 8px; min-width: 0; min-height: 24px; }
.beta-link-name { font-weight: 600; min-width: 0; overflow-wrap: anywhere; }
.beta-link-acts { display: flex; align-items: center; gap: 4px; flex: none; }
.beta-link-acts .danger { color: var(--rinch-color-red-6); }
.beta-link-acts button.beta-link-copy.copied { width: auto; min-width: max-content; padding: 0 6px; font-size: 12px; }
/* Read out, not seen: the button shows it. */
.beta-link-said { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
.beta-link-url { font-size: 12px; overflow-wrap: anywhere; user-select: all; margin-bottom: 6px; }
.export-saved { font-size: 13px; overflow-wrap: anywhere; padding-top: 6px; }
.export-saved:empty { display: none; }
.beta-link-acts button:focus-visible, .beta-form-check:focus-visible { box-shadow: var(--pw-focus-ring); outline: none; }

.beta-link-meta {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 12px;
    padding-top: 4px;
}
.beta-link-access { font-size: 12px; color: var(--rinch-color-placeholder); }
.beta-links-error { font-size: 13px; color: var(--rinch-color-red-6); margin-bottom: 8px; }
.beta-links-none { padding: 40px 0; text-align: center; color: var(--rinch-color-placeholder); }

.beta-form-row { display: flex; align-items: center; gap: 8px; }
.beta-form-limit {
    width: 80px; padding: 4px 8px; box-sizing: border-box; font-size: 13px;
    border: 1px solid var(--rinch-color-border); border-radius: 4px;
    background: var(--rinch-color-surface); color: var(--rinch-color-text);
}
.beta-form-check { padding: 0; border: none; border-radius: 4px; background: transparent; color: inherit; font: inherit; text-align: left; cursor: pointer; }
.beta-form-box {
    width: 20px; height: 20px; box-sizing: border-box; flex: none;
    display: flex; align-items: center; justify-content: center; font-size: 14px;
    border: 1px solid var(--rinch-color-border); border-radius: 3px;
}

/* ── Editor Feedback Sidebar ──────────────────────── */

.editor-feedback-sidebar {
    width: 300px;
    min-width: 300px;
    background: var(--pw-color-deep);
    border-left: 1px solid var(--rinch-color-border);
    display: flex;
    flex-direction: column;
    overflow: hidden;
}

.editor-feedback-header {
    padding: 10px 14px;
    border-bottom: 1px solid var(--rinch-color-border);
    font-weight: 600;
    font-size: 13px;
    display: flex;
    align-items: center;
    justify-content: space-between;
}

.editor-feedback-list {
    flex: 1;
    overflow-y: auto;
    padding: 8px;
}

.feedback-card {
    background: var(--rinch-color-surface);
    border: 1px solid var(--rinch-color-border);
    border-radius: 6px;
    padding: 10px 12px;
    margin-bottom: 8px;
    font-size: 13px;
}

.feedback-card.resolved {
    opacity: 0.4;
}

.feedback-reader-name {
    display: flex;
    align-items: center;
    gap: 4px;
    font-size: 12px;
    font-weight: 600;
    color: var(--rinch-color-teal-4);
    margin-bottom: 4px;
}

.feedback-reader-name svg {
    width: 14px;
    height: 14px;
}

.feedback-quote {
    font-style: italic;
    color: var(--rinch-color-teal-4);
    font-size: 12px;
    padding: 4px 8px;
    border-left: 2px solid var(--rinch-color-teal-7);
    margin-bottom: 6px;
    word-break: break-word;
    cursor: pointer;
}

.feedback-quote:hover {
    background: var(--rinch-color-teal-9);
    border-radius: 3px;
}

/* The colours of selected text (`app_shell.rs`: teal 8 and 1), then back to whatever the
   words have of their own: nothing, or Find's mark. Written out, because the desktop's
   renderer leaves out a keyframe's `var()`. */
@keyframes feedback-highlight-flash {
    0%, 60% { background-color: #099268; color: #c3fae8; }
}

/* On the editor's decoration of the words (`quote_highlight.rs`). An edit draws it anew,
   with the class that starts the fade where it was. */
.feedback-highlight {
    animation: feedback-highlight-flash 2s ease-out;
    border-radius: 2px;
}
.feedback-highlight-1 { animation-delay: -0.25s; }
.feedback-highlight-2 { animation-delay: -0.5s; }
.feedback-highlight-3 { animation-delay: -0.75s; }
.feedback-highlight-4 { animation-delay: -1s; }
.feedback-highlight-5 { animation-delay: -1.25s; }
.feedback-highlight-6 { animation-delay: -1.5s; }
.feedback-highlight-7 { animation-delay: -1.75s; }
/* No animation to show it (`app_shell.rs`): it stays as it is until it is taken away. */
@media (prefers-reduced-motion: reduce) {
    .feedback-highlight { background-color: #099268; color: #c3fae8; }
}

.feedback-comment {
    color: var(--rinch-color-text);
    margin-bottom: 4px;
    word-break: break-word;
}

.feedback-replies {
    margin-top: 6px;
    padding-top: 6px;
    border-top: 1px solid var(--rinch-color-border);
}

.feedback-reply {
    padding: 2px 0;
    font-size: 12px;
}

.feedback-reply-author {
    font-weight: 600;
    color: var(--rinch-color-teal-4);
}

.feedback-reply-author.owner {
    color: var(--rinch-color-teal-3);
}

/* Anything the author's AI agent wrote: the name reads like any reader's, with a
   small, quiet marker beside it. */
.feedback-reply-author.agent {
    color: var(--rinch-color-dimmed);
}

.feedback-agent-mark {
    display: inline-block;
    margin-left: 4px;
    padding: 0 4px;
    border: 1px solid var(--rinch-color-border);
    border-radius: 3px;
    font-size: 9px;
    font-weight: 600;
    letter-spacing: 0.06em;
    line-height: 14px;
    vertical-align: 1px;
    color: var(--rinch-color-dimmed);
    font-style: normal;
}

.feedback-actions {
    margin-top: 6px;
    padding-top: 6px;
    border-top: 1px solid var(--rinch-color-border);
}

.feedback-reply-input {
    display: flex;
    gap: 4px;
}

.feedback-reply-input textarea {
    flex: 1;
    padding: 4px 8px;
    border: 1px solid var(--rinch-color-border);
    border-radius: 4px;
    background: var(--rinch-color-body);
    color: var(--rinch-color-text);
    font-size: 12px;
    font-family: inherit;
    outline: none;
    resize: none;
    min-height: 28px;
    max-height: 120px;
    overflow-y: auto;
}

.feedback-reply-input textarea:focus {
    border-color: var(--rinch-color-teal-6);
}

/* ── Inline editor title input ────────────────────── */

.editor-title-input {
    flex: 1;
    min-width: 0;
}

.editor-title-input input {
    width: 100%;
    border: none !important;
    background: transparent !important;
    box-shadow: none !important;
    font-weight: 600;
    font-size: 16px;
    padding: 2px 4px;
    color: var(--rinch-color-text);
    border-bottom: 2px solid transparent !important;
    border-radius: 0 !important;
    transition: border-color 0.15s;
}

.editor-title-input input:focus {
    border-bottom-color: var(--rinch-color-teal-6) !important;
}
"#;

/// CSS for the find-and-replace panel (`panes::find`).
///
/// A fixed card in the top-right of the workspace rather than a pane or a
/// dialog: it has to stay legible over the chapter it is searching, and a
/// centred overlay would cover the very paragraph whose highlight it is asking
/// the author to look at. It sits at the popover step, under dialogs, so the
/// whole-book confirm still lands on top of it.
///
/// The hit colours are deliberately **not** theme tokens. A highlight has to
/// read as a highlight in both themes, which a surface colour cannot do: amber
/// at low alpha darkens a light page and lifts a dark one, and the prose colour
/// underneath stays the text colour either way — so one pair of values serves
/// both, and neither needs a `prefers-color-scheme` twin.
pub(super) const FIND_CSS: &str = r#"
.find-panel {
    position: fixed;
    top: var(--pw-space-sm);
    right: var(--pw-space-sm);
    z-index: var(--pw-z-popover);
    display: flex;
    flex-direction: column;
    gap: var(--pw-space-xs);
    width: 380px;
    max-width: calc(100vw - var(--pw-space-lg));
    max-height: calc(100dvh - var(--pw-space-lg));
    padding: var(--pw-space-sm);
    background: var(--rinch-color-surface);
    border: 1px solid var(--rinch-color-border);
    border-radius: var(--pw-radius-md);
    box-shadow: var(--pw-shadow-2);
    font-family: var(--pw-font-ui);
    font-size: var(--pw-text-sm);
    color: var(--rinch-color-text);
}

.find-row {
    display: flex;
    align-items: center;
    gap: var(--pw-space-2xs);
}

.find-row svg {
    flex-shrink: 0;
    width: 16px;
    height: 16px;
    color: var(--rinch-color-dimmed);
}

.find-input {
    flex: 1;
    min-width: 0;
    padding: 5px 8px;
    border: 1px solid var(--rinch-color-border);
    border-radius: var(--pw-radius-sm);
    background: var(--rinch-color-body);
    color: var(--rinch-color-text);
    font-family: inherit;
    font-size: var(--pw-text-sm);
    outline: none;
}

.find-input:focus {
    border-color: var(--rinch-color-teal-6);
}

.find-input::placeholder {
    color: var(--rinch-color-placeholder);
}

/* Fixed width so the panel does not twitch sideways as the count changes from
   "9 of 9" to "10 of 12" while the author holds Enter down. */
.find-count {
    flex-shrink: 0;
    min-width: 72px;
    text-align: right;
    font-size: var(--pw-text-xs);
    color: var(--rinch-color-dimmed);
    white-space: nowrap;
}

.find-step,
.find-toggle,
.find-action,
.find-scope-option {
    border: 1px solid transparent;
    border-radius: var(--pw-radius-sm);
    background: transparent;
    color: var(--rinch-color-dimmed);
    font: inherit;
    cursor: pointer;
}

.find-step {
    display: flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
    width: 24px;
    height: 24px;
    padding: 0;
}

.find-step:hover,
.find-toggle:hover,
.find-action:hover,
.find-scope-option:hover {
    background: var(--pw-color-deep);
    color: var(--rinch-color-text);
}

.find-toggle {
    flex-shrink: 0;
    min-width: 30px;
    padding: 3px 7px;
    border-color: var(--rinch-color-border);
    font-size: var(--pw-text-xs);
    font-weight: 600;
}

/* A translucent wash of the accent rather than `--rinch-color-teal-9`, which
   the rest of the app reaches for here. That token is #087f5b in *both* themes
   — rinch's scales do not flip — so on a light page it is a dark green block
   under `--rinch-color-text`'s near-black, which cannot be read. At 20% the
   same hue tints whatever is behind it and leaves the label its own colour. */
.find-toggle.is-on,
.find-scope-option.is-on {
    background: rgba(18, 184, 134, 0.20);
    border-color: var(--rinch-color-teal-6);
    color: var(--rinch-color-text);
}

.find-action {
    flex-shrink: 0;
    padding: 4px 9px;
    border-color: var(--rinch-color-border);
    font-size: var(--pw-text-xs);
    white-space: nowrap;
}

.find-action-wide {
    width: 100%;
}

.find-row-options {
    justify-content: flex-start;
}

.find-scope {
    display: flex;
    margin-left: auto;
    border: 1px solid var(--rinch-color-border);
    border-radius: var(--pw-radius-sm);
    overflow: hidden;
}

.find-scope-option {
    padding: 3px 9px;
    border: 0;
    border-radius: 0;
    font-size: var(--pw-text-xs);
}

/* While a whole-book replace walks the chapters, every control that would
   start a second one is dimmed. The click guards are in `panes::find`; this is
   only what the author sees. The close button stays live on purpose — it is the
   one thing that is always safe. */
.find-panel.is-busy .find-action,
.find-panel.is-busy .find-step:not(:last-child),
.find-panel.is-busy .find-toggle,
.find-panel.is-busy .find-scope-option,
.find-panel.is-busy .find-hit {
    opacity: 0.45;
    cursor: default;
}

.find-progress {
    padding: 4px 8px;
    border-radius: var(--pw-radius-sm);
    background: var(--pw-color-deep);
    font-size: var(--pw-text-xs);
    color: var(--rinch-color-dimmed);
}

.find-results {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    margin: 0 calc(-1 * var(--pw-space-2xs));
}

.find-group + .find-group {
    margin-top: var(--pw-space-2xs);
    border-top: 1px solid var(--pw-hairline);
}

.find-group-head {
    display: flex;
    align-items: baseline;
    gap: var(--pw-space-xs);
    padding: var(--pw-space-2xs) var(--pw-space-2xs) var(--pw-space-3xs);
    position: sticky;
    top: 0;
    background: var(--rinch-color-surface);
}

.find-group-title {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--pw-text-xs);
    font-weight: 600;
    color: var(--rinch-color-text);
}

.find-group-count {
    flex-shrink: 0;
    font-size: var(--pw-text-2xs);
    color: var(--rinch-color-dimmed);
}

/* One line per hit, clipped rather than wrapped: forty rows of two-line
   snippets is a list nobody scans. */
.find-hit {
    display: block;
    width: 100%;
    padding: 3px var(--pw-space-2xs);
    border: 0;
    border-radius: var(--pw-radius-sm);
    background: transparent;
    color: var(--rinch-color-dimmed);
    font: inherit;
    font-size: var(--pw-text-xs);
    line-height: var(--pw-lh-ui);
    text-align: left;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    cursor: pointer;
}

.find-hit:hover {
    background: var(--pw-color-deep);
}

/* The same wash, plus an accent bar — the wash alone is close enough to the
   hover background that "which row am I on" would depend on where the pointer
   happens to be. */
.find-hit.is-current {
    background: rgba(18, 184, 134, 0.20);
    box-shadow: inset 2px 0 0 var(--rinch-color-teal-6);
    color: var(--rinch-color-text);
}

.find-hit-match {
    font-weight: 700;
    color: var(--rinch-color-text);
}

.find-footer {
    padding-top: var(--pw-space-2xs);
    border-top: 1px solid var(--pw-hairline);
}

/* Under 768px the panel is the width of the screen, pinned to the top: a
   380px card floating over a phone-width workspace covers the prose it is
   searching, which is the one thing it must not do. */
@media (max-width: 767px) {
    .find-panel {
        top: 0;
        right: 0;
        left: 0;
        width: auto;
        max-width: none;
        border-radius: 0 0 var(--pw-radius-md) var(--pw-radius-md);
    }
}
"#;

/// The binder (phase P, P7c; mockup `design/06-projects-mockup.html` `.binder`, `.row`,
/// `.sheet`), and the plain list of a book that has none (`plain_list`).
pub(super) const BINDER_CSS: &str = r#"
.binder { flex: 1; overflow-y: auto; padding: 4px 4px 8px; position: relative; }
.bsec {
    display: flex; align-items: center; gap: 6px;
    padding: 10px 8px 4px; font-size: 11px; letter-spacing: .06em; text-transform: uppercase;
    color: var(--rinch-color-placeholder); user-select: none; border-radius: 6px;
}
.bsec.trash { cursor: pointer; margin-top: 8px; }
/* A later manuscript's rows stand apart from the one before. */
#binder-manuscript-rows > div:not(:first-child) > .brow-wrap.ms { margin-top: 10px; }
.bsec.di { background: var(--rinch-color-teal-light, rgba(32,201,151,.15)); color: var(--rinch-color-text); }
.bsec-label { flex: 1; }
.bsec-count { font-variant-numeric: tabular-nums; }
.bsec-add { position: relative; display: inline-flex; padding: 3px; margin: -3px; font-size: 14px; cursor: pointer; opacity: .7; }
.bsec-add:hover { opacity: 1; }
.bsec-add:focus-visible, .bact:focus-visible {
    opacity: 1; outline: 2px solid var(--rinch-color-teal-6); outline-offset: 1px; border-radius: 5px;
}
.brows { display: flex; flex-direction: column; }
.brow-wrap {
    position: relative; display: flex; align-items: center; min-height: 30px;
    padding-left: var(--ind, 8px); padding-right: 2px; border-radius: 6px;
}
.brow-wrap:hover { background: var(--pw-hover, rgba(127,127,127,.08)); }
.brow-wrap.sel { background: var(--pw-selected, rgba(32,201,151,.14)); }
.brow-wrap.dragging { opacity: .45; }
.brow-wrap.db { box-shadow: inset 0 2px 0 var(--rinch-color-teal-6); }
.brow-wrap.da { box-shadow: inset 0 -2px 0 var(--rinch-color-teal-6); }
.brow-wrap.di { background: var(--rinch-color-teal-light, rgba(32,201,151,.18)); outline: 1px solid var(--rinch-color-teal-6); }
.brow-wrap.ex .brow { opacity: .55; font-style: italic; }
.is-muted .brow { opacity: .55; }
.brow-wrap.ex .bico { border: 1px dashed currentColor; border-radius: 3px; }
.brow-wrap.gone .brow { opacity: .6; }
.brow-wrap.ms .btitle { font-family: var(--pw-font-display); font-size: var(--pw-text-md, 15px); }
.btw { width: 14px; min-width: 14px; text-align: center; cursor: pointer; font-size: 10px; color: var(--rinch-color-placeholder); }
.brow {
    flex: 1; min-width: 0; display: flex; align-items: center; gap: 6px;
    height: 30px; cursor: pointer; font-size: 13px;
}
.bico { display: inline-flex; width: 16px; height: 16px; opacity: .75; flex-shrink: 0; }
.bico svg { width: 15px; height: 15px; }
.bnum { min-width: 0; font-variant-numeric: tabular-nums; color: var(--rinch-color-placeholder); font-size: 12px; }
.bnum:empty { display: none; }
.btitle { flex: 1; min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.bw { font-size: 11px; color: var(--rinch-color-placeholder); font-variant-numeric: tabular-nums; }
.bfacet { font-size: 9px; color: var(--rinch-color-teal-6); }
.bfacet.event { color: var(--rinch-color-orange-6); }
.bhint { font-size: 11px; color: var(--rinch-color-orange-6); }
.bpill {
    font-size: 10px; padding: 0 6px; border-radius: 9px; line-height: 16px;
    background: var(--rinch-color-orange-light, rgba(253,126,20,.15)); color: var(--rinch-color-orange-7);
}
.bmore, .brestore {
    display: inline-flex; align-items: center; justify-content: center; cursor: pointer;
    width: 24px; height: 24px; border-radius: 5px; opacity: 0; color: var(--rinch-color-placeholder);
}
.brestore { width: auto; padding: 0 6px; font-size: 11px; opacity: .8; }
.bmore svg { width: 15px; height: 15px; }
.brow-wrap:hover .bmore, .brow-wrap.sel .bmore { opacity: 1; }
/* A row's own tools: a manuscript's (its readers, a new chapter), always there. */
.bact {
    position: relative; display: inline-flex; align-items: center; justify-content: center; flex-shrink: 0;
    width: 24px; height: 24px; border-radius: 5px; font-size: 15px; cursor: pointer; opacity: .7; color: var(--rinch-color-placeholder);
}
.bact:hover { opacity: 1; }
.brow-wrap .breaders { margin-left: 4px; }
/* A chapter's or scene's preview stands exactly where its word count does, which gives way
   to it under the pointer or the keyboard: nothing moves. */
.bw.under-preview { min-width: 24px; text-align: right; }
.brow-wrap .bprev { position: absolute; right: 26px; top: 3px; opacity: 0; }
.brow-wrap:hover .bprev, .brow-wrap .bprev:focus-visible { opacity: 1; }
.brow-wrap:hover .bw.under-preview, .bprev:focus-visible ~ .brow .bw.under-preview { visibility: hidden; }
/* A stop on the keyboard's way (P10e): shown while it has it. */
.bmore:focus-visible, .bmi:focus-visible {
    opacity: 1; outline: 2px solid var(--rinch-color-teal-6); outline-offset: 1px;
}
.bmi:focus-visible { outline-offset: -2px; background: var(--pw-hover, rgba(127,127,127,.1)); }
/* With nothing to hover with, the preview is in the row's menu. */
@media (hover: none) { .bmore { opacity: .8; } .brow-wrap .bprev { display: none; } }
@media (hover: none) { .brow-wrap:hover .bw.under-preview { visibility: visible; } }
.bmenu-backdrop { position: fixed; inset: 0; z-index: var(--pw-z-popover); }
.bmenu {
    position: absolute; right: 4px; top: 28px; z-index: calc(var(--pw-z-popover) + 1); min-width: 180px;
    background: var(--rinch-color-body); border: 1px solid var(--rinch-color-border);
    border-radius: 8px; box-shadow: var(--pw-shadow-2, 0 6px 24px rgba(0,0,0,.25)); padding: 4px;
}
.bmi { padding: 6px 10px; border-radius: 5px; cursor: pointer; font-size: 13px; }
.bmi:hover { background: var(--pw-hover, rgba(127,127,127,.1)); }
.bmi.sub { padding-left: 22px; }
.bmi.on::before { content: "\2713"; margin-left: -14px; width: 14px; display: inline-block; }
.bmi.danger { color: var(--rinch-color-red-6); }
.bmh { padding: 6px 10px 2px; font-size: 10px; text-transform: uppercase; letter-spacing: .06em; color: var(--rinch-color-placeholder); }
.bempty { padding: 6px 12px; font-size: 12px; color: var(--rinch-color-placeholder); }
.binder .crow-edit-input { flex: 1; min-width: 0; height: 26px; font-size: 13px; }
.binder .notes-filter { padding: 0 6px 4px; }
/* The manuscript filter (P8d): its toggle in the header, a dot while a filter is on. */
.bsec-filter.open, .bsec-filter.on { opacity: 1; color: var(--rinch-color-teal-6); }
.bsec-filter-dot {
    position: absolute; top: 2px; right: 0; width: 6px; height: 6px; border-radius: 50%;
    background: var(--rinch-color-teal-6); border: 1px solid var(--rinch-color-body);
}
.bsec-sub { padding: 0 8px 4px; font-size: 11px; color: var(--rinch-color-placeholder); font-variant-numeric: tabular-nums; }
.ms-filter-lbl { font-size: 10px; text-transform: uppercase; letter-spacing: .06em; color: var(--rinch-color-placeholder); margin-right: 2px; }

.binder-toast {
    position: sticky; bottom: 0; margin: 6px; padding: 8px 10px; border-radius: 8px;
    display: flex; align-items: center; gap: 10px; font-size: 12px; z-index: 60;
    background: var(--rinch-color-dark-6, #2b2b2b); color: #f1f1f1; box-shadow: var(--pw-shadow-2, 0 6px 24px rgba(0,0,0,.3));
}
.binder-toast-text { flex: 1; }
.binder-toast-undo { font-weight: 600; cursor: pointer; color: var(--rinch-color-teal-4, #63e6be); }
.binder-toast-x { cursor: pointer; opacity: .7; }

.binder-moveto-backdrop { position: fixed; inset: 0; background: rgba(0,0,0,.4); z-index: 300; }
.binder-moveto {
    position: fixed; z-index: 301; left: 50%; top: 12vh; transform: translateX(-50%);
    width: min(420px, 92vw); max-height: 70vh; display: flex; flex-direction: column;
    background: var(--rinch-color-body); border: 1px solid var(--rinch-color-border); border-radius: 10px;
    box-shadow: var(--pw-shadow-2, 0 10px 40px rgba(0,0,0,.35));
}
.binder-moveto-head { display: flex; align-items: center; padding: 12px 14px; border-bottom: 1px solid var(--pw-hairline); font-weight: 600; }
.binder-moveto-head span:first-child { flex: 1; }
.binder-moveto-x { cursor: pointer; opacity: .7; }
.binder-moveto-list { overflow-y: auto; padding: 6px; }
.bdest { padding: 7px 12px; border-radius: 6px; cursor: pointer; font-size: 13px; }
.bdest:hover { background: var(--pw-hover, rgba(127,127,127,.1)); }
.bdest.no { opacity: .4; cursor: default; }

.binder-banners { padding: 0 16px; }
.binder-banner {
    margin-top: 8px; padding: 8px 12px; border-radius: 8px; font-size: 13px;
    background: var(--rinch-color-gray-light, rgba(127,127,127,.12)); border: 1px dashed var(--rinch-color-border);
}
.binder-banner.hint { border-style: solid; }
.binder-banner-act { font-weight: 600; cursor: pointer; text-decoration: underline; }
.binder-children { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; padding: 8px 16px; border-top: 1px solid var(--pw-hairline); }
.binder-children-label { font-size: 11px; text-transform: uppercase; letter-spacing: .06em; color: var(--rinch-color-placeholder); }
.binder-child { font-size: 12px; padding: 3px 10px; border-radius: 12px; border: 1px solid var(--rinch-color-border); background: transparent; color: inherit; cursor: pointer; }

/* The manuscript page (`panes/manuscript.rs`): a header over Content and Settings
   (`ms_halves`), side by side (`.is-wide`) or as tabs. The header stays put and each half
   scrolls by itself. */
.mv-page {
    flex: 1; min-height: 0; width: 100%; max-width: 2000px; margin: 0 auto; box-sizing: border-box;
    display: flex; flex-direction: column;
}
.mv-top { flex: none; padding: 24px 48px 0; }
.mv-header { flex-wrap: wrap; row-gap: 4px; }
.mv-header > :first-child { flex: 1 1 140px; min-width: 0; overflow-wrap: anywhere; }
.mv-page.is-wide .mv-top { padding-top: 32px; }
.mv-page .mv-stats { margin-bottom: 8px; }
.mv-tabs {
    display: flex; gap: 4px; height: 38px; border-bottom: 1px solid var(--rinch-color-border);
    user-select: none; -webkit-user-select: none;
}
.mv-tab {
    display: flex; align-items: center; padding: 0 14px; font-size: 14px; cursor: pointer; outline: none;
    color: var(--rinch-color-dimmed); box-sizing: border-box;
}
.mv-tab:hover { color: var(--rinch-color-text); }
.mv-tab.on { color: var(--rinch-color-text); font-weight: 600; box-shadow: inset 0 -2px 0 var(--rinch-color-teal-6); }
.mv-tab:focus-visible { box-shadow: var(--pw-focus-ring); border-radius: 4px; }
.mv-halves { flex: 1; min-height: 0; display: flex; }
.mv-half { flex: 1 1 0; min-width: 0; overflow-y: auto; box-sizing: border-box; padding: 14px 48px 32px; }
.mv-page.is-wide .mv-content { padding: 6px 36px 32px 48px; }
.mv-page.is-wide .mv-settings { flex: 0 0 376px; padding: 12px 48px 32px 28px; border-left: 1px solid var(--pw-hairline); }
.pane.is-narrow .mv-top { padding: 16px 20px 0; }
.pane.is-narrow .mv-half { padding: 14px 20px 24px; }
@media (max-width: 768px) {
    .mv-top { padding: 14px 16px 0; }
    .mv-half { padding: 14px 16px 24px; }
}
/* In little room the three sit on the title's line. */
.pane.is-narrow .mv-header .chapters-pane-actions { margin-right: -8px; gap: 0; }
.pane.is-narrow .mv-header .chapters-pane-actions button { padding: 0 8px; }
.mv-settings > .mv-group { max-width: 640px; }
.mv-group { padding-bottom: 20px; margin-bottom: 20px; border-bottom: 1px solid var(--pw-hairline); }
.mv-group:last-child { padding-bottom: 0; margin-bottom: 0; border-bottom: none; }
.mv-group > .mv-section:last-child { margin-bottom: 0; }
.mv-group-title { margin: 0 0 8px; font-size: 15px; font-weight: 600; }
.mv-group-of { margin-left: 8px; font-size: 12px; font-weight: 400; color: var(--rinch-color-placeholder); }
.manuscript-view .mv-stats { display: flex; flex-wrap: wrap; gap: 4px 14px; color: var(--rinch-color-placeholder); font-size: 13px; margin: 4px 0 18px; }
.manuscript-view .mv-section { margin-bottom: 22px; }
.manuscript-view .mv-label { font-size: 11px; text-transform: uppercase; letter-spacing: .06em; color: var(--rinch-color-placeholder); margin-bottom: 6px; }
.manuscript-view .mv-help { font-size: 12px; color: var(--rinch-color-placeholder); margin-bottom: 8px; }
.manuscript-view .mv-stack { font-family: var(--pw-font-display); font-size: 18px; margin-bottom: 8px; }
.manuscript-view .mv-stack-edit { display: flex; gap: 8px; align-items: center; }
.manuscript-view .mv-input { flex: 1; min-width: 0; max-width: 320px; height: 30px; padding: 0 8px; border-radius: 6px; border: 1px solid var(--rinch-color-border); background: transparent; color: inherit; }
.manuscript-view .mv-hint { margin-top: 8px; font-size: 12px; color: var(--rinch-color-orange-7); }
.manuscript-view .mv-radio { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; font-size: 13px; }
.manuscript-view .mv-switch { display: flex; align-items: center; gap: 8px; margin-top: 10px; font-size: 13px; }
.manuscript-view .mv-switch > span { cursor: pointer; }
.manuscript-view .mv-opt { white-space: nowrap; padding: 5px 12px; border-radius: 14px; border: 1px solid var(--rinch-color-border); cursor: pointer; font-size: 13px; }
.manuscript-view .mv-opt.on { border-color: var(--rinch-color-teal-6); background: var(--rinch-color-teal-light, rgba(32,201,151,.15)); }
.manuscript-view .mv-row { display: flex; gap: 10px; align-items: baseline; padding: 7px 4px; border-bottom: 1px solid var(--pw-hairline); cursor: pointer; }
.manuscript-view .mv-row.ex { opacity: .55; font-style: italic; }
.manuscript-view .mv-row-title { flex: 1; }
.manuscript-view .mv-row-role { font-size: 11px; color: var(--rinch-color-placeholder); }

.history-aside-toggle { cursor: pointer; font-size: 13px; margin-bottom: 8px; color: var(--rinch-color-orange-7); }
.history-aside-passage { border: 1px dashed var(--rinch-color-border); border-radius: 6px; padding: 8px 10px; margin-bottom: 8px; }
.history-aside-head { display: flex; gap: 10px; align-items: center; }
.history-aside-text { white-space: pre-wrap; font-size: 13px; margin-top: 6px; max-height: 240px; overflow-y: auto; user-select: text; }
.restore-error { margin-top: 10px; font-size: 13px; color: var(--rinch-color-red-6); }

.chapters-pane-header { display: flex; align-items: center; justify-content: space-between; gap: 12px; }
.chapters-pane-actions { display: flex; gap: 4px; flex-shrink: 0; }

/* A book without a binder (`plain_list`): what it holds, to read. */
.plain-list { flex: 1; overflow-y: auto; padding: 4px 4px 8px; }
.plain-opening { padding: 14px 12px; font-size: 13px; color: var(--rinch-color-placeholder); }
.plain-why {
    margin: 8px 6px 4px; padding: 8px 10px; border-radius: 8px; font-size: 12px;
    border: 1px solid var(--rinch-color-border); color: var(--rinch-color-text);
}
.plain-row {
    display: flex; align-items: center; min-height: 30px; padding: 2px 4px 2px 8px;
    border-radius: 6px; cursor: pointer; font-size: 13px;
}
.plain-title { min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.plain-row .bprev { margin-left: auto; opacity: 0; }
.plain-row:hover .bprev, .plain-row .bprev:focus-visible { opacity: 1; }
@media (hover: none) { .plain-row .bprev { opacity: .8; } }
.plain-row:hover { background: var(--pw-hover, rgba(127,127,127,.08)); }
.plain-row.sel { background: var(--pw-selected, rgba(32,201,151,.14)); }
.plain-mark { margin-left: 8px; font-size: 11px; color: var(--rinch-color-placeholder); }
.plain-notice {
    margin-top: 12px; padding: 12px 14px; border-radius: 8px; font-size: 14px; line-height: 1.5;
    border: 1px solid var(--rinch-color-border);
}
.plain-notice-title { font-weight: 600; margin-bottom: 4px; }
/* Where a text would be that neither the server nor this device can read. */
.text-unreadable {
    max-width: 560px; margin: 24px auto; padding: 12px 14px; border-radius: 8px;
    font-size: 14px; line-height: 1.5; border: 1px solid var(--rinch-color-border);
}
.text-unreadable-title { font-weight: 600; margin-bottom: 4px; }
.plain-actions { margin-top: 14px; }
.editor-title-read, .note-title-read { flex: 1; min-width: 0; font-weight: 600; font-size: 16px; padding: 2px 4px; }
.note-facet-when-read { font-size: 13px; color: var(--rinch-color-placeholder); }
/* An editor waiting for its text takes no typing for a moment (`local_store`, "An editor
   waiting for its text"); rinch hides a read-only editor's placeholder, which would blink.
   Not in one that stays read-only: a book without a binder, a node with no text. */
.book-workspace:not(.is-read-only) .editor-content[data-doc*=":"] [data-pm-editor][data-pm-readonly] [data-pm-placeholder] { display: block; }
/* Nothing to write with where nothing can be written. */
.book-workspace.is-read-only .editor-layout .toolbar,
.book-workspace.is-read-only .note-edit-tools { display: none; }

/* The scene card (P8b; mockup `.chips`, `.chip`, `.pill`, `.syn`, `.cards`, `.sc`). */
/* In the prose column under the title (the mockup's `.doc`): the editor's measure and
   its 48px side padding, centred as `.editor-content` is, so the card reads as the
   scene's own heading matter, not as a second toolbar. */
.scene-card {
    width: 100%; max-width: var(--pw-measure); margin: 0 auto;
    padding: 6px 48px 4px; flex-shrink: 0; overflow: hidden; max-height: 400px;
    transition: opacity var(--pw-dur-slow, 320ms) var(--pw-ease, ease);
}
.editor-layout.is-writing .scene-card { opacity: 0; pointer-events: none; }
.sc-chips { display: flex; flex-wrap: wrap; gap: 6px; align-items: center; }
.sc-chip-slot, .sc-opt-slot { display: contents; }
.sc-chip {
    display: inline-flex; align-items: center; gap: 4px; font-size: 13px; line-height: 1.4;
    border: 1px solid var(--rinch-color-border); border-radius: 999px; padding: 2px 6px 2px 10px;
    background: var(--rinch-color-body); white-space: nowrap; max-width: 100%;
}
.sc-chip em { font-style: normal; color: var(--rinch-color-placeholder); }
.sc-chip .sc-val { cursor: pointer; overflow: hidden; text-overflow: ellipsis; }
.sc-chip .sc-val:hover { color: var(--rinch-color-teal-7, #087f5b); }
.sc-chip.words { padding-right: 10px; }
.sc-chip.words .sc-val { cursor: default; }
.sc-chip.words .sc-val:hover { color: inherit; }
.sc-chip.add { border-style: dashed; padding-right: 10px; color: var(--rinch-color-placeholder); }
.sc-chip.add .sc-add { cursor: pointer; }
.sc-chip.add:hover { color: var(--rinch-color-text); border-color: var(--rinch-color-teal-6); }
.sc-chip.gone .sc-val { text-decoration: line-through; color: var(--rinch-color-placeholder); }
.sc-chip.missing .sc-val { color: var(--rinch-color-placeholder); font-style: italic; }
.sc-edit { cursor: pointer; color: var(--rinch-color-placeholder); font-size: 11px; padding: 0 3px; border-radius: 4px; }
.sc-edit:hover { background: var(--pw-hover, rgba(127,127,127,.12)); color: var(--rinch-color-text); }
.sc-pill { font-size: 12px; border-radius: 999px; padding: 0 8px; white-space: nowrap; border: 1px solid currentColor; }
.sc-chip .sc-pill { padding: 0 7px; }
.s-first { color: var(--rinch-color-placeholder); }
.s-mid { color: var(--rinch-color-orange-7, #d9480f); }
.s-last { color: var(--rinch-color-teal-7, #087f5b); }
.s-unknown { color: var(--rinch-color-placeholder); border-style: dashed; }
.sc-syn {
    margin: 6px 0 2px; font-style: italic; color: var(--rinch-color-placeholder); font-size: 14px;
    white-space: pre-wrap; overflow-wrap: anywhere; cursor: text; border-radius: 6px; padding: 2px 4px; margin-left: -4px;
    font-family: var(--pw-font-ui, inherit);
}
.sc-syn:hover { background: var(--pw-hover, rgba(127,127,127,.08)); }
.sc-syn.empty { font-size: 13px; opacity: .8; }
.sc-syn.read { cursor: default; }
.sc-syn.read:hover { background: transparent; }
.sc-syn-input {
    display: block; width: 100%; margin: 6px 0 2px; min-height: 44px; resize: vertical; box-sizing: border-box;
    font: inherit; font-size: 14px; font-style: italic; padding: 6px 8px; border-radius: 6px;
    border: 1px solid var(--rinch-color-teal-6); background: transparent; color: inherit;
}
.sc-also { margin: 6px 0; padding: 8px 10px; border: 1px dashed var(--rinch-color-orange-6, #fd7e14); border-radius: 8px; font-size: 13px; }
.sc-also-head { color: var(--rinch-color-orange-7, #d9480f); margin-bottom: 4px; }
.sc-also-item { display: flex; gap: 10px; align-items: baseline; margin-bottom: 4px; }
.sc-also-text { flex: 1; min-width: 0; white-space: pre-wrap; overflow-wrap: anywhere; font-style: italic; }
.sc-also-keep { cursor: pointer; font-weight: 600; text-decoration: underline; white-space: nowrap; }
.sc-also-keep.mine { display: inline-block; margin-top: 2px; }
.sc-fold { display: none; }
.sc-sheet, .sc-sheet-backdrop { display: none; }

.sc-picker-backdrop { position: fixed; inset: 0; background: rgba(0,0,0,.35); z-index: 300; }
.sc-picker {
    position: fixed; z-index: 301; left: 50%; top: 12vh; transform: translateX(-50%);
    width: min(400px, 92vw); max-height: 70vh; display: flex; flex-direction: column;
    background: var(--rinch-color-body); border: 1px solid var(--rinch-color-border); border-radius: 10px;
    box-shadow: var(--pw-shadow-2, 0 10px 40px rgba(0,0,0,.35));
}
.sc-picker-head, .sc-sheet-head { display: flex; align-items: center; padding: 12px 14px; border-bottom: 1px solid var(--pw-hairline); font-weight: 600; }
.sc-picker-head span:first-child, .sc-sheet-head span:first-child { flex: 1; }
.sc-picker-x { cursor: pointer; opacity: .7; }
.sc-picker-gone { margin: 8px 10px 0; padding: 8px 10px; border-radius: 8px; font-size: 13px; border: 1px dashed var(--rinch-color-border); }
.sc-picker-act { font-weight: 600; cursor: pointer; text-decoration: underline; }
.sc-search, .sc-when { padding: 8px 10px 4px; }
.sc-when-preview { font-size: 12px; color: var(--rinch-color-placeholder); margin-top: 4px; }
.sc-when-preview.is-error { color: var(--rinch-color-red-6); }
.sc-when-actions { margin-top: 8px; }
.sc-picker-list { overflow-y: auto; overscroll-behavior: contain; padding: 4px 6px; }
.sc-opt { padding: 7px 10px; border-radius: 6px; cursor: pointer; font-size: 13px; }
.sc-opt:hover { background: var(--pw-hover, rgba(127,127,127,.1)); }
.sc-opt.on { font-weight: 600; }
.sc-opt.entity::before { content: "\25cf"; color: var(--rinch-color-teal-6); font-size: 9px; margin-right: 6px; vertical-align: 1px; }
.sc-opt.new { color: var(--rinch-color-teal-7, #087f5b); font-weight: 600; }
.sc-opt.sc-remove { margin: 0 6px 6px; color: var(--rinch-color-red-6); border-top: 1px solid var(--pw-hairline); border-radius: 0; }

/* Its own space before it: the event facet's orange dash sits just left of it. */
.bdot { width: 7px; height: 7px; border-radius: 50%; flex-shrink: 0; background: currentColor; margin-left: 4px; }
.bdot.s-unknown { background: transparent; border: 1px dashed currentColor; }

.manuscript-view .mv-head { display: flex; flex-wrap: wrap; gap: 4px 10px; align-items: baseline; margin: 16px 0 8px; cursor: pointer; font-weight: 600; }
.manuscript-view .mv-head.d1 { font-family: var(--pw-font-display); font-weight: 400; font-size: 19px; padding-bottom: 4px; border-bottom: 1px solid var(--pw-hairline); }
.manuscript-view .mv-head.ex { opacity: .55; font-style: italic; }
.manuscript-view .mv-head-words, .manuscript-view .mv-head-line { color: var(--rinch-color-placeholder); font-weight: 400; font-size: 12px; font-family: var(--pw-font-ui, inherit); }
.manuscript-view .mv-cards { display: grid; grid-template-columns: repeat(auto-fill, minmax(200px, 1fr)); gap: 8px; margin: 6px 0 10px; }
.manuscript-view .mv-card-slot { display: flex; }
.manuscript-view .mv-card {
    flex: 1; display: flex; flex-direction: column; gap: 4px; padding: 10px 12px; cursor: pointer; font-size: 13px;
    border: 1px solid var(--rinch-color-border); border-radius: 8px; background: var(--rinch-color-body);
}
.manuscript-view .mv-card:hover { border-color: var(--rinch-color-teal-6); }
.manuscript-view .mv-card.ex { opacity: .55; border-style: dashed; }
.manuscript-view .mv-card-title { font-weight: 600; font-size: 14px; }
.manuscript-view .mv-card-syn { flex: 1; color: var(--rinch-color-placeholder); font-style: italic; }
.manuscript-view .mv-card-meta { display: flex; justify-content: space-between; gap: 6px; align-items: center; font-size: 12px; color: var(--rinch-color-placeholder); }
.manuscript-view .mv-card-pov { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.manuscript-view .is-muted { opacity: .5; }
.manuscript-view .mv-filtered { font-size: 13px; color: var(--rinch-color-placeholder); margin-bottom: 8px; }
.manuscript-view .mv-link {
    background: none; border: 0; padding: 0; font: inherit; color: var(--rinch-color-teal-7, #087f5b);
    text-decoration: underline; cursor: pointer;
}
/* A manuscript's word goal (`panes/word_goal.rs`). */
.editor-goal, .mv-goal { display: flex; flex-wrap: wrap; column-gap: 14px; min-width: 0; }
.editor-goal { flex: 1 1 0; font-size: 12px; color: var(--rinch-color-dimmed); }
.goal-part, .editor-word-count { white-space: nowrap; }
.manuscript-view .mv-goal-set { display: flex; flex-wrap: wrap; align-items: baseline; gap: 4px 14px; font-size: 13px; }
#word-goal .mv-link, #ms-typography .mv-link, #ms-beta-readers .mv-link { font-size: 13px; }
.manuscript-view .mv-goal-form { display: flex; flex-direction: column; align-items: flex-start; gap: 10px; }
.manuscript-view .mv-goal-form .mv-help { margin-bottom: 0; }
.manuscript-view .mv-goal-fields { display: flex; flex-wrap: wrap; gap: 8px 20px; }
.manuscript-view .mv-goal-field { display: flex; align-items: center; gap: 8px; font-size: 13px; }
.manuscript-view .mv-goal-field .mv-input { flex: 0 0 auto; width: 96px; }
.manuscript-view #word-goal-count .mv-opt, .manuscript-view #link-default-pinned .mv-opt { background: transparent; color: inherit; font: inherit; }
.manuscript-view #word-goal-count .mv-opt.on, .manuscript-view #link-default-pinned .mv-opt.on { background: var(--rinch-color-teal-light, rgba(32,201,151,.15)); }
/* A manuscript's beta links, in its Settings: on the page's own ground, so drawn as boxes. */
#ms-beta-readers .beta-link-card { padding: 8px 8px 8px 10px; background: transparent; box-shadow: none; border: 1px solid var(--rinch-color-border); }
#ms-beta-readers .beta-link-name { font-size: 14px; }
#ms-beta-readers .beta-link-acts { gap: 0; }
@media (max-width: 768px) {
    .beta-link-acts button { width: 34px; height: 34px; min-width: 34px; min-height: 34px; }
}
#ms-beta-readers .beta-links-none { padding: 0; text-align: left; font-size: 13px; }
.manuscript-view .mv-links-acts { display: flex; flex-wrap: wrap; align-items: center; gap: 6px 14px; margin: 10px 0 18px; }
.manuscript-view .mv-links-start { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 20px; margin-bottom: 8px; }
#link-defaults .mv-help { margin-bottom: 0; }
#link-defaults .mv-hint { margin: 0 0 8px; }
.manuscript-view .mv-goal-acts { display: flex; gap: 8px; }
/* The status list editor (P8d). */
.manuscript-view .mv-statuses { list-style: none; margin: 0 0 8px; padding: 0; display: flex; flex-direction: column; gap: 8px; }
.manuscript-view .mv-status-row { display: flex; flex-wrap: wrap; align-items: center; gap: 2px 8px; }
.manuscript-view .mv-status-row .bdot { width: 9px; height: 9px; margin-left: 0; }
.manuscript-view .mv-status-label { min-width: 0; }
.manuscript-view .mv-status-meta { display: inline-flex; align-items: baseline; gap: 8px; flex: 0 0 100%; padding-left: 26px; box-sizing: border-box; overflow: hidden; }
.manuscript-view .mv-status-key { font-size: 11px; color: var(--rinch-color-placeholder); }
.manuscript-view .mv-status-uses { margin: 0; white-space: nowrap; }
.manuscript-view .mv-stray .mv-link { font-size: 12px; }
.manuscript-view .mv-icon-btn {
    width: 26px; height: 26px; border-radius: 5px; border: 1px solid var(--rinch-color-border);
    background: transparent; color: inherit; cursor: pointer; font-size: 13px; line-height: 1;
    display: inline-flex; align-items: center; justify-content: center; padding: 0;
}
.manuscript-view .mv-icon-btn:disabled { opacity: .35; cursor: default; }
.manuscript-view .mv-icon-btn.danger { color: var(--rinch-color-red-6); }
.manuscript-view .mv-strays { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; margin-top: 10px; }
.manuscript-view .mv-stray { display: inline-flex; align-items: center; gap: 4px; }

@media (max-width: 768px) {
    /* The card folds to one line under the title; a tap opens it as a bottom sheet. */
    .scene-card { max-width: none; padding: 2px 12px 4px; }
    .scene-card > .sc-full { display: none; }
    .sc-fold {
        display: flex; align-items: center; gap: 8px; flex-wrap: nowrap; overflow: hidden;
        font-size: 13px; cursor: pointer; min-height: 32px; white-space: nowrap;
    }
    .sc-fold-part { overflow: hidden; text-overflow: ellipsis; }
    .sc-fold-part em { font-style: normal; color: var(--rinch-color-placeholder); margin-right: 4px; }
    .sc-fold-part + .sc-fold-part::before { content: "\b7"; margin-right: 8px; color: var(--rinch-color-placeholder); }
    .sc-fold-empty { color: var(--rinch-color-placeholder); }
    .sc-fold-more { margin-left: auto; color: var(--rinch-color-placeholder); font-size: 11px; }
    .sc-sheet-backdrop { display: block; position: fixed; inset: 0; background: rgba(0,0,0,.35); z-index: 250; }
    .sc-sheet {
        display: flex; flex-direction: column; position: fixed; left: 0; right: 0; bottom: 0; z-index: 251;
        max-height: 80vh; overflow-y: auto; overscroll-behavior: contain; background: var(--rinch-color-body);
        border-radius: 12px 12px 0 0; box-shadow: var(--pw-shadow-3, 0 -8px 30px rgba(0,0,0,.3));
        padding-bottom: env(safe-area-inset-bottom, 0);
    }
    .sc-sheet .sc-full { padding: 10px 14px 16px; }
    .sc-chip { font-size: 14px; padding-top: 5px; padding-bottom: 5px; }
    .sc-edit { padding: 2px 8px; font-size: 13px; }
    /* Each picker is a full-height sheet with its search field. */
    .sc-picker { left: 0; right: 0; top: 0; bottom: 0; transform: none; width: auto; max-height: none; border-radius: 0; }
    .sc-opt { padding: 12px 12px; font-size: 15px; }
}
@media (min-width: 769px) {
    .sc-sheet, .sc-sheet-backdrop { display: none !important; }
}

.sheet-grab { display: none; }

@media (max-width: 768px) {
    .sheet-grab {
        display: block; width: 40px; height: 4px; border-radius: 2px; margin: 8px auto 2px;
        background: var(--rinch-color-border); flex-shrink: 0;
    }
    .ws-tools { padding-bottom: env(safe-area-inset-bottom, 0); }
    .plain-row { padding-top: 10px; padding-bottom: 10px; font-size: 15px; }
    .brow { height: 40px; font-size: 15px; }
    .brow-wrap { min-height: 40px; }
    .bmore, .bact { width: 36px; height: 36px; }
    .brow-wrap .bprev { right: 38px; top: 2px; }
    .bw.under-preview { min-width: 36px; }
    .bsec-add { padding: 6px; margin: -6px 0; }
    .bmi { padding: 10px 12px; font-size: 15px; }
}
"#;

/// CSS for split panes (phase P, P10c): the stage, each pane's strip, the tools rail and
/// the binder as a sheet. In the page only with the switch on.
///
/// The look is `design/06-projects-mockup.html`'s panes. The columns' widths and the
/// stage's height are written as pixels by `stage::stage_style`, never here (§4.1).
pub(super) const STAGE_CSS: &str = r#"
.pane-stage {
    position: relative;
    display: grid;
    flex: 1;
    min-height: 0;
    overflow: hidden;
}
.pane-slot {
    min-width: 0;
    min-height: 0;
    overflow: hidden;
    display: flex;
    flex-direction: column;
}
.pane {
    flex: 1;
    min-height: 0;
    min-width: 0;
    display: flex;
    flex-direction: column;
    position: relative;
    background: var(--rinch-color-body);
    outline: none;
}
/* The pane itself has the keyboard (Ctrl+Alt+arrows, Tab): §11. */
.pane:focus-visible::after {
    content: "";
    position: absolute;
    inset: 0;
    box-shadow: inset 0 0 0 2px var(--rinch-color-teal-6);
    pointer-events: none;
    z-index: 5;
}
.pane-slot.after-col .pane { border-left: 1px solid var(--rinch-color-border); }
.pane-slot.below .pane { border-top: 1px solid var(--rinch-color-border); }
.pane-body {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    transition: opacity var(--pw-dur-fast) var(--pw-ease);
}
.pane-view { display: contents; }
.pane.is-beside.off > .pane-body { opacity: .82; }
/* Kept, not taken away: the prose does not move when its pane is focused. */
.pane.is-beside.off .toolbar { visibility: hidden; }
/* In a column too narrow for it in one row: two, rather than tools out of reach. */
.pane.is-narrow .toolbar { flex-wrap: wrap; overflow: visible; max-height: 96px; }

/* ── The strip ── */
.pane-strip {
    position: relative;
    display: flex;
    align-items: center;
    gap: 6px;
    height: 38px;
    flex: none;
    padding: 0 6px 0 14px;
    border-bottom: 1px solid var(--pw-hairline);
    font-size: 13px;
    color: var(--rinch-color-dimmed);
}
.pane.on .pane-strip {
    color: var(--rinch-color-text);
    box-shadow: inset 0 2px 0 var(--rinch-color-teal-6);
}
.pane-strip .sp { flex: 1; min-width: 0; }
.pane-crumb {
    flex: 0 1 auto;
    min-width: 40px;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
}
.crumb-part + .crumb-part::before { content: "\203A"; margin: 0 5px; font-weight: 400; opacity: .6; }
.crumb-part:last-child { font-weight: 600; }
.pane-dot { width: 7px; height: 7px; border-radius: 50%; flex: none; background: var(--rinch-color-dimmed); }
.pane-dot.ok { background: var(--rinch-color-teal-6); }
.pane-dot.wait { background: var(--rinch-color-yellow-6, #f59f00); }
.pane-dot.bad { background: var(--rinch-color-red-6, #e03131); }
.pane-badge {
    flex: 0 1 auto;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 11.5px;
    border: 1px solid currentColor;
    border-radius: 999px;
    padding: 0 7px;
    color: var(--rinch-color-teal-6);
}
.pane-badge.is-trash { color: var(--rinch-color-red-6, #e03131); flex: none; }
.pane-badge.is-link, .pane-badge-add { cursor: pointer; }
.pane-badge-add { flex: none; font-size: 11.5px; font-weight: 600; color: var(--rinch-color-teal-6); }
.pane-tools { display: flex; align-items: center; flex: none; }
.ps-btn {
    width: 28px;
    height: 28px;
    flex: none;
    display: flex;
    align-items: center;
    justify-content: center;
    border-radius: var(--pw-radius-sm);
    color: var(--rinch-color-dimmed);
    cursor: pointer;
}
.ps-btn:hover { background: var(--pw-hairline); color: var(--rinch-color-text); }
.ps-btn:focus-visible { outline: none; box-shadow: var(--pw-focus-ring); }
.ps-btn svg { width: 16px; height: 16px; }
.ps-back { margin-left: -8px; }

.pane-menu-away { position: fixed; top: 0; left: 0; right: 0; bottom: 0; z-index: 40; }
.pane-menu {
    position: absolute;
    top: 34px;
    right: 6px;
    z-index: 41;
    min-width: 190px;
    padding: 6px;
    border: 1px solid var(--rinch-color-border);
    border-radius: var(--pw-radius-sm);
    background: var(--rinch-color-surface);
    box-shadow: var(--pw-shadow-2);
    color: var(--rinch-color-text);
}
.pane-menu-head { font-size: 11px; color: var(--rinch-color-placeholder); padding: 4px 10px 2px; }
.pane-menu-item { padding: 6px 10px; border-radius: var(--pw-radius-sm); cursor: pointer; }
.pane-menu-item:hover { background: var(--pw-hairline); }
.pane-menu-item.is-set { color: var(--rinch-color-teal-6); font-weight: 600; }
.pane-menu-rule { height: 1px; margin: 6px 4px; background: var(--pw-hairline); }

/* ── What the strip has already ── */
.pane.is-beside .editor-topbar-left > :first-child,
.pane.is-beside .note-editor-topbar,
.pane.is-beside .tl-back { display: none; }
/* Its trash, beside the mark in the strip: the save line stays on screen for what it has to
   say about text that is not saved. */
.pane.is-beside .editor-topbar { padding-left: 14px; }

/* ── A pane narrower than the notes' two columns: as a phone lays them out ── */
.pane.is-narrow .note-editor-split { flex-direction: column; overflow-y: auto; }
.pane.is-narrow .note-editor-body { flex: none; overflow: visible; }
.pane.is-narrow .note-rail {
    width: auto;
    flex: none;
    border-left: none;
    border-top: 1px solid var(--rinch-color-border);
    padding: 16px 24px;
}
.pane.is-narrow .book-main-scroll { padding: 24px 20px; }
.pane.is-narrow .editor-content { padding-left: 24px; padding-right: 24px; }

/* ── Found by the eye (§3.2): the line pulses once ── */
@keyframes pane-found-a { 0% { box-shadow: inset 0 0 0 2px var(--rinch-color-teal-6); } 100% { box-shadow: inset 0 0 0 2px transparent; } }
@keyframes pane-found-b { 0% { box-shadow: inset 0 0 0 2px var(--rinch-color-teal-6); } 100% { box-shadow: inset 0 0 0 2px transparent; } }
.pane::after { content: ""; position: absolute; top: 0; left: 0; right: 0; bottom: 0; pointer-events: none; }
.pane.flash-a::after { animation: pane-found-a 900ms ease-out 1; }
.pane.flash-b::after { animation: pane-found-b 900ms ease-out 1; }

/* ── The handles between columns ── */
.pane-grip {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 6px;
    z-index: 20;
    cursor: col-resize;
}
.pane-grip:hover, .pane-grip:focus-visible { background: var(--rinch-color-teal-6); opacity: .5; outline: none; }
.pane-grip.is-row { bottom: auto; height: 6px; cursor: row-resize; }
.pane-drag { position: fixed; top: 0; left: 0; right: 0; bottom: 0; z-index: 400; cursor: col-resize; }
.pane-drag.is-row { cursor: row-resize; }

/* ── A short stacked pane folds (§4.2): its strip one 28px line, its toolbar only while it
   is focused, its scene card the one line a phone shows; pressed, the card opens over the
   page ── */
.pane.is-short .pane-strip { height: 28px; padding-left: 10px; font-size: 12px; }
.pane.is-short .ps-btn { width: 22px; height: 22px; }
.pane.is-short .ps-btn svg { width: 14px; height: 14px; }
.pane.is-short .pane-menu { top: 26px; }
.pane.is-short.off .toolbar { display: none; }
/* What is left of the editor's chrome, kept to one short line each: the prose needs the room.
   The save line goes while another pane has the focus (the strip's dot still says it). */
.pane.is-short .editor-topbar { padding-top: 0; padding-bottom: 0; max-height: 32px; }
.pane.is-short .editor-title-input input { font-size: 14px; padding-top: 0; padding-bottom: 0; }
.pane.is-short .editor-title-read { font-size: 14px; padding-top: 0; padding-bottom: 0; }
.pane.is-short .toolbar { flex-wrap: nowrap; overflow-x: auto; overflow-y: hidden; max-height: 34px; }
.pane.is-short .editor-content { padding-top: 10px; padding-bottom: 10px; }
.pane.is-short .editor-footer { padding: 0 24px 2px; }
.pane.is-short.off .editor-footer { display: none; }
.pane.is-short .scene-card { padding-top: 2px; padding-bottom: 2px; }
.pane.is-short .scene-card > .sc-full { display: none; }
.pane.is-short .sc-fold {
    display: flex; align-items: center; gap: 8px; flex-wrap: nowrap; overflow: hidden;
    font-size: 12.5px; cursor: pointer; min-height: 24px; white-space: nowrap;
}
.pane.is-short .sc-fold-part { overflow: hidden; text-overflow: ellipsis; }
.pane.is-short .sc-fold-part em { font-style: normal; color: var(--rinch-color-placeholder); margin-right: 4px; }
.pane.is-short .sc-fold-part + .sc-fold-part::before { content: "\b7"; margin-right: 8px; color: var(--rinch-color-placeholder); }
.pane.is-short .sc-fold-empty { color: var(--rinch-color-placeholder); }
.pane.is-short .sc-fold-more { margin-left: auto; color: var(--rinch-color-placeholder); font-size: 11px; }
@media (min-width: 769px) {
    .pane.is-short .sc-sheet-backdrop.is-open {
        display: block !important; position: fixed; inset: 0; background: rgba(0,0,0,.3); z-index: 250;
    }
    .pane.is-short .sc-sheet.is-open {
        display: flex !important; flex-direction: column; position: fixed; z-index: 251;
        top: 50%; left: 50%; transform: translate(-50%, -50%); width: 480px; max-width: calc(100vw - 32px);
        max-height: 70vh; overflow-y: auto; background: var(--rinch-color-body);
        border: 1px solid var(--rinch-color-border); border-radius: 10px; box-shadow: var(--pw-shadow-2);
    }
    .pane.is-short .sc-sheet .sc-full { padding: 10px 14px 16px; }
}

/* ── An empty pane ── */
.pane-empty { flex: 1; overflow-y: auto; padding: 48px 24px; max-width: 420px; width: 100%; margin: 0 auto; box-sizing: border-box; }
.pane-empty-say { color: var(--rinch-color-dimmed); margin: 0 0 20px; }
.pane-empty-gone { margin: 0 0 8px; }
.pane-empty-list { margin: 0 0 20px; }
.pane-empty-head { font-size: 11px; color: var(--rinch-color-placeholder); margin: 0 0 4px; }
.pane-empty-row { padding: 6px 10px; margin: 0 -10px; border-radius: var(--pw-radius-sm); cursor: pointer; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.pane-empty-row:hover, .pane-empty-row:focus-visible { background: var(--pw-hairline); outline: none; }

/* ── The message line ── */
.pane-toast {
    position: fixed;
    left: 50%;
    bottom: 22px;
    transform: translateX(-50%);
    z-index: 250;
    max-width: 560px;
    padding: 9px 14px;
    border-radius: 8px;
    display: flex;
    align-items: center;
    gap: 12px;
    font-size: 13px;
    background: var(--rinch-color-dark-6, #2b2b2b);
    color: #f1f1f1;
    box-shadow: var(--pw-shadow-2, 0 6px 24px rgba(0, 0, 0, .3));
}
.pane-toast-act { font-weight: 600; white-space: nowrap; cursor: pointer; color: var(--rinch-color-teal-4, #63e6be); }
.pane-toast-x { cursor: pointer; opacity: .7; }
.binder-toast.of-page { position: fixed; left: 16px; bottom: 16px; width: 248px; margin: 0; z-index: 250; }

/* ── A row dragged over the panes (P10e, §5.1): each pane's target under the pointer. Over
   the binder sheet's backdrop, under the sheet itself, whose rows the same drag moves. ── */
.pane-drops { position: absolute; inset: 0; z-index: 199; }
.pane-drop { position: absolute; box-sizing: border-box; }
.pd-zone { position: absolute; pointer-events: none; display: none; box-sizing: border-box; border-radius: 6px; }
.pane-drop.is-here .pd-zone { display: block; inset: 0; border-radius: 0; box-shadow: inset 0 0 0 2px var(--rinch-color-teal-6); }
.pane-drop.is-right .pd-zone, .pane-drop.is-below .pd-zone {
    display: block; right: 4px; bottom: 4px;
    background: var(--pw-wash, rgba(18, 184, 134, .12)); border: 2px solid var(--rinch-color-teal-6);
}
.pane-drop.is-right .pd-zone { top: 4px; width: 45%; }
.pane-drop.is-below .pd-zone { left: 4px; height: 45%; }
.pane-drop.is-open-here { box-shadow: inset 0 0 0 2px var(--rinch-color-teal-6); }
.pd-label {
    position: absolute; top: 46px; left: 50%; transform: translateX(-50%); pointer-events: none;
    padding: 3px 10px; border-radius: 999px; font-size: 12px; font-weight: 600;
    background: var(--rinch-color-teal-6); color: #fff;
}

/* ── The layout presets (§5.4) ── */
.preset-backdrop { position: fixed; inset: 0; z-index: var(--pw-z-popover); }
.preset-pop {
    position: fixed; left: 12px; bottom: 56px; z-index: calc(var(--pw-z-popover) + 1);
    display: flex; gap: 4px; padding: 6px;
    border: 1px solid var(--rinch-color-border); border-radius: 8px;
    background: var(--rinch-color-surface); box-shadow: var(--pw-shadow-2);
}
.preset-pop.is-rail { left: 52px; bottom: auto; top: 8px; }
.preset {
    display: flex; flex-direction: column; align-items: center; gap: 4px; min-width: 64px; padding: 6px 8px;
    border-radius: var(--pw-radius-sm); cursor: pointer; color: var(--rinch-color-dimmed); font-size: 11px;
}
.preset:hover { background: var(--pw-hairline); color: var(--rinch-color-text); }
.preset:focus-visible { outline: none; box-shadow: var(--pw-focus-ring); }
.preset.is-on { color: var(--rinch-color-teal-6); }
.preset-shape { display: flex; gap: 2px; width: 34px; height: 22px; }
.preset-col { flex: 1; display: flex; flex-direction: column; gap: 2px; }
.preset-cell { flex: 1; border: 1.5px solid currentColor; border-radius: 2px; }
.preset-name { white-space: nowrap; }

/* ── The tools rail, and the binder as a sheet (§4.1) ── */
.tools-rail {
    width: 44px;
    flex: none;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 4px;
    padding: 8px 0;
    border-right: 1px solid var(--rinch-color-border);
    background: var(--pw-color-deep);
    transition: opacity var(--pw-dur-slow) var(--pw-ease);
}
.tools-rail .sp { flex: 1; }
.rail-group { display: flex; flex-direction: column; align-items: center; gap: 4px; }
.tools-rail .tool[data-tip]:hover::after {
    bottom: auto;
    top: 50%;
    left: calc(100% + 6px);
    transform: translateY(-50%);
}
.book-sidebar.is-sheet { display: none; }
.book-sidebar.is-sheet.open {
    display: flex;
    position: fixed;
    left: 0;
    top: 0;
    bottom: 0;
    z-index: 200;
    box-shadow: 8px 0 30px rgba(0, 0, 0, .3);
}
.sidebar-backdrop.is-sheet.open {
    display: block;
    position: fixed;
    top: 0;
    left: 0;
    right: 0;
    bottom: 0;
    background: rgba(0, 0, 0, .3);
    z-index: 199;
}

/* ── While the author writes (§3.1): the chrome fades in place. Nothing changes size, so
   no other pane's prose moves ── */
.pane-strip { transition: opacity var(--pw-dur-slow) var(--pw-ease); }
.has-panes.is-writing:not(.keeps-bars) .pane-strip,
.has-panes.is-writing:not(.keeps-bars) .pane.on .toolbar,
.has-panes.is-writing:not(.keeps-bars) .pane.on .editor-topbar,
.has-panes.is-writing .tools-rail { opacity: 0; pointer-events: none; }
/* Not the binder asked for as a sheet: with the toolbar kept it can be opened while writing. */
.has-panes.is-writing .book-sidebar:not(.is-sheet) { opacity: 0; pointer-events: none; }
@media (min-width: 769px) {
    .book-workspace.has-panes.is-writing .book-sidebar { width: 276px; min-width: 276px; border-right-width: 1px; }
}

/* ── The binder's other rows that a pane shows (§3.4) ── */
.brow-wrap.beside { background: var(--pw-hairline); }

/* ── One pane at a time (P10f, §6.2, §6.3): the tab strip across the top, the phone's stops
   along the bottom. A tab per pane in reading order, the focused one selected; both scroll
   sideways past the width ── */
.pane-switch {
    display: flex;
    flex: none;
    overflow-x: auto;
    overflow-y: hidden;
    scrollbar-width: thin;
    background: var(--pw-color-deep);
    user-select: none;
    -webkit-user-select: none;
    -webkit-touch-callout: none;
}
.pane-switch.is-tabs { height: 36px; border-bottom: 1px solid var(--rinch-color-border); padding: 0 6px; gap: 2px; }
/* Clear of a phone's own bar at the foot of the screen, as the bottom sheets are. */
.pane-switch.is-stops {
    height: 52px;
    height: calc(52px + env(safe-area-inset-bottom, 0px));
    padding-bottom: env(safe-area-inset-bottom, 0px);
    box-sizing: border-box;
    border-top: 1px solid var(--rinch-color-border);
}
.pane-tab-wrap { position: relative; display: flex; align-items: center; flex: none; min-width: 0; }
.pane-switch.is-tabs .pane-tab-wrap { max-width: 220px; border-radius: 6px 6px 0 0; margin-top: 4px; }
.pane-switch.is-tabs .pane-tab-wrap.on {
    background: var(--rinch-color-body);
    box-shadow: inset 0 2px 0 var(--rinch-color-teal-6);
}
/* More than four stops: the rest past the edge, to be scrolled to (§6.3). */
.pane-switch.is-stops .pane-tab-wrap { flex: 0 0 25%; max-width: 25%; justify-content: center; }
.pane-switch.is-stops .pane-tab-wrap.on { box-shadow: inset 0 3px 0 var(--rinch-color-teal-6); background: var(--rinch-color-body); }
.pane-tab {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    height: 100%;
    padding: 0 6px 0 12px;
    font-size: 13px;
    color: var(--rinch-color-dimmed);
    cursor: pointer;
    outline: none;
    box-sizing: border-box;
}
.pane-switch.is-stops .pane-tab { justify-content: center; width: 100%; padding: 0 8px; font-size: 12.5px; }
.pane-tab-wrap.on .pane-tab { color: var(--rinch-color-text); font-weight: 600; }
.pane-tab:focus-visible { box-shadow: var(--pw-focus-ring); border-radius: 4px; }
.pane-tab-title { overflow: hidden; white-space: nowrap; text-overflow: ellipsis; min-width: 0; }
/* The message lines sit above a phone's switcher, never over a stop. */
.pane-toast.above-stops { bottom: 64px; bottom: calc(64px + env(safe-area-inset-bottom, 0px)); max-width: calc(100vw - 24px); }
.binder-toast.of-page.above-stops { bottom: 64px; bottom: calc(64px + env(safe-area-inset-bottom, 0px)); }
.pane-tab-follow { width: 6px; height: 6px; border-radius: 50%; flex: none; background: var(--rinch-color-teal-6); }
.pane-tab-x {
    width: 22px;
    height: 22px;
    margin-right: 4px;
    flex: none;
    display: flex;
    align-items: center;
    justify-content: center;
    border-radius: var(--pw-radius-sm);
    color: var(--rinch-color-dimmed);
    cursor: pointer;
}
.pane-tab-x:hover { background: var(--pw-hairline); color: var(--rinch-color-text); }
.pane-tab-x svg { width: 14px; height: 14px; }
.has-panes.is-writing:not(.keeps-bars) .pane-switch.is-tabs { opacity: 0; pointer-events: none; }
.pane-switch.is-tabs { transition: opacity var(--pw-dur-slow) var(--pw-ease); }
"#;
