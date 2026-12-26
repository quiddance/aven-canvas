# Aven Canvas

Aven Canvas is the independent Rust workspace for Folio's document model, editing and rendering. The headless engine needs no browser, UI toolkit, graphics device or service credentials. After installing dependencies, builds and tests can run offline. The same [Rust library](engine/src/lib.rs) runs in native processes and WebAssembly. The [replay adapter](replay/src/lib.rs) exposes diagnostic snapshots for tests only.

The [shared rendering prototype and measurements](render/README.md) build on the same document, gesture and connector logic. The browser preview uses generated content locally.

## Host integration

- **Aven on macOS** discovers a sibling `aven-canvas` checkout or an absolute `AVEN_CANVAS_PATH`. Keep a matching Eidos checkout beside this repository. Aven links `target/release/libcanvas_render_native.a` from `cargo build --locked --release --manifest-path native/Cargo.toml --target-dir target`. The [native adapter](render/src/native.rs) paints the scene with Eidos Canvas. Aven owns document files, commands and save policy.
- **Web** uses `sh render/build-web.sh` after installing [wasm-bindgen](render/README.md#reproduce). Import the default initializer and `Preview` from `target/renderer-web/canvas_render.js`. Keep the generated WASM and type definitions alongside it. Run `node render/check-vite.mjs` with Vite and Playwright available to Node to test the bundled module. This preview uses a synthetic drawing. The invited guest editor is still pending.
- **Service boundary** keeps membership, invitations, authorization, keys, storage and transport outside this workspace. A local drawing has no remote registration. The native and web clients should pin the same reviewed revision when the repository is published.

### Inline media geometry

On 21 December 2026 Aven requested inline media players that follow their cards during editing. The native host calls `aven_folio_media_frame` with an object ID for logical x, y, width, height and zoom, independent of selection. The result follows an active drag. When a higher object overlaps, the host falls back to the scene's poster so the native player cannot cover later artwork. Overlap uses axis-aligned object bounds. Providers, files, visibility thresholds and playback remain host decisions. No player state enters the saved page.

Implementation builds on the Aven Canvas board and camera at a43a70b in `render/src/{scene,folio,macos}.rs`. The geometry test `media_frame_tracks_camera_drag_and_occlusion` covers pan, anchor zoom, draft drag, cancellation, deletion and overlapping cards.

## Folio export

The [native export contract](native/EXPORT.md) packages portable `.folio` documents and paints PNG and single-page PDF snapshots using the same Eidos renderer as the editor.

## Folio page compatibility

Run [the full-page checks](render/fixtures/folio/README.md) with `sh render/verify-pages.sh` to exercise native open/save, the Wasm viewer and checkpoint references. The geometry replay below covers the nested drawing separately.

## Reproduce

From this directory, use rustup with the [pinned toolchain and WASM target](rust-toolchain.toml), plus Node.js. The default parity test has no npm dependencies.

```sh
cargo test --workspace --locked
sh verify.sh
```

The script builds both release targets, then compares a native process with WASM in Node. After that build, `bun verify.mjs` exercises a second JavaScript runtime. To also test a disposable headless Chromium page, make Playwright and its Chromium installation available to Node and run `node verify.mjs --chromium`. A sibling installation can be selected by setting `NODE_PATH` to its node_modules directory. The harness loads the compiled module in a blank page and closes the browser on completion.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo clippy --workspace --lib --target wasm32-unknown-unknown --locked -- -D warnings
```

## Current behavior

- The host supplies unique unsigned 32-bit object IDs and document coordinates. Rectangles use a top-left origin and positive dimensions. The last inserted rectangle wins a hit, including on its edges. A straight connector links the midpoints of named sides of two different rectangles.
- Begin records a grab offset. Each move derives a preview from the original press. The nearest other rectangle origin within four document units wins independently per axis. Equal distances prefer the smaller ID. Attached segments follow the preview. Cancel discards it. Commit records one reversible move. A no-op leaves redo intact.
- Coordinates use doubles. The first version rounds inputs to 1/1024 of a document unit, ties away from zero, normalizes negative zero and bounds input magnitudes at one billion. This provisional grid keeps comparisons and drag arithmetic exact within that range. Revisit it before supporting deep zoom and ink.
- [Version 1](engine/src/document.rs) writes compact UTF-8 JSON with stable field and stacking order. Connector endpoints reference IDs. Derived anchors, lookup indexes, previews and undo history stay out of the file. Opening validates IDs, dimensions, references and version before replacing state. This is a test document format, independent of Folio archive packaging.

## Verification record

20 December 2026. The [parity harness](verify.mjs) ran the macOS ARM64 release binary and the same wasm32-unknown-unknown artifact in Node 26.3.1, Bun 1.3.14 and headless Chromium through Playwright 1.65.0. Each run compared the complete serialized response at 548 steps, including 19 hand-authored expectations and 529 numeric steps. Each runtime reopened 276 snapshots from the other build, including repeated states. Reopened documents and derived segments matched the original byte for byte in both directions.

The [Rust tests](engine/tests/editor.rs) cover history branching, validation, hit order, snap thresholds, invalid moves, rollback and connector references. Eight passed. Formatting and native and WASM Clippy checks passed. The engine also passed ARM64 Cargo checks for iOS, Android, Windows MSVC and Linux GNU on the Mac host. Those checks cover compilation only.

This exercise covers normalized editing operations. It does not establish pixel parity, presentation latency, real device behavior or concurrent editing. Hit testing and snapping still scan rectangles. The test adapter serializes the whole document per step. Use incremental updates and benchmark large scenes before adopting a UI bridge.

## Origin

Written independently against Nick's 20 December 2026 Folio direction and the local Aven Services planning records `docs/folio.md` and `docs/folio-editor.md` alongside base revision `f99ec41`. The engine implements the connector replay described there. The grid, tolerance, test format and tie break are initial engineering choices. [Cargo.lock](Cargo.lock) records the exact dependencies. No third-party application internals or user documents were used.

On 21 December 2026 the standalone repository imported only the original canvas subtree (tree `4a45eda95f387a6a0e778a84f5c5de48c0857598`). The web build and Vite smoke test use the same generated fixture as the rendering prototype. Distribution licensing and dependency notices remain open.

## Editable Folio connections

Nick’s 21 December 2026 Folio request specifies two-stage picking, shared points on object outlines, angular and Bézier routes, dragging, labels and independent line decoration. The implementation extends Aven Canvas 59bb3b4 and uses the existing Kurbo, Parley and Vello dependencies. There are no provider requests or new dependencies.

The original engine replay still exposes a rectangle segment. [Document](engine/src/document.rs) also supports deleting or reattaching a connection by ID. The Folio page keeps optional connection details keyed by that ID. Legacy pages without those details open with middle points and a right-angle route. Removing an object also removes its incident details. Preview, hover, selection and undo history stay outside the serialized page.

[Routing](render/src/routing.rs) intersects closed contours, samples open ink, builds paths and projects pointer positions onto arc length. It routes around the two attached objects for backward-facing ports where possible. Manual waypoints are absolute document points. Other objects are not obstacles. [Interaction](render/src/links.rs) owns picking, snapping, previews and commits. [Painting](render/src/link_paint.rs) draws shaped glyphs, lines, handles and ends. The [macOS bridge](render/src/native.rs) uses events 30–34 from Aven’s Folio.h for arming, hovering, applying or previewing an appearance and adjusting bends. Existing begin, move, cancel and commit events handle direct manipulation.

Run `cargo test --locked --manifest-path native/Cargo.toml --target-dir target -- --include-ignored --skip check_viewer_fixture` on a Mac with Metal. Tests cover contour geometry, route direction, shared ports, history, malformed and legacy data, preview isolation and rendered pixels. Setting AVEN_FOLIO_LINK_CAPTURE to an existing output directory writes two synthetic 1280×768 RGBA scenes. The shared code also compiles with `cargo check --locked -p canvas-render --features folio --target wasm32-unknown-unknown`. The browser benchmark and replay harness do not expose these Folio editing interactions.

### Sliding and rounding

Nick’s 21 December 2026 revision replaces drag-to-insert with perpendicular segment movement, double-click insertion and Option-click removal. Starting from b49b27e, render/src/routing.rs keeps the orthogonal vertices for editing and uses a rounded path for paint, picking and label distance. The radius shrinks beside short segments. In render/src/links.rs a drag moves two neighboring corners together. At an attached end it moves between compatible sockets on that side. A single straight span must have compatible sockets at both ends. No drag adds a manual point.

Page details can carry an optional corners array for a repositioned route. Adding, removing or moving a manual point or reconnecting an end recalculates the route from its anchors and waypoints. Reset clears manual routing. The bend event uses factor 3 to insert at the picked distance and factor 2 to remove a square or the waypoint behind a picked elbow. Rust tests cover both axes, label and curve geometry, zoom, cancellation, undo, reload and removal from a rounded turn.

## Inline shape text

Nick’s 21 December 2026 request extends Aven Canvas a89828f and the Aven 91acc65f inline editor to rectangles, ellipses and diamonds. The same text controls apply while editing. A shape owns its optional string in the page’s notes map. Empty shapes need no string. Existing styles default to automatic text contrast when the optional text_color field is absent. Border ink and opacity stay independent. Earlier readers can reject pages containing shape text.

[Session](render/src/folio.rs) exposes an empty string on selecting an unlabelled shape and editingShape while typing. The text frame for a shape is already inset. [Style](render/src/style.rs) computes the inscribed area and uses the existing Parley layout for wrapping inside fixed shapes. [Metal](render/src/native.rs) leaves the shape visible during native typing and centers the finished lines vertically. The shape tests cover preview isolation, clipping, movement, undo, deletion, reloading and rendered pixels. Set AVEN_SHAPE_RGBA to a file path for a synthetic 1280×768 RGBA capture. The WASM check verifies compilation only.

Nick’s 21 December 2026 correction supersedes the shape growth in 7504b5d. Only standalone text and notes can grow to fit. Shape text clips to its inset area, including during font previews, with no changes to connector geometry. All text remains in the saved document. The Metal test checks that partially visible glyphs paint only inside the label area. Set AVEN_CLIPPED_RGBA to a file path to capture that frame.

## Resizing and rotating shapes

Nick’s 21 December 2026 requests specify corner and side dragging, constrained and centered resizing, angle snapping and inside borders. His follow-up puts rotation just outside corners. This extends Aven Canvas 8397923 and the Aven e3509a9a input bridge with original Rust geometry and Vello painting.

[Transforms](render/src/transform.rs) measure pointer deltas in the selected shape’s local axes. Selection shows eight squares. An exterior hit near a corner rotates the shape about its center. The host queries aven_folio_handle for the pointer direction. Event 35 starts a transform and event 36 updates the preview with Shift and Option bits. Commit and cancel reuse the drawing commands. A page can store angles in radians keyed by shape ID. Unrotated drawings need no angles field. Old readers may reject drawings with rotation.

[Document](engine/src/document.rs) replaces the rectangle in place after validation. [Marks](render/src/marks.rs) clip a double-width stroke to the outer contour. [Routing](render/src/routing.rs) rotates sockets and keeps orthogonal departures aligned to the canvas axes. [Metal](render/src/native.rs) rotates both label and clip. The transform tests exercise hit regions at multiple zooms, each resize direction, modifiers, cancellation, history, reloading, rotated picking, attached sockets and inside stroke coverage. Set AVEN_TRANSFORM_RGBA to a file path to capture the Metal test scene. The web target compiles the geometry but has no interactive Folio host yet.

## Finding offscreen content

Nick’s 21 December 2026 navigation request extends Aven Canvas c7837b3 and Aven a3b4019d. [Session](render/src/folio.rs) checks individual object bounds, including rotation, so gaps between distant objects count as empty. Connectors do not suppress the guide. Return centers the indicated object at the existing scale. From a visible drawing it centers the extent, falling back to an object if the middle is empty. Fit includes manual routes. These view operations change no page bytes.

The [macOS bridge](render/src/native.rs) exposes zoom and a direction from the viewport center via aven_folio_navigation. Event 37 recenters and 38 requests an absolute scale at the viewport center. The sparse drawing test covers empty, separated, returned and fitted views. The WASM build checks shared geometry only.

## Rotating connected shapes

On 21 December 2026 Nick reported an existing right-angle connection developing a diagonal after rotation in Aven 65019ad8 with Aven Canvas e889770. The supplied image codex-clipboard-90a7a65e-5955-4d7d-a43a-e57d3cec6bc5.png showed a sloping middle span. A synthetic rectangle and diamond reproduced the defect after sliding a segment and rotating its destination.

[Routing](render/src/routing.rs) uses the outward direction at the contour intersection to choose a horizontal or vertical exit on rotated shapes. If the saved turns would produce a diagonal or reverse the exit, it reroutes through the existing manual points for this pose. Stored turns remain available when rotating back. This also repairs affected views on open without a document migration. [Session tests](render/src/links.rs) cover preview, cancel, commit, undo, redo and reopening. The routing tests vary the attachment at both ends through a full turn. The [Metal test](render/src/native.rs) checks pixels on the two straight runs and in the former diagonal area. AVEN_ROTATED_LINK_RGBA optionally captures the synthetic frame.

### Bézier curves during rotation

Nick’s 21 December 2026 report on Aven cd88544e with Aven Canvas 9faa4c5 described a connection alternating between smooth and angular as a shape rotated. A [session regression](render/src/links.rs) switched an existing line to Bézier and reproduced straight spans while the saved style still specified smooth.

[Routing](render/src/routing.rs) keeps the contour normal for the curved path and the nearest canvas axis for right angles. Only right angles use the orthogonal detour. Where a socket faces away, an extra cubic bends around the shape and meets the main curve with a shared tangent. Explicit waypoints take precedence. No document migration is needed.

The full-turn test samples every socket on a rectangle, ellipse and diamond in both connection directions. It checks cubic segments, tangent alignment, self-intersections and clearance for the fixture. The [Metal test](render/src/native.rs) compares nine synthetic orientations before and after reopen. AVEN_CURVE_ROTATION_RGBA optionally captures the frame.

### Curvature on long connections

Nick’s 21 December 2026 report and image codex-clipboard-d86a02a7-a108-4fdb-aff7-98d4a0fae234.png showed a tight exit and an abrupt change in bending at overview zoom in Aven 341b4779 with Aven Canvas 6e60742. An independent large rectangle and rotated diamond reproduced both features. A fixed handle limit shortened the exit and matching only the tangent left a change in curvature at the automatic join.

[Routing](render/src/routing.rs) fits a clamped cubic spline using weighted chord lengths for the automatic route. Matching second derivatives distributes the turn across the adjoining spans. The wrap uses the rotated contour bounds. [Visibility](render/src/links.rs) accounts for long curves extending outside the attached objects. Explicit waypoints still determine their own sections.

The rotation sweep checks curvature at automatic joins as well as tangents, clearance and loops. The [Metal test](render/src/native.rs) checks a selected connection at 18% zoom. Set AVEN_LARGE_CURVE_RGBA to capture the synthetic frame. The path remains in document space at any zoom.

### Held freehand strokes

Nick’s 21 December 2026 Pencil request for Aven 8cc17f9a and Aven Canvas 36b2f38 specifies fitting one held stroke to an editable straight line, circle, ellipse or square. The host owns the pause and pointer tolerance. [Recognition](render/src/recognition.rs) measures chord deviation for a straight stroke and samples closed strokes by distance. It compares normalized contour errors at candidate angles, checks winding and rejects large gaps and retracing. Near-circular loops become equal-axis ellipses. Squares use equal-sided rectangles.

Native event 39 requests a [draft](render/src/marks.rs) preview. Result 3 means a fit, 1 leaves the stroke alone. Another move resumes from the original samples. Release stores a single object with the original ink. Closed shapes start unfilled. A line stores its length in a one-unit-high local rectangle and uses the existing rotation field. [Endpoint controls](render/src/transform.rs) return handle 13 and reuse the transform protocol. Older readers may reject drawings containing the new line mark.

Nick’s follow-up on 21 December 2026 requested faster recognition and a visible morph in Aven 9ba3efa8 and Aven Canvas c2f51dd. After recognition, native event 43 sets transient progress from original ink (0) to exact vector (1). [Stroke interpolation](render/src/morph.rs) aligns the winding and starting location of closed contours and pairs both paths by distance. Each frame moves the ink toward the fitted stroke centerline. The [draft](render/src/marks.rs) keeps those pairs separate from the original samples and final geometry. Committing at any point after recognition accepts the fit. Hosts that skip animation retain the immediate preview.

Recognition tests cover uneven sampling, noise, direction, tilt, zoom and rejected gestures. Transform tests exercise line handles, history, formatting and reopening. The [Metal test](render/src/native.rs) compares the preview with the committed pixels without handles and checks reopening. Set AVEN_PENCIL_RGBA to capture all four results. The shared Rust code builds for WebAssembly. The interactive hold gesture currently ships only in the macOS preview.

### Animated navigation

Nick’s 21 December 2026 request for Aven f45608af and Aven Canvas 8b7accd calls for smooth zoom steps and return to the drawing. The [native bridge](render/src/native.rs) resolves a single destination with the same fit, recenter and absolute zoom commands used for immediate changes. Starting another command takes the displayed camera as its origin. The host supplies eased progress at display refresh and owns interruption and reduced motion.

[Camera interpolation](render/src/folio.rs) changes scale geometrically and weights translation by the projected scale to keep center zoom anchored. Panning at fixed zoom uses linear displacement. The last frame uses the exact destination. The navigation test checks the center across 1% to 400%, intermediate recentering, final camera values and unchanged document bytes. No animation state is serialized.

### Multiple selection and groups

Nick’s 21 December 2026 request for Aven 090e3c49 and Aven Canvas 49dae21 calls for partial intersection, individual toggling, shared transforms and persistent grouping. [Selection](render/src/selection.rs) compares a rectangle against open ink and closed outlines in document coordinates, including rotated members. The host sends event 40 for Select with a nonzero factor for additive selection. Move, commit, cancel and shape transform events continue the same gesture. Event 41 groups or ungroups, and 42 clears the selection. The status reports the multi-selection count and whether the set is one saved group.

Only disjoint sets of two or more existing objects and their group orientation persist. Grouping a larger selection combines earlier groups. A new page without groups omits the field. Older readers may reject drawings containing groups or newly supported object rotations. Connectors follow their endpoints. When both are selected their waypoints move with the selection and non-orthogonal pinned turns are recalculated. Legacy card artwork retains its original renderer.

[Document](engine/src/document.rs) validates a batch once. [Transforms](render/src/transform.rs) use one shared frame and each member’s own axes. Resizing keeps objects orthogonal, maintains the ink weight and leaves font sizes unchanged. [Metal](render/src/native.rs) shows the marquee and member outlines. The macOS host positions live media from the same pose. Tests cover partial intersections, group lifetime, invalid membership, attached routes, transforms, mixed media, cancellation, history and reopening. AVEN_SELECTION_RGBA captures the offscreen rotated selection.

### Zoomed ink and sticky note transforms

On 21 December 2026 Nick requested a change to stroke zoom and the shape transform controls for sticky notes in Aven 39a7e3d9 with Aven Canvas f75c784. [Ink and borders](render/src/marks.rs), [connector strokes](render/src/link_paint.rs) and [preview edges](render/src/scene.rs) in a34a72c initially scaled widths with canvas zoom. The clarification below supersedes that behavior. Selection controls keep their screen-space sizing. [Transform handling](render/src/transform.rs) uses the same oriented frame for notes and shapes. The shared [label area](render/src/style.rs) supplies the inset editable region for notes, standalone text and shapes. Native clients should use the frame directly. Existing documents need no migration.

Transform tests exercise all eight handles, preview and history, attached routes, and small note text. [Metal tests](render/src/native.rs) measure on-screen stroke widths and compare a note during drag, after commit and after reload. AVEN_NOTE_TRANSFORM_RGBA captures the rotated fixture. Physical pointer interaction and web editor integration are unverified.

### Contour bounds and screen-space ink

On 21 December 2026 Nick reported excess space around a rotated diamond and a line in Aven a1c83d14 with Canvas a34a72c and clarified that 23 pt should look equally thick at any zoom. The user screenshot codex-clipboard-64b1031d-892a-44b6-b217-1e567727b73d.png illustrates the symptom. Aven’s selection code combined the rotated rectangles of the members, including unused corners.

[Selection](render/src/selection.rs) measures each path in group coordinates before union, including curved extrema, arrowheads and the visible radius of open ink. Closed borders remain inside the outline. [Fit](render/src/folio.rs) measures the paths with a fixed screen margin. [Marks](render/src/marks.rs) use display density to convert ink widths to pixels. [Connector rendering](render/src/link_paint.rs) compensates for the camera transform. No saved geometry or width changes when navigating.

Rust tests cover contour bounds, interaction, group rotation, resizing and reopening. [Metal checks](render/src/native.rs) compare 23 pt strokes at 1%, 18%, 100% and 400% zoom on 1× and 2× surfaces. AVEN_BOUNDS_RGBA captures the rotated diamond and vector line fixture.

### Text emphasis

On 21 December 2026 Nick asked for bold, italic, underline and strikethrough on text, shape labels and sticky notes. Aven 986b809d and Canvas d69ba05 already shared whole-object font, size, alignment and color controls. These four settings originally used the same scope. See [character formatting](#character-formatting) for the updated behavior.

[Style](render/src/style.rs) defaults missing flags to off for older documents and selects font weight and style through Parley 0.14. [Metal text rendering](render/src/native.rs) passes variation coordinates to Glifo 0.6 and places decorations using the glyph run’s baseline and font metrics inside the existing clip and transform. The Rust compatibility test reads a prior style. The Metal formatting test checks that each toggle changes the rendered text in each supported font and that both decorations add visible ink. Interactive web rendering remains unverified.

### Live formatting sliders

On 21 December 2026 Nick requested live stroke width and shape appearance while dragging. Aven abc209b7 deferred the measurement controls until release. The existing Canvas 0b2da33 style and connection previews already supported temporary values. The new check_live_measurements test in [Metal rendering](render/src/native.rs) verifies that intermediate width, opacity and corner radius frames change the image while preserving saved bytes. Cancellation restores the previous pixels, and release produces the same pixels as the final preview. This test covers freehand, arrows, shapes and connector widths on macOS.

### Vertical alignment for shape labels

On 21 December 2026 Nick requested control of vertical text alignment in shapes. Aven b622eb65 with Canvas 6d3467e centered labels inside each shape’s inset area. [Style](render/src/style.rs) now stores top, middle or bottom independently of horizontal alignment. Missing values resolve to middle. The offset is relative to the shape, before rotation and zoom. Labels that overflow retain the beginning for top and middle, and the end for bottom. A partial line stays legible by clipping around its center.

[Metal rendering](render/src/native.rs) applies the offset only to shape labels. The shape label test measures glyphs in all three positions for rectangles, ellipses and diamonds, including a two-line label. Rust tests check older styles and oversized lines. Interactive web editing remains unverified.

### Vertical alignment for sticky notes

On 21 December 2026 Nick requested the same vertical controls for sticky notes in Aven 1633691a with Canvas 24eacf1. Previously note text appeared at the top, including styled notes carrying the unused middle value from shape controls. [Style](render/src/style.rs) now defaults notes to top and keeps shapes centered. [Metal](render/src/native.rs) aligns wrapped notes within the existing text area while preserving their own ink color and paper.

The [Folio page reader](render/src/folio.rs) treats version 1 sticky notes as top-aligned, including those with a saved middle value. Shape labels and standalone text retain their settings. Pages with explicitly middle- or bottom-aligned notes save as version 2 to distinguish intentional choices. Older previews cannot read version 2. Pages with only top-aligned notes and legacy text features continue to save as version 1. This does not change the embedded geometry document format.

Rust tests cover legacy styled notes with and without a vertical field, saving and reopening all three choices and rejecting unknown versions. An offscreen Metal test checks vertical ink positions on a resized multiline note and compares rotated output before and after reopening.

### Sticky note paper

On 21 December 2026 Nick requested preset-only sticky note backgrounds. Aven b575f1a1 and Canvas a96fce1 always painted yellow paper with a gold fold. The eight original paper and fold pairs in [Style](render/src/style.rs) retain that default. [Session](render/src/folio.rs) supplies the same palette to clients, checks previews, edits and tool defaults, and reuses the existing opaque fill. A legacy note with an unsupported fill opens on yellow paper and retains its text formatting. The page version is unchanged.

[Metal](render/src/native.rs) draws the chosen paper and fold on placement, during inline editing and with saved text. Tests sample both colors of every preset, check cancellation and persistence, reject custom colors and partial opacity, and exercise loading legacy styles. Interactive web editing remains unverified.

### Sticky note fold size

On 21 December 2026 Nick reported that the folded corner became hard to see at low zoom in Aven c59d2df1 with Canvas 93132e8. It followed camera magnification in both placement and final rendering. [Metal](render/src/native.rs) uses 18 logical screen points for both and limits the fold to one quarter of the note’s shorter visible side so it stops at the nearest [connection socket](render/src/routing.rs). Painted text clips to the paper where the corner reaches into the text inset. Layout and document geometry remain independent of the fold.

The check_note_fold_zoom test measures both edges at 1%, 18%, 100% and 400% zoom on 1× and 2× render targets with a large note. It also checks the small-note limit, unchanged saved bytes and the exposed canvas beside a bottom-right label. Live native text composition is outside the offscreen Metal test.

### Sticky note lift

On 21 December 2026 Nick requested a slight lift at the fold with the opposite corner touching the board. Canvas 065b993 painted flat paper and a darker triangle. The [macOS renderer](render/src/native.rs) now draws a single blurred shape behind the fold using the existing Vello GPU 0.5.0 renderer. A local shear tucks the shadow under the paper as it recedes from the fold. Its extent and softness follow the visible fold and rotate with the sheet. The shadow has no document or hit geometry.

The offscreen Metal test check_note_corner_shadow compares the canvas with and without notes at 18% and 100% zoom at 1× and 2× display scale. It checks the falloff, the clear opposite corner and a rotated edge. The effect is specific to the macOS painter.

### Connector ends

On 21 December 2026 Nick reported stroke showing through connector ends in Aven 9e239540 with Canvas 2586815. The Aven screenshot codex-clipboard-f59cbf37-ad07-47e6-bbb2-72c1138ae729.png shows a blunt section between an arrow and an ellipse. The [painter](render/src/link_paint.rs) drew to the socket beneath the head. It now shortens just the shaft along the original segments using Kurbo 0.13.2. Each [marker](render/src/links.rs) faces from its join to the socket. Dots stand clear of the marker and translucent overlaps composite once. If the two insets consume the whole path only the markers remain. [Automatic outside bends](render/src/routing.rs) reserve space for the widest inset and the turn.

The [Metal checks](render/src/native.rs) check_arrow_at_ellipse and check_connector_caps cover both routing modes, the two ends of each marker type, translucent joins and dot separation. Offscreen review also covered dashed curves. The web target was compile checked only.

### Dragging a copy

On 21 December 2026 Nick requested Alt-drag duplication of Folio objects. Aven ac457605 and Canvas 6939fd6 previously moved the originals. The [selection code](render/src/selection.rs) now switches a pending object move to fresh IDs in paint order. It copies each fully selected group and each connection with both ends in the selection. Media references share a source and keep independent transforms. [Session](render/src/folio.rs) keeps saved bytes and history unchanged during the preview. Canceling or returning to the starting location restores the original selection. A moved copy commits as one edit.

Selection tests cover independent artwork, mixed selections, group and connection mapping, grid snapping, cancellation, undo, redo and reopening. The [Metal check](render/src/native.rs) check_copy_preview_keeps_original checks both notes during the drag and compares the restored frame with the original. Host input and live provider playback are outside the engine tests.

### Browser drops

On 21 December 2026 Nick requested dragging images and links from an Aven split into a Folio with a cached view of the source page. Aven 0f3213a3 and Canvas 060bc2d supported media insertion near the viewport center. The host now converts the pointer to document coordinates through [the macOS bridge](render/src/native.rs) before fetching anything. The [Folio session](render/src/folio.rs) places the item there in one undoable edit, respecting snapping. A [page](render/src/media.rs) uses a local UUID with the foliolink extension. The host owns the URL, bytes, viewport image and offline rendering. The engine receives the same texture interface as other local media.

The dropped_page_stays_at_world_position_and_reopens test covers panning during a download, save, reopen, undo and rejection of invalid file references. Browser capture and storage are checked separately in Aven.

### Clipboard text in a Folio

On 21 December 2026 Nick requested canvas paste with no selection, including link previews. In Aven d7c58486 and Canvas 7835ffd text creation and typing used separate commands. The [Folio session](render/src/folio.rs) now inserts plain clipboard text using the current text defaults as one centered, undoable edit. The [macOS event bridge](render/src/native.rs) supplies UTF-8. Clipboard access, link classification and preview loading stay with the host. The paste_text_is_one_edit_and_preserves_selection test checks blank input, Unicode, an existing selection, reopening, undo and redo.

### Individual media transforms

On 21 December 2026 Nick requested the same inline handles for images, links and media as for shapes. In Aven 600eeb85 and Canvas 587ca40 group transforms included media, while a single media selection lacked these gestures. The [transform code](render/src/transform.rs) uses the same pointer and modifier handling for media, rounding dimensions before resolving the fixed anchor. [Selection](render/src/selection.rs) and [Folio storage](render/src/folio.rs) preserve matching integer dimensions in the drawing and media record. The [bridge](render/src/native.rs) exposes the live angle and frame to host players. The [scene](render/src/scene.rs) checks the transformed bounds for overlap.

Tests cover each media kind, all eight handle targets, centered proportional resizing, rotation, cancellation, undo, reopening, local axes and maximum dimensions. The Metal image test samples a live rotation and its cancellation separately from crop and quarter-turn edits.

### Path selection, text frames and proportional previews

On 22 December 2026 Nick reported stretched previews, missing text resize handles and rectangular stroke selections in Aven 25e8eb8e with Canvas 980f333. The existing freehand samples are local to an object. [Transforms](render/src/transform.rs) use the first and last samples as anchors, using the farthest sample for a near-closed loop. A similarity transform preserves the path and [selection](render/src/selection.rs) supplies the same local sample scaling used by group edits. [Metal painting](render/src/native.rs) and [connector painting](render/src/link_paint.rs) share the halo and circular handles. Text uses the existing shape handles, [wrapping](render/src/style.rs) and [constrained frame](render/src/folio.rs) behavior. The [media transform](render/src/media.rs) fits the oriented crop over the frame by a uniform scale about its center. The original texture, crop and document format remain unchanged.

The macOS workspace tests include live grips, modifier changes, cancellation, reopen, undo, rotated crops and a Metal pixel comparison of selected ink to unselected ink. The Folio renderer also passed a wasm32 compilation check. These interactions have no web host binding yet.

### Inline text parity

On 22 December 2026 Nick reported movement and different font rendering on entering text editing in Aven b0c27b16 and Canvas 4898fbfb. His screen recording from 04.01.02 showed a centered diamond label shifting and changing weight. The macOS renderer previously suppressed the label during editing.

[Metal drawing](render/src/native.rs) now uses the same glyph runs, clipping, transforms and alignment in both modes. [Inline geometry](render/src/inline.rs) derives caret positions, marked ranges, hit testing and selection rectangles from that Parley layout. AppKit exchanges UTF-16 offsets with the engine. Only marked input temporarily overrides the displayed string. Layout, selection, composition and overflow scrolling are session state outside document history.

The Metal tests compare the rendered frames before, during and after editing for shape labels, notes and plain text. They include rotated and clipped content, several zoom levels and both display scales. The layout test checks UTF-16 offsets and caret hit testing. WebAssembly compilation checks the shared code, without exercising browser input.

## Character formatting

On 22 December 2026 Nick requested selection formatting and more font choices. Aven 8aa5089c and Canvas deecc104 applied a single style across each text object, note or shape label. Font families were checked locally with AppKit for combined bold and italic support. No font assets are bundled.

[Character ranges](render/src/rich_text.rs) use ordered exclusive UTF-8 ends with complete coverage. The inline client exchanges UTF-16 offsets. Selecting text limits character changes to that span. Paragraph alignment and object appearance retain their original scope. Uniform text uses the base style. [Page version 3](render/src/folio.rs) is required for mixed runs or additional families. Previous builds cannot read those pages. Older uniform pages retain their original format rules. Selection, composition and previews remain transient.

[Parley layout](render/src/style.rs) maps each run to the corresponding font and brush. [Metal](render/src/native.rs) uses each glyph run for ink and decorations in both modes. The same history stores inline replacements and formatting. Regression tests exercise overlapping styles, Unicode replacement, malformed boundaries, constrained shapes, history, duplication, reopening and pixel equality across edit transitions. Browser interaction and font availability on other systems remain unverified.

## Media providers

Use `canvas_engine::provider::link` for a pasted or dropped link. For an existing document use `player` with the saved kind and source. A stored link must exactly match the provider and its canonical HTTPS URL. Failure leaves the media record available for a fallback card. The archive reader still checks portable data and allowed hosts independently.

The native `aven_folio_provider` adapter accepts UTF-8 source and kind buffers. An empty kind selects paste normalization. The result is UTF-8 JSON in the caller's buffer, with zero bytes returned on failure. The Wasm viewer uses `media_player(kind, source)` for stored links. Its result is the same JSON or undefined. Hosts own navigation, sandbox settings, loading, dismissal and playback.

QUI-298, 26 December 2026. The first-party inputs were Aven 8e3bf22a FolioMedia and Aven Web 6153f25 players.ts. Both clients now require two ASCII letters for the Apple Music storefront, a supported lowercase category, at most one title segment and a final identifier. The native and web fixtures cover these rules. The shared parser uses percent-encoding 2.3.2 (MIT or Apache-2.0), already present in the native lockfile. See engine/tests/providers.rs for synthetic examples.
