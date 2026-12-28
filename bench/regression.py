"""Run a reproducible subset of release checks against explicit Windows binaries."""
import argparse
import csv
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time

from PIL import Image, ImageChops, ImageOps


# Isolated Python (-I) does not add the script directory to sys.path.
_spec = importlib.util.spec_from_file_location("canaries", Path(__file__).with_name("canaries.py"))
canaries = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(canaries)


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def digest(file):
    with file.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def checked(file, expected):
    require(file.is_file() and file.resolve() == file and digest(file) == expected.lower(),
            "Reference or input integrity error")


def load(file):
    def unique(pairs):
        result = dict(pairs)
        require(len(result) == len(pairs), "Duplicate catalogue property")
        return result
    return json.loads(file.read_text(encoding="utf-8-sig"), object_pairs_hook=unique)


def copy_input(source, work, expected):
    # Never hand the candidate an original photograph or a writable reference.
    inputs = work / "inputs"
    inputs.mkdir(exist_ok=True)
    copy = inputs / source.name
    with source.open("rb") as src, copy.open("xb") as dest:
        shutil.copyfileobj(src, dest)
    checked(copy, expected)
    return copy


def invoke(exe, work, args, expected=0, **options):
    env = {k: v for k, v in os.environ.items()
           if not k.upper().startswith(("SEAMAESTRO_", "ORT_", "ONNXRUNTIME_", "OMP_", "RAYON_"))}
    env.update(TEMP=str(work), TMP=str(work), LOCALAPPDATA=str(work.resolve() / "profile"),
               SEAMAESTRO_RUNTIME_DIR=str(work / "runtime"), **options)
    result = subprocess.run([exe, *args], cwd=work, env=env,
                            stdin=subprocess.DEVNULL, capture_output=True, timeout=240)
    require(result.returncode == expected, f"Conversion exited {result.returncode}, expected {expected}")
    return (result.stdout + result.stderr).decode("utf-8", "replace")


def execute(exe, work, *args, expected=0, lang="en", **options):
    return invoke(exe, work, [*args, "--lang", lang, "--nopause"], expected, **options)


def scan_cases(catalog, full):
    """Private Scan controls. Preserve the exact pixels above each removed strip."""
    ref = load(catalog / "scan.json")
    require(re.fullmatch("[0-9a-f]{64}", ref["binary"]), "Invalid Scan reference binary")
    for entry, name in zip(ref["cases"], ("margin", "shadow", "fill"), strict=True):
        source = (catalog / "scan" / (name + ".jpg")).absolute()
        require(entry["name"] == name, "Unexpected Scan control")
        checked(source, entry["input"])
        trims = range(16, 33) if name == "margin" else (0,)
        for trim, expected in zip(trims, entry["outputs"], strict=True):
            require(re.fullmatch("[0-9a-f]{64}", expected), "Invalid Scan output digest")
            if full or trim <= 17:
                yield source, dict(input=entry["input"], reference_exe=ref["binary"],
                                   case=name, bottom=trim, expected=expected)


def check_scan(catalog, apps, work, full):
    results = []
    for source, case in scan_cases(catalog, full):
        trim = case["bottom"]
        folder = work / (case["case"] + str(trim))
        folder.mkdir()
        if trim:
            with Image.open(source) as image:
                rgb = ImageOps.exif_transpose(image).convert("RGB")
                require(rgb.height > trim, "Scan control too short")
                src = folder / "input.bmp"
                rgb.crop((0, 0, rgb.width, rgb.height - trim)).save(src)
        else:
            src = copy_input(source, folder, case["input"])
        staged = digest(src)
        for app in apps:
            out = folder / (app.stem + ".jpg")
            execute(app, folder, src, "--nocut", "--scan", "--format", "jpeg", "--quality", "85", "--output", out)
            checked(src, staged)
            actual = digest(out)
            results.append(dict(case, exe=app.name, output=actual, byte_identical=actual == case["expected"]))
        checked(source, case["input"])
    return results


def cut_inputs(catalog, root, full):
    samples = load(catalog / "cut.json")
    require(isinstance(samples, list) and samples and
            len({r["file"] for r in samples}) == len(samples), "Missing or duplicate Cut inputs")
    for sample in samples:
        path = Path(sample["file"])
        require(not path.anchor and ".." not in path.parts and isinstance(sample["alpha"], bool)
                and all(re.fullmatch("[a-f0-9]{64}", sample[k]) for k in ("input", "cpu", "dml")),
                "Invalid Cut sample")
    partial = [s for s in samples if s["alpha"] is True]
    require(partial and any(s["alpha"] is False for s in samples), "Incomplete Cut inventory")
    for entry in samples if full else partial[:1]:
        path = (root / entry["file"]).resolve(strict=True)
        require(path.is_relative_to(root), "Cut source outside data root")
        checked(path, entry["input"])
        yield path, entry


def refinement_input(catalog, root):
    ref = load(catalog / "cut-refine.json")
    require(isinstance(ref["size"], int) and ref["size"] > 1024 and
            all(re.fullmatch("[a-f0-9]{64}", ref[k]) for k in ("output", "binary")),
            "Invalid refinement reference")
    [(path, entry)] = cut_inputs(catalog, root, False)
    require(entry["input"] == ref["input"], "Refinement source mismatch")
    return path, ref


