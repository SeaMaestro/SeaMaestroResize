"""No owner data, binaries or accelerator required for the gate's own tests."""
import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("regression", Path(__file__).with_name("regression.py"))
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)


def pair(base, default=True, region=True):
    return [dict(mode=mode, name=base + "_l2000_q40_crop_scan.jpg", base=base,
                 marker="", marker_kind="", hyp=str(int(cropped)), exitcode="0",
                 sha256="a" * 64, verdict="cropped" if cropped else "no-candidates")
            for mode, cropped in [("legacy", default), ("region", region)]]


class Selection(unittest.TestCase):
    def test_one_pair_per_combination_in_any_order(self):
        rows = pair("b") + pair("a") + pair("c", False) + pair("d", True, False)
        expected = rows[2:]
        self.assertEqual(list(gate.select_frames(reversed(rows), False)), expected)
        self.assertEqual(list(gate.select_frames(rows, False)), expected)
        self.assertCountEqual(list(gate.select_frames(rows, True)), rows)

    def test_extra_scenes_preserve_pairs_and_are_bound_to_inputs(self):
        rows = pair("b") + pair("a") + pair("c", False)
        pins = {"a.jpg": "1"*64, "b.jpg": "2"*64, "c.jpg": "3"*64}
        scenes = {"light-table": pins["b.jpg"]}
        extra = gate.scene_names(pins, scenes)
        self.assertCountEqual(list(gate.select_frames(rows, False, extra)), rows)
        with self.assertRaises(ValueError):
            gate.scene_names(pins, {"changed": "4"*64})
        with self.assertRaises(ValueError):
            gate.scene_names(pins, {"one": "1"*64, "two": "1"*64})

    def test_difference_never_rescales_or_hides_changed_geometry(self):
        with tempfile.TemporaryDirectory() as folder:
            p = Path(folder)
            gate.Image.new("RGB", (8, 6), "red").save(p / "old.png")
            gate.Image.new("RGB", (7, 6), "red").save(p / "new.png")
            gate.pixel_diff(p / "old.png", p / "new.png", p / "diff.png")
            with gate.Image.open(p / "diff.png") as img:
                self.assertEqual(img.size, (8, 6))
                self.assertEqual(img.getpixel((0, 0)), (0, 0, 0))
                self.assertNotEqual(img.getpixel((7, 0)), (0, 0, 0))

    def test_batch_cut_outputs_use_names_and_can_be_nested(self):
        with tempfile.TemporaryDirectory() as tmp:
            dest = Path(tmp).resolve()
            group = dest / "batch"
            group.mkdir()
            files = [group / (stem + "_l1500_cut.png") for stem in ("first", "second")]
            for output in files:
                gate.Image.new("RGBA", (3, 2), "red").save(output)
            inputs = [Path("second.png"), Path("first.jpg")]
            self.assertEqual(gate.cut_outputs(dest, inputs, 1500), files[::-1])
            with self.assertRaises(ValueError):
                gate.cut_outputs(dest, [inputs[0], inputs[0]], 1500)
            with self.assertRaises(ValueError):
                gate.cut_outputs(dest, inputs, 1024)
            gate.Image.new("RGBA", (3, 2), "red").save(dest / files[0].name)
            with self.assertRaises(ValueError):
                gate.cut_outputs(dest, inputs, 1500)

    def test_missing_duplicate_and_invalid_excluded_rows_are_fatal(self):
        a = pair("a")
        b = pair("b")
        for rows in ([], a[:1], a + a, a + b[:1] + [dict(b[1], exitcode="1")],
                     a + b[:1] + [dict(b[1], marker_kind="hull")]):
            with self.assertRaises(ValueError):
                list(gate.select_frames(rows, False))

    def test_fallback_overrides_successful_solver(self):
        fitted = "[crop] hypotheses=2\n[crop] warp dst=300x300 gauss_degen=0"
        self.assertEqual(gate.crop_decision(fitted), "cropped")
        self.assertEqual(gate.crop_decision(fitted + "\n[crop] warp_fallback reason=perspective -> original"),
                         "rejected-by-perspective")
        self.assertEqual(gate.crop_decision("[crop] hypotheses=0"), "no-candidates")
        with self.assertRaises(ValueError):
            gate.crop_decision("")

    def test_reference_changes_and_duplicate_keys(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder).resolve() / "catalogue.json"
            path.write_bytes(b'{"a": 1}')
            expected = gate.digest(path)
            gate.checked(path, expected)
            path.write_bytes(b'{"a": 1, "a": 2}')
            with self.assertRaises(ValueError):
                gate.checked(path, expected)
            with self.assertRaises(ValueError):
                gate.load(path)


