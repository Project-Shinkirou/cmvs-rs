#!/usr/bin/env python3
"""Test the adapter and record its locked Cargo cdylib build."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = "crates/shinki-emu-cmvs-rs/Cargo.toml"
PACKAGE = "shinki-emu-cmvs-rs"
PLUGIN = "cmvs-rs"
FEATURE = "dynamic-plugin-export"
TARGETS = {
    "x86_64-pc-windows-msvc": "standalone",
    "x86_64-unknown-linux-gnu": "standalone",
    "aarch64-apple-darwin": "standalone",
    "x86_64-apple-darwin": "standalone",
}



def run(*args, **kwargs):
    return subprocess.run(args, cwd=ROOT, check=True, **kwargs)


def export_for_closure(env, name):
    if path := env.get("GITHUB_ENV"):
        with Path(path).open("a", encoding="utf-8") as stream:
            print(f"{name}={env[name]}", file=stream)


def setup_host(host, env):
    if host == "x86_64-pc-windows-msvc":
        if env.get("VSCMD_ARG_TGT_ARCH") != "x64":
            vswhere = Path(env["PROGRAMFILES(X86)"]) / "Microsoft Visual Studio/Installer/vswhere.exe"
            install = run(
                str(vswhere), "-latest", "-products", "*", "-requires",
                "Microsoft.VisualStudio.Component.VC.Tools.x86.x64", "-property", "installationPath",
                capture_output=True, text=True, env=env,
            ).stdout.strip()
            if not install:
                raise RuntimeError("Visual Studio x64 C++ build tools are required")
            vcvars = Path(install) / "VC/Auxiliary/Build/vcvars64.bat"
            shell = env["COMSPEC"]
            # cmd.exe needs native quoting, not the C argv quoting used for a list.
            settings = subprocess.check_output(
                f'"{shell}" /d /s /c ""{vcvars}" >nul && set"',
                executable=shell, text=True, cwd=ROOT, env=env,
            )
            for line in settings.splitlines():
                if "=" in line and not line.startswith("="):
                    key, value = line.split("=", 1)
                    env[key.upper()] = value
        redist = env.pop("VCTOOLSREDISTDIR", None) or env.get("VCToolsRedistDir")
        if not redist or not (Path(redist) / "x64").is_dir():
            raise RuntimeError("Visual Studio x64 redistributables are required")
        env["VCToolsRedistDir"] = redist
        export_for_closure(env, "VCToolsRedistDir")
    elif host == "x86_64-unknown-linux-gnu" and env.get("GITHUB_ACTIONS") == "true":
        run("sudo", "apt-get", "update", env=env)
        run("sudo", "apt-get", "install", "-y", "pkg-config", "libasound2-dev",
            "libfontconfig-dev", "libxkbcommon-dev", "libwayland-dev", env=env)
    elif host.endswith("-apple-darwin"):
        env["MACOSX_DEPLOYMENT_TARGET"] = "13.0"


def verify_report(path, target):
    library = None
    reports = {}
    finished = False
    extension = ".dll" if target.endswith("windows-msvc") else ".dylib" if "-apple-" in target else ".so"
    with path.open(encoding="utf-8") as stream:
        for line in stream:
            message = json.loads(line)
            if finished:
                raise RuntimeError("Unexpected Cargo message after build-finished")
            match message.get("reason"):
                case "build-script-executed":
                    reports[message["package_id"]] = Path(message["out_dir"]) / "core-build.json"
                case "compiler-artifact" if "cdylib" in message["target"]["crate_types"]:
                    if Path(message["manifest_path"]).resolve() == ROOT / MANIFEST:
                        images = [Path(name) for name in message["filenames"] if Path(name).suffix == extension]
                        if library is not None or len(images) != 1 or not images[0].is_file():
                            raise RuntimeError("Expected exactly one adapter cdylib in the Cargo report")
                        library = message["package_id"], images[0]
                case "build-finished":
                    finished = message["success"]
    if not finished or library is None:
        raise RuntimeError("No successful Cargo build of the adapter cdylib")
    report = json.loads(reports[library[0]].read_text(encoding="utf-8"))
    if (report["plugin_id"], report["target"], report["artifact_kind"]) != (PLUGIN, target, "rust-cdylib"):
        raise RuntimeError("Core build report does not match the requested release adapter")
    return library[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", required=True, choices=TARGETS)
    parser.add_argument("--mode", required=True, choices=sorted(set(TARGETS.values())))
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    target = args.target
    if args.mode != TARGETS[target]:
        parser.error(f"{target} requires {TARGETS[target]} mode")
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    messages = out / "cargo.jsonl"
    partial = out / "cargo.jsonl.partial"
    messages.unlink(missing_ok=True)
    partial.unlink(missing_ok=True)

    env = os.environ.copy()
    host = run("rustc", "--print", "host-tuple", capture_output=True, text=True, env=env).stdout.strip()
    expected_host = target
    if host != expected_host:
        parser.error(f"{target} requires a {expected_host} runner, found {host}")
    setup_host(host, env)
    env.setdefault("CARGO_TARGET_DIR", str(out.parent / "cargo-target"))
    env.setdefault("SHINKI_EMU_WORK_ROOT", str(out.parent / "native-work"))
    flags = ["--manifest-path", MANIFEST, "--locked", "--release", "--lib", "-p", PACKAGE,
             "--no-default-features", "--features", FEATURE]
    print(f"Running {PACKAGE} tests on {host}", flush=True)
    run("cargo", "test", *flags, "--target", host, env=env)

    target_env = env.copy()
    run("rustup", "target", "add", target, env=env)
    print(f"Building {PACKAGE} for {target} ({args.mode})", flush=True)
    with partial.open("wb") as stream:
        build = subprocess.run(
            ("cargo", "build", *flags, "--target", target, "--message-format=json"),
            env=target_env, cwd=ROOT, stdout=stream,
        )
    if build.returncode:
        with partial.open(encoding="utf-8") as stream:
            for line in stream:
                if rendered := json.loads(line).get("message", {}).get("rendered"):
                    print(rendered, file=sys.stderr, end="")
        build.check_returncode()
    image = verify_report(partial, target)
    partial.replace(messages)
    summary = f"{PACKAGE}: tests passed on {host}; release {image.name} built for {target} ({args.mode})."
    print(summary)
    if path := env.get("GITHUB_STEP_SUMMARY"):
        with Path(path).open("a", encoding="utf-8") as stream:
            print(summary, file=stream)


if __name__ == "__main__":
    main()