def cut_outputs(target, sources, size):
    # An explicit output directory can contain a batch subdirectory. Bind
    # each result to its input by the exact expected basename, never by order.
    expected = [path.stem + f"_l{size}_cut.png" for path in sources]
    paths = list(target.rglob("*.png"))
    found = {path.name: path for path in paths}
    require(len(found) == len(paths) == len(expected) and set(found) == set(expected)
            and all(path.resolve().parent.is_relative_to(target.resolve()) for path in paths),
            "Missing, duplicate or unexpected Cut output")
    return [found[name] for name in expected]


def check_cut(args, root, work, light, cut, ep, refine=False):
    if refine:
        path, ref = refinement_input(args.catalog, root)
        size = ref["size"]
        sources = [(path, dict(input=ref["input"], alpha=True, cpu=ref["output"]))]
    else:
        size = 1024
        sources = cut_inputs(args.catalog, root, args.profile == "full")
    inputs = [(copy_input(p, work, entry["input"]), entry) for p, entry in sources]
    target = work / "out"
    target.mkdir()
    # Keep the same size, refinement policy and batch shape as the archived Cut comparison.
    flags = [] if refine else ["--no-refine"]
    log = execute(cut, work, *(p for p, _ in inputs), "--ep", ep, "--size", str(size),
                  *flags, "--format", "png", "--profile", "--output", target,
                  SEAMAESTRO_ORT_LOG="1")
    provider = {"dml": "DmlExecutionProvider", "cpu": "CPUExecutionProvider"}[ep]
    require(f"All nodes placed on [{provider}]" in log, "Requested provider not confirmed")
    outputs = cut_outputs(target, [path for path, _ in inputs], size)
    results = []
    for (path, record), output in zip(inputs, outputs, strict=True):
        checked(path, record["input"])
        actual = digest(output)
        row = dict(input=record["input"], output=actual, expected=record[ep],
                   byte_identical=actual == record[ep], provider=provider)
        if refine:
            match = re.search(r"One full pass and (\d+) regions of (\d+) px", log)
            require(match and int(match[1]) >= 2 and "cut de-fringe" in log
                    and "Skipped the final edge touch-up" not in log,
                    "Edge refinement or de-fringe not confirmed")
            row.update(regions=int(match[1]), tile=int(match[2]), size=size, reference_exe=ref["binary"])
        with Image.open(output) as img:
            require("A" in img.getbands() and max(img.size) == size, "Missing alpha or unexpected size")
            alpha = img.getchannel("A")
        require(alpha.getextrema()[0] < alpha.getextrema()[1], "Uniform Cut mask")
        if record["alpha"]:
            control_file = work / f"source-{len(results)}.png"
            execute(light, work, path, "--size", str(size), "--format", "png", "--output", control_file)
            with Image.open(control_file) as ctrl:
                source = ctrl.getchannel("A")
            require(source.size == alpha.size and source.getextrema() == (0, 255)
                    and sum(source.histogram()[1:255]) > 0, "Unsuitable transparency control")
            # Subtraction saturates at zero. A positive value is a real opacity increase.
            row["raised"] = sum(ImageChops.subtract(alpha, source).histogram()[1:])
        if args.save_diffs and (not row["byte_identical"] or row.get("raised")):
            group = "refine" if refine else "cut-" + ep
            dest = args.save_diffs / f"{group}-{len(results):03}.png"
            shutil.copyfile(output, dest)
            checked(dest, actual)
        results.append(row)
    return results


def bind_pipeline(catalog, pin, rows, control, inputs):
    """Bind a separately approved combined render to BOTH standalone references."""
    path = catalog / "crop-scan.json"
    checked(path, pin)
    info = load(path)
    require(info["approved_at"] and info["decision"] == "approved"
            and re.fullmatch("[a-f0-9]{64}", info["binary"]),
            "Missing pipeline approval")
    checked(catalog / "crop-default.json", info["crop"])
    checked(catalog / "scan.json", info["scan"])
    # Match the complete archived inventory before selecting a quick subset.
    ordered = [{"mode": "control", "base": control}, *select_frames(rows, True)]
    approved = {}
    for old, item in zip(ordered, info["outputs"], strict=True):
        mode, source = old["mode"], inputs[old["base"] + ".jpg"]
        decision = item["decision"]
        require(item["mode"] == mode and item["input"] == source
                and re.fullmatch("[0-9a-f]{64}", item["output"])
                and (decision == "control" if mode == "control" else
                     re.fullmatch("cropped|kept-frame|no-candidates|rejected-by-\\w+", decision)),
                "Invalid combined inventory")
        approved[mode, source] = item
    require(len(approved) == len(ordered), "Duplicate combined input")
    return approved


