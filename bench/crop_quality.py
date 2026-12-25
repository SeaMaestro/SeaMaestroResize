"""Compare user-facing Crop JPEGs against a pinned release, without enabling Scan."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import importlib.util
import json
from pathlib import Path
import re
import shutil
import statistics
import tempfile

import cv2 as cv
import numpy as np
from PIL import Image

spec = importlib.util.spec_from_file_location("regression", Path(__file__).with_name("regression.py"))
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)
digest, require = runner.digest, runner.require
PRESETS = {"native": (runner.DROP_EXE, "_q85_crop.jpg"),
           "scaled": ("SeaMaestro_crop_l1600.exe", "_l1600_q85_crop.jpg")}


def measures(page, actual, viewport=None):
    a, b = (np.asarray(q, np.float32) for q in (page, actual))
    for q in (a, b):
        require(q.shape == (4, 2) and np.isfinite(q).all() and cv.isContourConvex(q)
                and cv.contourArea(q, oriented=True) > 0, "Bad page quadrilateral")
    if viewport is not None:
        w, h = viewport
        require(w > 0 and h > 0, "Invalid photo dimensions")
        photo = np.float32([[0, 0], [w, 0], [w, h], [0, h]])

        def visible(poly):
            area, points = cv.intersectConvexConvex(poly, photo)
            require(area > 0, "Polygon outside photograph")
            return cv.convexHull(points)

        a, b = visible(a), visible(b)
    area, pred = cv.contourArea(a), cv.contourArea(b)
    joint = min(area, pred, max(0, cv.intersectConvexConvex(a, b)[0]))
    return dict(iou=round(100 * joint / (area + pred - joint), 3),
                loss=round(100 * (area - joint) / area, 3),
                extra=round(100 * (pred - joint) / pred, 3))


def trace(log):
    proxy = re.search(r"\[crop\] proxy .*?img=(\d+)x(\d+)", log)
    require(proxy, "No detector dimensions")
    w, h = map(int, proxy.groups())
    pick = re.search(r"\[crop\] pick reason=(\S+).*?quad=\[([^\]]+)\]", log)
    require(not re.search(r"warp[ _]fallback", log), "Warp fell back")
    warped = re.search(r"\[crop\] warp dst=(\d+)x(\d+)", log)
    # detect_corners explicitly returns None when the contour search is empty.
    empty = re.search(r"(?m)^\s*\[crop\] proxy \d+x\d+ img=\d+x\d+ strong=\d+ hypotheses=0\s*$", log)
    require(not empty or (not pick and not warped), "Conflicting empty detector trace")
    if warped:
        require(pick and "keep frame" not in log, "Inconsistent crop trace")
        q = [list(map(float, p.split(","))) for p in pick[2].strip(";").split(";")]
        measures(q, q)
        return dict(method=pick[1], stage=[w, h], quad=q, warp=list(map(int, warped.groups())))
    require(empty or "keep frame" in log or "original" in log, "Decision missing from crop trace")
    return dict(method="keep", stage=[w, h], quad=[[0, 0], [w, 0], [w, h], [0, h]], warp=[w, h])


def ink_visible(image, corners, box):
    """Require a labelled stroke inside the chosen page AND dark pixels after export."""
    x, y, x1, y1 = box
    pts = np.float32([[x, y], [x1, y], [x1, y1], [x, y1]])
    q = np.float32(corners)
    if any(cv.pointPolygonTest(q, tuple(p), False) < 0 for p in pts):
        return False
    with Image.open(image) as im:
        w, h = im.size
        tx = cv.getPerspectiveTransform(q, np.float32([[0, 0], [w, 0], [w, h], [0, h]]))
        poly = cv.perspectiveTransform(pts[None], tx)[0].round().astype(np.int32)
        mask = np.zeros((h, w), np.uint8)
        cv.fillConvexPoly(mask, poly, 1)
        pixels = np.asarray(im.convert("L"))[mask > 0]
    return bool(pixels.size and (pixels < 120).sum() >= max(1, pixels.size // 20))


def regressions(before, after):
    flags = [f"{key}>{limit}" for key, limit in (("loss", 5), ("loss", 20), ("extra", 50))
             if before[key] <= limit < after[key]]
    if before["iou"] - after["iou"] > 5:
        flags.append("IoU drop >5 pp")
    if before["extra"] >= 25 and after["extra"] - before["extra"] > 2:
        flags.append("Background already >=25%, increase >2 pp")
    return flags


def visible_issues(values):
    """Catch bad framing shared with the reference release."""
    return [f"Visible {key}>{limit}%" for key, limit in (("loss", 5), ("extra", 50))
            if values[key] > limit]


def includes_background(frame, corners):
    """A small strip of the neighbouring page can pass an area-only check."""
    if "background" not in frame:
        return False
    return contains_marker(frame, corners, "background")


def contains_marker(frame, corners, key):
    """Test a labelled point in photo coordinates, regardless of ink darkness."""
    x, y = frame[key]
    w, h = frame["size"]
    require(0 <= x < w and 0 <= y < h, "Marker outside photograph")
    point = (float(x), float(y))
    location = cv.pointPolygonTest(np.float32(frame["page"]), point, False)
    require((key == "background" and location < 0) or (key == "content" and location > 0),
            "Marker disagrees with the page annotation")
    return cv.pointPolygonTest(np.float32(corners), point, False) >= 0


def verify_frame(frame, source, apps, out, require_visible=False):
    key = frame["id"]
    row = dict(id=key, sha=frame["sha"], issues=[])
    with tempfile.TemporaryDirectory(dir=out) as folder:
        work = Path(folder)
        src = runner.copy_input(source, work, row["sha"])
        for label, exe in apps.items():
            old = label == "old"
            for name, size in (("scaled", 1600), ("native", None), ("small", 800)):
                if old and name != "scaled":
                    continue
                dst = work / f"{label}-{name}.jpg"
                args = ["--size", str(size)] if size else []
                # The original binary name can enable background removal.
                # Match the Crop-only names used for the folder drops above.
                log = runner.execute(exe, work, src, "--crop", "--nocut", *args, "--format", "jpg",
                                     "--output", dst, SEAMAESTRO_CROP_DEBUG="1")
                state = trace(log)
                if not old and ("background" in frame or "content" in frame):
                    photo_quad = np.array(state["quad"]) * frame["size"] / state["stage"]
                    if includes_background(frame, photo_quad):
                        row["issues"].append(f"Included marked background at {name}")
                    if "content" in frame and not contains_marker(frame, photo_quad, "content"):
                        row["issues"].append(f"Excluded marked content at {name}")
                if name in PRESETS:
                    runner.checked(dst, digest(out / label / name / f"{key}.jpg"))
                if name == "scaled":
                    row[label] = state
                    if "page" in frame:
                        scaled = np.array(state["quad"]) * frame["size"] / state["stage"]
                        state.update(measures(frame["page"], scaled))
                        if require_visible:
                            state["visible"] = measures(frame["page"], scaled, frame["size"])
                        if old:
                            require(all(state[k] == frame["control"][k] for k in ("loss", "extra", "iou")),
                                    f"Historical geometry changed for {key}")
                        else:
                            row["issues"].extend(regressions(row["old"], state))
                            if require_visible:
                                row["issues"].extend(visible_issues(state["visible"]))
                elif state != {k: row[label][k] for k in state}:
                    row["issues"].append(f"Geometry changed at {name}")
                if not old and "ink" in frame and not ink_visible(dst, state["quad"], frame["ink"]):
                    row["issues"].append(f"Missing marginal ink at {name}")
                if not old and name == "native":
                    with Image.open(dst) as im:
                        require(list(im.size) == state["warp"], "Wrong native output dimensions")
        runner.checked(src, row["sha"])
        runner.checked(source, row["sha"])
    for name in PRESETS:
        for label in apps:
            row[label][name] = digest(out / label / name / f"{key}.jpg")
    return row


def summary(rows, label):
    data = [r[label] for r in rows if "iou" in r[label]]
    return dict(count=len(data), mean_iou=statistics.mean(x["iou"] for x in data),
                median_iou=statistics.median(x["iou"] for x in data),
                loss_over_5=sum(x["loss"] > 5 for x in data),
                loss_over_20=sum(x["loss"] > 20 for x in data),
                extra_over_50=sum(x["extra"] > 50 for x in data))


def margin_cases(size, page, full, *, offsets=None):
    # Change only the surroundings. Never trim any annotated corner.
    w, h = size
    x, y = np.asarray(page).T
    yield "left000", (0, 0, w, h)
    steps = offsets if offsets is not None else ([8, *range(16, 241, 16)] if full else [8, 16, 32, 64])
    for edge, limit in (("left", min(x)), ("right", w - max(x)),
                        ("top", min(y)), ("bottom", h - max(y))):
        if offsets is None and not full and edge != "left":
            continue
        for n in steps:
            require(type(n) is int and n > 0, "Expected a positive margin offset")
            if n >= limit:
                continue
            yield f"{edge}{n:03}", (n if edge == "left" else 0, n if edge == "top" else 0,
                                    w - (n if edge == "right" else 0), h - (n if edge == "bottom" else 0))


def suite_cases(frame, full):
    steps = [8, 16, 32, 64]
    if frame.get("intermediate"):
        steps = sorted(steps + [12, 24, 48])
    cases = dict(margin_cases(frame["size"], frame["page"], full, offsets=steps))
    require(len(cases) > 1, "Insufficient background for a margin variant")
    if "quick_margin" in frame:
        key = frame["quick_margin"]
        require(key in cases and key != "left000", "Invalid or unsafe quick margin")
        if not full:
            return [("left000", cases["left000"]), (key, cases[key])]
    require(full, "Missing quick margin")
    return list(cases.items())


def verify_margins(frame, source, app, out, full, *, suite=False):
    """Shift an annotated page on the sensor grid without resampling the print."""
    require("content" in frame, "Margin test needs a content marker")
    out.mkdir()
    rows = []
    with tempfile.TemporaryDirectory(dir=out) as folder:
        work = Path(folder)
        src = runner.copy_input(source, work, frame["sha"])
        bmp = work / "decoded.bmp"
        runner.execute(app, work, src, "--nocut", "--format", "bmp", "--output", bmp)
        with Image.open(bmp) as image:
            require(list(image.size) == frame["size"], "Unexpected oriented size")
            cases = suite_cases(frame, full) if suite else margin_cases(image.size, frame["page"], full)
            for key, box in cases:
                sample, dst = work / "sample.bmp", out / (key + ".jpg")
                image.crop(box).save(sample)
                log = runner.execute(app, work, sample, "--crop", "--nocut", "--format", "jpg",
                                     "--output", dst, SEAMAESTRO_CROP_DEBUG="1")
                state = trace(log)
                require(state["stage"] == [box[2] - box[0], box[3] - box[1]], "Unexpected input size")
                with Image.open(dst) as result:
                    result.load()
                    require(list(result.size) == state["warp"], "Unexpected output size")
                q = np.asarray(state["quad"]) + box[:2]
                values = measures(np.asarray(frame["page"]) - box[:2], state["quad"], state["stage"])
                marker = contains_marker(frame, q, "content")
                rows.append(dict(case=key, box=box, decision=state, sha=digest(dst), content=marker,
                                 **values))
        runner.checked(src, frame["sha"])
    require(len(rows) >= 2, "Insufficient background for stability check")
    return rows


def margin_suite(args, frames, sources, out, app, sha):
    full = args.profile == "full"
    samples, problems = [], []
    for frame in frames:
        key = frame["id"]
        rows = verify_margins(frame, sources[frame["sha"]], app, out / key, full, suite=True)
        for m in rows:
            if not m["content"] or m["loss"] > 1 or m["extra"] > 50:
                problems.append(f'{key}/{m["case"]}')
        samples.append(dict(id=key, sha=frame["sha"], margins=rows))
    runner.checked(app, sha)
    data = dict(profile=args.profile, candidate=sha, frames=samples, issues=problems)
    (out / "margins.json").write_text(json.dumps(data, indent=1), encoding="utf-8")
    rows = [r for f in samples for r in f["margins"]]
    print("Margin cases", len(rows), "kept whole", sum(r["decision"]["method"] == "keep" for r in rows),
          "issues:", problems, flush=True)
    return int(bool(problems))


def run(args):
    cv.setNumThreads(1)
    catalog = runner.load(args.catalog)
    frames = catalog["frames"]
    require_visible = catalog.get("require_visible", False)
    require(isinstance(require_visible, bool), "Invalid visible area policy")
    if require_visible:
        require(all("page" in f and "size" in f for f in frames), "Missing visible page controls")
    require(len({f["id"].lower() for f in frames}) == len({f["sha"] for f in frames}) == len(frames)
            and all(re.fullmatch("[A-Za-z0-9_-]+", f["id"]) for f in frames), "Invalid frame inventory")
    if args.profile == "quick":
        frames = ([f for f in frames if "quick_margin" in f] if args.margin_suite
                  else [f for f in frames if f["quick"]])
    require(frames, "No frames selected")
    sources = {digest(p): p for folder in args.sources
               for p in folder.absolute().glob("*.jpg") if p.is_file()}
    require(all(f["sha"] in sources for f in frames), "Missing or changed original")
    out = args.out.resolve()
    if args.margin_suite:
        app = args.candidate.resolve(strict=True)
        out.mkdir(parents=True, exist_ok=False)
        status = margin_suite(args, frames, sources, out, app, digest(app))
        require(catalog == runner.load(args.catalog), "Control catalogue changed")
        return status
    apps = dict(old=args.reference.resolve(strict=True), new=args.candidate.resolve(strict=True))
    hashes = {label: digest(exe) for label, exe in apps.items()}
    require(hashes["old"] == catalog["reference"], "Wrong reference executable")
    require(any("page" in f for f in frames) and any("ink" in f for f in frames), "Missing controls")
    out.mkdir(parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory(dir=out) as folder:
        work = Path(folder)
        originals = []
        for f in frames:
            dest = work / (f["id"] + ".jpg")
            shutil.copyfile(sources[f["sha"]], dest)
            runner.checked(dest, f["sha"])
            if require_visible:
                with Image.open(dest) as im:
                    require(list(im.size) == f["size"] and im.getexif().get(274, 1) == 1,
                            "Visible area requires upright photographs at annotated size")
            originals.append((dest, f["sha"]))
        for label, exe in apps.items():
            for name, (preset, ending) in PRESETS.items():
                dest = out / label / name
                dest.mkdir(parents=True)
                images = runner.drop_folder(exe, work / (label + name), preset, originals, ending)
                for f, image in zip(frames, images, strict=True):
                    if label == "old":
                        runner.checked(image, f[name])
                    with Image.open(image) as im:
                        require(im.format == "JPEG" and im.mode == "RGB" and im.info.get("progressive"),
                                "Expected progressive colour JPEG")
                        im.load()
                    shutil.copyfile(image, dest / (f["id"] + ".jpg"))
                print(label, name, len(images), flush=True)
    rows = []
    with ThreadPoolExecutor(max_workers=3) as pool:
        def compare(f):
            return verify_frame(f, sources[f["sha"]], apps, out, require_visible)
        for i, row in enumerate(pool.map(compare, frames), 1):
            rows.append(row)
            if i % 50 == 0:
                print("Verified", i, flush=True)
    for label, exe in apps.items():
        runner.checked(exe, hashes[label])
    require(catalog == runner.load(args.catalog), "Control catalogue changed")
    stats = {key: summary(rows, key) for key in apps}
    problems = [row["id"] for row in rows if row["issues"]]
    margins = []
    if args.vary_margins:
        frame = next((f for f in frames if f["id"] == args.vary_margins), None)
        require(frame is not None, "Unknown frame for margin check")
        margins = verify_margins(frame, sources[frame["sha"]], apps["new"], out / "margins",
                                 args.profile == "full")
        runner.checked(apps["new"], hashes["new"])
        problems.extend(f'{frame["id"]}/{m["case"]}' for m in margins
                        if not m["content"] or m["loss"] > 1)
        print("Margin cases", len(margins), "kept whole", sum(m["decision"]["method"] == "keep"
              for m in margins), "maximum loss", max(m["loss"] for m in margins), flush=True)
    if stats["new"]["mean_iou"] < stats["old"]["mean_iou"]:
        problems.append("mean IoU")
    data = dict(profile=args.profile, binaries=hashes, stats=stats, issues=problems, frames=rows)
    if margins:
        data.update(margin_frame=args.vary_margins, margins=margins)
    (out / "quality.json").write_text(json.dumps(data, indent=1), encoding="utf-8")
    print(stats, "issues:", problems, flush=True)
    return int(bool(problems))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile", choices=["quick", "full"])
    parser.add_argument("--catalog", type=Path, default=Path("bench/input/crop-quality.json"))
    parser.add_argument("--sources", type=Path, nargs="+", required=True)
    modes = parser.add_mutually_exclusive_group(required=True)
    modes.add_argument("--reference", type=Path, help="Pinned reference for the ordinary JPEG comparison")
    modes.add_argument("--margin-suite", action="store_true", help="Run only the multi-photo BMP stability checks")
    parser.add_argument("--vary-margins", metavar="FRAME", help="Also vary the background around a labelled page")
    for key in ("candidate", "out"):
        parser.add_argument("--" + key, type=Path, required=True)
    args = parser.parse_args()
    if args.margin_suite and args.vary_margins:
        parser.error("--vary-margins needs --reference")
    raise SystemExit(run(args))

