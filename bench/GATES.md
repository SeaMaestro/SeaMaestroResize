# Regression gates

Keep one small, permanent regression per confirmed defect. Reproduce the failure
before changing the implementation, then verify the fix with the same assertion.
Choose the smallest input that still exercises the failure. Keep a pair when
the property is comparative, such as preserving opacity or JPEG modes.
Check pixels, geometry, metadata or the relevant failure and output safety.
An exit code alone cannot establish image quality.

## Interactive start on Windows

Use a new directory for each run. Python with Pillow drives only the child
process in its own hidden console. Run `menu` on both editions, then `engine`
on Cut. Run `preset` on a Light copy named `SeaMaestro_90_webp_ru.exe`.
Run `summary` on the two Russian copies below. It checks the short startup,
batch labels, the size of each conversion choice, output dimensions and separators.
Check that `2000 webp` gives a resized WebP, `7` applies the named JPEG
preset and an empty Enter on the next photo gives an original-size JPEG.
Language-only names must not offer option 7.

Run `media` on both Russian copies. It exercises a folder plus overlapping
paths, adjacent quoted paths, all three media groups, explicit clip selection
and back, preserving a real animation, a mixed GIF slideshow and the 1280 px
long edge on a smaller input. It decodes the outputs. Console input injection
cannot demonstrate what a particular terminal forwards from Explorer.
Separately try a multiple-file drop, then copy a mixed selection in Explorer
and choose 3 in the source menu. Confirm the displayed inventory in both cases.
Copy three files and two folders in Explorer. Paste just one path, first a
file, then a folder. Check that only this source appears and no [+] is offered.
Entering + must not read the clipboard, change the destination, or start a job.
Use - to return to the source prompt and enter 3. Check the whole selection
and the group choice before converting. With a mixed photo and movie dropped
directly on the EXE, check rejection before any output. Verify the source appears
above the choices, the destination and option 8 below, then Back and Help.

Run the folder and color cases on both Russian builds. They exercise a corrupt
GIF alongside healthy albums, incomplete PDF naming, a locked file and child
directory, an inaccessible root, a mistyped path, and a separate movie job.
They use temporary handles to deny sharing on their own fixtures. No changes
to access permissions are needed. The color cases read console cell attributes
and verify restoration of the output mode. Test real removable media separately.

```powershell
# Isolated LOCALAPPDATA. Check menu language, CLI override, write failure,
# two photo animations and the GIF-only preview on the unrenamed binaries.
python -I -B -X utf8 bench/console_gate.py SeaMaestro.exe language bench/out/language-light
python -I -B -X utf8 bench/console_gate.py SeaMaestroCut.exe language bench/out/language-cut
python -I -B -X utf8 bench/console_gate.py SeaMaestro.exe menu bench/out/menu-light
python -I -B -X utf8 bench/console_gate.py SeaMaestroCut.exe menu bench/out/menu-cut
python -I -B -X utf8 bench/console_gate.py SeaMaestroCut.exe engine bench/out/menu-engine
python -I -B -X utf8 bench/console_gate.py SeaMaestro_90_webp_ru.exe preset bench/out/menu-preset
python -I -B -X utf8 bench/console_gate.py SeaMaestro_2000_ru.exe summary bench/out/menu-summary
python -I -B -X utf8 bench/console_gate.py SeaMaestroCut_ru.exe summary bench/out/menu-summary-cut
python -I -B -X utf8 bench/console_gate.py SeaMaestro_ru.exe media bench/out/media-light
python -I -B -X utf8 bench/console_gate.py SeaMaestroCut_ru.exe media bench/out/media-cut
foreach ($exe in 'SeaMaestro_ru.exe', 'SeaMaestroCut_ru.exe') {
    foreach ($case in 'folders', 'independent', 'blocked', 'albums', 'color', 'plain', 'dumb', 'location') {
        python -I -B -X utf8 bench/console_gate.py $exe $case "bench/out/$exe-$case"
        if ($LASTEXITCODE) { throw "Failed $exe $case" }
    }
}
```

Check the transcript, the decoded files and the exit code. The engine case uses
real CPU inference twice in the same process. Separately check file and folder
pickers, cancel, a Start menu launch of the installed package and a removable
drive with and without an explicit destination. The location case checks the
blank line after the frame, the automatic preview, overlapping inputs, Help,
the absence of repeated destination controls and the actual collision suffix.
Check that a whole video batch gets one final summary and that an excerpt
does not claim a percentage saving against a complete movie.
On a desktop use 8 from a mixed group, cancel, then choose a path with spaces.
Check switching groups, slideshow settings, a new job via 4, restoring auto
via 9 and a fresh source. Compare the final output path to the saved files. Keep stdin, direct Explorer
drop, unknown short options and `--nopause` covered outside the menu.

From the repository root on Windows, point `$bin` at the candidate release
directory and `$data` at the owner's benchmark directory. Use a new report
filename each time. The local runner uses Python 3.11+ and Pillow.

