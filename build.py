"""Reproducible local build for Lite2allsRust (Windows x64 GNU, zero global install required).

Usage:
  python build.py              # Use installed rustc/cargo or download pinned GNU 1.85.0 into temp dir
  python build.py --portable   # Always download/use isolated GNU 1.85.0 toolchain in build root
  python build.py --offline    # Force cargo --offline (requires vendored deps or populated CARGO_HOME)
  python build.py --clean      # Remove build temp dir / target after packaging dist/
"""
from __future__ import annotations

from pathlib import Path
import hashlib
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request

HERE = Path(__file__).resolve().parent
HOST = "x86_64-pc-windows-gnu"
VERSION = "1.85.0"
STEM = f"rust-{VERSION}-{HOST}"
ARCHIVE = f"{STEM}.tar.xz"
URL = f"https://static.rust-lang.org/dist/{ARCHIVE}"
EXPECTED_SHA256 = "426aba97a84cdc1428fd9a2d16c4db82e1d7357be73f89142394c9ae4b660924"
_fallback_root = (
    Path(tempfile.gettempdir()) / "Lite2allsRust-build"
    if not str(HERE).isascii()
    else HERE / ".build-tmp"
)
DEFAULT_BUILD_ROOT = Path(os.environ.get("LITE2ALLS_BUILD_ROOT", _fallback_root))
ROOT = DEFAULT_BUILD_ROOT / "toolchain" / STEM


def executable(cmd: str) -> bool:
    return shutil.which(cmd) is not None


def download(url: str, dest: Path) -> None:
    print("Downloading", url, flush=True)
    dest.parent.mkdir(parents=True, exist_ok=True)
    if executable("curl.exe"):
        subprocess.run(
            [
                "curl.exe",
                "--fail",
                "--location",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--retry",
                "3",
                "--connect-timeout",
                "15",
                "--output",
                str(dest),
                url,
            ],
            check=True,
        )
    else:
        with urllib.request.urlopen(url, timeout=120) as r, dest.open("wb") as out:
            shutil.copyfileobj(r, out)


def locate_archive() -> Path | None:
    candidates = (
        HERE,
        HERE / ".build" / "downloads",
        HERE.parent,
        Path.home() / "Downloads",
        Path("D:/Downloads"),
        DEFAULT_BUILD_ROOT,
        Path(tempfile.gettempdir()) / "Lite2allsRust-build",
    )
    for d in candidates:
        f = d / ARCHIVE
        if f.is_file():
            return f
    return None


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest().lower()


def activate_toolchain(root: Path) -> str:
    bin_path = root / "bin"
    gnu_bin = root / "lib" / "rustlib" / HOST / "bin"
    os.environ["PATH"] = (
        os.pathsep.join(map(str, (bin_path, gnu_bin, gnu_bin / "self-contained")))
        + os.pathsep
        + os.environ.get("PATH", "")
    )
    os.environ["RUSTC"] = str(bin_path / "rustc.exe")
    os.environ.pop("CARGO_BUILD_TARGET", None)
    os.environ.pop("CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER", None)
    self_contained = root / "lib" / "rustlib" / HOST / "lib" / "self-contained"
    if self_contained.is_dir():
        flag = f"-C link-self-contained=yes -L {self_contained}"
        os.environ["RUSTFLAGS"] = flag
    return str(bin_path / "cargo.exe")


