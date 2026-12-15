# wechat-media

Image inspection and decoding support shared by `wechat-protocol` and
`wechat-profile`. It identifies supported image formats, checks their dimensions
and handles supported WeChat image containers.

This supporting crate follows the same release version as those libraries.
It does not download attachments, enqueue transfers or manage message delivery.
Some decoding paths need FFmpeg on `PATH`. On `wasm32-unknown-unknown`, standard
image inspection, PNG/JPEG/GIF/WebP handling and WXGF container reading stay
available while native FFmpeg previews and filesystem archive/export helpers are
omitted automatically.

WXGF is read the way the official client reads it (container versions 0 to 5).
`inspect_image` checks a WXGF image's header; `wxgf_preview` and
`wxgf_hevc_still` read its frame records and return the first frame, the latter
as HEVC parameter sets and slices for a platform decoder. They refuse grid-tiled
and VVC images with `wxgf_unsupported`; transparency is not applied.

`prepare_sticker` validates image/GIF/MOV/MP4 input and produces a GIF plus still
and sampled-frame previews. Fit and trim are caller choices; compliant GIFs retain
their original bytes and loop metadata. `prepare_sticker_file_keeping_png` keeps a
static PNG a PNG so its partial transparency survives: it removes metadata chunks,
encodes again after a resize and falls back to GIF only above 1 MiB. Read
`inspection.content_type` to choose the output extension.

`decode_sticker_archive` validates a
selected pack's archive against supplied content identities. Caller-side
`export_sticker_pack` writes numbered GIFs and a checksum index with partial
outcomes and verified resumption. These functions do not establish membership.

See the [Rust libraries reference](https://thisnick.github.io/agent-wechat/api/rust/)
for dependencies, compatibility and examples.