```powershell
python -I -B bench/test_regression.py -v
.\run_gate.cmd quick --bin-dir "$bin" --data "$data" --report quick.json
.\run_gate.cmd quick --only cut --ep both --bin-dir "$bin" --data "$data" --report cut.json
.\run_gate.cmd full --bin-dir "$bin" --data "$data" --report full.json
```

### Video to GIF, animated WebP and APNG

Run this additional process suite on the exact same pair. It does not replace
the photo, animation or Cut tests. On Windows with H.264, VP9, HEVC and MPEG-TS support use

```powershell
python -I -B bench/video_gate.py "$bin/SeaMaestro.exe" "$bin/SeaMaestroCut.exe" --webm --hevc --transport
```

If a system decoder is unavailable, omit only its flag and record the skip. Test real local
screen recordings separately, including small text, a window change, pauses
and a non-keyframe seek. Compare original size with 1280 and 960 when the
source allows it. Check readability, timing, file sizes and the last-to-first
transition. In a console, verify the video banner precedes the first path and
shows the effective format, frame rate, loop count and size. Verify a complete long recording
without prompts in a single job, a folder and a preset. Compare full output
bytes with explicit `--duration all`. For an unknown length, check progress
and output size without percentage or ETA. In the interactive video menu
choose 4 to request an interval. Only then does Enter twice select 15 seconds,
`all` at Start selects the whole video and `all` at Duration keeps the chosen
start. Mistyped times must prompt again at the same field. Check that size
warnings explain the suggested options and Ctrl+C during writing preserves
a previous explicit output and leaves no temporary file. Compare GIF bytes
before and after palette optimizations on large captures with odd widths.
Use `--profile` on the same complete videos and record elapsed time and peak
working set. Test both static screen content and continuous motion. Vary the
process's `SEAMAESTRO_RAM_MB` setting to exercise GIF queue depths 1, 2 and 3
on a multicore host. Check identical files at every depth and verify that
insufficient memory for a single frame preserves an existing output.
With terminal input, launch a renamed video preset with no arguments.
Check the source menu, help via `?` and the explicit preset in the video group.
The regular EXE with just `--video` should show help and exit successfully.
Redirected stdin with no file is an error. Verify that a junction is rejected
and, where available, try a local clip in a synced Cloud Files directory.

For video, compare the decoded RGBA pixels and frame delays of lossless WebP
and APNG on identical clips. Verify acTL, fcTL/fdAT sequence numbers and CRCs.
Confirm the loop count, source-relative trimming, output sampling rate, and
playback at 0.5×, 1×, 2× and 2.6×. Exercise both png and apng names, long holds,
preset overrides, incompatible options and explicit paths. Test cancellation
for each output format. Check that the existing stills-to-animation writer
still enforces the input frame count. Record checks on both editions.

The small silent test inputs under `tests/fixtures/video` use generated
graphics. The 320×180, 30 fps chart has eight colour bars, a text sample,
a moving red 8×8 square and a late blue patch. The MP4 and VP9 WebM use
BT.709. The turn fixture adds a 90-degree display rotation to the MP4.
The pause fixture advances the second half by half a second. The 35.5 s
clock at 2 fps marks only [12.5, 13) with red. Its GOP is five seconds.
The HEVC chart has a padded surface. The TS chart has a video frame
starting past the estimated duration on the original Windows test host.
The tail MP4 pairs the one-second chart with 2.5 seconds of silent AAC.
The test also removes the last tenth of a private copy to exercise early
EOF with incomplete media data. The 104 ms edge MP4 is a 250 fps grayscale
ramp. Requesting 110 ms at 30 fps must retain four distinct displays with
delays of 30, 30, 20 and 20 ms. A 30 ms remainder can fit only one display.
Checks read the composited GIF including timing, loop and disposal information.
The test runner requires no video tools beyond the two binaries.

### Existing profiles

- `--only core` runs the same distribution checks as CI on both executables.
  They include an actual CPU inference with the embedded model. The CI script
  itself only needs Python's standard library and can run on one binary.
- **Scan alone** (`--only scan`). Test both executables with `--nocut --scan`
  at native size and JPEG quality 85. This explicitly clears the Cut filename
  preset. The local Scan catalogue is sufficient for this suite.
- **User comparison** (`--only crop`). Drop a folder onto Light renamed to
  `SeaMaestrocrop.exe`. Pass the folder as its only argument, with no tuning
  variables, Scan, requested size or quality overrides. Check one automatically
  named progressive Q85 JPEG per input against the last owner-approved output.
  Quick uses the private scene selection plus a representative per historical
  outcome pair. Full uses every photo. Compare the two builds side by side
  with identical filenames, inputs and settings. Use this suite for owner review.