class ScanCases(unittest.TestCase):
    def test_scan_inventory_is_complete_and_input_bound(self):
        import json
        with tempfile.TemporaryDirectory() as folder:
            catalog = Path(folder).resolve()
            (catalog / "scan").mkdir()
            cases = []
            for name, count in (("margin", 17), ("shadow", 1), ("fill", 1)):
                src = catalog / "scan" / (name + ".jpg")
                src.write_bytes(name.encode())
                cases.append(dict(name=name, input=gate.digest(src), outputs=["e" * 64] * count))
            table = catalog / "scan.json"
            table.write_text(json.dumps(dict(binary="b"*64, cases=cases)))
            self.assertEqual([r["bottom"] for _, r in gate.scan_cases(catalog, False)], [16, 17, 0, 0])
            self.assertEqual([r["bottom"] for _, r in gate.scan_cases(catalog, True)], [*range(16, 33), 0, 0])
            last = cases[0]["outputs"].pop()
            table.write_text(json.dumps(dict(binary="b"*64, cases=cases)))
            with self.assertRaises(ValueError):
                list(gate.scan_cases(catalog, True))
            cases[0]["outputs"].append(last)
            table.write_text(json.dumps(dict(binary="b"*64, cases=cases)))
            (catalog / "scan/margin.jpg").write_bytes(b"changed")
            with self.assertRaises(ValueError):
                next(gate.scan_cases(catalog, False))


class PipelineCases(unittest.TestCase):
    def test_separate_pipeline_binds_both_references_and_each_mode(self):
        with tempfile.TemporaryDirectory() as folder:
            catalog = Path(folder).resolve()
            crop, scan = catalog / "crop-default.json", catalog / "scan.json"
            crop.write_bytes(b"crop")
            scan.write_bytes(b"scan")
            cases = [dict(mode=mode, input="1"*64, output=str(i)*64, decision=decision)
                     for i, (mode, decision) in enumerate((("control", "control"),
                                                          ("legacy", "cropped"),
                                                          ("region", "kept-frame")))]
            info = dict(decision="approved", approved_at="today", binary="a"*64,
                        crop=gate.digest(crop), scan=gate.digest(scan), outputs=cases)
            path = catalog / "crop-scan.json"

            def bind(pin=None):
                path.write_text(gate.json.dumps(info))
                return gate.bind_pipeline(catalog, pin or gate.digest(path), pair("sheet"),
                                          "sheet", {"sheet.jpg": "1"*64})

            self.assertEqual(bind()["region", "1"*64]["decision"], "kept-frame")
            pin = gate.digest(path)
            for key, value in (("input", "2"*64), ("mode", "legacy"), ("decision", "control")):
                with patch.dict(cases[2], {key: value}), self.assertRaises(ValueError):
                    bind()
            with patch.dict(cases[2], output="b"*64), self.assertRaises(ValueError):
                bind(pin)
            with patch.dict(info, outputs=cases[:-1]), self.assertRaises(ValueError):
                bind()
            with patch.dict(info, decision="pending"), self.assertRaises(ValueError):
                bind()
            for file in (crop, scan):
                original = file.read_bytes()
                file.write_bytes(b"another reference")
                with self.assertRaises(ValueError):
                    bind()
                file.write_bytes(original)