def crop_reference(catalog, root, *, combined=False):
    # The owner's external catalogue pins the approval, which pins the table and outputs.
    index = load(catalog / "frozen_references.json")
    active = index["active"]
    require(re.fullmatch(r"seals_[a-z0-9_]+", active), "Invalid selection")
    seal = root / "VarTest" / "_g0_manifest" / active
    approval = seal / "approval.json"
    checked(approval, index["approvals"][active])
    info = load(approval)
    require(info["decision"] and info["approved_at"] and info["source"] and info["proposal"] == active
            and re.fullmatch("[a-f0-9]{40}", info["product_tree"]),
            "Invalid approval")
    flag1, ref, flag2, table = info["v5_options"]
    ref, table = Path(ref), Path(table)
    require((flag1, flag2) == ("-RefManifest", "-FrozenRefs") and
            ref.parent == table.parent == seal, "Unexpected reference location")
    checked(ref, info["reference"])
    checked(table, info["checksum_table"])
    entries = {}
    for line in table.read_text(encoding="utf-8-sig").splitlines():
        if line.strip() and not line.startswith("#"):
            sha, name = line.split()
            require(Path(name).name == name and ":" not in name and name not in entries, "Invalid table")
            checked(seal / name, sha)
            entries[name] = sha.lower()
    controls = [p for p, h in entries.items() if h == info["nocrop"] and p.endswith("_nocrop.jpg")]
    require(len(controls) == 1 and entries.get(ref.name) == info["reference"], "Missing control")
    control = controls[0].removesuffix("_nocrop.jpg")
    with ref.open(encoding="utf-8-sig", newline="") as stream:
        rows = list(csv.DictReader(stream))
    require("capture.json" in entries, "No authenticated source hashes")
    inputs = load(seal / "capture.json")["inputs"]
    require(set(inputs) == {r["base"] + ".jpg" for r in rows}, "Source catalogue differs")
    if combined and "combined" in index:
        approved = bind_pipeline(catalog, index["combined"], rows, control, inputs)
        for row in rows:
            item = approved[row["mode"], inputs[row["base"] + ".jpg"]]
            row["combined_output"] = item["output"]
            row["combined_decision"] = item["decision"]
        return rows, control, approved["control", inputs[control + ".jpg"]]["output"], index["combined"], inputs
    return rows, control, info["nocrop"], info["reference"], inputs


def scene_names(inputs, scenes):
    # Extra cases are pinned independently of candidate output, one input per scenario.
    require(isinstance(scenes, dict) and scenes, "Missing scenario selection")
    names = {h: Path(name).stem for name, h in inputs.items()}
    require(len(names) == len(inputs) and all(scenes) and
            len(set(scenes.values())) == len(scenes) and set(scenes.values()) <= names.keys(),
            "Duplicate or stale scenario selection")
    return {names[h] for h in scenes.values()}


def select_frames(rows, full, extra=()):
    pairs = {}
    for row in rows:
        mode, base = row["mode"], row["base"]
        require(mode in ("legacy", "region") and base and Path(base).name == base and
                ":" not in base and row["exitcode"] == "0" and
                row["name"] == base + "_l2000_q40_crop_scan.jpg" and
                row["verdict"] == ("rejected-by-" + row["marker_kind"] if row["marker_kind"] else
                                   "no-candidates" if row["hyp"] == "0" else "cropped") and
                row["marker"] == ("1" if row["marker_kind"] else "") and
                re.fullmatch("[0-9a-fA-F]{64}", row["sha256"]), "Invalid frozen row")
        pair = pairs.setdefault(base, {})
        require(mode not in pair, "Duplicate frozen row")
        pair[mode] = row
    require(pairs and all(len(pair) == 2 for pair in pairs.values()), "Incomplete mode pairs")
    groups = set()
    for name, pair in sorted(pairs.items()):
        signature = tuple((pair[m]["verdict"], pair[m]["marker_kind"]) for m in ("legacy", "region"))
        if full or signature not in groups or name in extra:
            yield pair["legacy"]
            yield pair["region"]
        groups.add(signature)


def crop_decision(log):
    candidates = re.search(r"\bhypotheses=(\d+)", log)
    require(candidates, "Missing Crop diagnostics")
    if int(candidates[1]) == 0:
        return "no-candidates"
    if "-> keep frame" in log:
        return "kept-frame"
    if rejection := re.search(r"warp_fallback reason=(\w+)", log):
        return "rejected-by-" + rejection[1]
    if "warp_fallback res=" in log:
        return "rejected-by-residual"
    require("warp dst=" in log and "gauss_degen=0" in log and "warp fallback" not in log,
            "Missing or failed warp")
    return "cropped"


def pixel_diff(old, new, output):
    # Absolute differences at matching coordinates, without resampling. Magenta
    # marks the non-overlapping strips instead of hiding a changed page size.
    with Image.open(old) as a, Image.open(new) as b:
        w, h = min(a.width, b.width), min(a.height, b.height)
        box = (0, 0, w, h)
        delta = ImageChops.difference(a.crop(box).convert("RGB"), b.crop(box).convert("RGB"))
        canvas = Image.new("RGB", (max(a.width, b.width), max(a.height, b.height)))
        for image in (a, b):
            canvas.paste((255, 0, 255), (0, 0, image.width, image.height))
        canvas.paste(delta)
        canvas.save(output, compress_level=1)
        return a.size


