#!/usr/bin/env python3
"""Render AUR, Homebrew, nfpm (.deb/.rpm), and Windows Scoop manifests from SHA256SUMS.txt."""

from __future__ import annotations

import argparse
import hashlib
import json
import pathlib
import re
import sys

SEMVER_RE = re.compile(r"^\d+\.\d+\.\d+$")
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")

REQUIRED_ASSETS = {
    "phaenna-linux-x86_64": "__SHA256_LINUX_X86_64__",
    "phaenna-linux-aarch64": "__SHA256_LINUX_AARCH64__",
    "phaenna-macos-aarch64": "__SHA256_MACOS_AARCH64__",
    "phaenna-macos-x86_64": "__SHA256_MACOS_X86_64__",
    "phaenna-windows-x86_64.exe": "__SHA256_WINDOWS_X86_64__",
}


def sha256_file(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def parse_checksums(path: pathlib.Path) -> dict[str, str]:
    sums: dict[str, str] = {}
    for raw_line in path.read_text(encoding="utf-8").splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split()
        if len(parts) < 2:
            continue
        digest = parts[0].lower()
        name = parts[1].lstrip("*").removeprefix("./")
        if not SHA256_RE.match(digest):
            raise ValueError(f"Invalid SHA256 digest for {name!r}: {digest!r}")
        sums[name] = digest
    missing = [asset for asset in REQUIRED_ASSETS if asset not in sums]
    if missing:
        raise ValueError(f"SHA256SUMS.txt missing required assets: {', '.join(missing)}")
    return sums


def render_template(template_path: pathlib.Path, replacements: dict[str, str]) -> str:
    text = template_path.read_text(encoding="utf-8")
    for key, val in replacements.items():
        text = text.replace(key, val)
    unreplaced = re.findall(r"__[A-Z0-9_]+__", text)
    if unreplaced:
        raise ValueError(f"{template_path.name} has unreplaced placeholders: {unreplaced}")
    return text


def render_srcinfo(version: str, subs: dict[str, str]) -> str:
    return (
        f"pkgbase = phaenna-bin\n"
        f"\tpkgdesc = High-definition terminal YouTube & YouTube Music client with SponsorBlock, Karaoke, and mpv playback\n"
        f"\tpkgver = {version}\n"
        f"\tpkgrel = 1\n"
        f"\turl = https://github.com/abdullah-binmadhi/Phaenna\n"
        f"\tarch = x86_64\n"
        f"\tarch = aarch64\n"
        f"\tlicense = MIT\n"
        f"\tdepends = mpv\n"
        f"\tdepends = yt-dlp\n"
        f"\tdepends = deno\n"
        f"\tdepends = ffmpeg\n"
        f"\tdepends = glibc\n"
        f"\toptdepends = kitty: GPU-accelerated terminal with crisp HD thumbnails\n"
        f"\toptdepends = ghostty: GPU-accelerated terminal with crisp HD thumbnails\n"
        f"\toptdepends = libva-utils: hardware video decode profile probing\n"
        f"\toptdepends = chromium: optional popup browser for Google Sign-In if no Chrome/Firefox/Brave/Zen browser is installed\n"
        f"\tprovides = phaenna\n"
        f"\tconflicts = phaenna\n"
        f"\tconflicts = phaenna-git\n"
        f"\toptions = !strip\n"
        f"\toptions = !debug\n"
        f"\tsource = LICENSE-{version}::https://raw.githubusercontent.com/abdullah-binmadhi/Phaenna/v{version}/LICENSE\n"
        f"\tsource = README-{version}.md::https://raw.githubusercontent.com/abdullah-binmadhi/Phaenna/v{version}/README.md\n"
        f"\tsha256sums = {subs['__SHA256_LICENSE__']}\n"
        f"\tsha256sums = {subs['__SHA256_README__']}\n"
        f"\tsource_x86_64 = phaenna-{version}-x86_64::https://github.com/abdullah-binmadhi/Phaenna/releases/download/v{version}/phaenna-linux-x86_64\n"
        f"\tsha256sums_x86_64 = {subs['__SHA256_LINUX_X86_64__']}\n"
        f"\tsource_aarch64 = phaenna-{version}-aarch64::https://github.com/abdullah-binmadhi/Phaenna/releases/download/v{version}/phaenna-linux-aarch64\n"
        f"\tsha256sums_aarch64 = {subs['__SHA256_LINUX_AARCH64__']}\n"
        f"\n"
        f"pkgname = phaenna-bin\n"
    )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", required=True, help="Clean SemVer version (e.g. 2.8.0)")
    parser.add_argument("--checksums", required=True, type=pathlib.Path, help="Path to SHA256SUMS.txt")
    parser.add_argument("--repo-root", default=".", type=pathlib.Path, help="Repository root path")
    parser.add_argument("--artifacts-dir", default="artifacts", type=pathlib.Path, help="Built release binaries directory")
    parser.add_argument("--out-dir", required=True, type=pathlib.Path, help="Output directory for rendered manifests")
    args = parser.parse_args()

    version = args.version.lstrip("vV")
    if not SEMVER_RE.match(version):
        print(f"ERROR: --version must be clean SemVer X.Y.Z, got {args.version!r}", file=sys.stderr)
        return 1

    repo_root = args.repo_root.resolve()
    artifacts_dir = args.artifacts_dir.resolve()
    out_dir = args.out_dir.resolve()

    license_path = repo_root / "LICENSE"
    readme_path = repo_root / "README.md"
    if not license_path.is_file() or not readme_path.is_file():
        print("ERROR: LICENSE and README.md must exist at repo root", file=sys.stderr)
        return 1

    checksums = parse_checksums(args.checksums)
    subs = {
        "__VERSION__": version,
        "__SHA256_LICENSE__": sha256_file(license_path),
        "__SHA256_README__": sha256_file(readme_path),
    }
    for asset_name, placeholder in REQUIRED_ASSETS.items():
        subs[placeholder] = checksums[asset_name]

    pkg_dir = repo_root / "packaging"

    # 1. AUR (phaenna-bin)
    aur_dir = out_dir / "aur"
    aur_dir.mkdir(parents=True, exist_ok=True)
    (aur_dir / "PKGBUILD").write_text(
        render_template(pkg_dir / "aur" / "PKGBUILD.template", subs),
        encoding="utf-8",
    )
    (aur_dir / ".SRCINFO").write_text(render_srcinfo(version, subs), encoding="utf-8")

    # 2. Homebrew Tap
    hb_dir = out_dir / "homebrew" / "Formula"
    hb_dir.mkdir(parents=True, exist_ok=True)
    (hb_dir / "phaenna.rb").write_text(
        render_template(pkg_dir / "homebrew" / "phaenna.rb.template", subs),
        encoding="utf-8",
    )

    # 3. nfpm (.deb & .rpm for amd64/arm64)
    nfpm_dir = out_dir / "nfpm"
    nfpm_dir.mkdir(parents=True, exist_ok=True)
    for arch, bin_name in [("amd64", "phaenna-linux-x86_64"), ("arm64", "phaenna-linux-aarch64")]:
        nfpm_subs = {
            **subs,
            "__ARCH__": arch,
            "__BINARY_PATH__": str(artifacts_dir / bin_name),
            "__LICENSE_PATH__": str(license_path),
            "__README_PATH__": str(readme_path),
        }
        (nfpm_dir / f"nfpm-{arch}.yaml").write_text(
            render_template(pkg_dir / "nfpm" / "nfpm.yaml.template", nfpm_subs),
            encoding="utf-8",
        )

    # 4. Windows Scoop
    scoop_dir = out_dir / "scoop"
    scoop_dir.mkdir(parents=True, exist_ok=True)
    scoop_json = render_template(pkg_dir / "scoop" / "phaenna.json.template", subs)
    json.loads(scoop_json)  # Validate JSON strictly
    (scoop_dir / "phaenna.json").write_text(scoop_json, encoding="utf-8")

    print(f"Rendered packaging manifests for Phaenna v{version} into {out_dir}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