- **Operation order** (`--only crop-order`). Check the direct combined preset
  against Crop to lossless BMP followed by Scan, a 2000 px long edge and JPEG
  Q40. Compare all decoded RGB pixels and the dimensions computed from the
  original page. Also re-encode the intermediate at plain Q85 and check its
  pixels against the approved output. BMP can discard an ICC profile.
  Only this split-path test compares pixels across containers. The primary
  gate still requires identical JPEG bytes. Quick picks the strongest aspect
  change in the reference sample, independent of rotation. Full checks every
  page. A mismatch needs investigation and may reflect resampling or tone.
- **Technical checks** (`--only crop-scan`). Keep all previous checks for
  Crop with Scan at 2000 px and Q40. The legacy-labelled series uses the
  standard detector. The region series forces a diagnostic detector. Run the
  uncropped Scan control too. Require the approved JPEG hashes, detector
  decisions and fallback checks. Report these separately from the user
  comparison. Both standard profiles include all three suites. A failure
  in any suite still blocks release.
- `--only cut` uses one real partial-alpha input with CPU for quick. Full uses
  every catalogued Cut input on CPU and DirectML. Override with `--ep cpu`,
  `--ep dml` or `--ep both`. The runner checks provider placement, output hash,
  non-uniform alpha and any increase over the resized original opacity.
  GPU and driver differences can affect exact output.

The local catalogues are deliberately outside source control. `--catalog`
defaults to `bench/input`. Its `frozen_references.json` names the active approval
and maps approved seals to their SHA-256 digests. The seal must include the
original manifest, control, checksum table and authenticated input inventory.
`cut.json` is an ordered array with relative input path `file`, original SHA-256
`input`, boolean `alpha` and output SHA-256 values `cpu` and `dml`. Supply these
from trusted prior measurements. Never derive expectations from the candidate.
Photographs stay local. Missing data or a mismatch returns a nonzero exit code.


## Scan stability at document margins

```powershell
.\run_gate.cmd quick --only scan --bin-dir "$bin" --report scan-quick.json
.\run_gate.cmd full --only scan --bin-dir "$bin" --report scan-full.json
```

The v2.5.10 Scan is the historical reference. The experimental
`protect_print` flood fill changed a large printed area when a single row
of distant background was removed. On one ticket (local V10) it produced
five adjacent jumps over 100 luma levels in sixteen transitions. This is
a sensitivity test on one scene. The frequency on unrelated photos is unknown.

Keep `scan.json` in the private catalogue. Record the approved Light digest
as `binary` and the three ordered entries in `cases`. Each entry stores the
`name`, SHA-256 `input` for `scan/<name>.jpg` and ordered JPEG hashes in
`outputs`. For `margin` use 17 approved results. Decode the oriented source
to RGB, remove only the bottom 16 through 32 rows and save lossless BMP
inputs without scaling. Quick uses the adjacent 16 and 17 pair. Both
profiles also use a `shadow` control with print under a cast shadow and a
`fill` control with a dark illustration, one unmodified JPEG each. Compare
every output to the approved reference, keeping the known limitations of
the old colour rendering visible. Verify the complete sequence for both
binaries when validating a full release report. The standalone control
does not supersede the processing-order or combined-preset checks.

For a future colour correction, compare visible detail, hue, shadows
and plain paper on new documents as well as these probes. Use real output
and check adjacent margin variations before proposing a new reference.
Keep the historical 2.5.10 results available for comparison.

### Colour and light

The first attempt to retain coloured printing tinted a cold white page
(W06). Estimating the light across the whole frame resolved that case
but left a blue cast in 15 SmartDoc photos of small documents on a warm
desk. Run Scan on the original frame and on a common lossless Crop output.
Compare the same paper regions at full resolution. Count bright blue pixels
(B ≥ 230 and B − R ≥ 16) and inspect the actual page. Blue ink and sky also
count. Check the sky in W10, the pink cover in V12, the shadow control
and the complete V10 margin sequence before accepting a change.

The Rust tests cover small sheets under opposite colour casts at three
horizontal positions, a 16-bit colour ramp and alpha. The full canary
`mixed_light` records median RGB at the left, centre and right of a
synthetic page. Inspect changes to these observations. Only missing
observations, damaged geometry or lost ink fail this probe. A residual
tint under strongly mixed light is a known limitation.

### Separate approvals for Crop, Scan and their combination

Keep the approved Crop archive dated 2026-12-24 intact. For each release,
compare both executables to its 2,597 outputs, 65 single-page variations
and 210 multi-page variations. Preserve the 19 recorded absolute findings
independently of the comparison with the archive.

The private index can pin a separately approved `crop-scan.json` by its
SHA-256 in `combined`. It must contain `decision` equal to `approved`,
`approved_at`, the reference Light SHA-256 in `binary`, and the SHA-256
digests of `crop-default.json` and `scan.json` in `crop` and `scan`.
List `outputs` in the original order, control first then each pair of
legacy and region measurements. Bind every `mode` and `input` hash to
the accepted `decision` and `output` hash. The old seal still authenticates
the input inventory. Without a new approval its JPEGs and decisions remain
the expected results. Pure Crop and Scan use their own references.
Changing an approved reference requires owner review. The gate cannot
promote observations to approvals.

