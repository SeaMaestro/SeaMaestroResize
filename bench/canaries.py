"""Small behavioural probes for packaged EXEs, with no access to the photo inventory."""
import gzip
import hashlib
import io
import re
import struct
import subprocess
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def clip(path):
    frames = [Image.new("RGB", (54, 34), c) for c in ("red", "green", "blue")]
    frames[0].save(path, save_all=True, append_images=frames[1:], duration=[100, 200, 300], loop=0)


def motion(path, count):
    with Image.open(path) as img:
        require(img.n_frames == count, "Missing animation frames")
        for i in range(count):
            img.seek(i)
            img.load()
            pixel = img.convert("RGB").getpixel((10, 10))
            require(pixel.index(max(pixel)) == i % 3, "Frame order changed")
            require(img.info.get("duration") == (1 + i % 3) * 100, "Frame timing changed")


def albums(run, root):
    for album in ("A", "B"):
        folder = root / "albums" / album
        folder.mkdir(parents=True)
        for name in ("a.gif", "b.gif"):
            clip(folder / name)
    target = root / "old.gif"
    run("albums/A", "--format", "gif", "--output", target.name)
    motion(target, 6)
    before = digest(target)
    bad = root / "albums/A/broken.gif"
    bad.write_bytes(bad.with_name("a.gif").read_bytes()[:16])
    inputs = {p: digest(p) for p in (root / "albums").rglob("*.gif")}
    for name, flags in (("old.gif", []), ("new.gif", ["--format", "Gif"])):
        log = run("albums/A", *flags, "--output", name, expected=1)
        require("broken.gif" in log and "--output <DIR>" not in log and log.count("MAYDAY!") == 1,
                "Damaged album misdiagnosed")
        require(digest(target) == before and not (root / "new.gif").exists(), "Partial publication")
    run("albums", "--format", "gif", "--output", "out", expected=1)
    files = list((root / "out").rglob("*.gif"))
    require([p.name for p in files] == ["B.gif"], "Wrong album isolated")
    motion(files[0], 6)
    require(all(digest(p) == sha for p, sha in inputs.items()), "Input changed")
    return [*inputs, target, *files]


def animation(run, root):
    src = root / "clip.gif"
    clip(src)
    run(src.name, "--format", "APNG", "--output", "movie.png")
    run(src.name, "--animate", "--format", "webp", "--output", "movie.webp")
    for name in ("movie.png", "movie.webp"):
        motion(root / name, 3)
    run(src.name, "--format", "webp", "--output", "frame.webp")
    frames = sorted(root.glob("frame_*.webp"))
    require(len(frames) == 3, "Default WebP extraction changed")
    for index, file in enumerate(frames):
        with Image.open(file) as img:
            pixel = img.convert("RGB").getpixel((10, 10))
            require(img.n_frames == 1 and pixel.index(max(pixel)) == index, "Wrong extracted frame")
    sentinels = [root / "old.png", root / "old_000002.png"]
    for path in sentinels:
        path.write_bytes(b"previous")
    run(src.name, "--output", "old.png", expected=1)
    require(set(root.glob("old*.png")) == set(sentinels)
            and all(f.read_bytes() == b"previous" for f in sentinels), "Frame collision changed output")
    return [src, root / "movie.png", root / "movie.webp", *frames]


def scan(run, root):
    # Change only the colour under transparent pixels. Visible ink must not react.
    samples = []
    paths = []
    for hidden in (0, 255):
        img = Image.new("RGBA", (128, 128), (hidden, hidden, hidden, 0))
        img.paste((128, 128, 128, 255), (0, 0, 64, 128))
        src, dst = root / f"src{hidden}.png", root / f"dst{hidden}.png"
        img.save(src)
        run(src.name, "--scan", "--format", "png", "--output", dst.name)
        with Image.open(dst) as result:
            rgba = result.convert("RGBA")
            require(rgba.size == img.size and rgba.getchannel("A").tobytes() == img.getchannel("A").tobytes(),
                    "Scan changed alpha")
            samples.append(rgba.crop((0, 0, 64, 128)).tobytes())
        paths.extend([src, dst])
    require(samples[0] == samples[1], "Hidden RGB affected Scan")
    return paths