def save_crop(args, work, source, target, idx, record, options, env):
    if not args.save_diffs or (record["byte_identical"] and record["decision"] == record["approved"]):
        return
    folder = args.save_diffs / f"{idx:03}-{record['mode']}"
    folder.mkdir()
    shutil.copyfile(target, folder / "current.jpg")
    checked(folder / "current.jpg", record["output"])
    if args.reference:
        old = folder / "reference.jpg"
        log = execute(args.reference, work, source, *options, "--output", old, **env)
        checked(source, record["input"])
        checked(old, record["expected"])
        record["reference_decision"] = "control" if not idx else crop_decision(log)
        record["reference_method"] = crop_method(log)
        record["reference_pixels"] = pixel_diff(old, target, folder / "difference.png")


def crop_method(log):
    result = re.search(r"pick reason=([a-z0-9_]+)", log)
    return result[1] if result else None


def crop_samples(args, root, *, combined=False):
    records = crop_reference(args.catalog, root, combined=combined)
    rows, control, expected, ref, inputs = records
    scan = root / "VarTest" / "scan"
    files = {p.name for p in scan.iterdir() if p.is_file()}
    require(files == {r["base"] + ".jpg" for r in rows} and control + ".jpg" in files,
            "Frame inventory differs from approved reference")
    full = args.profile == "full"
    extra = () if full else scene_names(inputs, load(args.catalog / "crop-scenes.json"))
    selected = list(select_frames(rows, full, extra))
    require(full or len(selected) >= 12, "Quick needs at least six distinct scene pairs")
    return records, scan, selected


DROP_EXE = "SeaMaestrocrop.exe"


def desktop_reference(catalog, inputs):
    ref = load(catalog / "crop-default.json")
    outputs = ref["outputs"]
    require(ref["preset"] == DROP_EXE and len(inputs) == len(outputs) > 0
            and set(outputs) == set(inputs.values()), "Invalid folder-drop inventory")
    for source, entry in outputs.items():
        require(all(re.fullmatch("[0-9a-f]{64}", h)
                    for h in (ref["binary"], source, entry["sha256"], entry["rgb"]))
                and len(entry["pixels"]) == 2 and all(type(n) is int and n > 0 for n in entry["pixels"]),
                "Invalid folder-drop reference")
    return ref


def drop_folder(light, work, preset, sources, suffix):
    # Simulate Explorer's command line. Do not pass even --output or --nopause.
    work.mkdir()
    app = work / preset
    binary = digest(light)
    shutil.copyfile(light, app)
    checked(app, binary)
    copies = [copy_input(path, work, sha) for path, sha in sources]
    invoke(app, work, [work / "inputs"])
    checked(app, binary)
    for path, (_, sha) in zip(copies, sources, strict=True):
        checked(path, sha)
    out = work / "SeaMaestroResized"
    expected = [out / (p.stem + suffix) for p in copies]
    require(expected and len(set(expected)) == len(expected) and
            {p for p in out.rglob("*") if p.is_file()} == set(expected)
            and all(p.resolve() == p for p in expected), "Missing or unexpected folder-drop files")
    return expected


def jpeg_info(path):
    with Image.open(path) as im:
        require(im.format == "JPEG" and im.mode == "RGB", "Expected a colour JPEG")
        return list(im.size), bool(im.info.get("progressive")), hashlib.sha256(im.tobytes()).hexdigest()


def compare_files(folder, old, new):
    folder.mkdir()
    shutil.copyfile(new, folder / "current.jpg")
    if old:
        shutil.copyfile(old, folder / "reference.jpg")
        pixel_diff(old, new, folder / "difference.png")


def crop_review(rows, decisions):
    """Keep measured changes intact. Reuse a visual decision only for the same image pair."""
    require(rows and isinstance(decisions, dict), "Invalid review inventory")
    seen = set()
    counts = dict(unchanged=0, improved=0, pending=0, regressed=0)
    for row in rows:
        source = row["input"]
        require(source not in seen, "Duplicate review frame")
        seen.add(source)
        identical = row["output"] == row["expected"]
        require(row["progressive"] is True and row["byte_identical"] is identical,
                "Invalid JPEG or inconsistent reference measurement")
        verdict = "unchanged" if identical else "pending"
        if source in decisions:
            decision = decisions[source]
            require(not identical and isinstance(decision, dict)
                    and all(decision.get(k) == row[k] for k in ("expected", "output"))
                    and decision.get("verdict") in ("unchanged", "improved", "regressed")
                    and isinstance(decision.get("reason"), str) and decision["reason"].strip(),
                    "Stale or incomplete visual decision")
            verdict = decision["verdict"]
            row["reason"] = decision["reason"].strip()
        row["visual"] = verdict
        counts[verdict] += 1
    require(decisions.keys() <= seen, "Review includes an untested image")
    return counts


def review_exit(counts):
    if counts["regressed"]:
        return 1
    return 2 if counts["pending"] else 0