## Focused probes and diagnosis

- `crop-scenes.json` is a nonempty object in the same private catalogue.
  Map each scenario label to the SHA-256 of an original in the approved
  capture. Unknown or duplicate hashes fail. Keep the first representative
  of each frozen verdict pair, then add scenes to cover other winning methods,
  visible colours, difficult backgrounds and perspective. The current local
  selection has nine photos, including clipped handwriting at a binding.
  Revisit the observed methods on a reference change.
  The selection never depends on candidate success.
- `crop-default.json` records the SHA-256 of the owner-approved Light EXE
  (`binary`), its renamed filename (`preset`), and an `outputs` map keyed by
  the original input SHA-256. Each value contains the observed JPEG `sha256`,
  `pixels` as [width, height] and `rgb` as the SHA-256 of Pillow's decoded
  RGB bytes in row order. Verify the previous EXE reproduces the original
  files. Archive that catalogue and binary. Update only approved entries
  and pin the binary that reproduces the complete approved set. Check that
  the previous EXE still exposes the intentional change. Keep this separate
  from the historical Crop/Scan capture and the quality comparison with the
  published release. The runner never rewrites a catalogue.
- `quick --only refine` adds a dedicated CPU run on the first partial-alpha
  input above 1024 pixels. Full includes this when running CPU Cut.
  `cut-refine.json` holds `input`, `output` and `binary` SHA-256 digests from an
  independently verified prior release and the integer long edge `size`.
  Require the CPU provider, multiple refinement regions, de-fringe, the
  expected output and no opacity increase. The ordinary 1024 px samples
  retain their archived `--no-refine` configuration. The default CPU quick
  profile warns above 60 seconds. The dedicated probe has its own clock.
- Use a new private directory with `--save-diffs` to retain changed JPEGs
  and failed Cut comparisons. For Crop, add `--reference-bin-dir` to replay
  the approved Light executable. Its output must match the approved digest.
  For crop-order, reference.jpg is the split output from the same binary.
  Each comparison directory uses an ordinal and mode. Open `reference.jpg`,
  `current.jpg` and `difference.png` locally. The PNG shows absolute RGB
  differences at equal coordinates and marks unmatched strips in magenta.
  Changes in position or size can dominate the difference. Inspect the page
  edges and readable content. Treat these files as sensitive.
- Keep the frozen label, the old executable's diagnostic decision and the new
  decision separate. In particular a nonzero candidate count can still lead
  to keeping the frame. Check frame retention against Scan at native size
  on a rejected warp or an explicit frame guard. Preserve all mismatches.

```powershell
.\run_gate.cmd quick --only refine --bin-dir "$bin" --data "$data" --report edge.json
.\run_gate.cmd full --only crop --bin-dir "$bin" --data "$data" --report crop.json --save-diffs "$privateDiffs" --reference-bin-dir "$prior"
.\run_gate.cmd full --verify-full --bin-dir "$bin" --data "$data" --report full.json
```

## Keeping a failing case

A confirmed defect needs a permanent test. Reproduce it with the affected
implementation, keep a valid control, then run the same assertion on the fix.
Record both outcomes, the inputs or generation recipe and the owner decision
if a reference changes. Mark missing historical reproductions explicitly.
When another defect has a different failure mechanism, give it its own check.
A smaller case replaces bulk work only when it still detects that failure.

Keep the existing Rust suites for **both** configurations. Run these in the
configured Windows build environment alongside the binary gates. They test
the compiled source and CLI test binaries. The packaged EXEs have separate
checks below. Record counts by target, failures and ignored diagnostics.

```powershell
cargo test --locked --all-targets
cargo test --locked --all-targets --features bg
.\run_gate.cmd quick --only canary --bin-dir "$bin" --report canary.json
.\run_gate.cmd full --only canary --bin-dir "$bin" --report canary-full.json
```

Both profiles include the behavioural probes in `bench/canaries.py`.
The standalone form needs no photo archive. Full requires Poppler
(`pdftoppm` on PATH) for rendering and a CPU capable of running Cut.
Each probe works on disposable generated files. A missing tool, unexpected
exit, omitted probe or failed assertion blocks acceptance. For additions,
register the probe in `cases` and record its failure mode here. Keep expensive
hardware or model runs in full. Keep cheap probes in both profiles.

### Conversion and linked image checks

Quick and full run `conversion` and `svg_links` in both builds. They inspect
the exported EXIF and search the entire JPEG for the original colour preview,
round-trip gray and alpha through BMP, and check a valid SVG neighbour plus
forbidden parent and URI links. Full also runs `gradient_pdf` (print scale,
fractional canvas, hard stops, separate font subsets) and `webp_padding`
(odd ALPH and VP8L chunks, RIFF boundaries and decoding every frame).
Run `cargo test --bin SeaMaestro -- audit4_` for the companion arithmetic,
metadata, memory-only SVG, path and profile allocation tests. Repeat with
`--features bg` before the test separator for Cut.

