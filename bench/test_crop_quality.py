"""Small synthetic counterexamples for the document gate."""
import importlib.util
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location("crop_quality", Path(__file__).with_name("crop_quality.py"))
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)


class CropQuality(unittest.TestCase):
    def test_equal_size_moved_frame_can_lose_text(self):
        page = [(0, 0), (100, 0), (100, 50), (0, 50)]
        shifted = [(x + 10, y) for x, y in page]
        result = gate.measures(page, shifted)
        self.assertEqual(result, dict(loss=10, extra=10, iou=81.818))
        self.assertIn("loss>5", gate.regressions(gate.measures(page, page), result))

    def test_watch_extra_background_before_half_the_photo(self):
        before = dict(loss=1, extra=5, iou=94)
        after = dict(loss=0, extra=16, iou=84)
        self.assertEqual(gate.regressions(before, after), ["IoU drop >5 pp"])

    def test_another_sheet_in_an_already_loose_crop(self):
        before = dict(loss=0, extra=30, iou=70)
        after = dict(loss=0, extra=33, iou=67)
        self.assertTrue(gate.regressions(before, after))
        self.assertEqual(gate.regressions(after, before), [])

    def test_malformed_or_ambiguous_geometry_is_not_a_pass(self):
        with self.assertRaises(ValueError):
            gate.measures([(0, 0)] * 4, [(0, 0)] * 4)
        with self.assertRaises(ValueError):
            gate.trace("[crop] proxy 512x288 img=1920x1080 hypotheses=1")
        with self.assertRaises(ValueError):
            gate.trace("[crop] proxy 512x288 img=1920x1080\n[crop] warp_fallback reason=hull -> original")

    def test_marginal_ink_outside_the_crop_fails_even_if_size_is_unchanged(self):
        self.assertFalse(gate.ink_visible(None, [(12, 0), (32, 0), (32, 40), (12, 40)], [10, 8, 14, 24]))


class VisiblePage(unittest.TestCase):
    def test_shared_bad_crop_still_fails(self):
        page = [(0, 0), (40, 0), (40, 100), (0, 100)]
        crop = [(0, 10), (100, 10), (100, 100), (0, 100)]
        values = gate.measures(page, crop, (100, 100))
        self.assertEqual(gate.regressions(values, values), [])
        self.assertEqual(gate.visible_issues(values), ["Visible loss>5%", "Visible extra>50%"])

    def test_out_of_frame_corner_is_not_lost_paper(self):
        page = [(-20, 0), (100, 0), (100, 100), (-20, 100)]
        crop = [(0, 0), (100, 0), (100, 100), (0, 100)]
        self.assertGreater(gate.measures(page, crop)["loss"], 5)
        self.assertEqual(gate.measures(page, crop, (100, 100)), dict(loss=0, extra=0, iou=100))
        self.assertEqual(gate.visible_issues(dict(loss=5, extra=50)), [])

    def test_unobservable_page_cannot_pass(self):
        outside = [(110, 0), (150, 0), (150, 100), (110, 100)]
        with self.assertRaises(ValueError):
            gate.measures(outside, outside, (100, 100))


class BackgroundMarker(unittest.TestCase):
    def test_skip_neighbour_without_hiding_a_bad_marker(self):
        page = [(10, 0), (70, 0), (70, 100), (10, 100)]
        frame = dict(size=[100, 100], page=page, background=[74, 50])
        self.assertFalse(gate.includes_background(frame, page))
        self.assertTrue(gate.includes_background(frame, [(10, 0), (78, 0), (78, 100), (10, 100)]))
        for point in ([70, 10], [45, 25], [100, 25], [-1, 50]):
            with self.assertRaises(ValueError):
                gate.includes_background(dict(frame, background=point), page)


