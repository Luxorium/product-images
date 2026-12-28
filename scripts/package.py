"""Package a native release and exercise the exact binaries and CPU runtime going into it."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import struct
import subprocess
import tarfile
import tempfile
import urllib.request
import zipfile
import zlib

ROOT = Path(__file__).resolve().parents[1]
VERSION = re.search(r'^version = "(.+?)"$', (ROOT / "Cargo.toml").read_text(), re.M)[1]
APP = "Luxor Product Images"
RUNTIMES = {
    "linux-x64": ("linux-x64", "1.32.0", "bb169b7e374731730d2ae406fb39de7be4b315f413a9132efe896261c31bb503"),
    "windows-x64": ("win-x64", "1.32.0", "aaa1d04fcf86bd31e84b90bc0cbde80e632bd0720dcc5d8ba05c4fe45c09d127"),
    "macos-arm64": ("osx-arm64", "1.32.0", "8ddca23f532b9d4fbb279ba9b08dab6c0ac94fdc9aec2eb44a1db7049216c043"),
    "macos-x64": ("osx-x86_64", "1.23.2", "d10359e16347b57d9959f7e80a225a5b4a66ed7d7e007274a15cae86836485a6"),
}


def run(*args, **kwargs):
    print("+", *args, flush=True)
    subprocess.run(args, cwd=ROOT, check=True, **kwargs)


def runtime(target, lib, notices, local_file):
    name, version, digest = RUNTIMES[target]
    windows = target.startswith("windows")
    mac = target.startswith("macos")
    archive = f"onnxruntime-{name}-{version}" + (".zip" if windows else ".tgz")
    if not local_file:
        local_file = ROOT / "target" / archive
        if not local_file.exists() or hashlib.sha256(local_file.read_bytes()).hexdigest() != digest:
            url = f"https://github.com/microsoft/onnxruntime/releases/download/v{version}/{archive}"
            with urllib.request.urlopen(url, timeout=120) as response, local_file.open("wb") as out:
                shutil.copyfileobj(response, out)
    if hashlib.sha256(local_file.read_bytes()).hexdigest() != digest:
        raise ValueError(f"Checksum mismatch for {archive}")
    libraries = ({"lib/onnxruntime.dll": "onnxruntime.dll",
                  "lib/onnxruntime_providers_shared.dll": "onnxruntime_providers_shared.dll"} if windows else
                 {f"lib/libonnxruntime.{version}.dylib": "libonnxruntime.dylib"} if mac else
                 {f"lib/libonnxruntime.so.{version}": "libonnxruntime.so",
                  "lib/libonnxruntime_providers_shared.so": "libonnxruntime_providers_shared.so"})
    # Only copy exact files from the pinned archive. Do not extract paths or follow symlinks.
    wants = {src: lib / dst for src, dst in libraries.items()}
    for filename in ("LICENSE", "ThirdPartyNotices.txt", "Privacy.md", "VERSION_NUMBER"):
        wants[filename] = notices / f"ONNXRuntime-{filename}"
    with (zipfile.ZipFile(local_file) if windows else tarfile.open(local_file)) as src:
        for part, dest in wants.items():
            expected = f"onnxruntime-{name}-{version}/{part}"
            if windows:
                content = src.read(expected)
            else:
                member = next(t for t in src.getmembers() if t.name.removeprefix("./") == expected and t.isfile())
                content = src.extractfile(member).read()
            dest.write_bytes(content)
            if part in libraries:
                dest.chmod(0o755)
    return lib / next(iter(libraries.values()))


def notices(output):
    for file in (ROOT / "assets").glob("*-LICENSE.txt"):
        shutil.copy(file, output)
    host = re.search(r"host: (\S+)", subprocess.check_output(["rustc", "-Vv"], text=True))[1]
    meta = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", host], cwd=ROOT
    ))
    sections = []
    for dep in meta["packages"]:
        if not dep["source"]:
            continue
        name, version = dep["name"], dep["version"]
        folder = Path(dep["manifest_path"]).parent
        section = [f"{name} {version} · {dep['license']}", f"https://crates.io/crates/{name}/{version}"]
        files = [p for p in folder.iterdir() if p.is_file() and p.name.upper().startswith(("LICENCE","LICENSE","COPYING","NOTICE"))]
        if name == "epaint_default_fonts":
            files.extend((folder / "fonts").glob("*.txt"))
        if name == "aws-lc-sys":
            files.extend(p for p in (folder / "aws-lc").glob("LICENSE*") if p.is_file())
        for path in sorted(files):
            section.append(path.read_text(encoding="utf-8", errors="replace"))
        sections.append("\n\n".join(section))
    (output / "Rust-dependencies.txt").write_text(("\n\n" + "=" * 70 + "\n\n").join(sections), encoding="utf-8")


def mac_app(root, exe, minimum):
    bundle = root / (APP + ".app")
    contents = bundle / "Contents"
    for folder in ["MacOS", "Frameworks", "Resources"]:
        (contents / folder).mkdir(parents=True)
    props = dict(CFBundleName=APP, CFBundleDisplayName=APP, CFBundleExecutable=exe, CFBundleIconFile="icon.icns",
                 CFBundleIdentifier="io.luxorium.product-images", CFBundleVersion=VERSION,
                 CFBundleShortVersionString=VERSION, CFBundlePackageType="APPL", NSHighResolutionCapable=True,
                 LSMinimumSystemVersion=minimum, NSHumanReadableCopyright="Copyright 2026 Luxorium")
    (contents / "Info.plist").write_bytes(plistlib.dumps(props))
    shutil.copy(ROOT / "assets" / "icon.icns", contents / "Resources")
    return contents / "MacOS", contents / "Frameworks"


def test_pattern():
    """Encode a red 3 × 6 rectangle in an opaque 8 × 8 RGB PNG."""
    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))
    rows = b"".join(b"\0" + b"".join(bytes([255 if x > 4 and y < 6 else 0, 120, 160])
                                     for x in range(8)) for y in range(8))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 8, 8, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))


def smoke(binary, ort, gui):
    # Use absolute paths so the CLI cannot accidentally resolve resources from the source tree.
    env = dict(os.environ)
    env.pop("ORT_DYLIB_PATH", None)
    env.pop("ORT_DISABLE_TELEMETRY", None)
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        if subprocess.check_output([binary, "--version"], text=True).strip() != "product-images " + VERSION:
            raise RuntimeError("Wrong release version")
        for command in ("gui", "run", "audit", "preset", "fetch", "shopify", "profile"):
            help_text = subprocess.check_output([binary, command, "--help"], text=True, encoding="utf-8")
            if command == "shopify":
                assert help_text.count("--limit <") == 1 and "--limit-percent" in help_text
        sample = ROOT / "assets" / "perfume.png"
        dest = folder / "job"
        run(binary, "run", "--model", "alpha", "--output", dest, sample, env=env, timeout=90)
        line = subprocess.check_output([binary, "audit", dest / "normalized"], text=True, env=env)
        if json.loads(line)["audit"]["status"] != "Meets":
            raise RuntimeError(line)
        # Minimal, local ONNX Gather graph shared with the integration test.
        source = (ROOT / "tests/pipeline.rs").read_text(encoding="utf-8")
        hex_graph = re.search(r'"(08083a8801[a-f0-9]+)"', source)[1]
        (folder / "red.onnx").write_bytes(bytes.fromhex(hex_graph))
        (folder / "model.json").write_text(json.dumps({"name":"Runtime check", "model":"red.onnx",
            "transform":{"mean":[0,0,0],"std":[1,1,1],"activation":"probability"}}))
        (folder / "input.png").write_bytes(test_pattern())
        run(binary, "run", "--model", folder, "--output", folder / "ort-test",
            "--canvas", "64x64", "--subject", "48", folder / "input.png", env=env, timeout=75)
        geometry = json.loads((folder / "ort-test/report.jsonl").read_text(encoding="utf-8"))["geometry"]
        if geometry["trimmed"] != [3, 6] or geometry["subject"] != [24, 48] or geometry["offset"] != [20, 8]:
            raise RuntimeError(f"Unexpected mask geometry: {geometry}")
        scratch = folder / "profile temp"
        scratch.mkdir()
        isolated = dict(env, TMPDIR=str(scratch), TMP=str(scratch), TEMP=str(scratch))
        diagnostic = subprocess.run(
            [binary, "profile", "--model", folder, "--threads", "1", folder / "input.png"],
            env=isolated, timeout=60, capture_output=True)
        profile = json.loads(diagnostic.stdout)
        print("ONNX profile:", profile, flush=True)
        if profile["bounds"] != [5, 0, 8, 6] or profile["requested_provider"] != "CPUExecutionProvider":
            raise RuntimeError(f"Unexpected runtime assignment: {profile}")
        if platform.system() == "Darwin" and not profile["providers"]:
            # Some Apple builds omit per-node profiling data. In that case
            # require correct inference AND explicit failure of the diagnostic.
            if diagnostic.returncode != 1 or b"No compute kernels" not in diagnostic.stderr:
                raise RuntimeError("Unverified placement must fail explicitly")
            if profile["requested_provider_observed"]:
                raise RuntimeError("Missing events cannot prove a provider assignment")
            print("::warning::This macOS runtime did not report compute events for Gather.")
        else:
            diagnostic.check_returncode()
            if (not profile["requested_provider_observed"]
                    or profile["providers"]["CPUExecutionProvider"]["kernel_events"] < 1):
                raise RuntimeError(f"Missing CPU compute event: {profile}")
        if (scratch / ".ses").exists() or list(scratch.glob("luxor-profile-*")):
            raise RuntimeError("Unexpected telemetry session or retained profiling trace")
        if gui:
            run(binary, "gui", "--smoke-test", env=env, timeout=50)
    run("cargo", "test", "--release", "--locked", "--test", "pipeline", "native_onnx", "--",
        "--ignored", "--exact", env=dict(env, ORT_DYLIB_PATH=str(ort), ORT_DISABLE_TELEMETRY="1"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", choices=RUNTIMES)
    parser.add_argument("--archive", type=Path, help="Local copy of the pinned ONNX Runtime distribution")
    parser.add_argument("--gui", action="store_true", help="Open a window and verify that it can render")
    args = parser.parse_args()
    target = args.target
    windows, mac = target.startswith("windows"), target.startswith("macos")
    host = {"Linux":"linux","Windows":"windows","Darwin":"macos"}[platform.system()]
    arch = {"x86_64":"x64","amd64":"x64","aarch64":"arm64","arm64":"arm64"}[platform.machine().lower()]
    if target != f"{host}-{arch}":
        raise SystemExit(f"Run this on the target OS and architecture: host is {host}-{arch}")
    name = f"product-images-{VERSION}-{target}"
    dist = ROOT / "dist"
    dist.mkdir(exist_ok=True)
    compiled = ROOT / "target/release"
    exe = "product-images" + (".exe" if windows else "")
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as stage:
        root = Path(stage) / name
        licenses = root / "licenses"
        licenses.mkdir(parents=True)
        bin_dir, lib = mac_app(root, exe, "14.0" if arch == "arm64" else "13.4") if mac else (root, root)
        binary = bin_dir / exe
        shutil.copy(compiled / exe, binary)
        if windows:
            shutil.copy(compiled / "luxor-desktop.exe", root / (APP + ".exe"))
        elif not mac:
            shutil.copy(ROOT / "assets/icon.png", root)
        for filename in ["README.md", "LICENSE"]:
            shutil.copy(ROOT / filename, root)
        shutil.copytree(ROOT / "docs", root / "docs")
        notices(licenses)
        ort = runtime(target, lib, licenses, args.archive)
        if mac:
            run("codesign", "--force", "--sign", "-", ort)
            run("codesign", "--force", "--sign", "-", root / (APP + ".app"))
            run("codesign", "--verify", "--deep", "--strict", root / (APP + ".app"))
        smoke(binary, ort, args.gui)
        output = dist / (name + (".zip" if mac or windows else ".tar.gz"))
        if mac:
            run("ditto", "-c", "-k", "--keepParent", root, output)
        elif windows:
            shutil.make_archive(str(dist / name), "zip", stage, name)
        else:
            with tarfile.open(output, "w:gz") as out:
                out.add(root, arcname=name)
        checksum = hashlib.sha256(output.read_bytes()).hexdigest()
        print(checksum, output.name)
        (dist / (output.name + ".sha256")).write_text(f"{checksum}  {output.name}\n", encoding="ascii")


if __name__ == "__main__":
    main()