### Retained release scenarios

These are focused checks from the 2.5.10 release work. They supplement
the Rust targets. Historical timing experiments, hardware fault simulations,
manual verification and full Cartesian product sweeps remain separate.

| Regression | Probe and expected result |
|---|---|
| Damaged GIF album and accidental overwrite | `albums` checks correct diagnosis, a preserved existing output, absent new partial file, intact inputs and all six frames of the healthy sibling. |
| Frame timing, format selection and rollback | `animation` checks APNG, explicit animated WebP, default extraction, order, timestamps and a pre-existing second frame. |
| Hidden RGB influencing document processing | `scan` changes transparent RGB only, then compares visible pixels and the complete alpha plane. |
| Silent loss of intermediate values | `depth` sends a 16-bit gradient through grayscale and sharpen separately. Require more than 256 levels and non-8-bit values. |
| Long SVG preamble, compression, overlapping stroke and fill | `document` verifies the painted pixel. Full also runs `vector_pdf` with an independent PDF renderer, checking vector preservation and that same overlap. |
| Incomplete PDF overwriting a complete one | Full `merge` checks a corrupt middle image with and without Max, warning, separate partial name, both rendered pages in order and original PDF digest. |
| Help or language mismatch | Full `help_text` exercises the eight CLI locales on both editions. It checks Cut guidance against the language table and detects language duplication. |
| Cut applied to motion or lost on a still | Full `mixed_cut` checks standalone rejection, then compares the photo mask to a single CPU run in both input orders and checks frame opacity and sequence. |

In the Rust suites preserve the independent format, merge, Max, trim, print,
memory, orientation and provider assertions, plus the integration targets
`animation`, `crop_determinism`, `crop_exif_orientation`, `smoke` and
`sprint_b_filesystem`. Recheck the inventory against earlier release logs
when porting or replacing tests. Review any missing or newly ignored test
individually. Never count an old report as a new run.

## Release rule

Run quick on current changes. Before tagging, retain a successful **complete**
full report with the private release evidence. Run the last command above on
the exact two executables to be shipped. It reads the saved report, checks
both SHA-256s, suite membership, every selected input and expected output,
and rejects differences, provider gaps and incomplete records. A partial
profile cannot authorize a release. Repeat full after a rebuild that changes
either hash. Compare the files actually distributed, including CI rebuilds.
The check assumes trustworthy local reports and catalogues. It does not
sign them, enforce a remote branch rule or upload private files.

## Regression register

Recorded 2026-12-23 during release review. The project owner approves
reference changes separately. The runner never updates an approval.
Retain the previous evidence, date, rationale and owner decision with any
new reference. For a new defect add the smallest failing check first.

| Risk | Permanent check | Input and provenance |
|---|---|---|
| Silent SVG image loss | `src/decode.rs` · `audit3_image_errors_invalidate_svg_before_export` | Inline malformed images, including a data URI without a comma. Dependency regression guard added during review. |
| Folder-drop output changed | `check_crop` | Owner-approved JPEG bytes and geometry, one ordinary folder argument. |
| Both versions lose the same text or keep excessive background | `crop_quality.py` with `require_visible` | Separate annotated photos and receipt heading boxes. Keep an intact tilted receipt as a control. |
| Output size changes the page before Crop | `check_crop_order` | Compare direct and explicitly staged exports on the same input. |
| Invalid perspective drops page content | `src/crop.rs` · `reject_extreme_perspective_before_resampling` and `check_crop_scan` | Synthetic geometry and paired real frames. The active private seal was approved on 2026-12-17. Approval, capture, manifest and output digests are anchored by `frozen_references.json`. |
| Scan changes without Crop | `check_crop_scan` control | Authenticated original and uncropped JPEG from the same seal. |
| Provider fallback or increased opacity | `check_cut` | Private `cut.json` per-provider hashes and resized original alpha. |
| Skipped edge refinement | `check_cut` with `refine` | Local comparison recorded 2026-12-23 against the published Cut 2.5.10, stored separately in `cut-refine.json`. No change to the approved seal. |
| Seams in deterministic de-fringe | `src/cut.rs` · `large_fringe_blocks_match_whole_rgba` | Generated nonuniform RGBA. Force both axes to split and compare every channel with whole-frame processing. Neural refinement on different inputs has no such equality requirement. |
| Broken packaged features or output safety | `.github/scripts/smoke_release.py` via `core` | Generated inputs for both binaries, including format checks and actual CPU inference for Cut. |
| Missing pairs, stale scenes or incomplete reports | `bench/test_regression.py` | Synthetic catalogues, PNG geometry and mismatched records. |
| Page lost against desk, adjacent sheet selected, marginal ink clipped | `crop_quality.py`, Rust `crop_quality` tests | Hashed photographs, labelled page boundaries, a marginal stroke, generated controls for blank paper and overlapping edges. |

