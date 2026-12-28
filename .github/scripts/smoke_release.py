"""Fast checks of the actual Windows distribution, using synthetic data only."""
import argparse
import base64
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


def tiff(preview):
    # Big-endian TIFF. The SHORT is in the high half of the four-byte slot.
    tags = [(254, 3, int(preview)), (256, 4, 16), (257, 4, 16), (258, 3, 8),
            (259, 3, 1), (262, 3, 1), (273, 4, 134), (277, 3, 1), (278, 4, 16), (279, 4, 256)]
    entries = b"".join(struct.pack(">HHII", tag, kind, 1, value << 16 if kind == 3 else value)
                       for tag, kind, value in tags)
    return struct.pack(">2sHIH", b"MM", 42, 8, len(tags)) + entries + bytes(4) + b"\x74" * 256


def jpeg_header(data):
    if data[:2] != b"\xff\xd8":
        raise RuntimeError("Missing JPEG SOI")
    pos = 2
    while pos < len(data):
        start = pos
        while data[pos] == 255:
            pos += 1
        marker = data[pos]
        if pos == start or marker in (0xda, 0xd9):
            break
        yield marker, start
        length, = struct.unpack_from(">H", data, pos + 1)
        if length < 2:
            raise RuntimeError("Invalid JPEG marker length")
        pos += 1 + length


def format_checks(run, root):
    # Check the frame header, never search entropy-coded data for marker bytes.
    def jpeg(*flags):
        target = (flags[0][2:] if flags else "default") + ".jpg"
        run("doc.png", "--format", "jpeg", *flags, "--output", target)
        return (root / target).read_bytes()

    default = jpeg()
    baseline = jpeg("--baseline")
    markers = dict(jpeg_header(default))
    if 0xc2 not in markers or 0xc0 not in dict(jpeg_header(baseline)) or jpeg("--progressive") != default:
        raise RuntimeError("Unexpected JPEG default, baseline or compatibility flag")

    def svg(jpg):
        return (b'<svg xmlns="http://www.w3.org/2000/svg" width="320" height="400">'
                b'<image width="320" height="400" href="data:image/jpeg;base64,'
                + base64.b64encode(jpg) + b'"/></svg>')

    # Legal fill bytes before DQT must not erase an embedded image.
    at = markers[0xdb]
    padded = default[:at] + b"\xff" * 3 + default[at:]
    original = run("--format", "png", data=svg(default))
    raster = run("--format", "png", data=svg(padded))
    doc = run("--format", "pdf", data=svg(padded))
    if (not raster.startswith(b"\x89PNG") or raster != original or not doc.startswith(b"%PDF-")
            or b"/DCTDecode" not in doc or b"/Subtype /Image" not in doc):
        raise RuntimeError("Embedded padded JPEG changed or disappeared")
    if run("--format", "pdf", data=svg(default[:at]), expected=1):
        raise RuntimeError("Broken SVG image produced output")

    for preview in (False, True):
        (root / "renamed.jpg").write_bytes(tiff(preview))
        dest = root / ("preview.png" if preview else "full.png")
        run("renamed.jpg", "--format", "png", "--output", dest.name, expected=int(preview))
        if preview and dest.exists():
            raise RuntimeError("Preview-only TIFF was published")
        if not preview and dest.read_bytes()[16:24] != struct.pack(">II", 16, 16):
            raise RuntimeError("Valid TIFF lost")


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
    # Real MF decoding on both packaged executables, including the Cut default override.
    clip = Path(__file__).resolve().parents[2] / "tests/fixtures/video/chart.mp4"
    run("--video", clip, "--output", "chart.gif")
    data = (root / "chart.gif").read_bytes()
    if (not data.startswith(b"GIF89a" + struct.pack("<HH", 320, 180))
            or not data.endswith(b";") or data.count(b"\x21\xf9\x04") < 6):
        raise RuntimeError("Incomplete video GIF or unexpected display size")
    run("chart.gif", "--frames", "--format", "png", "--output", "decoded")
    frames = sorted((root / "decoded").rglob("*.png"))
    if not 6 <= len(frames) <= 10 or frames[0].read_bytes() == frames[-1].read_bytes():
        raise RuntimeError("Expected distinct decoded frames of the moving chart")
    print(f"{exe.name}: video to GIF and frame extraction passed")
    format_checks(run, root)
    print(f"{exe.name}: JPEG modes, SVG images and renamed TIFF passed")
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