def check_crop(args, root, work, light):
    records, scan, selected = crop_samples(args, root)
    inputs = records[-1]
    ref = desktop_reference(args.catalog, inputs)
    sources = [(scan / name, inputs[name]) for name in
               dict.fromkeys(row["base"] + ".jpg" for row in selected)]
    for src, sha in sources:
        checked(src, sha)
    images = drop_folder(light, work / "release", DROP_EXE, sources, "_q85_crop.jpg")
    prior = None
    if args.reference:
        require(digest(args.reference) == ref["binary"], "Wrong folder-drop reference binary")
        prior = drop_folder(args.reference, work / "previous", DROP_EXE, sources, "_q85_crop.jpg")
    result = []
    for i, ((src, sha), image) in enumerate(zip(sources, images, strict=True)):
        checked(src, sha)
        entry = ref["outputs"][sha]
        if prior:
            checked(prior[i], entry["sha256"])
            require(jpeg_info(prior[i]) == (entry["pixels"], True, entry["rgb"]),
                    "Inconsistent approved JPEG")
        pixels, progressive, rgb = jpeg_info(image)
        actual = digest(image)
        same = (actual == entry["sha256"] and pixels == entry["pixels"]
                and rgb == entry["rgb"] and progressive)
        result.append(dict(preset=DROP_EXE, input=sha, reference_exe=ref["binary"], output=actual,
                           expected=entry["sha256"], pixels=pixels, rgb=rgb,
                           progressive=progressive, byte_identical=same))
        if not same and args.save_diffs:
            folder = args.save_diffs / f"drop-{i+1:03}"
            compare_files(folder, prior[i] if prior else None, image)
            if args.crop_review:
                shutil.copyfile(src, folder / "source.jpg")
                for name, value in (("source.jpg", sha), ("reference.jpg", entry["sha256"]),
                                    ("current.jpg", actual)):
                    checked(folder / name, value)
                result[-1]["comparison"] = folder.name
    require(desktop_reference(args.catalog, inputs) == ref and crop_reference(args.catalog, root) == records,
            "References changed during test")
    return result