## Reviewing Crop during development

Keep the original photos, the published binary and the owner-approved
exports. A changed JPEG is a request to inspect the page. Run both
executables on the same folder, using the approved binary for
`$accepted`. Use fresh output paths on each run.

```powershell
.\run_gate.cmd full --only crop --crop-review --bin-dir "$bin" --data "$data" --report "$work/review.json" --reference-bin-dir "$accepted" --save-diffs "$work/compare"
```

The normal format, input and reference checks still run. Each changed
page has a private comparison folder with the source, both actual JPEGs
and a pixel difference image. Inspect full images and margins at native
resolution. Check text, signatures, figures, perspective and unwanted
background. Keep prior reviews so that small losses cannot accumulate.
Compare the published version separately when it differs from the approved
one. A higher mean overlap cannot compensate for a lost word.

Exact matches are `unchanged`. Changed outputs start as `pending`.
After inspection, record each decision in a private JSON file. Use the
full values of `input`, `expected` and `output` from the measurement.

```json
{
  "<input SHA-256>": {
    "expected": "<approved JPEG SHA-256>",
    "output": "<candidate JPEG SHA-256>",
    "verdict": "improved",
    "reason": "The complete signature is visible and the opposite margin is intact."
  }
}
```

Repeat the command with new report and comparison paths and add
`--decisions "$work/decisions.json"`. Valid decisions are `improved`,
`unchanged` for visually equivalent output, or `regressed`. Preserve
uncertain pages as pending by omitting their entries. Changed bytes
remain visible in `changed` and `byte_identical`. Exit 1 indicates a
regression or verification error, 2 indicates outstanding inspection,
and 0 indicates no unresolved pages for this development run.

The release gate rejects development reports. Only the owner can approve
new references. Keep checking order, content markers and background
separately with the original gates. For the edge recovery changes use
`cargo test --bin SeaMaestro crop_develop` and the same command with
`--features bg`. The synthetic controls cover desk edges, shadows,
isolated colour bands, glare, dense print and full-width receipts.

## Crop quality before replacing a reference

This is an additional local gate. Keep the exact-output and operation-order
checks above. A better measurement cannot approve a changed JPEG. A human
must inspect the exports before approving any new reference.

Run from the repository root with Python, Pillow, NumPy and OpenCV. Supply
the two actual release executables, the folders of original JPEGs and a
fresh output directory. Keep originals and the private catalogue outside
version control. Do not publish the output directory.

```powershell
python -I -B bench/test_crop_quality.py -v
python -I -B bench/crop_quality.py quick --reference "$previous" --candidate "$candidate" --sources "$documents" "$extra" "$local" --out "$small"
python -I -B bench/crop_quality.py full --reference "$previous" --candidate "$candidate" --sources "$documents" "$extra" "$local" --out "$complete"
```

The local `bench/input/crop-quality.json` catalogue pins the reference
executable and every input and baseline output by SHA-256. Each entry has
a neutral ID, input digest, selection flag and the default and 1600 px
reference digests. Annotated documents also supply dimensions, clockwise
corners and prior overlap, loss and excess measurements. A labelled ink
box uses coordinates in the oriented full-size source. Quick includes
representatives of the historical failures and clean controls. Full uses
every entry. The local quick set of 25 covers all six final decisions
observed on the candidate in the main collection. Recheck this coverage
after detector changes.

The runner drops folders on both EXEs with identical names and settings.
Direct geometry probes pass `--nocut` so the original EXE name cannot
turn on background removal. The separate Cut tests still run inference.
It requires the same output bytes from the separate geometry probe for
the previous 1600 preset and both candidate presets. The candidate must
use the same decode dimensions, decision, corners and warp size at native,
1600 and 800. Missing files, a failed warp, missing labelled ink, a
drop in mean overlap or a per-page drop over five percentage points fail
the gate. So does any new crossing of 5% or 20% lost paper or 50% excess
background. When background already covers at least a quarter of the
export, an increase over two percentage points also fails. This catches
extra strips of another sheet on cluttered desks. Label small logos and
handwriting separately because the area checks can miss a clipped letter.
Inspect both JPEG sets even when these tests pass. In
particular compare small handwriting, outer columns, page tilt, bindings,
extra background and any blank corner beyond the photographed area.

### Independent document series

Freeze the executable hashes, sampling rule and source revision before
running the comparison. Use a separate local catalogue and fresh output
directory. Keep the photographs out of version control and release files.

```powershell
$set = "bench/input/independent"
python -I -B bench/crop_quality.py full --catalog "$set/catalog.json" --sources "$set" --reference "$previous" --candidate "$candidate" --out "$independent"
```

