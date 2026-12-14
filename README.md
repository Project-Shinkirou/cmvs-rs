# CMVS-rs for ShinkiEMU

This workspace contains only the ShinkiEMU ABI v3 adapter. The engine, profiles, desktop input, audio, and frame composition come from [Shizuku-in/cmvs-rs](https://github.com/Shizuku-in/cmvs-rs/tree/7887d98425ad15e22f993111d293fbc7a41ab54c). Use the upstream repository for the standalone player and its tools.

```sh
cargo test --locked --lib -p shinki-emu-cmvs-rs --features dynamic-plugin-export
cargo build --locked --release -p shinki-emu-cmvs-rs --features dynamic-plugin-export
```

For a dependency update, change the five CMVS revisions together, refresh Cargo.lock and review the upstream notices, the source attribution and the [adapter behavior](MODIFICATIONS.md). The release workflow requires separately reviewed version metadata. A branch build does not publish a release.

The development revision follows a specific main commit newer than v0.2.2. The tag workflow requires an upstream version tag. Before release, align the dependency revisions and attribution with the reviewed upstream tag.