class ReleaseFixture(unittest.TestCase):
    def setUp(self):
        self.hashes = {"a.exe": "a"*64, "b.exe": "b"*64}
        self.samples = [(None, dict(input="h", cpu="c", dml="d", alpha=True))]
        self.edge = dict(input="h", output="e", binary="z", size=1500)
        self.frozen = (pair("sheet"), "sheet", "no", "manifest", {"sheet.jpg": "source"})
        suites = {}
        for name in ("crop", "crop-order", "crop-scan", "scan", "core", "cut-cpu", "cut-dml", "refine"):
            suites[name] = dict(changed=0, raised=0, different_decisions=0, invalid_fallbacks=0, measurements=[])
        self.scan = [(None, dict(input="s", reference_exe="r", case="margin", bottom=i, expected="y"))
                     for i in (16, 17)]
        suites["scan"]["measurements"] = [
            dict(case, exe=name, output="y", byte_identical=True)
            for _, case in self.scan for name in self.hashes]
        self.report = dict(profile="full", binaries=self.hashes.copy(), suites=suites)
        suites["core"]["measurements"] = [dict(smoke=n) for n in self.hashes]
        suites["canary"] = dict(suites["core"], measurements=[
            dict(smoke=name, case=probe.__name__, calls=1, artifacts=["e"*64])
            for name in self.hashes for probe in gate.canaries.cases(False, True)])
        for row in suites["canary"]["measurements"]:
            if row["case"] == "mixed_light":
                row["paper_rgb"] = [[255, 249, 233], [255, 255, 255], [231, 252, 255]]
        self.desktop = dict(binary="e"*64, outputs={"source": dict(sha256="d"*64, pixels=[600, 900], rgb="c"*64)})
        suites["crop"]["measurements"].append(dict(preset=gate.DROP_EXE, reference_exe="e"*64,
            input="source", output="d"*64, expected="d"*64, byte_identical=True,
            pixels=[600, 900], rgb="c"*64, progressive=True))
        suites["crop-order"]["measurements"].append(dict(input="source", same_page=True,
            native_pixels=[600, 900], bmp_pixels=[600, 900], native_rgb="c"*64,
            combined_pixels=[1333, 2000], split_pixels=[1333, 2000], combined_rgb="a"*64, split_rgb="a"*64))
        for mode in ("control", "legacy", "region"):
            decision = "control" if mode == "control" else "cropped"
            sha = "no" if mode == "control" else "a"*64
            suites["crop-scan"]["measurements"].append(dict(mode=mode, decision=decision, approved=decision,
                input="source", manifest="manifest", output=sha, expected=sha, byte_identical=True))
        for name, sha in (("cut-cpu", "c"), ("cut-dml", "d"), ("refine", "e")):
            provider = "DmlExecutionProvider" if name == "cut-dml" else "CPUExecutionProvider"
            suites[name]["measurements"].append(dict(input="h", provider=provider, output=sha, expected=sha,
                byte_identical=True, raised=0, regions=2, size=1500, reference_exe="z"))

    def verify(self):
        with (patch.object(gate, "checked"), patch.object(gate, "crop_reference", return_value=self.frozen),
              patch.object(gate, "scan_cases", return_value=self.scan),
              patch.object(gate, "desktop_reference", return_value=self.desktop),
              patch.object(gate, "cut_inputs", return_value=self.samples),
              patch.object(gate, "refinement_input", return_value=(None, self.edge))):
            gate.verify_full(self.report, self.hashes, None, Path("."))


