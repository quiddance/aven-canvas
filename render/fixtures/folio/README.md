# Folio file compatibility

From the repository root, use the pinned Rust toolchain with its Wasm target, Node 26, and a sibling Eidos checkout for the native adapter. The tests run without a window, GPU device or network service. Install the binding generator once or set `WASM_BINDGEN` to the matching executable.

```sh
cargo install wasm-bindgen-cli --version 0.2.130 --locked --root ./target/wasm-tools
sh render/verify-pages.sh
sh verify.sh
```

The first script tests the [native file interface](../../src/page_compatibility.rs) and [Wasm viewer](../../verify-pages.mjs). Both must produce the exact checked-in UTF-8 bytes, excluding the fixture's final newline, and reopen them without further changes. The optional `page-replay` feature exposes the viewer's serialized page for this test. Build the normal read-only viewer with `viewer` alone. The second script exchanges geometry snapshots between native and Wasm.

## What a save preserves

The outer [page](../../src/folio.rs) and its nested [drawing](../../../engine/src/document.rs) have independent versions. Every supported example here uses drawing version 1. Save chooses the oldest page version that can express the content.

| Input | Expected result |
| --- | --- |
| [Legacy v1](v1-legacy.json) | [v1](v1.json) keeps the text and ID. A sticky note defaults to top alignment, opaque paper and yellow for an unrecognized fill. |
| [v2](v2.json) | Bottom alignment and the preset paper survive. A top-aligned note with a legacy font can save as v1. |
| [v3](v3.json) | Mixed runs use exclusive UTF-8 offsets 1 and 5 in `A💡`. A nonlegacy font alone also requires v3. Rectangle order 7, 2, 30, group membership, rotations, connector 51 with its bend and label, and the cropped media reference survive. |
| [Future v4](v4.json) | Reject the file. Opening supplied bytes must return failure and leave both the source bytes and existing page intact. Only explicit creation uses a null input. |

Local object handles are numeric. Aven supplies stable UUIDs separately for sharing. [checkpoint.json](checkpoint.json) represents the data field of a schema 2 checkpoint. Both builds merge independent note and position edits while keeping UUIDs, layer order, group membership and connector targets unchanged.

Keep the existing expected files fixed when adding a version. Add a new example and move the unsupported-version case forward. These are synthetic inputs. They cover the engine boundary only. The host owns disk replacement, backups, UUID assignment, and the media bytes.

## Provenance

23 December 2026, QUI-200. The requirements come from Aven's Folios 1.0 compatibility task. The examples were authored from the reader and writer at Aven Canvas `c54ef44` and the host mapping in Aven `3648291`, `FolioCheckpoint.swift` and `FolioObjectIDs.swift`. Native verification used Eidos `961a983`. No user documents or media were used.