def bootstrap_toolchain(force_portable: bool) -> str:
    if (ROOT / "bin" / "cargo.exe").is_file() and (ROOT / "bin" / "rustc.exe").is_file():
        return activate_toolchain(ROOT)
    legacy = HERE / ".build" / "toolchain" / STEM
    if (legacy / "bin" / "cargo.exe").is_file() and (legacy / "bin" / "rustc.exe").is_file():
        return activate_toolchain(legacy)
    if executable("cargo") and executable("rustc") and not force_portable:
        return "cargo"

    DEFAULT_BUILD_ROOT.mkdir(parents=True, exist_ok=True)
    bundle = locate_archive()
    if bundle is None:
        bundle = DEFAULT_BUILD_ROOT / ARCHIVE
        part = bundle.with_suffix(".partial")
        download(URL, part)
        part.replace(bundle)

    actual = sha256_file(bundle)
    if actual != EXPECTED_SHA256:
        raise ValueError(f"SHA-256 mismatch for {bundle}: expected {EXPECTED_SHA256}, got {actual}")

    print("Verified SHA-256. Extracting Rust toolchain to", ROOT, flush=True)
    ROOT.mkdir(parents=True, exist_ok=True)
    components = {"rustc", "cargo", f"rust-std-{HOST}", "rust-mingw"}
    with tarfile.open(bundle, "r|xz") as tar:
        for entry in tar:
            parts = entry.name.split("/")
            if (
                len(parts) < 4
                or parts[0] != STEM
                or parts[1] not in components
                or parts[2] not in ("bin", "lib")
                or not entry.isfile()
            ):
                continue
            target = ROOT.joinpath(*parts[2:]).resolve()
            if ROOT.resolve() not in target.parents:
                raise ValueError(f"Unsafe archive path: {entry.name}")
            target.parent.mkdir(parents=True, exist_ok=True)
            with tar.extractfile(entry) as src, target.open("wb") as dst:
                shutil.copyfileobj(src, dst)

    for rel in ("bin/rustc.exe", "bin/cargo.exe", f"lib/rustlib/{HOST}/lib"):
        if not (ROOT / rel).exists():
            raise FileNotFoundError(rel)
    return activate_toolchain(ROOT)


def run(*args: object) -> None:
    cmd = list(map(str, args))
    print(">", " ".join(cmd), flush=True)
    subprocess.run(cmd, cwd=HERE, check=True)


def stage_dist(exe_src: Path) -> None:
    dist_dir = HERE / "dist" / "Lite2allsRust"
    dist_dir.mkdir(parents=True, exist_ok=True)

    exe_dst = dist_dir / "Lite2allsRust.exe"
    shutil.copy2(exe_src, exe_dst)
    shutil.copy2(exe_src, HERE / "Lite2allsRust.exe")

    loader_src = HERE / "assets" / "WebView2Loader.dll"
    shutil.copy2(loader_src, dist_dir / "WebView2Loader.dll")
    shutil.copy2(loader_src, HERE / "WebView2Loader.dll")

    web_dst = dist_dir / "web"
    if web_dst.exists():
        shutil.rmtree(web_dst)
    shutil.copytree(HERE / "web", web_dst)


def main() -> None:
    os.chdir(HERE)
    force_portable = "--portable" in sys.argv
    force_offline = "--offline" in sys.argv or (HERE / "vendor").is_dir()
    clean_after = "--clean" in sys.argv

    cargo = bootstrap_toolchain(force_portable)
    default_target = (
        DEFAULT_BUILD_ROOT / "target"
        if not str(HERE).isascii()
        else HERE / "target"
    )
    os.environ.setdefault("CARGO_TARGET_DIR", str(default_target))
    os.environ.setdefault("CARGO_HOME", str(DEFAULT_BUILD_ROOT / "cargo-home"))

    run(os.environ.get("RUSTC", "rustc"), "-Vv")

    extra = ["--offline"] if force_offline else []
    run(cargo, "test", *extra)
    run(cargo, "build", "--release", *extra)

    target_dir = Path(os.environ["CARGO_TARGET_DIR"])
    exe_src = target_dir / HOST / "release" / "Lite2allsRust.exe"
    if not exe_src.is_file():
        exe_src = target_dir / "release" / "Lite2allsRust.exe"
    if not exe_src.is_file():
        raise FileNotFoundError(exe_src)

    stage_dist(exe_src)
    dist_exe = HERE / "dist" / "Lite2allsRust" / "Lite2allsRust.exe"
    run(dist_exe, "--test")

    print(f"\nVerified release binary: {dist_exe} ({dist_exe.stat().st_size:,} bytes)")
    print("Note: exit C# Lite2alls before running Lite2allsRust.exe (shared single-instance mutex & config).")

    if clean_after:
        for p in (HERE / "target", DEFAULT_BUILD_ROOT):
            if p.exists():
                shutil.rmtree(p, ignore_errors=True)
        print("Cleaned intermediate build directories.")


if __name__ == "__main__":
    try:
        main()
    except Exception as e:
        print("Build stopped:", e, file=sys.stderr)
        sys.exit(1)
