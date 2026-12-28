"""Video-only process tests for both Windows executables. Requires Pillow."""
import argparse
import hashlib
import os
import shutil
import struct
import subprocess
import tempfile
import unittest
import zlib
from pathlib import Path

from PIL import Image, ImageSequence

FIX = Path(__file__).resolve().parents[1] / "tests" / "fixtures" / "video"


def digest(path):
    with path.open("rb") as src:
        return hashlib.file_digest(src, "sha256").hexdigest()


class Conversion(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="sm-video-")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.clip = self.root / "демо 01.mp4"
        shutil.copyfile(FIX / "chart.mp4", self.clip)
        self.gif = self.clip.with_suffix(".gif")

    def run_app(self, *args, success=True, app=None):
        env = dict(os.environ, LOCALAPPDATA=str(self.root / "profile"))
        result = subprocess.run([app or self.exe, *args], cwd=self.root, timeout=60, env=env,
                                stdin=subprocess.DEVNULL, capture_output=True)
        log = result.stderr.decode("utf8", "replace").replace(str(self.root), "<test>")
        self.assertEqual(result.returncode, 0 if success else 1, log)
        self.assertFalse(list(self.root.rglob("*.tmp")))
        return log

    def frames(self, path, size, ms, loop=0):
        with Image.open(path) as im:
            self.assertEqual(im.format, "GIF")
            self.assertEqual(im.size, size)
            self.assertEqual(im.info.get("loop"), loop)
            self.assertNotIn("transparency", im.info)
            self.assertEqual(im.dispose_extent, (0, 0, *size))
            frames, times = [], []
            for frame in ImageSequence.Iterator(im):
                self.assertEqual(frame.disposal_method, 1)
                times.append(frame.info["duration"])
                frames.append(frame.convert("RGB"))
            self.assertGreaterEqual(min(times), 20)
            self.assertEqual(sum(times), ms)
            return frames, times

    def test_native_motion_colour_and_names(self):
        self.run_app("--video", self.clip)
        frames, times = self.frames(self.gif, (320, 180), 1000)
        self.assertLessEqual(len(times), 10)
        self.assertGreaterEqual(len(times), 6)
        for i, color in enumerate([(0, 0, 0), (255, 0, 0), (0, 255, 0),
                                    (0, 0, 255), (0, 255, 255), (255, 255, 0),
                                    (128, 128, 128), (255, 255, 255)]):
            pixel = frames[0].getpixel((20 + 40 * i, 20))
            self.assertLess(max(abs(a - b) for a, b in zip(pixel, color)), 10)
        for i, frame in enumerate(frames[:5]):
            red = frame.getpixel((8 + 30 * i, 108))
            self.assertGreater(red[0] - red[1], 190)
        self.assertGreater(min(frames[-1].getpixel((8, 108))), 238)  # no trail
        self.assertLess(frames[-1].getpixel((288, 100))[0], 60)
        original = digest(self.gif)
        self.run_app("--video", self.clip)
        self.assertEqual(digest(self.gif), original)
        self.assertEqual(digest(self.root / "демо 01_1.gif"), original)
        self.assertEqual(digest(self.clip), digest(FIX / "chart.mp4"))

    def test_drag_drop_preset_cli_priority(self):
        # The executable name itself must activate video without CLI flags.
        app = self.root / (self.exe.stem + "_video_160_fps15.exe")
        shutil.copyfile(self.exe, app)
        self.run_app(self.clip, app=app)
        frames, times = self.frames(self.root / "демо 01_l160.gif", (160, 90), 1000)
        self.assertEqual(times[:3], [70, 60, 70])
        self.run_app("--size", "0", "--fps10", "--format", "gif", "--loop", "1",
                     self.clip, "--output", self.gif, app=app)
        _, times = self.frames(self.gif, (320, 180), 1000, None)
        self.assertEqual(times[:3], [100] * 3)

    def test_five_source_and_result_sizes_and_profile(self):
        def size(p):
            n = p.stat().st_size
            self.assertLess(n, 1_000_000)
            return f"{n} B" if n < 1000 else f"{n / 1000:.1f} KB"

        for fmt, label in [("gif", "GIF"), ("webp", "WebP"), ("png", "APNG")]:
            out = self.clip.with_suffix("." + fmt)
            args = ("--video", self.clip, "--lang", "en", "--format", fmt, "--duration", "0.5")
            log = self.run_app(*args, "--output", out)
            self.assertLess(log.index(f"Source file · {size(self.clip)}"), log.index("320×180"))
            self.assertIn("Video length · 00:00:01.000", log)
            self.assertIn(f"Source file {size(self.clip)} → {label} {size(out)}", log)
            self.assertNotIn("video_ms", log)
            self.assertNotIn("gif_ms", log)
            second = self.root / ("profile." + fmt)
            profile = self.run_app(*args, "--profile", "--output", second)
            self.assertIn("video_ms samples=", profile)
            self.assertEqual("gif_ms palette_map=" in profile, fmt == "gif")
            self.assertEqual(digest(out), digest(second))

    def test_six_gif_order_and_delays_across_block_boundaries(self):
        # 304-wide scan lines split 64-pixel blocks. Both runs sample the
        # same pictures, with twice the display time in the second GIF.
        args = ("--video", self.clip, "--size", "304")
        profile = self.run_app(*args, "--fps", "10", "--profile", "--output", self.gif)
        self.assertRegex(profile, r"gif_ms .*reused_blocks=\d+ depth=[123] wait=\d+")
        frames, times = self.frames(self.gif, (304, 171), 1000)
        self.assertGreaterEqual(len(frames), 6)
        slow = self.root / "slow.gif"
        self.run_app(*args, "--fps", "5", "--speed", "0.5", "--output", slow)
        other, delays = self.frames(slow, (304, 171), 2000)
        self.assertEqual(delays, [2 * ms for ms in times])
        for a, b in zip(frames, other, strict=True):
            self.assertEqual(a.tobytes(), b.tobytes())

    def test_five_speed_comma_and_glued_language(self):
        app = self.root / (self.exe.stem + "_ruvideofps15SPEED2,6Xpng.exe")
        shutil.copyfile(self.exe, app)
        log = self.run_app(self.clip, app=app)
        self.assertIn("Видео → APNG", log)
        self.assertIn("2.6×", log)
        out = self.root / "reference.png"
        self.run_app("--video", self.clip, "--speed", "2.6", "--fps", "15",
                     "--format", "png", "--output", out)
        self.assertEqual(digest(self.clip.with_suffix(".png")), digest(out))

    def test_video_banner_tracks_effective_settings(self):
        log = self.run_app("--video", self.clip, "--lang", "en", "--size", "160",
                           "--fps", "15", "--loop", "2", "--output", self.gif)
        banner, marker, body = log.partition("[1/1]")
        self.assertTrue(marker)
        self.assertEqual(banner.count("╔"), 1)
        self.assertIn("Video → GIF", banner)
        self.assertRegex(banner, r"FPS:\s+15\s")
        self.assertRegex(banner, r"Plays:\s+2\s")
        self.assertIn("Long edge: 160 px", banner)
        self.assertRegex(banner, r"Format:\s+GIF\s")
        self.assertNotIn("JPEG", banner)
        self.assertNotIn("Quality:", banner)
        self.assertNotIn("DirectML", banner)
        self.assertIn("320×180 → GIF 160×90", body)
        self.assertNotIn("--duration 15", body)
        self.frames(self.gif, (160, 90), 1000, 1)

    def test_video_size_advice_explains_the_effect(self):
        for seconds in (1, 16):
            log = self.run_app("--video", FIX / "clock.mp4", "--lang", "en",
                               "--size", "1921", "--fps", "1", "--duration", str(seconds),
                               "--output", self.gif)
            self.assertIn("For a smaller GIF, use --size 1280", log)
            self.assertEqual("--duration 15" in log, seconds > 15)
            if seconds > 15:
                self.assertIn("To keep only 15 seconds", log)
            with Image.open(self.gif) as im:
                self.assertEqual(im.size, (1921, 1080))
                self.assertEqual(sum(f.info["duration"] for f in ImageSequence.Iterator(im)),
                                 seconds * 1000)

    def test_rotation_and_vfr(self):
        self.run_app("--video", FIX / "turn.mp4", "--output", self.gif)
        frames, _ = self.frames(self.gif, (180, 320), 1000)
        self.assertLess(max(frames[0].getpixel((20, 300))), 10)
        self.assertGreater(frames[0].getpixel((20, 260))[0], 245)
        self.run_app("--video", FIX / "pause.mp4", "--output", self.gif)
        _, times = self.frames(self.gif, (320, 180), 1470)
        self.assertGreaterEqual(max(times), 500)

    def test_audio_tail_holds_last_video_frame(self):
        movie = FIX / "tail.mp4"
        self.run_app("--video", movie, "--output", self.gif)
        frames, times = self.frames(self.gif, (320, 180), 2500)
        self.assertGreaterEqual(times[-1], 1500)
        self.run_app("--video", movie, "--start", "1.5", "--duration", "0.8",
                     "--output", self.gif)
        still, _ = self.frames(self.gif, (320, 180), 800)
        self.assertEqual(still[0].tobytes(), frames[-1].tobytes())

    def test_incomplete_media_keeps_previous_output(self):
        data = (FIX / "tail.mp4").read_bytes()
        self.assertLess(data.index(b"moov"), data.index(b"mdat"))
        self.clip.write_bytes(data[:len(data) * 9 // 10])
        self.gif.write_bytes(b"previous complete result")
        self.run_app("--video", self.clip, "--output", self.gif, success=False)
        self.assertEqual(self.gif.read_bytes(), b"previous complete result")

    def test_early_end_keeps_minimum_display_time(self):
        movie = FIX / "edge.mp4"
        self.run_app("--video", movie, "--fps", "30", "--duration", "0.11",
                     "--output", self.gif)
        frames, times = self.frames(self.gif, (160, 90), 100)
        self.assertEqual(times, [30, 30, 20, 20])
        levels = [frame.getpixel((10, 10))[0] for frame in frames]
        self.assertTrue(all(a < b for a, b in zip(levels, levels[1:])))
        self.run_app("--video", movie, "--fps", "30", "--start", "0.07",
                     "--duration", "0.04", "--output", self.gif)
        self.frames(self.gif, (160, 90), 30)

    def test_video_needs_a_path_with_redirected_stdin(self):
        log = self.run_app("--video", success=False)
        self.assertIn("stdin", log)
        empty = self.root / "empty"
        empty.mkdir()
        self.assertIn("--video", self.run_app("--video", empty, success=False))
        self.assertFalse(list(self.root.rglob("*.gif")))

    def test_accurate_seek_and_clipped_end(self):
        clock = FIX / "clock.mp4"
        self.run_app("--video", "--start", "00:12,5", "--duration", "6",
                     "--loop", "3", clock, "--output", self.gif)
        frames, times = self.frames(self.gif, (160, 90), 6000, 2)
        self.assertEqual(times, [500] * 12)
        self.assertGreater(frames[0].getpixel((25, 25))[0], 240)
        self.assertLess(frames[0].getpixel((25, 25))[1], 12)
        self.assertLess(max(frames[1].getpixel((25, 25))), 12)
        self.run_app("--video", "--start", "34.99", "--duration", "10",
                     clock, "--output", self.gif)
        self.frames(self.gif, (160, 90), 510)
        self.run_app("--video", "--duration", "all", clock, "--output", self.gif)
        self.frames(self.gif, (160, 90), 35500)

    def test_no_silent_mix_or_replacement(self):
        still = self.root / "still.png"
        Image.new("RGB", (12, 8), "lime").save(still)
        self.assertIn("--video", self.run_app(self.clip, success=False))
        for flags in [("--crop",), ("--scan",), ("--cut",), ("--frames",),
                      ("--animate",), ("--delay", "50"), ("--format", "jpeg"),
                      ("--format", "webp", "--output", self.gif),
                      ("--start", "1"), ("--duration", "0"), ("--output", self.clip),
                      ("--output", still), (still,)]:
            self.run_app("--video", self.clip, *flags, success=False)
            self.assertFalse(self.gif.exists())
        self.assertEqual(digest(self.clip), digest(FIX / "chart.mp4"))
        self.assertEqual(len(list(self.root.iterdir())), 2)
        self.gif.write_bytes(b"previous complete result")
        self.clip.write_bytes(b"truncated media")
        self.run_app("--video", self.clip, "--output", self.gif, success=False)
        self.assertEqual(self.gif.read_bytes(), b"previous complete result")

    def animation(self, path, ms, plays=0, size=(320, 180)):
        times, frames = [], []
        with Image.open(path) as im:
            self.assertEqual(im.format, "WEBP" if path.suffix == ".webp" else "PNG")
            self.assertEqual(im.size, size)
            self.assertEqual(im.info.get("loop"), plays)
            for frame in ImageSequence.Iterator(im):
                rgb = frame.convert("RGBA")
                self.assertEqual(rgb.getchannel("A").getextrema(), (255, 255))
                frames.append(hashlib.sha256(rgb.tobytes()).digest())
                times.append(frame.info["duration"])
        self.assertGreaterEqual(min(times), 20)
        self.assertAlmostEqual(sum(times), ms, places=3)
        if path.suffix != ".webp":
            # Verify the count, CRC, and chunk sequence independently of Pillow.
            data = path.read_bytes()
            pos, sequence, counts, controls = 8, 0, [], 0
            while pos < len(data):
                n, tag = struct.unpack_from(">I4s", data, pos)
                crc = struct.unpack_from(">I", data, pos + 8 + n)[0]
                self.assertEqual(zlib.crc32(data[pos+4:pos+8+n]), crc)
                if tag == b"acTL":
                    counts.append(struct.unpack_from(">II", data, pos + 8))
                if tag in (b"fcTL", b"fdAT"):
                    self.assertEqual(struct.unpack_from(">I", data, pos+8)[0], sequence)
                    sequence += 1
                    controls += tag == b"fcTL"
                pos += 12 + n
            self.assertEqual((pos, tag), (len(data), b"IEND"))
            self.assertEqual(counts, [(len(frames), plays)])
            self.assertEqual(controls, len(frames))
        return frames, times

    def test_next_lossless_pixels_delays_loops_and_aliases(self):
        args = ("--video", self.clip, "--fps", "15", "--speed", "2.6x", "--loop", "3")
        ref = None
        for fmt, ext in [("apng", "png"), ("png", "png"), ("webp", "webp")]:
            options = ("--lossless",) if fmt == "webp" else ()
            output = self.root / (fmt + "." + ext)
            log = self.run_app(*args, "--format", fmt, *options, "--output", output)
            self.assertIn("2.6×", log)
            self.assertIn("Video → " + ("WebP" if fmt == "webp" else "APNG"), log)
            actual = self.animation(output, 385, 3)
            self.assertGreater(len(set(actual[0])), 1)
            if ref is not None:
                self.assertEqual(actual, ref)
            ref = actual

    def test_next_preset_speed_cli_and_format_overrides(self):
        app = self.root / (self.exe.stem + "_video_webp_speed0.5x_fps15.exe")
        shutil.copyfile(self.exe, app)
        self.run_app(self.clip, app=app)
        self.animation(self.root / "демо 01_q85.webp", 2000)
        self.run_app(self.clip, "--format", "png", "--speed2", app=app)
        self.animation(self.clip.with_suffix(".png"), 500)
        self.run_app(self.clip, "--format", "gif", "--speed", "1.25", app=app)
        self.frames(self.gif, (320, 180), 800)

    def test_next_source_interval_and_long_hold(self):
        for fmt in ("png", "webp"):
            out = self.clip.with_suffix("." + fmt)
            self.run_app("--video", FIX / "clock.mp4", "--format", fmt, "--start", "12.5",
                         "--duration", "6", "--speed", "2", "--output", out)
            self.animation(out, 3000, size=(160, 90))
            with Image.open(out) as im:
                first = im.convert("RGB").getpixel((25, 25))
                self.assertGreater(first[0], 230)
                self.assertLess(max(first[1:]), 25)
                im.seek(1)
                self.assertLess(max(im.convert("RGB").getpixel((25, 25))), 25)
            self.run_app("--video", FIX / "tail.mp4", "--format", fmt, "--start", "1.5",
                         "--duration", "0.8", "--speed", "0.01", "--output", out)
            images, _ = self.animation(out, 80_000)
            self.assertEqual(len(set(images)), 1)

    def test_next_vfr_rotation_and_short_final_slot(self):
        for fmt in ("png", "webp"):
            out = self.clip.with_suffix("." + fmt)
            self.run_app("--video", FIX / "edge.mp4", "--format", fmt, "--fps", "30",
                         "--duration", "0.11", "--output", out)
            _, times = self.animation(out, 104, size=(160, 90))
            self.assertEqual(times, [33, 34, 37])
            self.run_app("--video", FIX / "pause.mp4", "--format", fmt, "--output", out)
            with Image.open(out) as im:
                delays = []
                for f in ImageSequence.Iterator(im):
                    f.load()
                    delays.append(f.info["duration"])
                self.assertGreaterEqual(max(delays), 500)
                self.assertLessEqual(abs(sum(delays) - 1470), 5)
            self.run_app("--video", FIX / "turn.mp4", "--format", fmt, "--output", out)
            self.animation(out, 1000, size=(180, 320))

    def test_next_invalid_speed_or_options_do_not_replace(self):
        out = self.clip.with_suffix(".png")
        out.write_bytes(b"keep")
        for opts in [("--speed", "0"), ("--speed", "1.0001"), ("--speed", "NaN"),
                     ("--speed", "200x"), ("--quality", "80"), ("--lossless",)]:
            self.run_app("--video", self.clip, "--format", "png", "--output", out,
                         *opts, success=False)
            self.assertEqual(out.read_bytes(), b"keep")
        self.run_app("--video", self.clip, "--format", "webp", "--quality", "80",
                     "--lossless", success=False)
        self.run_app(self.clip, "--speed", "2", success=False)

    @unittest.skipUnless(os.name == "nt", "NTFS directory junction")
    def test_next_junction_input_is_rejected(self):
        real = self.root / "real"
        real.mkdir()
        shutil.copyfile(self.clip, real / "test.mp4")
        subprocess.run(["cmd.exe", "/d", "/c", "mklink", "/J", "link", "real"],
                       cwd=self.root, check=True, capture_output=True, timeout=10)
        link = self.root / "link"
        self.assertTrue((link / "test.mp4").samefile(real / "test.mp4"))
        for path in [link, link / "test.mp4"]:
            self.assertIn("--video · link", self.run_app("--video", path, success=False))
        self.assertFalse(list(real.glob("*.gif")))

    def test_whole_by_default_and_start_to_end(self):
        movie = FIX / "clock.mp4"
        renamed = self.root / "SeaMaestro_video.exe"
        shutil.copyfile(self.exe, renamed)
        self.run_app(movie, "--output", self.gif, app=renamed)
        self.frames(self.gif, (160, 90), 35500)
        for fmt in ("gif", "webp", "apng"):
            default = self.root / ("start." + fmt)
            explicit = self.root / ("all." + fmt)
            args = ("--video", movie, "--format", fmt, "--start", "1.5")
            self.run_app(*args, "--output", default)
            self.run_app(*args, "--duration", "all", "--output", explicit)
            self.assertEqual(digest(default), digest(explicit))
            if fmt == "gif":
                self.frames(default, (160, 90), 34000)
            else:
                self.animation(default, 34000, size=(160, 90))

    def test_folder_and_explicit_batch(self):
        src = self.root / "input"
        (src / "nested").mkdir(parents=True)
        shutil.copyfile(self.clip, src / "nested" / "short.MP4")
        Image.new("RGB", (12, 8), "lime").save(src / "still.png")
        long = src / "long.mp4"
        shutil.copyfile(FIX / "clock.mp4", long)
        msg = self.run_app("--video", "--nopause", src)
        self.assertNotIn("--duration all", msg)
        short = self.root / "SeaMaestroResized" / "input_Resized" / "nested_Resized" / "short.gif"
        complete = short.parent.parent / "long.gif"
        self.assertCountEqual(self.root.rglob("*.gif"), [short, complete])
        self.frames(short, (320, 180), 1000)
        self.frames(complete, (160, 90), 35500)
        control = self.root / "explicit.gif"
        self.run_app("--video", long, "--duration", "all", "--output", control)
        self.assertEqual(digest(complete), digest(control))
        out = self.root / "batch"
        self.run_app("--video", self.clip, long, "--duration", "2", "--output", out)
        self.assertEqual(sorted(f.name for f in out.rglob("*.gif")), ["long.gif", self.gif.name])
        self.frames(next(out.rglob(self.gif.name)), (320, 180), 1000)
        self.frames(next(out.rglob("long.gif")), (160, 90), 2000)

    def test_photo_folder_ignores_movies(self):
        src = self.root / "input"
        src.mkdir()
        shutil.copyfile(self.clip, src / "movie.mp4")
        Image.new("RGB", (12, 8), "lime").save(src / "still.png")
        self.run_app("--nocut", "--format", "jpeg", src)
        out = self.root / "SeaMaestroResized"
        self.assertEqual(list(out.rglob("*")), [out / "still_q85.jpg"])
        with Image.open(out / "still_q85.jpg") as image:
            self.assertEqual(image.size, (12, 8))
        self.assertFalse(list(self.root.rglob("*.gif")))

    def test_hevc_visible_aperture(self):
        if not self.hevc:
            self.skipTest("Use --hevc on hosts with HEVC support")
        self.run_app("--video", FIX / "aperture.mp4", "--output", self.gif)
        frames, _ = self.frames(self.gif, (320, 180), 1000)
        self.assertLess(max(frames[0].getpixel((20, 20))), 10)
        self.assertGreater(min(frames[0].getpixel((160, 179))), 240)

    def test_transport_stream_duration(self):
        if not self.transport:
            self.skipTest("Use --transport on hosts with the MPEG-TS splitter")
        self.run_app("--video", FIX / "clock.ts", "--output", self.gif)
        frames, _ = self.frames(self.gif, (320, 180), 1000)
        self.assertLess(frames[-1].getpixel((288, 100))[0], 60)

    def test_webm_matrix(self):
        if not self.webm:
            self.skipTest("Use --webm on hosts with VP9 support")
        self.run_app("--video", FIX / "chart.webm", "--output", self.gif)
        frames, _ = self.frames(self.gif, (320, 180), 1000)
        red = frames[0].getpixel((60, 20))
        self.assertGreater(red[0], 245)
        self.assertLess(max(red[1:]), 12)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("apps", nargs="+", type=Path)
    parser.add_argument("--webm", action="store_true")
    parser.add_argument("--hevc", action="store_true")
    parser.add_argument("--transport", action="store_true")
    args = parser.parse_args()
    success = True
    for app in args.apps:
        Conversion.exe = app.resolve(strict=True)
        Conversion.webm = args.webm
        Conversion.hevc = args.hevc
        Conversion.transport = args.transport
        before = digest(Conversion.exe)
        print(app.name, before, flush=True)
        suite = unittest.defaultTestLoader.loadTestsFromTestCase(Conversion)
        result = unittest.TextTestRunner(verbosity=2).run(suite)
        if not result.wasSuccessful() or before != digest(Conversion.exe):
            success = False
    return 0 if success else 1


if __name__ == "__main__":
    raise SystemExit(main())