def mixed_light(run, root):
    # Observation only for colour. The ink and geometry must still survive.
    from PIL import ImageStat

    src, dst = root / "mixed.png", root / "paper.png"
    warm, cool = (233, 199, 152), (150, 194, 235)
    image = Image.new("RGB", (512, 320))
    draw = ImageDraw.Draw(image)
    for x in range(image.width):
        t = min(1, max(0, (x / (image.width - 1) - .18) / .64))
        t = t * t * (3 - 2 * t)
        rgb = tuple(round(a + (b - a) * t) for a, b in zip(warm, cool))
        draw.line((x, 0, x, image.height - 1), rgb)
    for y in range(16, image.height, 16):
        draw.line((16, y, 495, y), (24, 24, 24))
    image.save(src)
    run(src.name, "--scan", "--format", "png", "--output", dst.name)
    with Image.open(dst) as png:
        # The lossless PNG optimizer can store these colours as palette entries.
        require(png.format == "PNG" and png.size == image.size and
                png.convert("RGBA").getchannel("A").getextrema() == (255, 255),
                "Unexpected Scan layout")
        result = png.convert("RGB")
        for x in (48, 256, 464):
            require(max(result.getpixel((x, 160))) < min(result.getpixel((x, 168))),
                    "Missing ink under mixed light")
        run.paper_rgb = [ImageStat.Stat(result.crop((x - 16, 32, x + 16, 288))).median
                         for x in (48, 256, 464)]
    return [src, dst]


def depth(run, root):
    # The lower eight bits carry information even in regions of low contrast.
    src = root / "gradient.png"
    raw = b"".join((4000 + x * 97).to_bytes(2, "little") for x in range(600))
    Image.frombytes("I;16", (600, 32), raw * 32).save(src)
    results = [src]
    for flag in ("--bw", "--sharpen"):
        dst = root / (flag[2:] + ".png")
        run(src.name, flag, "--format", "png", "--output", dst.name)
        with Image.open(dst) as img:
            require(img.size == (600, 32) and img.mode in ("I", "I;16"), "Lost 16-bit grayscale")
            values = {img.getpixel((x, 12)) for x in range(img.width)}
            require(len(values) > 256 and any(x % 257 for x in values), "Quantized to eight bits")
        results.append(dst)
    return results


def document(run, root):
    svg = ('<!--' + 'a' * 9000 + '--><svg xmlns="http://www.w3.org/2000/svg" width="320" height="120">'
           '<rect width="320" height="120" fill="white"/>'
           '<path d="M40 25H280V95H40Z" fill="#2277dd" stroke="#e23b34" stroke-width="24" '
           'paint-order="stroke fill"/></svg>')
    src = root / "long.svgz"
    src.write_bytes(gzip.compress(svg.encode(), mtime=0))
    dst = root / "long.png"
    run(src.name, "--format", "png", "--output", dst.name)
    with Image.open(dst) as img:
        require(img.size == (320, 120) and img.convert("RGB").getpixel((46, 60)) == (34, 119, 221),
                "SVG fill order changed")
    return [src, dst]


def run_pages(pdf, count):
    prefix = pdf.parent / "page"
    subprocess.run(["pdftoppm", "-png", "-r", "72", pdf, prefix], cwd=pdf.parent, check=True,
                   stdin=subprocess.DEVNULL, capture_output=True, timeout=30)
    paths = sorted(pdf.parent.glob("page-*.png"))
    require(len(paths) == count, "Unexpected PDF page count")
    return paths


def vector_pdf(run, root):
    src, raster = document(run, root)
    pdf = root / "vector.pdf"
    run(src.name, "--format", "pdf", "--output", pdf.name)
    require(b"/Subtype /Image" not in pdf.read_bytes(), "Vector page became a bitmap")
    [page] = run_pages(pdf, 1)
    with Image.open(page) as rendered, Image.open(raster) as expected:
        require(rendered.size == expected.size and
                max(ImageChops.difference(rendered.convert("RGB"), expected.convert("RGB"))
                    .getpixel((46, 60))) <= 10, "Rendered PDF differs at the overlapping stroke")
    return [src, raster, pdf, page]


