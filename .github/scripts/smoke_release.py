"""Fast checks of the actual Windows distribution, using synthetic data only."""
import argparse
import os
from pathlib import Path
import struct
import subprocess
import tempfile
import zlib


def png(width, height):
    def chunk(name, data):
        return struct.pack(">I", len(data)) + name + data + struct.pack(">I", zlib.crc32(name + data))

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    rows = bytearray()
    for y in range(height):
        rows.append(0)
        for x in range(width):
            value = 40 if min(x, y, width - x, height - y) < 20 or y % 20 < 2 else 240
            rows.extend([value] * 3)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
            + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))


def check(exe, root):
    runtime = root / "runtime"
    env = dict(os.environ, SEAMAESTRO_RUNTIME_DIR=str(runtime))

    def run(*args, expected=0, data=None, cut=False):
        mode = ["--cut", "--ep", "cpu"] if cut else ["--nocut"]
        proc = subprocess.run([exe, *mode, "--nopause", "--lang", "en", *args], env=env,
                              cwd=root, input=data or b"", capture_output=True, timeout=180 if cut else 60)
        if proc.returncode != expected:
            raise RuntimeError(f"{exe.name} {args} exited {proc.returncode}: "
                               + proc.stderr[-600:].decode("utf-8", "replace"))
        return proc.stdout

    (root / "doc.png").write_bytes(png(320, 400))
    (root / "other.png").write_bytes(png(120, 80))
    run("doc.png", "other.png", "--animate", "--output", "clip.gif")
    sentinel = root / "existing.gif"
    sentinel.write_bytes(b"keep")
    run("clip.gif", "missing.gif", "--format", "gif", "--output", sentinel.name, expected=1)
    if sentinel.read_bytes() != b"keep":
        raise RuntimeError("Incomplete batch replaced an existing file")

    (root / "bad.gif").write_bytes((root / "clip.gif").read_bytes()[:16])
    run("bad.gif", "clip.gif", "--format", "gif", "--output", "batch", expected=1)
    if not (root / "batch/clip_animated.gif").read_bytes().startswith(b"GIF8"):
        raise RuntimeError("Valid clip lost after damaged input")

    run("doc.png", "--bw", "--format", "jxl", "--output", "gray.jxl")
    run("gray.jxl", "--crop", "--format", "jxl", "--output", "crop.jxl")
    run("crop.jxl", "--format", "png", "--output", "check.png")
    if not (root / "check.png").read_bytes().startswith(b"\x89PNG"):
        raise RuntimeError("JPEG XL crop round trip failed")

    svg = (b'<svg xmlns="http://www.w3.org/2000/svg" width="60" height="40">'
           b'<rect x="2" y="2" width="40" height="30" fill="blue"/></svg>')
    doc = run("--format", "pdf", data=svg)
    if not doc.startswith(b"%PDF-") or b"/Subtype /Image" in doc:
        raise RuntimeError("Simple SVG was not preserved as a vector PDF")
    print(f"{exe.name}: batch safety, GIF, grayscale JXL crop and vector PDF passed")
    if exe.name.lower() == "seamaestrocut.exe":
        run("other.png", "--format", "png", "--output", "cut.png", cut=True)
        cut = (root / "cut.png").read_bytes()
        if not any(runtime.rglob("onnxruntime.dll")):
            raise RuntimeError("Cut CPU did not extract the private runtime")
        # Lossless PNG optimization can reduce neutral RGB + alpha to gray + alpha.
        if (not cut.startswith(b"\x89PNG\r\n\x1a\n") or cut[16:25] != struct.pack(">IIB", 120, 80, 8)
                or cut[25:26] not in (b"\x04", b"\x06")):
            raise RuntimeError("Cut CPU expected a 120x80 PNG with alpha, IHDR=" + cut[16:26].hex())
        run("cut.png", "--format", "jpg", "--output", "check.jpg")
        print(f"{exe.name}: Cut CPU and private runtime passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executables", type=Path, nargs="+")
    for path in parser.parse_args().executables:
        with tempfile.TemporaryDirectory(prefix="smoke-") as work:
            check(path.resolve(strict=True), Path(work))