class Release(ReleaseFixture):
    def test_pipeline_report_cannot_reuse_a_historical_measurement(self):
        row = self.frozen[0][0]
        with patch.dict(row, combined_output="b"*64, combined_decision="kept-frame"):
            with self.assertRaises(ValueError):
                self.verify()
            result = self.report["suites"]["crop-scan"]["measurements"][1]
            result.update(expected="b"*64, output="b"*64, approved="kept-frame",
                          decision="kept-frame", native_scan="same", native_fallback="same")
            self.verify()
            result["native_fallback"] = "wrong"
            with self.assertRaises(ValueError):
                self.verify()

    def test_scan_requires_both_binaries_and_all_offsets(self):
        self.verify()
        rows = self.report["suites"]["scan"]["measurements"]
        for key in ("bottom", "output", "input", "exe", "reference_exe"):
            with self.subTest(key=key), patch.dict(rows[0], {key: "changed"}), self.assertRaises(ValueError):
                self.verify()
        rows.pop()
        with self.assertRaises(ValueError):
            self.verify()

    def test_full_bound_to_both_binaries_and_all_suites(self):
        self.verify()
        self.report["binaries"]["b.exe"] = "c"*64
        with self.assertRaises(ValueError):
            self.verify()
        self.report["binaries"] = self.hashes.copy()
        del self.report["suites"]["cut-dml"]
        with self.assertRaises(ValueError):
            self.verify()

    def test_missing_canary_or_its_artifacts_blocks_release(self):
        self.verify()
        rows = self.report["suites"]["canary"]["measurements"]
        for replacement in (rows[:-1], [rows[0], *rows[:-1]]):
            with patch.dict(self.report["suites"]["canary"], measurements=replacement):
                with self.assertRaises(ValueError):
                    self.verify()
        for field, value in (("artifacts", []), ("calls", 0)):
            with patch.dict(rows[0], {field: value}), self.assertRaises(ValueError):
                self.verify()
        del self.report["suites"]["canary"]
        with self.assertRaises(ValueError):
            self.verify()

    def test_mixed_light_records_colour_without_a_hue_cutoff(self):
        rows = self.report["suites"]["canary"]["measurements"]
        item = next(row for row in rows if row["case"] == "mixed_light")
        item["paper_rgb"][0] = [255, 203, 108]
        self.verify()
        item["paper_rgb"].pop()
        with self.assertRaises(ValueError):
            self.verify()

    def test_stale_summary_never_overrides_measurements(self):
        for suite, field, value in (("crop-scan", "output", "x"), ("refine", "regions", 1),
                                    ("cut-dml", "provider", "CPUExecutionProvider"), ("cut-cpu", "raised", 1)):
            row = self.report["suites"][suite]["measurements"][0]
            with self.subTest(suite=suite), patch.dict(row, {field: value}), self.assertRaises(ValueError):
                self.verify()
        self.report["suites"]["crop-scan"]["measurements"].pop()
        with self.assertRaises(ValueError):
            self.verify()