def merge(run, root):
    # Merge sorts by path. Exercise both colour orders and check actual pages.
    broken = root / "bad.jpg"
    broken.write_bytes(b"Not a valid JPEG")
    results = [broken]
    for mode, names, flags in (("normal", ("good0.jpg", "good1.jpg"), ()),
                               ("limited", ("red.jpg", "green.jpg"), ("--max", "1MB"))):
        src = [root / name for name in names]
        for path, color in zip(src, ("red", "green"), strict=True):
            Image.new("RGB", (90, 60), color).save(path)
        out = root / mode
        out.mkdir()
        args = ("--merge", *flags, "--output", mode)
        run(src[0].name, src[1].name, *args)
        [complete] = out.rglob("*.pdf")
        before = digest(complete)
        log = run(src[0].name, broken.name, src[1].name, *args, expected=1)
        [partial] = out.rglob("*INCOMPLETE*.pdf")
        require(digest(complete) == before and "2/3" in log and "bad.jpg" in log and "Incomplete PDF" in log,
                "Incomplete PDF damaged its predecessor or lost the warning")
        pages = run_pages(partial, 2)
        for source, page in zip(sorted(src), pages, strict=True):
            with Image.open(page) as img, Image.open(source) as original:
                rgb = img.convert("RGB").getpixel((img.width // 2, img.height // 2))
                expected = original.convert("RGB").getpixel((45, 30))
                require(max(abs(a - b) for a, b in zip(rgb, expected)) <= 10,
                        "Missing or reordered PDF page")
        results.extend([*src, complete, partial, *pages])
    return results


def help_text(run, root):
    language = (Path(__file__).resolve().parents[1] / "src/lang.rs").read_text(encoding="utf-8")
    languages = ("en", "ru", "uk", "de", "es", "fr", "el", "fil")
    strings = [re.findall(r'^    ' + key + r': "(.*)",', language, re.M)
               for key in ("cut_help", "threads_help", "note_dml_fallback")]
    paths = []
    for lang, cut, threads, warning in zip(languages, *strings, strict=True):
        require("8" in cut and "0 =" in threads and "CPU" in warning and "GPU" in warning
                and "{" not in warning, "Unexpected provider or thread guidance")
        text = run("--help", lang=lang)
        flat = " ".join(re.sub("[║│]", " ", text).split())
        require("--animate" in flat, "Incomplete help")
        if run.cut:
            require(cut in flat and threads in flat, "Cut help incomplete or wrong language")
        else:
            require("--threads 4" not in flat and cut not in flat, "Cut example in Light help")
        dst = root / (lang + ".txt")
        dst.write_text(flat, encoding="utf-8")
        paths.append(dst)
    require(len({digest(p) for p in paths}) == len(languages), "Duplicated locale")
    return paths


def mixed_cut(run, root):
    still = root / "still.png"
    picture = Image.new("RGB", (480, 480), "white")
    ImageDraw.Draw(picture).ellipse((85, 85, 395, 395), fill="#df2435")
    picture.save(still)
    movie = root / "clip.gif"
    clip(movie)
    run(movie.name, "--ep", "cpu", "--output", "blocked", expected=1)
    require(not (root / "blocked").exists(), "Provider accepted for animation alone")
    single = root / "single.png"
    run(still.name, "--ep", "cpu", "--format", "png", "--output", single.name)
    with Image.open(single) as src:
        reference = src.convert("RGBA")
    require(reference.size == picture.size and reference.getchannel("A").getextrema() == (0, 255),
            "Missing reference mask")
    outputs = []
    for order, args in enumerate(((still.name, movie.name), (movie.name, still.name, "--format", "png"))):
        name = f"mixed{order}"
        log = run(*args, "--ep", "cpu", "--output", name)
        paths = sorted((root / name).rglob("*.png"))
        require("--cut" in log and len(paths) == 4, "Incomplete mixed batch")
        frames = []
        for path in paths:
            with Image.open(path) as src:
                rgba = src.convert("RGBA")
                if rgba.size == reference.size:
                    require(rgba.tobytes() == reference.tobytes(), "Batch changed the Cut still")
                else:
                    require(rgba.size == (54, 34) and rgba.getchannel("A").getextrema() == (255, 255),
                            "Cut applied to animation frames")
                    rgb = rgba.getpixel((10, 10))[:3]
                    frames.append(rgb.index(max(rgb)))
        require(frames == [0, 1, 2], "Missing or reordered mixed frames")
        outputs.extend(paths)
    return [still, movie, single, *outputs]


def webp_padding(run, root):
    def chunks(data, pos, limit):
        while pos < limit:
            require(pos + 8 <= limit, "Truncated WebP chunk")
            name, size = struct.unpack_from("<4sI", data, pos)
            start = pos + 8
            end = start + size
            pos = end + size % 2
            require(pos <= limit and (end == pos or data[end] == 0), "Invalid RIFF padding")
            yield name, start, end

    inputs = []
    for k in range(12):
        frame = Image.new("RGBA", (73, 49))
        frame.putdata([((x*(5+k)+y*2) % 256, (x*y+k*17) % 256, (x*k+y*7) % 256,
                        (x*13+y*(k+1)) % 256 if k % 2 else 255)
                       for y in range(49) for x in range(73)])
        inputs.append(f"frame{k:02}.png")
        frame.save(root / inputs[-1])
    outputs = []
    for flags, target in [(("--quality", "85"), b"ALPH"), (("--lossless",), b"VP8L")]:
        path = root / (target.decode() + ".webp")
        run(*inputs, "--animate", *flags, "--output", path.name)
        data = path.read_bytes()
        require(data[:12] == struct.pack("<4sI4s", b"RIFF", len(data)-8, b"WEBP"), "Bad RIFF size")
        odd = set()
        count = 0
        for name, start, end in chunks(data, 12, len(data)):
            if name == b"ANMF":
                count += 1
                require(end > start + 16 and (end-start) % 2 == 0, "Invalid ANMF size")
                for kind, a, b in chunks(data, start + 16, end):
                    if (b-a) % 2:
                        odd.add(kind)
        require(count == len(inputs) and target in odd, "Missing odd WebP subchunk coverage")
        with Image.open(path) as movie:
            require(movie.n_frames == count, "WebP frame count changed")
            for i in range(count):
                movie.seek(i)
                movie.load()
        outputs.append(path)
    return outputs


def conversion(run, root):
    preview = io.BytesIO()
    Image.new("RGB", (24, 18), "red").save(preview, "JPEG")
    thumb = preview.getvalue()
    tiff = (struct.pack("<2sHIHHHIII", b"II", 42, 8, 1, 274, 3, 1, 1, 26)
            + struct.pack("<HHHIIHHIIHHIII", 3, 259, 3, 1, 6, 513, 4, 1, 68,
                          514, 4, 1, len(thumb), 0) + thumb)
    Image.new("RGB", (500, 330), "green").save(root / "src.jpg", exif=b"Exif\0\0" + tiff)
    run("src.jpg", "--exif", "--bw", "--size", "128", "--format", "jpeg", "--output", "gray.jpg")
    jpg = root / "gray.jpg"
    with Image.open(jpg) as result:
        require(result.getexif().get(274) == 1 and result.mode == "L" and thumb not in jpg.read_bytes(),
                "Transformed JPEG lost EXIF or retained a colour preview")
    la = Image.new("LA", (120, 30))
    la.putdata([(45, 0), (157, 123), (212, 255)] * 1200)
    la.save(root / "alpha.png")
    run("alpha.png", "--format", "bmp", "--output", "alpha.bmp")
    bmp = root / "alpha.bmp"
    with Image.open(bmp) as result:
        require(result.mode == "RGBA" and result.tobytes() == la.convert("RGBA").tobytes(),
                "BMP gray or alpha changed")
    return [jpg, bmp]


def svg_links(run, root):
    doc = root / "doc"
    assets = doc / "assets"
    assets.mkdir(parents=True)
    for directory in (assets, root):
        Image.new("RGB", (24, 12), "#1155aa").save(directory / "image.png")
    output = root / "valid.png"
    for case, link in [("valid", "./assets/image.png"), ("escape", "../image.png"),
                       ("absolute", (root / "image.png").as_uri())]:
        src = doc / (case + ".svg")
        src.write_text('<svg xmlns="http://www.w3.org/2000/svg" width="24" height="12">'
                       f'<image width="24" height="12" href="{link}"/></svg>')
        run(f"doc/{src.name}", "--format", "png", "--output", case + ".png",
            expected=0 if case == "valid" else 1)
        if case != "valid":
            require(not (root / (case + ".png")).exists(), "Unsafe SVG link was published")
    with Image.open(output) as image:
        require(image.convert("RGB").getpixel((12, 6)) == (17, 85, 170), "Local SVG image missing")
    return [output]


def gradient_pdf(run, root):
    for name, height, size in [("print", "180", ["--size", "w20cm"]), ("fraction", "4.4", [])]:
        src = root / (name + ".svg")
        src.write_text(f'<svg xmlns="http://www.w3.org/2000/svg" width="320" height="{height}">'
                       '<defs><linearGradient id="g"><stop stop-color="red"/>'
                       '<stop offset="1" stop-color="blue"/></linearGradient></defs>'
                       f'<g opacity=".8"><rect width="320" height="{height}" fill="url(#g)"/></g></svg>')
        pdf = src.with_suffix(".pdf")
        run(src.name, "--format", "pdf", *size, "--output", pdf.name)
        data = pdf.read_bytes()
        require(b"/Subtype /Form" in data and b"/ShadingType 2" in data, "Lost vector gradient")
        if name == "print":
            [render] = run_pages(pdf, 1)
            with Image.open(render) as im:
                rgb = im.convert("RGB").getpixel((im.width//2, im.height//2))
                require(max(abs(v-w) for v, w in zip(rgb, (153, 51, 153))) < 5, "Scaled gradient")
        else:
            matrix = re.search(rb"/PatternType 2 /Matrix \[([^]]+)\]", data)
            require(matrix and abs(abs(float(matrix[1].split()[3])) - float(height)) < .001,
                    "Form gradient got the page's fractional scale twice")
    for i, word in enumerate(["First", "Second"]):
        (root / f"font{i}.svg").write_text(
            '<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180">'
            '<defs><linearGradient id="g"><stop stop-color="red"/>'
            '<stop offset=".5" stop-color="red"/><stop offset=".5" stop-color="blue"/>'
            '<stop offset="1" stop-color="blue"/></linearGradient></defs>'
            '<rect width="320" height="80" fill="url(#g)"/>'
            f'<text x="15" y="150" font-family="Arial" font-size="43">{word}</text></svg>')
    run("font0.svg", "font1.svg", "--merge", "--output", "merged")
    [merged] = (root / "merged").rglob("*.pdf")
    data = merged.read_bytes()
    names = re.findall(rb"/BaseFont /([A-Z]{6})\+", data)
    require(len(names) == 4 and len(set(names)) == 2, "Missing or reused subset prefix")
    bounds = re.findall(rb"/Bounds \[([^]]*)\]", data)
    require(len(bounds) == 2, "Missing stitched gradients")
    for group in bounds:
        values = [0., *map(float, group.split()), 1.]
        require(all(a < b for a, b in zip(values, values[1:])), "Invalid stitching bounds")
    pages = run_pages(merged, 2)
    for path in pages:
        with Image.open(path) as im:
            require(im.getpixel((150, 40))[0] > 245 and im.getpixel((170, 40))[2] > 245,
                    "Lost hard stop")
    return [root / "print.pdf", pdf, render, merged, *pages]


def cases(cut, full):
    probes = [albums, animation, scan, depth, conversion, svg_links]
    if full:
        probes.extend([vector_pdf, merge, help_text, mixed_light, webp_padding, gradient_pdf])
        if cut:
            probes.append(mixed_cut)
    else:
        probes.append(document)
    return probes


def run_cases(execute, apps, work, full):
    measurements = []
    failures = []
    for index, exe in enumerate(apps):
        cut = exe.name == "SeaMaestroCut.exe"
        for number, probe in enumerate(cases(cut, full)):
            # Leave room for nested output names and extracted DLLs in long TEMP paths.
            folder = work / f"{index}-{number}"
            folder.mkdir()
            calls = 0

            def run(*args, expected=0, lang="en"):
                nonlocal calls
                options = () if probe in (mixed_cut, help_text) else ("--nocut",)
                log = execute(exe, folder, *options, *args, expected=expected, lang=lang)
                calls += 1
                return log

            run.cut = cut
            try:
                paths = probe(run, folder)
                require(paths and calls, "Missing probe evidence")
                measurements.append(dict(smoke=exe.name, case=probe.__name__,
                                         calls=calls, artifacts=[digest(path) for path in paths]))
                if probe is mixed_light:
                    measurements[-1]["paper_rgb"] = run.paper_rgb
            except (OSError, subprocess.SubprocessError, ValueError, KeyError, EOFError) as exc:
                reason = str(exc) if type(exc) is ValueError else type(exc).__name__
                failures.append(f"{exe.name}/{probe.__name__}: {reason}")
    require(not failures, " | ".join(failures))
    return measurements


def verify(rows, apps):
    expected = [(name, probe.__name__) for name in apps
                for probe in cases(name == "SeaMaestroCut.exe", True)]
    require([(row["smoke"], row["case"]) for row in rows] == expected, "Incomplete canary coverage")
    for row in rows:
        if row["case"] == mixed_light.__name__:
            samples = row["paper_rgb"]
            require(len(samples) == 3 and all(len(rgb) == 3 and all(
                type(v) is int and 0 <= v <= 255 for v in rgb) for rgb in samples),
                "Missing mixed-light observations")
        require(row["calls"] > 0 and row["artifacts"]
                and all(re.fullmatch("[a-f0-9]{64}", h) for h in row["artifacts"]),
                "Missing canary evidence")