The independent catalogue sets `"require_visible": true`. Supply upright
JPEGs with explicit dimensions and page corners for every frame. The usual
relative checks still apply. Additionally, clip both polygons to the camera
frame. Reject over 5% of visible paper lost or over 50% of the selected
area outside the sheet, even if both binaries agree. The nested `visible`
values measure area on the input photograph. The existing summary uses
the complete annotation, including corners extrapolated past the edge.
Keep historical failures in quick with a clean control. Only the original
selection supports estimates for this series. Use fresh documents for
independent evaluation after tuning. Run this separately from `--verify-full`.

For the multi-view collection, keep all views of a document in the same
split. Record the executable digest and thresholds before opening the
held-out split. Preserve the first results even when a later correction
is necessary. Once used to guide a fix, that split is regression data.

Compare the expanded catalogue against the last accepted candidate as
well as checking the original series against the published release. Keep
a dark receipt with marked heading, a clean receipt, a distant sheet on
texture, illumination changes and partial neighbours in the quick set.
Keep the spread and notebook checks in the original collection. A trace
with an explicit empty contour search means the whole frame was kept.
Measure its excess background too. Missing diagnostics are an error.
For a sheet beside another document or a distracting object, optionally
set `"background": [x, y]` on a frame. Mark a point in the original photo
outside the annotated sheet. Every candidate size must exclude this
point. Keep the separate `ink` boxes on headings and handwriting.

```powershell
python -I -B bench/test_crop_quality.py
$set = "bench/input/new-documents"
python -I -B bench/crop_quality.py full --catalog "$set/catalog.json" --sources "$set" --reference "$accepted" --candidate "$candidate" --out "$multiView"
```

### Independent field check