def order_matches(row, entry):
    w, h = entry["pixels"]
    scaled = [max(1, n * 2000 // max(w, h)) for n in (w, h)]
    return (row["native_pixels"] == row["bmp_pixels"] == entry["pixels"]
            and row["native_rgb"] == entry["rgb"]
            and row["combined_pixels"] == row["split_pixels"] == scaled
            and row["combined_rgb"] == row["split_rgb"]
            and bool(re.fullmatch("[0-9a-f]{64}", row["combined_rgb"])))


def aspect_ratio(pixels):
    return max(pixels) / min(pixels)


def check_crop_order(args, root, work, light):
    # A lossless intermediate fixes the page BEFORE scan, size and quality.
    # The JPEG container may differ (e.g. ICC), so compare all decoded pixels.
    records, scan, selected = crop_samples(args, root)
    inputs = records[-1]
    ref = desktop_reference(args.catalog, inputs)
    names = list(dict.fromkeys(row["base"] + ".jpg" for row in selected))
    if args.profile == "quick":
        # A large input can simply be a fallback that retained the whole frame.
        # Prefer the largest change in aspect, independent of EXIF rotation.
        def aspect_change(name):
            checked(scan / name, inputs[name])
            with Image.open(scan / name) as im:
                before = aspect_ratio(im.size)
            after = aspect_ratio(ref["outputs"][inputs[name]]["pixels"])
            return max(before / after, after / before)
        names = [max(names, key=aspect_change)]
    result = []
    for start in range(0, len(names), 8):
        with tempfile.TemporaryDirectory(dir=work) as tmp:
            batch = Path(tmp)
            sources = [(scan / name, inputs[name]) for name in names[start:start + 8]]
            for src, sha in sources:
                checked(src, sha)
            bmps = drop_folder(light, batch / "crop", "SeaMaestrocrop_bmp.exe", sources, "_crop.bmp")
            pages = [(p, digest(p)) for p in bmps]
            native = drop_folder(light, batch / "native", "SeaMaestro.exe", pages, "_q85.jpg")
            split = drop_folder(light, batch / "split", "SeaMaestro_scan_l2000_q40.exe",
                                pages, "_l2000_q40_scan.jpg")
            combined = drop_folder(light, batch / "combined", "SeaMaestro_crop_scan_l2000_q40.exe",
                                   sources, "_l2000_q40_crop_scan.jpg")
            for (src, sha), bmp, jpg, first, direct in zip(sources, bmps, native, split, combined, strict=True):
                checked(src, sha)
                with Image.open(bmp) as im:
                    require(im.format == "BMP", "Expected lossless Crop intermediate")
                    row = dict(input=sha, bmp_pixels=list(im.size))
                for key, file in (("native", jpg), ("split", first), ("combined", direct)):
                    row[key + "_pixels"], _, row[key + "_rgb"] = jpeg_info(file)
                row["same_page"] = order_matches(row, ref["outputs"][sha])
                if not row["same_page"] and args.save_diffs:
                    compare_files(args.save_diffs / f"order-{len(result)+1:03}", first, direct)
                result.append(row)
    require(desktop_reference(args.catalog, inputs) == ref and crop_reference(args.catalog, root) == records,
            "References changed during test")
    return result


def check_crop_scan(args, root, work, light):
    records, scan, selected = crop_samples(args, root, combined=True)
    rows, control, expected, ref, inputs = records
    print(f"Crop/Scan: {len(selected)}/{len(rows)} frozen outputs + control", flush=True)
    result = []
    staged = {}
    for idx, row in enumerate([dict(mode="control", base=control, sha256=expected), *selected]):
        name, mode = row["base"], row["mode"]
        if name not in staged:
            path = scan / (name + ".jpg")
            require(path.resolve().parent == scan, "Invalid scan path")
            original = inputs[path.name]
            staged[name] = copy_input(path, work, original), original
        source, original = staged[name]
        target = work / f"{idx}.jpg"
        env = {} if mode == "control" else {"SEAMAESTRO_CROP_DEBUG": "1"}
        if mode == "region":
            env["SEAMAESTRO_CROP_SCORE"] = "region"
        flags = [] if mode == "control" else ["--crop"]
        options = ["--size", "2000", "--quality", "40", "--format", "jpeg", *flags, "--scan"]
        log = execute(light, work, source, *options, "--output", target, **env)
        checked(source, original)
        actual = digest(target)
        decision = "control" if mode == "control" else crop_decision(log)
        with Image.open(target) as image:
            require(image.format == "JPEG", "Unexpected output format")
            image.load()
            geometry = image.size
            progressive = bool(image.info.get("progressive"))
        reference_hash = row.get("combined_output", row["sha256"]).lower()
        result.append(dict(mode=mode, input=original, output=actual, pixels=geometry,
                           progressive=progressive, decision=decision,
                           approved=row.get("combined_decision", row.get("verdict", "control")),
                           expected=reference_hash, manifest=ref, byte_identical=actual == reference_hash))
        record = result[-1]
        record["method"] = crop_method(log)
        save_crop(args, work, source, target, idx, record, options, env)
        if idx and idx % 10 == 0:
            print(f"Crop/Scan: {idx}/{len(selected)}", flush=True)
        if decision == "kept-frame" or decision.startswith("rejected-by-"):
            # Crop requires a full JPEG decode, while plain downscaling can use
            # a reduced DCT. Compare like-for-like before testing frame retention.
            native = []
            for label, switches in (("scan", []), ("attempt", ["--crop"])):
                out = work / f"{idx}-{label}.jpg"
                diagnostic = execute(light, work, source, "--size", "100%", "--quality", "40",
                                     "--format", "jpeg", *switches, "--scan", "--output", out, **env)
                if switches:
                    require(crop_decision(diagnostic) == decision, "Fallback changed at native size")
                native.append(digest(out))
            result[-1].update(native_scan=native[0], native_fallback=native[1])
            checked(source, original)
    require(crop_reference(args.catalog, root, combined=True) == records, "References changed during test")
    return result


def core(apps):
    script = Path(__file__).resolve().parents[1] / ".github/scripts/smoke_release.py"
    env = {k: v for k, v in os.environ.items() if not k.upper().startswith(("SEAMAESTRO_", "ORT_", "RAYON_"))}
    subprocess.run([sys.executable, "-I", "-B", script, *apps], check=True, timeout=480, env=env)
    return [{"smoke": app.name} for app in apps]


def release_rows(report, hashes):
    require("crop_review" not in report, "Development reviews cannot authorize a release")
    require(report["profile"] == "full" and report["binaries"] == hashes,
            "Need a full report for this exact pair of executables")
    suites = report["suites"]
    require(set(suites) == {"core", "canary", "scan", "crop", "crop-order", "crop-scan", "cut-cpu", "cut-dml", "refine"},
            "Missing or unexpected release suite")
    for name, suite in suites.items():
        require("error" not in suite and suite["measurements"] and
                all(suite[field] == 0 for field in
                    ("raised", "changed", "different_decisions", "invalid_fallbacks")),
                f"Unresolved release differences in {name}")
    results = {name: suite["measurements"] for name, suite in suites.items()}
    require(results["core"] == [{"smoke": name} for name in hashes], "Missing distribution checks")
    canaries.verify(results["canary"], hashes)
    return results


def verify_full(report, hashes, catalog, root):
    # Reconstruct the inventory from the trusted catalogues. A summary alone
    # cannot prove that all files ran or that a specific binary was tested.
    results = release_rows(report, hashes)
    expected_scan = (dict(case, exe=name, output=case["expected"], byte_identical=True)
                     for _, case in scan_cases(catalog, True) for name in hashes)
    require(results["scan"] == list(expected_scan), "Incomplete or changed Scan controls")
    rows, control, expected, manifest, inputs = crop_reference(catalog, root, combined=True)
    desktop = desktop_reference(catalog, inputs)
    pairs = list(select_frames(rows, True))
    names = dict.fromkeys(r["base"] + ".jpg" for r in pairs)
    for file, row, order in zip(names, results["crop"], results["crop-order"], strict=True):
        sha = inputs[file]
        entry = desktop["outputs"][sha]
        require(row["preset"] == DROP_EXE and row["reference_exe"] == desktop["binary"]
                and row["input"] == order["input"] == sha and row["progressive"] is True
                and row["pixels"] == entry["pixels"] and row["rgb"] == entry["rgb"]
                and row["byte_identical"] is True and row["output"] == row["expected"] == entry["sha256"],
                "Folder-drop result disagrees with the reference")
        require(order["same_page"] is True and order_matches(order, entry), "Crop order mismatch")
    frozen = [dict(base=control, mode="control", sha256=expected, verdict="control"), *pairs]
    for row, ref in zip(results["crop-scan"], frozen, strict=True):
        name = ref["base"] + ".jpg"
        checked(root / "VarTest" / "scan" / name, inputs[name])
        require(row["manifest"] == manifest and row["input"] == inputs[name]
                and row["mode"] == ref["mode"]
                and row["decision"] == row["approved"] == ref.get("combined_decision", ref["verdict"])
                and row["byte_identical"]
                and row["output"] == row["expected"] == ref.get("combined_output", ref["sha256"]).lower(),
                "Crop record disagrees with the approved inventory")
        if row["decision"].startswith("rejected-by-") or row["decision"] == "kept-frame":
            require(row["native_scan"] == row["native_fallback"], "Unverified frame retention")
    samples = [entry for _, entry in cut_inputs(catalog, root, True)]
    _, edge = refinement_input(catalog, root)
    for suite, ep in (("cut-cpu", "cpu"), ("cut-dml", "dml"), ("refine", "cpu")):
        refs = samples if suite != "refine" else [dict(input=edge["input"], cpu=edge["output"], alpha=True)]
        provider = "CPUExecutionProvider" if ep == "cpu" else "DmlExecutionProvider"
        for row, ref in zip(results[suite], refs, strict=True):
            require(row["input"] == ref["input"] and row["provider"] == provider
                    and row["byte_identical"] and row["output"] == row["expected"] == ref[ep]
                    and (not ref["alpha"] or row["raised"] == 0), "Cut record disagrees with catalogue")
            if suite == "refine":
                require(row["regions"] >= 2 and row["size"] == edge["size"]
                        and row["reference_exe"] == edge["binary"], "Unverified edge refinement")


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("profile", choices=("quick", "full"))
    crop_suites = ("crop", "crop-order", "crop-scan")
    p.add_argument("--only", choices=(*crop_suites, "scan", "cut", "core", "refine", "canary"))
    p.add_argument("--ep", choices=("cpu", "dml", "both"))
    p.add_argument("--bin-dir", type=Path, required=True)
    p.add_argument("--data", type=Path, default=os.environ.get("SEAMAESTRO_BENCH"))
    p.add_argument("--catalog", type=Path, default=Path(__file__).parent / "input")
    p.add_argument("--report", type=Path, required=True)
    p.add_argument("--save-diffs", type=Path, help="New private folder for changed outputs")
    p.add_argument("--reference-bin-dir", type=Path, help="Reproduce approved Crop images for comparisons")
    p.add_argument("--crop-review", action="store_true", help="Development only. Exit 2 for pending photos")
    p.add_argument("--decisions", type=Path, help="Visual decisions bound to inputs and both JPEG hashes")
    p.add_argument("--verify-full", action="store_true", help="Check a complete saved release report")
    args = p.parse_args()
    if args.crop_review and (args.only != "crop" or not args.save_diffs or not args.reference_bin_dir):
        p.error("--crop-review requires --only crop, --save-diffs and --reference-bin-dir")
    if args.decisions and not args.crop_review:
        p.error("--decisions applies only to --crop-review")
    if args.verify_full and (args.profile != "full" or args.only or args.ep
                             or args.save_diffs or args.reference_bin_dir):
        p.error("--verify-full checks the complete full profile only")
    needs_data = args.only not in ("core", "canary", "scan")
    if needs_data and not args.data:
        p.error("Specify --data or SEAMAESTRO_BENCH")
    if args.ep and args.only in ("core", *crop_suites, "refine", "canary", "scan"):
        p.error("--ep only applies to Cut")
    root = args.data.resolve(strict=True) if needs_data else None
    light = (args.bin_dir / "SeaMaestro.exe").resolve(strict=True)
    cut = (args.bin_dir / "SeaMaestroCut.exe").resolve(strict=True) if args.only not in crop_suites else None
    apps = [light, cut] if cut else [light]
    hashes = {f.name: digest(f) for f in apps}
    require(len(set(hashes.values())) == len(apps), "Expected independent builds")
    if args.verify_full:
        try:
            verify_full(load(args.report), hashes, args.catalog, root)
        except (ValueError, KeyError, OSError, TypeError, AttributeError) as exc:
            reason = str(exc) if type(exc) is ValueError else type(exc).__name__
            print(f"Release report rejected: {reason}", file=sys.stderr)
            return 1
        print("Full report matches both binaries and the local reference inventories")
        return 0
    args.reference = None
    if args.reference_bin_dir:
        if not args.save_diffs or args.only not in (None, "crop", "crop-scan"):
            p.error("--reference-bin-dir needs --save-diffs and Crop")
        args.reference = (args.reference_bin_dir / "SeaMaestro.exe").resolve(strict=True)
    reference_hash = digest(args.reference) if args.reference else None
    if args.save_diffs:
        args.save_diffs = args.save_diffs.resolve()
        if args.save_diffs.exists() or args.report.exists():
            p.error("Choose a new comparison directory and report")
        args.save_diffs.mkdir(parents=True)
    tasks = {}
    if args.only in (None, "core"):
        tasks["core"] = lambda wd: core(apps)
    if args.only in (None, "canary"):
        tasks["canary"] = lambda wd: canaries.run_cases(execute, apps, wd, args.profile == "full")
    if args.only in (None, "scan"):
        tasks["scan"] = lambda wd: check_scan(args.catalog, apps, wd, args.profile == "full")
    if args.only in (None, "crop"):
        tasks["crop"] = lambda wd: check_crop(args, root, wd, light)
    if args.only in (None, "crop-order"):
        tasks["crop-order"] = lambda wd: check_crop_order(args, root, wd, light)
    if args.only in (None, "crop-scan"):
        tasks["crop-scan"] = lambda wd: check_crop_scan(args, root, wd, light)
    if args.only in (None, "cut"):
        provider = args.ep or ("both" if args.profile == "full" else "cpu")
        for ep in ("cpu", "dml") if provider == "both" else (provider,):
            tasks["cut-" + ep] = lambda wd, ep=ep: check_cut(args, root, wd, light, cut, ep)
    if args.only == "refine" or (args.profile == "full" and args.only in (None, "cut")
                                 and args.ep != "dml"):
        tasks["refine"] = lambda wd: check_cut(args, root, wd, light, cut, "cpu", refine=True)
    records = {}
    review = {}
    with args.report.open("x", encoding="utf-8") as log:
        for name, action in tasks.items():
            start = time.monotonic()
            try:
                with tempfile.TemporaryDirectory(prefix="sm-") as folder:
                    measurements = action(Path(folder))
                require(measurements, "No measurements")
                drift = sum(not r["byte_identical"] for r in measurements if "byte_identical" in r)
                drift += sum(not r["same_page"] for r in measurements if "same_page" in r)
                violations = sum(r.get("raised", 0) for r in measurements)
                decisions = sum(r["decision"] != r["approved"] for r in measurements if "decision" in r)
                lost = sum(r["native_scan"] != r["native_fallback"] for r in measurements if "native_scan" in r)
                records[name] = dict(measurements=measurements, changed=drift, raised=violations,
                                     different_decisions=decisions, invalid_fallbacks=lost)
                if name == "core":
                    print(f"core: smoke_release.py completed for {len(measurements)} executables")
                elif name == "canary":
                    calls = sum(r["calls"] for r in measurements)
                    print(f"canary: {len(measurements)} behavioural checks, {calls} CLI calls")
                elif name == "scan":
                    print(f"scan: {len(measurements)} standalone outputs, {drift} byte differences")
                elif name == "crop":
                    print(f"crop: {len(measurements)} folder-drop JPEGs at Q85, {drift} mismatches")
                    if args.crop_review:
                        counts = crop_review(measurements, load(args.decisions) if args.decisions else {})
                        review["crop_review"] = counts
                        print("Development review:", counts)
                elif name == "crop-order":
                    print(f"crop-order: {len(measurements)} pages, {drift} geometry or RGB mismatches")
                elif name == "crop-scan":
                    print(f"crop-scan (technical): {len(measurements)} measurements, {drift} byte differences, "
                          f"{decisions} different decisions, {lost} invalid fallbacks")
                else:
                    print(f"{name}: {len(measurements)} measurements, {drift} byte differences, "
                          f"{violations} alpha increases")
            except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as exc:
                reason = str(exc) if isinstance(exc, ValueError) else type(exc).__name__
                if isinstance(exc, OSError):
                    reason += f" (errno={exc.errno}, winerror={getattr(exc, 'winerror', None)})"
                print(name, reason, file=sys.stderr)
                records[name] = dict(error=reason)
            records[name]["seconds"] = round(time.monotonic() - start, 3)
        require(hashes == {f.name: digest(f) for f in apps}, "Binaries changed during test")
        require(not args.reference or digest(args.reference) == reference_hash, "Reference executable changed")
        duration = round(sum(s["seconds"] for s in records.values()), 3)
        if args.profile == "quick" and not args.only and provider == "cpu" and duration > 60:
            print(f"Warning: CPU quick took {duration:.1f}s (target 60s)", file=sys.stderr)
        json.dump(dict(profile=args.profile, binaries=hashes, suites=records, seconds=duration,
                       reference_exe=reference_hash, **review), log, indent=2)
    if args.crop_review:
        return review_exit(review["crop_review"]) if review else 1
    return int(any("error" in r or r["changed"] or r["raised"] or r["different_decisions"] or r["invalid_fallbacks"]
                   for r in records.values()))


if __name__ == "__main__":
    sys.exit(main())
