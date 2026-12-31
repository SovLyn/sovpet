# SPDX-License-Identifier: LicenseRef-MITNC-1.1
# Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

"""Build the Windows portable package locally or in Actions. Never publish it."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import tomllib
from zipfile import ZIP_DEFLATED, ZipFile

ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / "target" / "dist"
HOST = "x86_64-pc-windows-msvc"
# These are individual source files, not directories or globs. Never copy the
# executable's neighbours (especially default-skin) or local application data.
FILES = {
    "LICENSE": ROOT / "LICENSE",
    "README.txt": ROOT / "docs/portable.txt",
    "assets/snowcap/skin.toml": ROOT / "assets/snowcap/skin.toml",
    "assets/snowcap/idle.png": ROOT / "assets/snowcap/idle.png",
}


def version_tag(requested):
    with (ROOT / "Cargo.toml").open("rb") as manifest:
        version = tomllib.load(manifest)["package"]["version"]
    tag = f"v{version}"
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag):
        raise SystemExit("Portable releases require a stable X.Y.Z package version")
    if requested and requested != tag:
        raise SystemExit(f"Release tag does not match Cargo.toml (expected {tag})")
    for path in FILES.values():
        if not path.is_file() or path.is_symlink():
            raise SystemExit(f"Missing or linked package input: {path.name}")
    return tag


def build():
    # Cargo's artifact messages identify the actual executable and dependency
    # versions, even when CARGO_TARGET_DIR is set. Do not take a stale local EXE.
    host = subprocess.check_output(["rustc", "-vV"], text=True, cwd=ROOT)
    if f"host: {HOST}" not in host.splitlines():
        raise SystemExit(f"Build on Windows with the {HOST} Rust toolchain")
    # Panic locations can embed the developer's Windows profile in a release
    # executable. Keep these flags and their build cache local to packaging.
    prefixes = [(Path.home(), "/build/home"), (ROOT, "/build/sovpet")]
    for var in ("CARGO_HOME", "RUSTUP_HOME"):
        if os.getenv(var):
            prefixes.append((Path(os.environ[var]).resolve(), f"/build/{var.lower()}"))
    flags = [f"--remap-path-prefix={path}={alias}" for path, alias in prefixes]
    output = subprocess.check_output(
        ["cargo", "build", "--release", "--locked", "--bin", "sovpet",
         "--target-dir", "target/windows-package", "--message-format=json-render-diagnostics"],
        cwd=ROOT, env={**os.environ, "CARGO_ENCODED_RUSTFLAGS": "\x1f".join(flags)},
    )
    dependencies = set()
    executable = None
    for line in output.splitlines():
        event = json.loads(line)
        if event["reason"] != "compiler-artifact":
            continue
        if event["target"]["name"] == "sovpet" and event["executable"]:
            if event["profile"]["debug_assertions"]:
                raise SystemExit("Refusing a build with debug assertions enabled")
            executable = Path(event["executable"])
        else:
            dependencies.add(event["package_id"])
    if not executable or executable.name != "sovpet.exe":
        raise SystemExit("Cargo did not produce sovpet.exe")
    with executable.open("rb") as binary:
        binary.seek(0x3C)
        binary.seek(int.from_bytes(binary.read(4), "little"))
        if binary.read(6) != b"PE\0\0\x64\x86":
            raise SystemExit("Expected a Windows x64 executable")
    image = executable.read_bytes().lower()
    for path in (Path.home(), ROOT):
        for name in (str(path), path.as_posix()):
            if any(name.encode(codec).lower() in image for codec in ("utf-8", "utf-16-le")):
                raise SystemExit("Local profile or checkout path found in executable")
    return executable, dependencies


def notices(dependencies):
    # Include build-time crates conservatively. Registry packages without a
    # notice file still get an SPDX entry and a link for pre-publication review.
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1",
         "--filter-platform", HOST], cwd=ROOT,
    ))
    packages = {p["id"]: p for p in metadata["packages"]}
    parts = ["Third-party Rust crates (including build dependencies)\n"]
    missing = []
    for key in sorted(dependencies):
        crate = packages[key]
        if crate["source"] != "registry+https://github.com/rust-lang/crates.io-index":
            raise SystemExit(f"Review non-registry dependency: {crate['name']}")
        name, version = crate["name"], crate["version"]
        root = Path(crate["manifest_path"]).parent
        parts.append(f"\n{'=' * 72}\n{name} {version} | {crate['license'] or 'see license file'}\n"
                     f"https://crates.io/crates/{name}/{version}\n")
        files = sorted(p for p in root.iterdir() if p.is_file() and re.fullmatch(
            r"(?:licen[cs]e|unlicense|notice|copyright|copying)(?:[.-][\w.-]+)?", p.name, re.I,
        ))
        if crate["license_file"]:
            files.append(root / crate["license_file"])
        if not files:
            missing.append(f"{name} {version}")
        for path in dict.fromkeys(files):
            if not path.resolve().is_relative_to(root.resolve()):
                raise SystemExit(f"License outside registry package: {name}")
            parts.append(f"\n--- {path.name} ---\n{path.read_text(encoding='utf-8')}\n")
    if missing:
        message = "Review crates without bundled license files before publication: " + ", ".join(missing)
        print(message)
        if os.getenv("GITHUB_STEP_SUMMARY"):
            with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as summary:
                print(f"### Third-party notices\n\n{message}", file=summary)
    print(f"Collected notices for {len(dependencies)} crates")
    return "".join(parts).encode("utf-8")


def package(tag, executable, third_party):
    DIST.mkdir(parents=True, exist_ok=True)
    filename = f"Sovpet-{tag}-windows-x64.zip"
    files = {**FILES, "sovpet.exe": executable}
    with tempfile.TemporaryDirectory(dir=DIST) as staging:
        archive = Path(staging) / filename
        with ZipFile(archive, "w", compression=ZIP_DEFLATED) as out:
            for name, path in files.items():
                out.write(path, name)
            out.writestr("THIRD-PARTY-NOTICES.txt", third_party)
        with ZipFile(archive) as check:
            if check.namelist() != [*files, "THIRD-PARTY-NOTICES.txt"] or check.testzip():
                raise SystemExit("Invalid archive contents or checksum")
        with archive.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        checksum = archive.with_suffix(".zip.sha256")
        checksum.write_text(f"{digest}  {filename}\n", encoding="ascii", newline="\n")
        archive.replace(DIST / filename)
        checksum.replace(DIST / checksum.name)
    if os.getenv("GITHUB_OUTPUT"):
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
            print(f"archive={filename}", file=output)
    print(f"{digest}  target/dist/{filename}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", default="", help="Expected vX.Y.Z tag (defaults to Cargo.toml)")
    parser.add_argument("--check", action="store_true", help="Check version and inputs only")
    args = parser.parse_args()
    tag = version_tag(args.tag)
    print(f"Windows x64: {tag}", flush=True)
    if not args.check:
        executable, dependencies = build()
        package(tag, executable, notices(dependencies))


if __name__ == "__main__":
    main()