Lock the source revision, selection and thresholds before opening the
photographs. Keep the original images and first results outside Git.
The local `crop-field` catalogue uses the reviewed test split of
[DocCornerDataset](https://huggingface.co/datasets/mapo80/DocCornerDataset/tree/65fc3ea47a0c933727bee74b42d91b2785ebc1b0/test_reviewed).
It includes books, receipts and loose sheets. The short run keeps the
six initial failures plus a positive print control. Retain near-duplicates
in the first results and flag them when interpreting the scene count.
Check both missing print and excessive background even if the released
binary made the same mistake. A failed field check remains a failure.
Use `"content": [x, y]` for a point strictly inside the labelled page
that the crop must retain in all sizes. This checks inclusion only.
Keep `ink` boxes for high-contrast strokes that must also survive export.
The faint strokes on the book and receipt in this collection are too
light for the dark-ink test even in the uncropped originals.

```powershell
$set = "bench/input/crop-field"
python -I -B bench/crop_quality.py quick --catalog "$set/content.json" --sources "$set" --reference "$official" --candidate "$candidate" --out "$fieldQuick"
python -I -B bench/crop_quality.py full --catalog "$set/content.json" --sources "$set" --reference "$official" --candidate "$candidate" --out "$fieldFull"
```

The next local series, `crop-paper`, has separate controls for an
inset dark panel, a barcode, a curved receipt with print at the edge
and a correctly detected receipt. Keep the original first-use results
when investigating missed strokes. Review the area and the marked
print separately. Keeping an entire photograph can save the words
while still failing the background check.

```powershell
$set = "bench/input/crop-paper"
python -I -B bench/crop_quality.py quick --catalog "$set/catalog.json" --sources "$set" --reference "$official" --candidate "$candidate" --out "$paperQuick"
python -I -B bench/crop_quality.py full --catalog "$set/catalog.json" --sources "$set" --reference "$official" --candidate "$candidate" --out "$paperFull"
```

The local `crop-boundary` catalogue keeps the three missed content
markers from the fourth source (Dizaj, Mendeley Data V3, DOI
10.17632/x3nm4cxr83.3, CC BY 4.0). It checks the last lines of a curved
sheet, the text beside an illustration on a dark page and the QR on a
folded booklet. It also checks one background point on each image and
the exported dark strokes in the QR. Coordinates refer to the upright
photo after EXIF orientation. Use the original JPEGs. The reference is
the uncorrected Light candidate identified by the catalogue, kept to
reproduce the three failures. A change in candidate bytes is allowed.
Review the rendered images, including glare, folds and page margins.

```powershell
$set = "bench/input/crop-boundary"
python -I -B bench/crop_quality.py quick --catalog "$set/catalog.json" --sources "$set" --reference "$beforeBoundary" --candidate "$candidate" --vary-margins F08 --out "$boundaryQuick"
python -I -B bench/crop_quality.py full --catalog "$set/catalog.json" --sources "$set" --reference "$beforeBoundary" --candidate "$candidate" --vary-margins F08 --out "$boundaryFull"
```

Keep the ordinary JPEG checks above. The additional margin test decodes
the selected upright photo once to BMP and removes only background.
Quick checks the unchanged BMP and 8, 16, 32 and 64 pixels from the left.
Full checks the control and each of the four edges separately at 8 pixels
and multiples of 16 through 240, stopping short of the annotated page.
The selected frame must have a content marker. Inspect every change in
framing. Losing the marker or more than 1% of the visible page fails
the check. The report lists whole-frame decisions separately. They
preserve the content but do not count as successful page detections.
The margin test measures retention only. The ordinary checks for
background, content, output files and size invariance still apply to
the original. Keep the synthetic edge, polarity, fragment and adjacent
card controls in the Rust suite (`cargo test --bin SeaMaestro crop_stability`).

Run this diagnostic separately from the accepted Crop and combined
Crop + Scan catalogues. For independent evaluation of a later Scan
change, select different documents before inspecting the new outputs.

### Multi-photo margin check

Run this standalone check in addition to the regular JPEG gate. The
local catalogue identifies the page of interest and a point of print on
each photo. Store the names, annotations and pinned originals outside
version control under `bench/input`. The detector never reads this data.

```powershell
$set = "bench/input/crop-ten"
python -I -B bench/crop_quality.py quick --margin-suite --catalog "$set/catalog.json" --sources "$set" --candidate "$candidate" --out "$quickOut"
python -I -B bench/crop_quality.py full --margin-suite --catalog "$set/catalog.json" --sources "$set" --candidate "$candidate" --out "$fullOut"
```

Choose fresh output directories per binary. Each entry in `frames`
requires `id`, `sha`, `size`, `page` and `content` as above. Quick uses
entries with a `quick_margin` such as `"right032"`. It exports the
untouched control and that single shift. Full tests every entry, removing
8, 16, 32 or 64 original pixels from one side at a time. Set `intermediate`
to true to include 12, 24 and 48 pixels on each eligible side. Omit
shifts that would touch the annotated page. A missing or unsafe requested
quick shift fails. The control is always included, even if the annotated
page touches the left edge. Measure against the visible page and translate
the marker back to the original coordinates before testing it.

The current ten-photo set provides 7 quick pairs, 10 controls and 124
primary shifts in full, plus 76 intermediate shifts on the seven unstable
photos. These are correlated variations of known documents. Count the
originals and the exports separately. In `margins.json` flag a lost point,
more than 1% page loss or more than 50% background. Inspect all changes
and report whole-frame decisions separately. A single control point cannot
prove that every line is legible. A label may cover a card inside a slide,
leaving slide text outside the measured region.

Keep the single-page sweep in addition to this check. On the earlier
65-case dark-page sweep, 38 full-frame decisions retained all labelled
content. In 17 cases the release cropped more tightly without a large
loss. Treat this as a recorded tradeoff. Review the actual output before
accepting any change. Do not convert these counts into detection targets.

### Page edges and missing print

The local `crop-edges` catalogue covers 14 difficult photographs. It
checks marked print and background against the preceding candidate.
Keep the original 11-frame `crop-margins` run for diagnosis. One of its
background marks landed on a folded sheet. The second catalogue uses
a point on the desk, adds a mark on the last line of a receipt, and
includes three more scenes. Keep both sets of results. A preserved
line does not excuse excess background.

```powershell
$set = "bench/input/crop-edges"
python -I -B bench/crop_quality.py full --catalog "$set/catalog.json" --sources "$set" --reference "$previous" --candidate "$candidate" --out "$edgesFull"
```

Record the reference executable's digest with the result. Select new
control documents before testing the final build. If the detector is
changed after inspection, retain that first result and treat those
documents as regression cases in future runs.

## Batch memory regression

Run `cargo test --bin SeaMaestro -- svgz` and repeat with `--features bg`
before the test separator. The shared SVG budget must retain parent and
image bytes while releasing each decompression buffer on success, truncated
gzip and malformed XML. Checking the final process budget alone misses
charges left behind while a parent document is still being parsed.

Run from the repository root on Windows with Python 3.11+ and Pillow. Use a
new private output directory per command and ten distinct RGB JPEGs of
25–27 MP with real documents, including at least one full page. Use a
known-good full-memory reference EXE. The outputs contain the original
photographs and should stay local. Both builds use the photo path with
background removal disabled.

```powershell
python -I -B -X utf8 bench/memory_gate.py "$bin/SeaMaestro.exe" --reference "$ref/SeaMaestro.exe" --photos "$photos" --output bench/out/memory-light
python -I -B -X utf8 bench/memory_gate.py "$bin/SeaMaestroCut.exe" --reference "$ref/SeaMaestroCut.exe" --photos "$photos" --output bench/out/memory-cut
```

For Scan, Crop, Sharpen, their combinations and SVG to PDF, compare
every output against the reference at automatic, 1024, 1060, 1280 and
2048 MiB settings. Repeat 1024 and 2048. PDF comparison checks both trailer
IDs and excludes only their values. At 400 MiB the internal budget floor
is 256 MiB. Compare each affected scan against its own isolated run. Verify
exit status, file-level warnings and summary. The large embedded JPEG must
exceed the per-image SVG limit in this last case. Check the recorded process
working set independently. SEAMAESTRO_RAM_MB does not impose a Windows RAM
limit. Exercise an actual low-memory machine or Windows Sandbox separately.