class FolderDrop(ReleaseFixture):
    def test_unmodified_folder_command_and_no_extra_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            src, app = root / "in.jpg", root / "app.exe"
            src.write_bytes(b"input")
            app.write_bytes(b"fixture")
            def simulate(args, **kw):
                self.assertEqual(len(args), 2)
                self.assertEqual(args[0].name, "SeaMaestrocrop.exe")
                self.assertEqual(args[1], kw["cwd"] / "inputs")
                self.assertFalse(any(k.startswith("SEAMAESTRO_CROP") for k in kw["env"]))
                self.assertEqual((args[1] / src.name).read_bytes(), b"input")
                out = kw["cwd"] / "SeaMaestroResized"
                out.mkdir()
                (out / "in_q85_crop.jpg").touch()
                if kw["cwd"].name == "extra":
                    (out / "other.jpg").touch()
                return gate.subprocess.CompletedProcess(args, 0, b"", b"")
            def run(name):
                return gate.drop_folder(app, root / name, gate.DROP_EXE,
                                        [(src, gate.digest(src))], "_q85_crop.jpg")
            with (patch.dict(gate.os.environ, {"SEAMAESTRO_CROP_SCORE": "region", "SEAMAESTRO_CROP_DEBUG": "1"}),
                  patch.object(gate.subprocess, "run", side_effect=simulate)):
                self.assertEqual(len(run("normal")), 1)
                with self.assertRaises(ValueError):
                    run("extra")

    def test_no_catalogue_substitutions(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            item = self.desktop["outputs"]["source"]
            data = dict(binary="a"*64, preset=gate.DROP_EXE, outputs={"b"*64: item})
            def read(inputs):
                (root / "crop-default.json").write_text(gate.json.dumps(data))
                return gate.desktop_reference(root, inputs)
            self.assertEqual(read({"frame": "b"*64}), data)
            for inputs in ({"frame": "c"*64}, {"frame": "b"*64, "other": "b"*64}):
                with self.assertRaises(ValueError):
                    read(inputs)
            data["preset"] = "SeaMaestro_scan.exe"
            with self.assertRaises(ValueError):
                read({"frame": "b"*64})

    def test_recheck_all_outputs_and_preset_before_release(self):
        self.verify()
        for suite, field, value in (
                ("crop", "output", "x"), ("crop", "pixels", [900, 600]), ("crop", "progressive", False),
                ("crop", "preset", "SeaMaestro_scan.exe"), ("crop", "reference_exe", "x"),
                ("crop-order", "combined_rgb", "f"*64), ("crop-order", "split_pixels", [1334, 2000]),
                ("crop-order", "native_rgb", "d"*64), ("crop-order", "bmp_pixels", [599, 900])):
            with (self.subTest(field=field), patch.dict(self.report["suites"][suite]["measurements"][0],
                                                       {field: value}), self.assertRaises(ValueError)):
                self.verify()
        for name in ("crop", "crop-order"):
            with patch.dict(self.report["suites"][name], {"measurements": []}), self.assertRaises(ValueError):
                self.verify()


class CropReview(ReleaseFixture):
    def setUp(self):
        super().setUp()
        self.photo = dict(input="a"*64, expected="b"*64, output="c"*64, progressive=True,
                          byte_identical=False)
        self.choice = dict(expected="b"*64, output="c"*64, verdict="improved",
                           reason="Lower margin now includes the complete last line")

    def test_changed_bytes_require_review_even_alongside_a_match(self):
        match = dict(self.photo, input="d"*64, output="b"*64, byte_identical=True)
        counts = gate.crop_review([match, self.photo], {})
        self.assertEqual(counts, dict(unchanged=1, improved=0, pending=1, regressed=0))
        self.assertEqual(self.photo["visual"], "pending")
        self.assertEqual(gate.review_exit(counts), 2)

    def test_decision_keeps_actual_drift(self):
        for verdict in ("improved", "unchanged"):
            counts = gate.crop_review([self.photo], {"a"*64: dict(self.choice, verdict=verdict)})
            self.assertEqual(gate.review_exit(counts), 0)
            self.assertEqual(counts[verdict], 1)
            self.assertEqual(self.photo["reason"], self.choice["reason"])
            self.assertFalse(self.photo["byte_identical"])

    def test_one_regression_blocks_improvements_and_pending(self):
        rows = [dict(self.photo, input=x*64) for x in "ade"]
        counts = gate.crop_review(rows, {"a"*64: self.choice, "d"*64: dict(
            self.choice, verdict="regressed", reason="Signature missing")})
        self.assertEqual(counts, dict(unchanged=0, improved=1, regressed=1, pending=1))
        self.assertEqual(gate.review_exit(counts), 1)

    def test_stale_or_invalid_decisions_and_bad_output_are_rejected(self):
        for changes in (dict(expected="e"*64), dict(output="d"*64), dict(verdict="ok"),
                        dict(reason="  "), dict(reason=None)):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                gate.crop_review([self.photo], {"a"*64: dict(self.choice, **changes)})
        for photos in ([], [self.photo, self.photo], [dict(self.photo, progressive=False)],
                       [dict(self.photo, byte_identical=True)], [dict(self.photo, input="d"*64)]):
            with self.assertRaises(ValueError):
                gate.crop_review(photos, {"a"*64: self.choice})

    def test_development_report_is_ineligible_for_release(self):
        with patch.dict(self.report, {"crop_review": {"unchanged": 1}}), self.assertRaises(ValueError):
            self.verify()


if __name__ == "__main__":
    unittest.main()
