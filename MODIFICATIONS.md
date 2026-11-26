# ShinkiEMU adapter modifications

Upstream: https://github.com/Shizuku-in/cmvs-rs

Base commit: b9fed68ba05f80444338331bb3999f14c8f4f976 (main).

The Project-Shinkirou fork adds `crates/shinki-emu-cmvs-rs`, a C ABI v3 host adapter. It runs the upstream `Startup` on a joinable worker, forwards input through the upstream desktop input adapter, uses the upstream CPU/font/movie renderers and native audio backend, and publishes immutable CPU frame leases. Dynamic symbol export is feature-gated; static callers use the Rust-path query.

The desktop library exposes its existing encoding selector, movie-canvas compositor and UTC save-label clock for host reuse. Their implementations, the VM, scene composition, format decoders, audio and save algorithms are unchanged.

The profile registry backports akitaSummer's verified Amatsutsumi 1.03 startup hash from upstream `a190de59991399b1c412bedbf62e355e8a9d7743` and shared save identity from `e8f20d83b42ac854e68372a8e2a54f86b184cb33`. Both variants retain the exact script archive, executable checks and original game ID.

Optional `user-data-dir` is passed directly to upstream `Startup::set_user_data_directory`; the empty default does not redirect saves. No save/key/config paths or formats are changed. Probe checks the PS2A startup format without a title list; upstream profile identification keeps its existing compatibility boundary.

The ABI adapter translates only upstream `SelectionError::UnknownGame` and `SelectionError::UnknownBinary` to `NO_MATCH`, retaining their original messages and rejection checks. I/O, missing-resource and format/decode errors remain failures. A synthetic regression exercises real probe/open rejection, null session ownership, unchanged saves and the distinct missing-resource error path without commercial game data.

The adapter publishes complete opaque RGBA8 canvases. Scene and font frames already composite over the upstream opaque clear color. The adapter composites exact-size movies over black before publishing, as the desktop presentation does; resized movies already use the upstream opaque, letterboxed canvas.

C ABI v3 cannot express custom cursor shapes, display enumeration/selection or host aspect/filter policy. Cosmetic cursor shape requests retain the Host default cursor with a one-time diagnostic. Other unavailable operations fail explicitly with UNSUPPORTED. Font selection uses the Host text-input modal and the upstream font-family resolver, never a native adapter-owned window.

Corresponding source is published at https://github.com/Project-Shinkirou/cmvs-rs on branch `shinki`, and included in ShinkiEMU source bundles. The upstream LICENSE-MIT, LICENSE-APACHE and THIRD_PARTY_NOTICES.txt are retained unchanged and accompany the adapter.
