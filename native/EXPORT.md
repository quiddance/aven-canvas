# Native Folio export

Use `canvas_render_native::export` with a committed page snapshot. The Rust library owns validation, packaging, layout and encoding. File panels, atomic writes, cancellation UI and private Library import belong to the native host in QUI-205. These APIs do not register a drawing or perform I/O on the user's files.

## Portable file v1

`pack(title, page, resolve)` returns bytes and the sorted list of missing local sources. It requests each referenced local asset once. Return `Ok(None)` only for missing originals, and propagate cancellation or read failures. A missing source retains its frame and can be reported before writing. Only pass originals from the drawing's media directory. Enforce file size limits before reading and refuse symbolic links or paths outside the directory.

`unpack(bytes)` validates the entire package in memory and returns the title, normalized page and a source-to-asset map. Reject files over 256 MiB before loading. An import should create a new private document with fresh Library and object identities. Preserve page-local object handles and references. Treat imported media and URLs as untrusted. Decode only supported media, reconstruct web cards through the host's typed cache adapter, and never execute an attachment or fetch a URL during import.

| Order | Encoding |
| --- | --- |
| Header | ASCII `AVENFOL` and one binary version byte, currently 1 |
| Title | UTF-8 field, at most 4,096 bytes |
| Page | Validated UTF-8 Folio page field, at most 8 MiB |
| Assets | One record per distinct local source in ascending ASCII order, derived from the page |
| Trailer | Little-endian CRC-32 of all preceding bytes, for accidental corruption detection |

A field is a little-endian unsigned 32-bit byte length and that many bytes. A missing record is one empty field. An image, audio or video record is one nonempty original field up to 128 MiB. A web card record contains a nonempty HTTP(S) URL field up to 4,096 bytes, a UTF-8 summary field up to 16 KiB and a preview field up to 12 MiB. Empty summary and preview fields indicate absence. The total limit includes framing and trailer.

The page contains UUID-based relative asset names and provider references. No additional filenames, local directory, remote checkpoint, sharing state, actor, grant, account, key, cached HTTP response, editor history or orphan media is collected. The file is unencrypted. User content includes notes, titles, full link destinations, previews and original file metadata. Anyone with a copy can read that data. A checksum does not authenticate the sender.

## Static images

`render(page, format, resolve)` accepts `Format::Png` or `Format::Pdf`. Return premultiplied RGBA8 sRGB buffers in the same row order as the native editor for images and cached page posters. The callback gets the object ID, relative source and kind. Reuse host decoding and orientation handling. Keep each dimension within 4,096 pixels and all uploaded texture bytes within 128 MiB. Missing textures get a visible placeholder and are reported by source. Local and hosted players always get an inert play symbol.

Eidos renders the full drawing at 100% geometry, including rotation, routes, markers, labels, note folds and rich text. The output uses the paper color without grid dots, empty text hints, current viewport or editor controls. The camera includes a 40-unit margin on each edge. Resolution starts at two pixels per unit, reduced uniformly to fit 4,096 pixels per side. An empty drawing returns `EmptyBoard` for static output and remains portable. PDF embeds the same opaque RGB pixels losslessly on one page at 144 pixels per inch. Text is flattened. Font availability depends on the host.

## Verification and origin

Run from the repository root with the pinned Eidos checkout alongside it.

```sh
cargo test --manifest-path native/Cargo.toml --locked --lib export::
# On a machine with an Eidos device, include the offscreen rendering check.
cargo test --manifest-path native/Cargo.toml --locked --lib export:: -- --include-ignored
```

Set `FOLIO_EXPORT_TEST_DIR` to an existing disposable folder to save all three synthetic outputs. The fixture includes a deliberately missing web card.

25 December 2026. Requirements from QUI-204 and Nick's confirmation of the three formats. Implementation uses Aven Canvas 5cf2abd page fixtures and native scene, Eidos 961a983 offscreen readback and Aven d39d951b media and web card contracts. Encoding and validation dependencies are pinned in `native/Cargo.lock`. No third-party application implementation material or user documents were used.
