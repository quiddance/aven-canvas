# Folio rendering prototype

The benchmark uses the Rust [scene](src/scene.rs) and [GPU submission](src/gpu.rs) code on macOS Metal and browser WebGPU. The native editor uses [Eidos Canvas](#native-folios). [Vello GPU](https://docs.rs/vello_gpu/0.5.0/vello_gpu/) draws into a 1280 × 768 RGBA8 target through wgpu. An R-tree selects visible cards and links. Sorting restores document order. The drag preview includes the moving card and its incident links even when they cross the original viewport. A committed move updates their index entries. The six original postcard illustrations reuse vector paths. Below 14 pixels the renderer draws a colored footprint per card and keeps the links.

## Product boundary

Nick specified the following behavior on 20 December 2026. The eventual macOS sidebar media drawer has a separate **Folios** section immediately after **Spaces** and before **Archived Tabs**. The browser integration points are Aven `c62f2faf`, `LibrarySection` in `core/Sources/AvenCore/Workspace.swift` and `platforms/macos/Sources/AvenUI/LibraryView.swift`. This worktree contains the shared renderer only. The first macOS integration is on the browser branch `codex/macos-folio` based on `2346a487`.

Folios are local-first. Create, open, edit, autosave, generate thumbnails and export locally. Keep unshared documents, references, previews and assets out of browser sync and uploads, even when sync is enabled. Only explicit confirmation of sharing that particular Folio may start an upload. Opening the share sheet, cancelling it, or sharing another Folio must leave the local document untouched. Test those cases with two local documents, inspection of the upload queue and a recording transport before enabling the service.

The [local preview](preview.html) opens a generated fixture. Drag a card or Shift-drag the canvas, scroll to zoom, use the arrow keys to pan and press Escape to cancel a drag. **Fit all** shows every card. **Reset view** resets the camera and preserves edits. Reloading resets this session-only demo. It has no storage provider, sharing backend or creation flow. The packaged file embeds WASM, blocks connections and requires WebGPU and WASM SIMD. [The smoke test](check-preview.mjs) checks the local file, drag, overview, reset, zoom, keyboard pan and absence of HTTP requests.

## Reproduce

From the repository root, use the pinned Rust 1.96 toolchain, Node 26 and Playwright 1.65 with Chromium available to Node. Set `NODE_PATH` to a local node_modules folder if needed. Install the matching binding generator once. The native binary needs a Mac with Metal access.

```sh
cargo install wasm-bindgen-cli --version 0.2.130 --locked --root ./target/wasm-tools
sh render/build.sh
node render/check-preview.mjs
node render/benchmark.mjs
```

Open `target/folio-preview.html` locally. After building, `render/preview.html` also forwards to this file. Use the standalone file when copying the demo to another folder.

The [runner](benchmark.mjs) writes timings, summary, raw readbacks and PNGs under `target/render-results`. Only the synthetic fixture enters the browser. Playwright intercepts the test origin and supplies the compiled JS and WASM from disk. Each row of the sample arrays contains card count, link count and three cumulative elapsed times in milliseconds through scene construction, queue submission and queue completion. Scene construction includes input processing. The final texture readback and PNG encoding occur outside the timings.

## Native Folios

Native hosts supply the window lifetime, view scale, input and decoded assets. The [native adapter](src/native.rs) converts the document, camera, typography and interaction overlays into a single Eidos scene. Eidos owns the adapter, frame acquisition, texture bindings, resize and submission. The web viewer and headless model have no Eidos dependency. The two manifests produce distinct archive names so building the benchmark cannot replace the editor ABI.

The macOS host builds [the native package](../native/Cargo.toml) with a sibling Eidos checkout and links the release static library through the C interface in Aven's `platforms/macos/Sources/CAvenFolio/Folio.h`. Keep this checkout beside Aven or set `AVEN_CANVAS_PATH` to its absolute path. Keep the host header and [ABI](src/native.rs) together when changing the interface.

```sh
cargo test --locked --workspace --features folio
cargo test --locked --manifest-path native/Cargo.toml --target-dir target
cargo test --locked --manifest-path native/Cargo.toml --target-dir target check_metal_note_pixels -- --ignored
cargo clippy --locked --workspace --all-targets --features folio -- -D warnings
```

[Session](src/folio.rs) starts empty. Its versioned local payload embeds the validated drawing and note text keyed by card ID. The host owns titles and atomic writes. Selection, camera, drag previews and up to 64 undo steps are transient. A structural edit rebuilds the index. Gestures reuse the index. A host view owns a Metal surface sized in backing pixels. Note layout uses Parley with system fonts and Vello glyph runs. The offline WASM fixture remains separate from local document creation and storage. The engine replay corpus covers shared drawing operations only. It does not test web note layout or the native Folio envelope.

Implementation provenance, 20–21 December 2026. Nick requested creation, editing and local saves from the Aven macOS Library with promotion and split presentation. Implementation builds on Aven Services `a244541`, the pre-existing canvas prototype, the public APIs in wgpu 30.0.2, Vello GPU 0.5.0, Glifo 0.6.0 and Parley 0.14.0 as pinned in Cargo.lock, and the AppKit host. The Metal pixel test requires a local GPU. This is a development build. Dependency notices and release review remain open.

## Measurements on 20 December 2026

The [per-trial measurements](measurements.json) include scene and submission costs, completion percentiles and final-frame pixel differences. The timings below pool the three raw sample files before computing percentiles.

Apple M5 Max with 40 GPU cores, macOS 26.5, ARM64 native release and WASM SIMD128 in headless Chromium 158.0.8127.18, Apple Metal hardware adapter. Three trials per platform, 20 warmups and 120 samples per workload per trial. The table uses nearest-rank percentiles pooled across 360 samples per cell. Times are milliseconds from processing a [trace step](src/bench.rs) through GPU queue completion, with one frame in flight. The count in each row is the number of cards. There is also one connector per pair.

| Workload | Mac p50 | Mac p95 | Mac p99 | Web p50 | Web p95 | Web p99 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Pan 1,000 | 0.948 | 1.443 | 1.779 | 1.510 | 2.220 | 2.845 |
| Pan 10,000 | 0.939 | 1.530 | 1.712 | 1.475 | 2.170 | 2.505 |
| Zoom 10,000 | 0.808 | 2.240 | 2.785 | 1.190 | 2.935 | 3.955 |
| Drag 1,000 | 0.915 | 1.501 | 2.240 | 1.410 | 2.130 | 2.740 |
| Drag 10,000 | 0.960 | 1.473 | 1.705 | 1.435 | 2.120 | 2.400 |
| Fit 10,000 and pan | 2.361 | 3.242 | 4.525 | 4.270 | 5.020 | 5.445 |

Both pan traces submitted 160–187 cards. Drag submitted 176. Zoom ranged from 714 to 40. Overview submitted 10,000 simplified cards and 5,000 links. All 4,320 timed samples completed within 8.33 ms in these trials. This measures serialized offscreen work including callback and scheduling latency. It excludes OS input delivery, composition, display refresh, cold start and document loading. It cannot establish sustained 120 Hz.

Per-frame visible counts matched. The six final-frame comparisons repeated across all trials. Zoom and overview were pixel-identical. Pan differed at one and two pixels respectively, and both drags at 58 out of 983,040 pixels. The maximum absolute difference was one 8-bit channel level. This is a separate check from exact document replay. The runner rejects missing coverage, non-opaque browser output, a mean absolute error of 0.1 or more, or differences at 1% or more of the pixels.

A preliminary scalar WASM run measured 4.76 ms p95 for the 10,000-card pan. Enabling SIMD128 reduced the scene-construction portion from 2.625 ms to 0.860 ms p95 in the pooled trials. These exploratory numbers favor keeping SIMD enabled for the next test. They do not cover browser fallback, lower-end devices, real photos, text shaping, accessibility or power usage. The current renderer rebuilds the visible scene each frame, and snap search still scans rectangles.

## Provenance

The implementation follows the user's Folio rendering and local-first requirements, Aven Services canvas engine `a83ae80` and the 20 December architecture decision. The test harness uses the published Vello GPU 0.5.0 headless example and wgpu 30.0.2 public APIs for texture setup, submission and readback. [Cargo.lock](../Cargo.lock) pins the dependencies. All benchmark images are generated by the Rust fixture. Distribution and third-party notices require separate review.

## Drawing tools on macOS

The [session](src/folio.rs) stores the original rectangles, links and note strings. An optional map of [marks](src/marks.rs) gives an object its text, shape, pen path or arrow appearance. Empty maps are omitted so drawings with only notes and cards retain their original encoding. A reader that predates marks will reject a file that contains them. The newer reader validates references, path lengths and local sample bounds before opening.

The native event range 17–24 starts a preview for a note, card, text, rectangle, ellipse, diamond, pen or arrow. Move updates the preview, commit creates one undo entry and cancel drops it. Paths use coordinates relative to their bounding box. A stroke accepts up to 32,768 samples. Ellipse, diamond, arrow and stroke picking use their geometry. Connectors attach at the side midpoints of object bounds.

Grid spacing starts at 24 document units and doubles while adjacent dots would be less than 14 logical points apart. The origin stays fixed while zooming. Event 16 enables or disables grid snapping. Enabled snapping takes precedence over object alignment. Freehand samples keep their drawn coordinates. Snapping, the active tool, camera, preview and history are local session state. The host supplies the usable viewport for fit and the full physical surface for drawing.

On 21 December 2026 the Aven floating palette and canvas requirements informed this implementation. The native checks exercise document round trips, pointer anchoring, negative coordinates, reverse drags, undo and precise hits. Two optional Metal tests read back generated pixels including the four corners of a grid cell. Run them with the following command.

```sh
cargo test --locked --manifest-path native/Cargo.toml --target-dir target check_metal -- --ignored
```

The shared replay now compares 550 steps including grid drag previews in Node and Chromium. The web demo still uses the synthetic card scene. Its rendering checks do not verify web editing for the newer tools.

## Inline text and object styles

The 21 December 2026 Aven requirements for direct canvas input and per-tool styling inform [styles](src/style.rs), [painting and picking](src/marks.rs), [session history](src/folio.rs), [document resizing](../engine/src/document.rs) and the [macOS adapter](src/native.rs). Each optional `styles` entry addresses an existing note or mark. Colors are 24-bit sRGB, opacities are integer percentages, and dimensions are in document units. Font choices are logical identifiers with a local family mapping. Whole-object styles survive undo, redo and reopening. Changing tool defaults only affects future placements in this session. Unstyled files omit the map. Older readers reject files with the map.

Event 25 takes a validated JSON style. For selection edits x is zero and y is the expected selected ID, protecting against stale callbacks. For defaults x is the placement event number. Event 26 sets the inline editing flag through z. While active, the scene omits that object's glyphs and `aven_folio_text_frame` returns its logical viewport x, y, width, height and scale. The native input client owns composition and selection. Both paths inset text by 14 units and use 1.3 times the font size for line height. Text bounds grow for larger type and explicit newlines in the same edit. Wrapped overflow can still be clipped on the rendered page.

Session tests exercise validation, old drawings, history, sizing and persistence. The optional third Metal test checks alignment, glyph suppression, translucent strokes and rounded fills. Native and Wasm replay covers shared geometry, not native typography or the input client.

### Live font size

Nick’s 21 December 2026 request for live font sizing informed the transient text preview in [the session](src/folio.rs), [scene](src/scene.rs) and [native adapter](src/native.rs). Event 27 takes the expected selected object ID in y and a whole number of points in z. Zero clears the preview. The preview overrides the displayed style, text frame and painted bounds, always starting from the committed object. It leaves the stored page, attached connector geometry and undo history unchanged. The host commits the chosen size through event 25. Session checks exercise bounds, cancellation, stale IDs and undo. Metal readback verifies that a larger size repaints text and clearing the preview restores the original pixels.

### Live color and opacity

The 21 December 2026 Aven custom color picker request informed the general style preview in [the session](src/folio.rs) and [native adapter](src/native.rs). Event 28 uses the selected object ID in y, zero in x and the same validated style payload as event 25. An empty payload clears that object's preview. The original drawing, tool defaults and history stay unchanged until event 25 commits the color and opacity together. Color-only previews reuse existing geometry. The selected style in the status response follows the preview so an inline text client can match the canvas. Session tests cover invalid input, stale targets and an undo round trip. Metal readback verifies changed fill pixels and exact restoration on cancel.

## Media on local Folios

Nick’s 21 December 2026 requirements for images, editable crop, size and rotation, local audio and video and linked players informed [media metadata and painting](src/media.rs), [document history](src/folio.rs), [texture ownership](src/gpu.rs) and the [macOS adapter](src/native.rs). Implementation uses the public texture binding and paint transform APIs of Vello GPU 0.5 and wgpu 30 under the workspace lockfile. No remote player or local file access runs in the renderer.

The optional media map keys objects by rectangle ID. Source identifiers for imports use a UUID and file extension. Linked players carry an HTTPS URL. Each host validates the service, destination and local storage boundary before loading. Event 29 accepts validated JSON and places an object at the viewport center with y equal to zero. A nonzero y identifies the selected image for an edit and must match its original source. The size is in document units. Rotation counts clockwise quarter turns. Horizontal reflection follows rotation. Crop is a normalized top-left rectangle on that oriented image. Applying an edit records one history entry. Restoring history needs no original-file mutation. Old drawings omit this map and older readers reject drawings that use it.

The macOS host supplies premultiplied RGBA8 via `aven_folio_image` per surface and object. A zero length releases a binding. Images and poster frames share scene ordering, object dragging, selection and camera math with other artwork. Media bytes never enter history or status. Host playback starts separately on request. Session tests verify crop validation, source constraints, deletion, undo and reopening. The Metal test reads back distinct texture colors through resize, rotation and crop. Wasm compilation and native replay still check the general renderer and geometry only. Media editing and playback are currently wired on macOS.