class DetectorRoutes(unittest.TestCase):
    def test_pale_print_inside_sheet_requires_geometry_even_below_loss_limit(self):
        page = [(0, 0), (100, 0), (100, 100), (0, 100)]
        clipped = [(0, 0), (97, 0), (97, 100), (0, 100)]
        frame = dict(size=[120, 120], page=page, content=[98, 45])
        self.assertEqual(gate.visible_issues(gate.measures(page, clipped)), [])
        self.assertTrue(gate.contains_marker(frame, page, "content"))
        self.assertFalse(gate.contains_marker(frame, clipped, "content"))
        for p in ([0, 20], [105, 10], [120, 15]):
            with self.assertRaises(ValueError):
                gate.contains_marker(dict(frame, content=p), page, "content")

    def test_enclosed_warp_and_held_grid(self):
        prefix = "[crop] proxy 384x512 img=960x1280 "
        log = (prefix + "hypotheses=1\n"
               "[crop] pick reason=enclosed idx=0 quad=[20,25;820,25;820,1225;20,1225]\n"
               "[crop] warp dst=800x1200 gauss_degen=0")
        self.assertEqual(gate.runner.crop_method(log), "enclosed")
        self.assertEqual(gate.runner.crop_decision(log), "cropped")
        result = gate.trace(log)
        self.assertEqual(result["method"], "enclosed")
        self.assertEqual(result["warp"], [800, 1200])
        self.assertEqual(result["quad"][0], [20, 25])
        with self.assertRaises(ValueError):
            gate.trace(log + "\n[crop] warp_fallback reason=fold")
        held = gate.trace(prefix + "hypotheses=0 -> keep frame")
        self.assertEqual(held["method"], "keep")
        self.assertEqual(held["warp"], [960, 1280])


class EmptyContours(unittest.TestCase):
    def test_empty_search_measures_whole_frame(self):
        log = "[crop] proxy 384x512 img=960x1280 strong=12 hypotheses=0"
        result = gate.trace(log)
        self.assertEqual(result["method"], "keep")
        self.assertEqual(result["quad"], [[0, 0], [960, 0], [960, 1280], [0, 1280]])
        with self.assertRaises(ValueError):
            gate.trace(log + "\n[crop] pick reason=paper idx=0 quad=[0,0;1,0;1,1;0,1]")
        with self.assertRaises(ValueError):
            gate.trace(log.replace("hypotheses=0", "hypotheses=1"))


class MarginStability(unittest.TestCase):
    def test_only_background_can_be_removed(self):
        page = [[40, 32], [240, 32], [240, 130], [40, 130]]
        cases = dict(gate.margin_cases((300, 160), page, True))
        self.assertEqual(cases["left032"], (32, 0, 300, 160))
        self.assertEqual(cases["right032"], (0, 0, 268, 160))
        self.assertEqual(cases["top016"], (0, 16, 300, 160))
        self.assertEqual(cases["bottom016"], (0, 0, 300, 144))
        for l, t, r, b in cases.values():
            self.assertTrue(all(l < x < r and t < y < b for x, y in page))

    def test_quick_includes_unmodified_control_and_small_offsets(self):
        page = [[90, 20], [180, 20], [180, 90], [90, 90]]
        cases = dict(gate.margin_cases((200, 100), page, False))
        self.assertEqual([box[0] for box in cases.values()], [0, 8, 16, 32, 64])


class MarginSuite(unittest.TestCase):
    def setUp(self):
        self.frame = dict(size=[160, 140], page=[[0, 16], [110, 16], [110, 120], [0, 120]],
                          quick_margin="right032")

    def test_control_even_with_no_left_margin(self):
        self.assertEqual(gate.suite_cases(self.frame, False),
                         [("left000", (0, 0, 160, 140)), ("right032", (0, 0, 128, 140))])

    def test_full_tests_all_available_sides(self):
        cases = dict(gate.suite_cases(self.frame, True))
        self.assertEqual(set(cases), {"left000", "right008", "right016", "right032",
                                      "top008", "bottom008", "bottom016"})
        self.assertEqual(cases["bottom016"], (0, 0, 160, 124))

    def test_intermediate_offsets_stop_before_the_sheet(self):
        cases = dict(gate.suite_cases(dict(self.frame, intermediate=True), True))
        self.assertIn("top012", cases)
        self.assertIn("right048", cases)
        self.assertNotIn("top016", cases)
        self.assertNotIn("bottom024", cases)

    def test_refuse_to_skip_or_run_an_unsafe_quick_check(self):
        for key in ("top016", "left000", "right064", "bad"):
            for full in (True, False):
                with self.assertRaises(ValueError):
                    gate.suite_cases(dict(self.frame, quick_margin=key), full)

    def test_cannot_pass_on_the_control_alone(self):
        with self.assertRaises(ValueError):
            gate.suite_cases(dict(size=[100, 100], page=[[0, 0], [100, 0], [100, 100], [0, 100]]), True)


if __name__ == "__main__":
    unittest.main()
