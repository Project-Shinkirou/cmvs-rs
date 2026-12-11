use shinki_emu_build::{BuildAsset, CoreBuildManifest, write_core_build_manifest};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-env-changed=TARGET");
    println!("cargo:rerun-if-changed=src");
    let target = std::env::var("TARGET")?;
    if !matches!(
        target.as_str(),
        "x86_64-pc-windows-msvc"
            | "x86_64-unknown-linux-gnu"
            | "x86_64-apple-darwin"
            | "aarch64-apple-darwin"
    ) {
        return Err("cmvs-rs adapter requires the desktop host; mobile lifecycle/audio/static embedding is not integrated".into());
    }
    let root = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").ok_or("CARGO_MANIFEST_DIR")?,
    )
    .join("../..")
    .canonicalize()?;
    let mut manifest = CoreBuildManifest::new("cmvs-rs", "rust-cdylib")?;
    for file in [
        "LICENSE-MIT",
        "LICENSE-APACHE",
        "THIRD_PARTY_NOTICES.txt",
        "MODIFICATIONS.md",
    ] {
        println!("cargo:rerun-if-changed={}", root.join(file).display());
        manifest.licenses.push(BuildAsset {
            source: root.join(file),
            dest: format!("licenses/cmvs-rs/{file}"),
        });
    }
    write_core_build_manifest(&manifest)?;
    Ok(())
}
