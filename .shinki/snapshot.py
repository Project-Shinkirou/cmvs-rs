"""Exact release allocation for the reviewed cmvs-rs fork snapshot."""
import json
from pathlib import Path
import sys
import tomllib

SOURCE = "https://github.com/Shizuku-in/cmvs-rs"
SHA = "7887d98425ad15e22f993111d293fbc7a41ab54c"
TAG = "snapshot-7887d98425ad-shinki-6"


def check(repo, tag, record, root):
    expected = dict(adapter_branch="shinki", release_sequence=6,
                    upstream_identity=dict(repo=SOURCE, ref_kind="branch", ref_name="main", commit=SHA))
    if (repo != "Project-Shinkirou/cmvs-rs" or tag != TAG or record != expected
            or type(record["release_sequence"]) is not int):
        raise ValueError("unallocated fork snapshot")
    for path, keys in (("Cargo.toml", {"cmvs-native", "cmvs-host"}),
                       ("crates/shinki-emu-cmvs-rs/Cargo.toml", {"cmvs-core", "cmvs-desktop", "cmvs-audio"})):
        manifest = tomllib.loads((root / path).read_text("utf8"))
        deps = manifest.get("workspace", manifest)["dependencies"]
        for key in keys:
            dep = deps[key]
            if dep.get("git") != SOURCE or dep.get("rev") != SHA:
                raise ValueError("unreviewed dependency " + key)
    packages = tomllib.loads((root / "Cargo.lock").read_text("utf8"))["package"]
    pins = {p["source"] for p in packages if p.get("source", "").startswith("git+" + SOURCE)}
    if pins != {f"git+{SOURCE}?rev={SHA}#{SHA}"}:
        raise ValueError("wrong locked upstream")


if __name__ == "__main__":
    check(sys.argv[1], sys.argv[2], json.loads(Path(sys.argv[3]).read_bytes()), Path("."))
