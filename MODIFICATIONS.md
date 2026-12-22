# ShinkiEMU adapter modifications

Upstream: https://github.com/Shizuku-in/cmvs-rs

This workspace builds the adapter against unmodified upstream commit 7887d98425ad15e22f993111d293fbc7a41ab54c. Cargo resolves all five CMVS dependencies from this single revision.

The Project-Shinkirou fork adds `crates/shinki-emu-cmvs-rs`, a C ABI v3 host adapter. It runs the upstream `Runtime` on a joinable worker, forwards input through the upstream desktop input adapter, uses the upstream CPU/font/movie renderers and native audio backend, and publishes immutable CPU frame leases. Dynamic symbol export is feature-gated; static callers use the Rust-path query.

The adapter uses upstream host bootstrap, cooperative frame driving and CPU frame composition, including deferred screenshot capture. It leaves profile identification and Amatsutsumi 1.03 recognition to upstream.

With `encoding=auto`, upstream checks `encoding.txt`, then `conversion.json`, then bounded script detection. Inconclusive detection uses Shift-JIS. An explicit encoding bypasses this preflight. An empty `font` selects an installed CJK font from known system font files, with Simplified Chinese priority for GBK and Japanese priority for Shift-JIS and UTF-8. A configured font path and collection index override selection. Systems without a supported default emit a warning and retain the fontless path.

Optional `user-data-dir` selects upstream `SaveStorage::UserDirectory`; the empty default selects read-only storage. The ABI probe checks the PS2A startup format without a title list.

The ABI adapter translates only upstream `SelectionError::UnknownGame` and `SelectionError::UnknownBinary` to `NO_MATCH`, retaining their original messages and rejection checks. I/O, missing-resource and format/decode errors remain failures. A synthetic regression exercises real probe/open rejection, null session ownership, unchanged saves and the distinct missing-resource error path without commercial game data.

The adapter publishes complete opaque RGBA8 canvases. Scene and font frames already composite over the upstream opaque clear color. The adapter composites exact-size movies over black before publishing, as the desktop presentation does; resized movies already use the upstream opaque, letterboxed canvas.

C ABI v3 cannot express custom cursor shapes, display enumeration/selection or host aspect/filter policy. Cosmetic cursor shape requests retain the Host default cursor with a one-time diagnostic. Other unavailable operations fail explicitly with UNSUPPORTED. Font selection uses the Host text-input modal and the upstream font-family resolver, never a native adapter-owned window.

Adapter source is included here. The engine sources are resolved directly from the upstream Git commit in Cargo.lock.

## Project-Shinkirou snapshot-7887d98425ad-shinki-6

This fork release uses the untagged Shizuku-in/cmvs-rs main snapshot
7887d98425ad15e22f993111d293fbc7a41ab54c. Its nearest upstream release
baseline is v0.2.2 (4f893928b0147a3424cccb299d87a56bfbf47a32), four commits earlier.
The fork tag identifies the adapter commit. Each package records that commit,
the distinct upstream revision and fork release sequence 6.
