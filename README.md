# 🔱 SeaMaestro

**Pick files in Windows, choose a result and let SeaMaestro do the work.**
Resize photos, remove backgrounds, turn scans into a PDF or make a GIF from
a screen recording. Everything runs locally on Windows 10 or 11 (x64).

**[What's new in 2.6.0](release_notes.md)** · [Menu codes](#menu-codes) · [Command line](#cli) · [Ask a question](https://github.com/SeaMaestro/SeaMaestroResize/discussions)

## Download

| Portable edition | What you get |
|---|---|
| **[Download Light](https://github.com/SeaMaestro/SeaMaestroResize/releases/latest/download/SeaMaestro.exe)** · ~38 MiB | Photo conversion, resizing, document scans, PDFs, animations and video to GIF, WebP or APNG. |
| **[Download SeaMaestroCut](https://github.com/SeaMaestro/SeaMaestroResize/releases/latest/download/SeaMaestroCut.exe)** · ~290 MiB | Everything in Light plus background removal. The AI model is included. |

Light has a turquoise ring. SeaMaestroCut has an open amber ring.
These portable downloads need no installation. Both EXEs are unsigned.
Windows may show a SmartScreen warning.
[Verify your download](https://github.com/SeaMaestro/SeaMaestroResize/releases/latest) · [System requirements](#requirements) · [Privacy](PRIVACY.md)

## Quick start

**New in 2.6.0 · An interactive menu with graphical file and folder pickers.**
Double-click the EXE or open the installed app from Start. The menu runs in
a console window. Type a choice and press **Enter**. No commands required.

```text
⚓ Captain, what shall we take aboard?
Drop files or folders here, or paste a path.

[1] Choose files…
[2] Choose folders…
[3] Paste all files and folders from Explorer (Ctrl+C → 3 → Enter)

[Enter] Exit    [?] Help    [L] Language
```

1. **Drag a file or folder from Explorer into the open SeaMaestro window**
   and press Enter. You can also paste a path or enter `1` or `2` to open a
   Windows dialog. If you see several groups, choose which one to process first.
2. **Check the save folder.** Look below the choices on the first screen
   after selection. Enter `8` to choose a different folder or `9` to restore
   automatic placement. You can skip this step.
3. **Choose the result.** Enter a number, type [short codes](#menu-codes)
   or press Enter for the action shown beside it. For example, in Light's
   photo menu, enter `1` for WebP at the original size, or type `800 webp`
   for a WebP with an 800 px long edge.

| Screen | What Enter does with no text |
|---|---|
| First screen or **Another voyage?** | Exit |
| Photos in Light | Save one JPEG per photo at quality 85 |
| Photos in SeaMaestroCut | Remove the background and save one transparent PNG per photo |
| Existing animations | Save each as a separate animated WebP at quality 85 |
| Videos | Save one full-length GIF per video at 10 fps. Four videos give four GIFs. |

Default conversions keep the original dimensions. Enter `?` for help
or `-` to go back. Choose `L` at the first prompt to [switch languages](#languages).

**Dragging several items?** Check the displayed counts. Some terminals
pass only one path. To import the entire selection, go back with `-`,
press Ctrl+C in Explorer and enter `3` at the source prompt. This also
works for a mix of files and folders.

[Run immediately with a portable preset](#portable-presets) · [Make an animation](#video) · [Merge a folder into a PDF](#merge-to-pdf)

## Contents

- **Getting started** · [How it works](#how-it-works) · [Where files go](#where-files-go) · [Portable presets](#portable-presets) · [Languages](#languages)
- **Reference** · [Menu codes](#menu-codes) · [CLI options & EXE rename](#cli) · [Supported formats](#supported-formats) · [Examples](#examples)
- **Photos** · [Features](#features) · [Cut](#cut-build-behaviour) · [Print size](#print-size-in-cm) · [Size limit](#max) · [Trim](#trim) · [EXIF](#exif-behavior)
- **Documents** · [Photographing documents](#photographing-documents) · [Merge to PDF](#merge-to-pdf) · [PDF naming](#pdf-naming) · [SVG & PDF](#svg-export)
- **Motion** · [Video to animation](#video) · [Slideshows, animations and frames](#animation)
- **Technical guide** · [Requirements](#requirements) · [Diagnostics](#diagnostics) · [Benchmark](#benchmark) · [Build from source](#build-from-source)
- **Project** · [License](#license) · [Code signing policy](#code-signing-policy) · [Third-party codecs](#third-party-codecs) · [Author](#author)

## How it works

**One selection, several jobs.** A folder can contain photos, existing
animations and videos. The menu counts a file only once if you also picked
it individually. Choose a group to see its actions. After processing a mixed set,
enter `4` at **Another voyage?** to return to that selection.
Newly saved files stay out of this list. Choose new inputs for a fresh scan.

- **Photos.** In Light, `4` merges photos into a PDF per folder. In
  SeaMaestroCut, `4` keeps the background and saves JPEGs. For a document
  pack in SeaMaestroCut, type `nocut crop scan merge`.
- **Slideshows.** When offered, `5` previews the frame count, canvas,
  timing and looping for a GIF per folder. On the group screen it can
  combine photos and animations. For animated WebP or APNG, type
  `animate webp` or `animate png` directly in the photo menu.
- **Existing animations.** Keep the motion, or choose numbered PNG or
  JPEG frames. See [how direct conversion differs](#animation).
- **Videos.** Choose `1` for a GIF with a 1280 px long edge, `2` for WebP,
  `3` for APNG or `4` to set a time range before choosing the format.
  A selection with just photos and videos also lets you switch groups with `6`.

Only the explicit Explorer import reads the copied file list. Entering
an unknown code keeps the selection so you can correct it. Enter `?` to
see the guide and return to the current prompt. The Help link and the matching hint appear in green in colour terminals.
The full banner shows the settings when the job starts.

### Where files go

Automatic placement keeps results near the source on fixed disks, including
external HDDs and SSDs reported as fixed, and on network drives for supported
inputs. Drives Windows reports as removable, such as many USB sticks and SD
cards, use **SeaMaestro** inside your Windows **Downloads** folder. This
also applies to animations and video. Video input must be local.

A folder chosen with `8` stays with the selection across groups and submenus.
New inputs return to automatic placement. A chosen folder is a base. Batches
can create subfolders such as `SeaMaestroResized`, `SeaMaestroCut` or
`SeaMaestroMerged`. The summary shows the actual output location, elapsed
time and sizes, plus page or frame counts when applicable. To specify a
file name, use `--output PATH` on the command line.

**If an input cannot be read.** Check any path you entered and reselect an
inaccessible source. If an image fails the initial check within a folder,
the menu reports its name and counts only the files it could inspect.
You can still convert the other files. An unrelated image error does not
affect a video job. Merge marks a PDF with missing pages, and GIF slideshows
skip the affected folder. If an entire subfolder cannot be listed, select
a readable folder for a combined document or slideshow. Individual conversions
remain available. Select the source again after correcting a problem to refresh
the list.

### Portable presets

**Drop on the EXE to run immediately.** A drop inside the open window
lets you choose the action first. A drop on the `SeaMaestroCut.exe` icon
removes the background straight away and saves a transparent PNG.

<img src="docs/Cut.gif" width="720" alt="A photo dropped onto SeaMaestroCut.exe becomes a transparent PNG">

A single photo dropped onto `SeaMaestro.exe` becomes a JPEG at the
original size. Drop several photos to create a `SeaMaestroResized` folder. Drop a folder to process its contents
recursively and preserve the tree. Check the source before repeating a run.
The next folder scan also includes supported files you previously saved there.

<img src="docs/Resize.gif" width="720" alt="Drag photos onto the Light EXE to resize and convert them">

**Rename the portable EXE** to `SeaMaestro_q80_w800_webp.exe` and drop a
photo on it for an 800 px wide WebP at quality 80. Double-clicking the same
EXE opens the menu and picks up only the language automatically. Choose `7`
to use its preset. This choice appears only for a matching preset.

**Use one EXE for several presets.** Create Windows shortcuts (`.lnk`) to
Light or SeaMaestroCut. Append options after the closing quote in each
shortcut's **Target** field, for example `--size 1280 --format webp`. Drop
files on the shortcut. Its name has no effect. Store help omits portable
EXE naming and shortcut instructions.

Prefer a terminal? See [command-line options](#cli)
and [examples](#examples), including redirected input.

## Menu codes

At an action prompt, enter a number or combine codes from `?`. Codes
ignore case. Separate them with spaces, hyphens or underscores. For a
single-digit long edge, use `l8` for 8 px to avoid the numbered choices.
Running a command? See [CLI options](#cli).

| Code | Result |
|---|---|
| **Parameters** | **Size, format and appearance** |
| `800` or `l800` | Set the long edge to 800 px. Enlarges or reduces. |
| `w800` or `h600` | Set the width or height and keep the proportions. |
| `800x600` or `w800_h600` | Fill 800 × 600 px with a centre crop. |
| `50pct` or `50p` | Scale both dimensions to 50%. Also accepts `50%`. |
| `0` | Keep the original size. |
| `jpg`, `png`, `webp`, `avif`, `jxl` | Choose a [photo format](#supported-formats). For JPEG with background removal, add `bgwhite` or another colour. |
| `q85` | Set quality from 1 to 100. Default 85. |
| `lossless` | Use lossless WebP, JPEG XL or PDF compression. |
| `baseline` | Write JPEG for older readers. Progressive is the default. |
| `max17mb` | Aim for a [total size limit](#max). In SeaMaestroCut add `nocut`. |
| `bw` | Convert to grayscale. Also accepts `gray`, `grey`, `mono` or `grayscale`. |
| `sharp` | Sharpen after resizing. |
| `trim` or `trim20px` | [Trim transparent margins](#trim). Leave 2% by default or specify a margin. |
| `bgwhite`, `bg#336699`, `bgnone` | Add a solid background or keep transparency in a compatible format. |
| `exif` | Keep supported camera metadata, which may include GPS coordinates. |
| **Print** | **Physical dimensions** |
| `w20cm` or `h100mm` | Set one side and keep the proportions. |
| `w20cm_h10cm` | Print at exactly 20 × 10 cm with a centre crop. |
| `dpi300` | Set print resolution. Default 300 dpi. |
| **Documents** | **Use `nocut` in SeaMaestroCut to keep the page background** |
| `scan` | Even out lighting and lighten the paper. |
| `crop` | Find the page and straighten it. |
| `pdf` or `merge` | Save one PDF per input or merge pages into one PDF per folder. |
| **Cut** | **SeaMaestroCut only** |
| `cut` or `cutout` | Remove the background. Choose PNG or WebP for transparency. |
| `nocut` | Keep the background for ordinary conversion. |
| `soft` or `hard` | Keep soft edges by default or choose crisp edges for flat artwork. |
| `plain` | Keep the original edge colour and skip halo cleanup. |
| `norefine` | Use only the global mask. Try this on fine netting. |
| `epauto`, `epcpu`, `epdml` | Choose automatic device selection, CPU or DirectML. |
| `threads4` | Use four CPU threads for Cut. Omit this code for automatic selection. |
| `tile` | Process large frames in tiles. This can take longer. |
| **Output** | **[Where files go](#where-files-go)** |
| `name` | Keep the original base name without settings suffixes. |
| `8` or `9` | On the first menu after selecting inputs, choose a folder or restore automatic placement. |
| **Misc** | **For this job only** |
| `nopause` | Exit after this job without waiting for Enter. |
| `shanty` | Show sea shanties while processing. |
| `ru` | Use Russian for this job. See [all eight codes](#languages). |
| **Formats** | [Input formats](#input-formats) · [Output formats](#output-formats) |
| **Animation from photos** | **Type these in the photo menu. The preview under `5` makes GIF only.** |
| `gif` | Make a GIF slideshow per folder. |
| `animate webp` or `animate png` | Make an animated WebP or APNG. |
| `delay500` | Show each frame for 500 ms. Photos default to 1000 ms. GIF uses 10 ms steps. |
| `loop0` or `loop3` | Repeat forever or play three times. |
| **Existing animations** | **Keep motion** |
| `webp`, `gif` or `apng` | Save each animation separately. Enter defaults to animated WebP Q85. |
| `cut` | In SeaMaestroCut, explicitly request background removal on every frame. |
| **Frames from animations** | **Export numbered pictures** |
| `frames` or `frames png` | Save each frame as a PNG. |
| `frames jpg` or `frames webp` | Save each frame as a JPEG or WebP. |
| **Video → animation** | **One silent file per recording** |
| `gif`, `webp` or `apng` | Choose an animation format. Here `png` also means APNG. |
| `fps15` | Sample 15 frames per second. Range 1–30, default 10. |
| `speed2x` | Play at double speed. Range 0.01–100×, default 1×. |
| `4` | In the video menu, choose a clip before selecting the format. Default is full length. |

<a id="cli"></a>

## CLI options & EXE rename

Run `.\SeaMaestro.exe --help` or `.\SeaMaestroCut.exe --help` for the
command-line guide. Put paths containing spaces in quotes. The Store Light
alias is `seamaestro`. Use full option names such as `--output`, `--quality`,
`--size` and `--format`. Put `--` before a file name that looks like an option.

For a [portable preset](#portable-presets), use the short codes above in
the EXE name. `SeaMaestro GIF delay500.exe`, `SeaMaestro-GIF-delay500.exe`,
`SeaMaestro_GIF_delay500.exe` and `SeaMaestroGIFdelay500.exe` are equivalent.
Separate adjacent numbers (`loop3_640`). `100png` means 100 px and PNG,
while `100pctPNG` means 100% and PNG. Add `video` for recordings.
Do not copy menu numbers such as `8` into a preset. In a file name, `8` is a size.

| Option | Result |
|---|---|
| **Parameters** | **Size, format and appearance** |
| `--size 800` | Set the long edge to 800 px. Also accepts `l800`. |
| `--size w800` or `--size h600` | Set one side, keeping the proportions. |
| `--size 800x600` | Fill the rectangle with a centre crop. Also accepts `w800_h600`. |
| `--size 50pct` or `--size 0` | Scale to 50% or keep the original dimensions. |
| `--format jpeg` | Choose a [format](#supported-formats). For photos, set the format explicitly even when naming the output. |
| `--quality 85` | Quality 1–100. JPEG XL at 100 uses lossless compression. |
| `--lossless` | Lossless WebP, JPEG XL or PDF. JPEG and AVIF stay lossy. |
| `--baseline` | Use Baseline JPEG in images or newly compressed PDF pages. `--progressive` selects the default. |
| `--max 17MB` | Limit total output size in decimal KB or MB. A bare number means MB. [Restrictions](#max) |
| `--bw` | Convert to grayscale. |
| `--sharpen` | Sharpen after resize with alpha weighting. Sigma 1.0, threshold 3 at 8 bits or 771 at 16 bits. |
| `--trim` or `--trim 20px` | Crop transparent margins. Default padding 2%. Also accepts `--trim=20px`. |
| `--bg white` | Set a background. Also accepts `black`, `"#336699"` or `none`. |
| `--exif` | Keep [supported EXIF](#exif-behavior). Alias `--keep-exif`. |
| **Print** | **[Print size in cm or mm](#print-size-in-cm)** |
| `--size w20cm` | Set the width to 20 cm and keep the proportions. |
| `--size w20cm_h10cm` | Request an exact physical size with a centre crop. |
| `--dpi 300` | Set resolution for print sizes and physical trim margins. Range 1–10000. |
| `--preview DIR` | Also save print previews in DIR, up to 2000 px without enlargement. |
| **Documents** | **Use `--nocut` to keep the background in SeaMaestroCut** |
| `--scan` | Improve readability and even out lighting. |
| `--crop` | Find and straighten the page before resizing. |
| `--merge` | Write one PDF per folder. Implies `--format pdf`. |
| **Cut** | **SeaMaestroCut only** |
| `--cut` or `--nocut` | Remove the background or disable removal, including a preset's Cut setting. |
| `--soft` or `--hard` | Soft edges by default, or crisp edges. Aliases `--raw-alpha` and `--alpha-levels`. |
| `--plain` | Skip halo cleanup. Alias `--no-de-fringe`. |
| `--norefine` | Skip edge refinement. Alias `--no-refine`. |
| `--ep auto`, `--ep cpu`, `--ep dml` | Automatic, CPU or DirectML. Omit with `--nocut`. |
| `--threads 4` | Set Cut's CPU thread count. Default 0 selects automatically. |
| `--tile` | Process large frames tile by tile. |
| **Output** | **[Where files go](#where-files-go)** |
| `--name` | Omit settings suffixes from file names. Automatic names avoid collisions. |
| `--output PATH` | Name a file for one input, a [frame series](#animation) or a destination directory for a batch. |
| **Misc** | **Terminal controls** |
| `--nopause` | Do not wait for Enter on exit. Alias `--no-pause`. |
| `--shanty` | Show sea shanties while processing. |
| `--help` or `--version` | Show help or version. Also `-h` and `-V`. |
| `--lang ru` | Use Russian for this launch. [Language codes](#languages) |
| `--profile` | Print [stage timings](#diagnostics). Hidden in Help. Preset code `profile`. |
| **Formats** | [Input formats](#input-formats) · [Output formats](#output-formats) |
| **Animation from photos** | **Create a slideshow** |
| `--format gif` | One GIF per folder. |
| `--animate --format webp` | Create an animated WebP. Use `--animate --format png` for APNG. |
| `--delay 500` | Set milliseconds per frame. Photos default to 1000 ms. |
| `--loop 3` | Play three times. Use 0 for continuous playback. |
| **Existing animations** | **Direct conversion has different defaults from the menu** |
| `--animate --format webp` | Keep motion in WebP. Use `--format apng` for animated PNG. |
| `--format gif` | Keep a single clip animated or assemble a GIF per folder. |
| `--cut` | In SeaMaestroCut, explicitly remove the background on each frame. |
| **Frames from animations** | **A size alone exports numbered JPEGs at quality 85** |
| `--frames` | Export PNG frames. Use `--frames --format jpeg` or `--frames --format webp` for other formats. Alias `--extract-frames`. |
| `--format png` or `--format webp` | Without `--animate` these export still frames from an animation. |
| **Video → animation** | **Local recordings only** |
| `--video` | Convert each video to a silent GIF by default. Use `--format webp` or `--format png` for animated WebP or APNG. |
| `--fps 15` | Output frame rate, 1–30 fps. Default 10. |
| `--speed 2` | Double the playback speed. Range 0.01–100×. |
| `--start 1:20` | Start at 80 seconds in the original recording. |
| `--duration 15` | Take up to 15 seconds. Use `all` or omit the option to continue to the end. |

**Explicit output.** An existing folder or a trailing slash selects directory
mode. A destination directory relocates the normal output tree. For a batch
with `--merge`, use a directory. A new path ending in `.pdf` is rejected
unless you add a trailing slash. A single explicit file path can replace
an existing result. Never use an input as the output.

**Other spellings.** Compact forms such as `--bgwhite`, `--epcpu`, `--threads4`,
`--max17mb` and `--trim20px` also work. Use [examples](#examples) for complete
commands. To select a clip, use the video menu or the CLI. Start and
duration cannot be set in the EXE name.

## Merge to PDF

Enter `merge` in Light's photo menu or `nocut merge` in SeaMaestroCut.
For direct conversion use a `merge` preset or `--merge`. Each folder produces
its own PDF. See [where the documents go](#pdf-naming).
If a page fails, the remaining pages stay in order. A partial PDF carries a
suffix such as `_INCOMPLETE_2-of-3.pdf`. The console lists the failure and the
program returns exit code 1. A folder with no readable pages produces no PDF.

<img src="docs/Merge.gif" width="720" alt="A folder of images becomes one PDF">

## Print size in cm

Ask for the physical size instead of pixels: put `w20cm`, `w200mm`, `h10cm` or
`w210mm_h297mm` (or `w20cm_h10cm`, mixed `cm`/`mm` included) in the exe name, or
pass the same tokens to `--size`. `--dpi` (default 300, range 1..10000) — or
`dpi150` in the exe name — sets the print resolution.

```powershell
.\SeaMaestro.exe poster.jpg --size w20cm --dpi 150
.\SeaMaestro_w20cm_h10cm.exe poster.jpg
.\SeaMaestro.exe scan.jpg --size w210mm_h297mm --dpi 300 --format pdf
```

One side follows the image ratio. Two sides give exactly that physical size with
a centre crop. Each specified physical dimension is rounded to the nearest pixel.
If a print shop requires a strict minimum pixel count, check
the resulting size or pass exact pixels directly. JPEG, PNG, TIFF and BMP carry
the DPI in their headers; WebP, AVIF and JXL carry it in EXIF. PDF pages are
exactly the requested size, and GIF, ICO and QOI have no DPI field — the banner
says so once.

## What to expect

The interactive menu, portable presets and command line use the same
conversion tools. Each new job starts with fresh settings. SeaMaestroCut
can reuse a loaded model for compatible jobs in the same window.

## Changes in 2.6.0

Both editions now offer a [menu with Windows pickers](#quick-start) and
[video conversion](#video). Large batches share memory more reliably during
Crop, Scan, Sharpen and SVG conversion. See the [release notes](release_notes.md)
for performance improvements, fixes and changes since 2.5.11.

<details>
<summary>Upgrading from 2.5.10 or earlier</summary>

## Changes in 2.5.11

- Crop detects the page before resizing. Scan retains more colour in
  printed illustrations. Strong mixed lighting can leave a tint.
- Cut disables ONNX Runtime telemetry. See [Privacy](PRIVACY.md).

## Changes in 2.5.10

- **Animations.** A size-only preset exports JPEG frames at Q85. Use GIF,
  APNG or `--animate` to keep motion. [Check the examples](#animation)
  before updating a script. A broken clip now affects only its own GIF album.
- **Cut.** The status shows the active engine. Cut considers the model's memory
  needs when deciding how many photos to process together.
- **JPEG and size limits.** Try `--baseline` for older printers. [Max](#max)
  uses measured file sizes to make better use of the available space.
- **Documents.** Merge marks incomplete PDFs. Scan preserves 16-bit samples
  and transparency. SVG export improves gradients and text opacity.

See the [release notes](release_notes.md) for compatibility changes and earlier versions.

</details>

## Cut build behaviour

In the photo menu, SeaMaestroCut defaults to background removal regardless
of the EXE name. For direct runs the `cut` in `SeaMaestroCut.exe` enables it.
To cut every frame of an animation, add `--cut` or a separate
`_cut` token, as in `SeaMaestroCut_cut_apng.exe`. Each frame runs through
the model, so try a short clip first.

For ordinary photo conversion use `nocut` in the menu or `--nocut` on
the command line. For a direct drop you can also rename the Cut build
without `cut` or `cutout`. These jobs skip inference. Background removal
requires SeaMaestroCut.

## Features

<details>
<summary>Photo processing, performance, metadata and memory use</summary>

- **Batch & parallel** processing with recursive directory scan (Rayon).
- **Resize modes**: long edge (`800`), exact width (`w800`), exact height
  (`h600`), cover crop (`800x600`), percentage (`50pct`).
  - **Fast JPEG downscale** uses a scaled inverse DCT when the requested size
    and processing steps allow it. Document crop (`--crop`) decodes the full
    JPEG first to preserve small print. This can take more time and memory.
  - **High-quality upscale**: Lanczos3 resampling keeps raster enlargements crisp,
    and SVG/SVGZ are rasterized at the target size, so vector sources scale to
    any size without pixelation.
- **Print sizes in `cm` / `mm`**: `w20cm`, `w200mm`, `h10cm`, `w210mm_h297mm` or
  `w20cm_h10cm` in the exe name or `--size`, plus `--dpi` (default 300, range
  1..10000). One side follows the image ratio; two sides give exactly that
  physical size with a centre crop.
- **Convert** between WebP, JPEG, AVIF, JXL, PNG, ICO, TIFF, QOI, BMP, GIF.
- **PDF output** — `--format pdf` writes one PDF per input; `--merge` writes
  one PDF per folder and rebuilds the tree with **Path Compression**. Pages are
  sorted, processed in parallel in bounded groups, then written in order.
- **Multi-drive & USB routing** — inputs are grouped by drive/network prefix,
  each disk keeps its own output. For USB sticks and memory cards reported
  as removable by Windows, automatic output goes under `Downloads\SeaMaestro`
  in your Windows Downloads folder. This also applies to animations and video.
  External HDDs and SSDs reported as fixed disks keep the usual layout near
  the source, as do network drives. Explicit `--output` takes priority.
- **Size limit (`--max`)**: fit a single file, batch (including multi-drive runs),
  or `--merge` PDF set under a decimal KB/MB cap by stepping down lossy quality
  first and capping the long edge second.
- **Trim transparent margins (`--trim`)**: auto-crop empty alpha borders using
  hysteresis detection (drops detached background haze while keeping soft
  shadows, smoke and pale watermarks) with equal symmetric padding (`2%`
  default, or `0`, `px`, `%`, `mm`, `cm`) in both Light and Cut builds.
- **Quality control** for lossy formats, lossless WebP/JXL/PDF and a choice of Progressive or Baseline JPEG.
- **Document crop** (`--crop`) finds and straightens a page. **Smart Scan**
  (`--scan`) improves readability. Use either on its own or combine them.
  An uncertain outline keeps the full image. If memory prevents straightening,
  the program keeps the frame, names the affected file and returns exit code 1.
  SeaMaestro plans memory for perspective correction, Scan colour noise
  reduction and sharpening. It can run fewer files at once when memory is tight.
  If Scan cannot fit its noise filter, the result is saved without that step.
  The summary names the file and skipped step. Exit code 1 signals a partial
  result. Free some memory and retry the affected file.
- **Grayscale** (`--bw`) and **sharpen** (`--sharpen`).
- **Background cut** (`SeaMaestroCut.exe`, `--cut`) uses BEN2 on the GPU
  via DirectML or on the CPU. The inference runtime (~38 MiB) is embedded and
  unpacks once into `%LOCALAPPDATA%\SeaMaestro\ort\` — nothing is installed and
  no DLL sits next to the program.
- **Two cut looks**: `--soft` (default, raw model alpha — best for photos) and
  `--hard` (crisp, old look — best for flat art, logos and screenshots), plus
  `--plain` to keep the raw edge colour without the halo cleanup.
- **Compatible ICC color profiles** preserved for JPEG, PNG, JXL, WebP, TIFF, AVIF.
- **EXIF passthrough** (`--exif`) with orientation normalization and
  resized pixel-dimension update; EXIF is cleared by default.
- **Auto-rotation** from EXIF `Orientation`.
- **Drag-and-drop / EXE rename**: bake settings into the executable name.
- **stdin → stdout** pipe mode.
- **8 languages**: English, Русский, Українська, Deutsch, Español, Français,
  Ελληνικά, Filipino.
- **Sea shanties** while it works (`--shanty`).

</details>

## Supported formats

### Input formats

| Input | Formats |
|---|---|
| Images | JPG, JPEG, PNG, APNG, WebP, AVIF, JXL, ICO, TIFF, TIF, QOI, BMP, GIF, HEIC, HEIF, HIF |
| Vector images | SVG, SVGZ |
| Other images | TGA, PNM, PBM, PGM, PPM, PAM, DDS, HDR, EXR, FF (Farbfeld) |
| Camera RAW | CR2, CR3, CRW, NEF, NRW, ARW, SRF, SR2, DNG, RAF, ORF, PEF, RW2, MRW, MEF, ERF, KDC, DCS, DCR, SRW, IIQ, 3FR, MOS, X3F, ARI |
| [Existing animations](#animation) | GIF, APNG, animated WebP |
| [Local video](#video) **for animation output only** | MP4, M4V, MOV, MKV, AVI, WebM, WMV, ASF, TS, M2TS, MTS, 3GP, 3G2, MPG, MPEG |

Video support depends on Windows Media Foundation and the installed codecs.
Start with MP4/H.264. HDR (PQ/HLG) and changing frame sizes are unsupported.

### Output formats

| Output | Formats |
|---|---|
| Images | JPEG (JPG), PNG, WebP, AVIF, JXL, TIFF (TIF), ICO, QOI, BMP, single-frame GIF |
| Documents | PDF |
| Animations | GIF, APNG (animated PNG, saved as `.png`), animated WebP |
| Numbered frames from existing animations | JPEG, PNG, WebP |

Video input produces one silent animation per recording. SeaMaestro does
not encode video files or export individual frames directly from video.

### Reading photos and RAW files

Folder scans use the listed input extensions. PDF is output only.
For RAW, the camera and recording mode also matter.
SeaMaestro tries the built-in **LibRaw** decoder first. If it cannot develop
the file, **Rawler 0.8.0** is the fallback. Sigma X3F uses LibRaw only.
Memory and image size limits still apply. If a recognized RAW file cannot be
developed, SeaMaestro reports an error instead of enlarging a thumbnail.
Ordinary single-image TIFFs can also be read when saved under another
supported image extension such as `.jpg`. Files with RAW extensions, sensor
tags or a possible preview are still handled as camera files.
Use `--profile` to see the decoder and developed dimensions. RAW development
can look darker or have different colours than the camera's processed JPEG.
Check a few photos from your camera before converting a batch. Keep your originals.

**JPEG compatibility**

SeaMaestro Light saves **Progressive JPEG at quality 85** by default. A size
preset alone keeps this format. If an older printer or viewer cannot read the
file, use `SeaMaestro_baseline.exe` or `--baseline`. For background removal, choose a solid colour
(`SeaMaestroCut_jpg_baseline_bgwhite.exe`). JPEG flattens transparency.

- Baseline changes how JPEG is written. Both modes use lossy compression.
  You can still set quality, resize or export individual animation frames.
- In PDF and Merge, the choice applies to newly compressed JPEG images.
  Existing images copied into a PDF, including JPEGs inside vector SVGs,
  keep their original encoding.
- `--max` measures each candidate in the selected mode. The same quality
  can produce different file sizes in the two modes.
- Use `--baseline` only with JPEG or JPEG-compressed PDF. Remove it for
  other formats or `--lossless`. Older `--progressive`, `_progressive` and
  `_prog` presets still select the default and cannot be combined with Baseline.

**Before converting**

- **Icons.** One ICO contains square images at 8, 16, 20, 24, 30, 32, 36, 40,
  48, 60, 64, 72, 80, 96, 128, 192 and 256 px for a source at least 256 px
  on its long side. Smaller inputs stop at their actual long side. Rectangular
  artwork is centered on transparent padding. For Windows compatibility,
  layers below 256 px use 32-bit bitmaps with transparency masks and the
  256 px layer uses PNG. This can increase file size. When reading an ICO,
  SeaMaestro selects the largest image, preferring greater color depth at equal area.
- **High bit depth.** PNG and TIFF keep 16-bit samples when available.
  Scan, Sharpen and adding a background can preserve 16-bit precision.
  Cut produces 8-bit output. Floating-point HDR/EXR values are clipped to
  0–1 for integer export, without HDR tone mapping.
- **Animation.** Drop a GIF, animated WebP or APNG on `SeaMaestro.exe` for a
  folder of numbered JPEG frames at quality 85. Each file contains a full
  picture, so their combined size can exceed a GIF that stores only changed
  regions. For a single animated GIF,
  use `SeaMaestro_gif.exe`. A size-only preset such as `SeaMaestro_500.exe`
  resizes every frame and still gives you JPEGs at quality 85. Add a format
  to choose a different result. A still photo stays a single image.

<a id="video"></a>
<details>
<summary><b>Video • make one animation per recording</b></summary>

**In the menu**, drag a local recording into the open window and press
Enter. Choose the video group if prompted. Press Enter at the action menu
for a GIF, or choose WebP or APNG. Each video makes its own animation.

**For a portable preset**, rename a copy to `SeaMaestro_video.exe` and
drop a short MP4 onto it.
`demo.mp4` makes `demo.gif` next to it. If the name is taken, the next
automatic name is `demo_1.gif`. For smaller files try `SeaMaestro_video_1280.exe`.
For more motion try `SeaMaestroCut_video_960_fps15.exe`. Both editions use the
same video path. The Cut name alone never runs background removal on video.

| Drop your recording on a copy named | Result |
|---|---|
| `SeaMaestro_video.exe` | GIF at the video's display size and 10 fps |
| `SeaMaestro_video_webp.exe` | Animated WebP at quality 85 |
| `SeaMaestro_video_webp_lossless.exe` | Animated WebP without additional colour loss |
| `SeaMaestro_video_png.exe` | One animated `.png` file with full colour |
| `SeaMaestro_video_1280_speed2x.exe` | GIF at double speed with a 1280 px long edge |

Open an animated PNG in a browser if your photo viewer shows a still picture.
`png` and `apng` mean the same thing in video mode. To make a WebP or PNG,
select the format in the EXE name or with `--format` even when using `--output`.

```powershell
.\SeaMaestro.exe --video demo.mp4
.\SeaMaestro.exe --video demo.mp4 --format webp --quality 90 --output motion.webp
.\SeaMaestro.exe --video demo.mp4 --format png --start 10 --duration 6 --speed 2 --output fast.png
.\SeaMaestro.exe --video demo.mp4 --start 12.5 --duration 6 --size 1280 --fps 15 --output excerpt.gif
.\SeaMaestroCut.exe --video .\recordings --duration 10 --size 960 --nopause
```

- **Keep the default size for small text.** Default output uses the displayed
  dimensions, including rotation and pixel aspect ratio. An explicit size can
  enlarge the image. Use a long edge, width, height, percentage or cover size
  as for photos. `--size 0` clears a size in the EXE name.
- **Full length by default.** The menu, CLI, preset EXEs and batch jobs
  take the entire recording, including when its duration is unknown.
  To choose a clip, use option `4` in the video menu. The same interval
  applies to each selected video. Use `-` to cancel editing the interval.
  At **Start**, type `all` for the whole recording. For a clip from 0:10 to
  0:16, enter `10`, press Enter, then enter `6` at **Duration** and press
  Enter again. The equivalent command-line options are `--start 10 --duration 6`.
  Type `all` at **Duration** to keep everything from your chosen start.
  Press Enter twice for the first 15 seconds. If you mistype a time, the prompt
  repeats. The final sizes compare the entire input file with the saved animation.
  Times accept seconds, `m:ss` or
  `h:mm:ss` with an optional decimal point or comma. A duration extending
  past the end stops there. A start beyond the end is an error.
- **Automating video jobs.** Omit the duration or use `--duration all` to
  run to the end. With `--start 10` alone, conversion begins at ten seconds.
  Use `--duration 10` for up to ten seconds per input. Large animations can
  use gigabytes of disk. The console tracks processed time and current output
  size. When duration is unknown the spinner omits the percentage and ETA.
  A low disk space warning does not interrupt the job. Press Ctrl+C to stop.
  Completed files stay in place.
- **Folders keep the usual output layout.** The interactive menu separates
  media groups. For direct conversion, select video mode with `--video` or
  a `video` preset. It ignores photos in folders and rejects an explicit mix
  of images and movies. A batch takes an output directory. A single explicit
  output file can replace a previous result. Keep original inputs separate.
- **Change speed.** Choose the start and duration in the source recording.
  Six seconds at `--speed 2` take three seconds to play. Use `--speed 0.5` for
  slow motion. Factors from 0.01 to 100 accept up to three decimal places.
  Use `speed2.6x` or `speed2,6x` in a preset. Keep neighboring numbers
  separate, e.g. `fps15_1280`. Use `1280x720` for exact dimensions.
  `--fps` is the sampling rate of the output.
  Slowing down repeats existing pictures without inventing intermediate ones.
  Allow at least 20 ms of playback. Fast playback can skip short events.
- **Measure processing time.** Add `--profile` for video stage times in
  milliseconds. `samples` counts selected source pictures. `submit_drain`
  includes waiting for the encoder to finish. GIF palette mapping, changed
  areas and compression are timed separately. `reused_blocks` counts groups
  of up to 64 pixels that kept their palette indices. `depth` is the GIF
  queue limit (1–3 frames, depending on memory, frame size and CPU threads).
  With room for more than one frame, the encoder also keeps the previous
  mapping while testing a new palette. `wait` measures time waiting for
  compressed frames. `lzw_write` includes
  overlapping work on multiple frames, so adding the stage times would
  overcount. Use the final `--video` time for the whole conversion.
- **Timing and colour.** The sample grid follows presentation timestamps.
  Identical displays can share one frame. GIF uses hundredths of a second.
  WebP and APNG use milliseconds.
  When a complete recording ends with a still image or a longer audio track,
  the final picture stays on screen for the remaining presentation time.
  An event shorter than one sampling interval can be missed. Try `--fps 15`
  for smoother movement or `--fps 30` for brief click indicators. Even at
  30 fps a short flash between samples can disappear. GIF limits each
  palette to 256 colours, so gradients can show bands. No audio is copied.
- **Options.** Use `--loop`, `--bw`, `--sharpen`, `--name`, `--output` or
  `--format gif|webp|png|apng`. For WebP use either `--quality` or `--lossless`.
  The WebP container must stay below 4 GiB and its sides at or below 16383 px.
  APNG can get large. For a smaller output, try a shorter clip or `--size 1280`
  on a large screen recording. Photo-only options, `--cut`, `--frames`,
  `--animate`, `--delay`, print sizes and `--max` conflict with video mode.
- **Compatibility.** Local files only. Windows Media Foundation opens the
  first video stream using installed codecs. Try MP4/H.264 first. Other
  candidates include MOV, M4V, MKV, WebM, AVI, WMV, ASF, TS, M2TS, MTS,
  3GP, 3G2, MPG and MPEG. Container support depends on Windows and the
  encoded tracks. Recognized HDR (PQ/HLG) and changing frame sizes are
  unsupported. Without colour metadata, NV12 uses a limited-range fallback
  and BT.709 for HD or BT.601 for SD. Windows N may need the Media Feature
  Pack. Network paths, junctions and symlinks are rejected. A synced folder
  can be used if Windows can supply the file locally.
  No external video executable is required.

</details>

<a id="animation"></a>
<details>
<summary><b>Animation • resize, create and extract frames</b></summary>

**In the menu**, Enter keeps each existing animation moving as a separate
WebP. Use `frames png` or `frames jpg` to export stills. To create a
slideshow, select photos and use `5` for GIF or enter `animate webp` or
`animate png` in the photo menu.

**With a direct drop or CLI**, a size alone exports individual JPEGs.
The following examples use Light. For motion, specify the format and add
`--animate` for animated WebP or PNG.

| What you drop | EXE name | CLI options | Result |
|---|---|---|---|
| An animation | `SeaMaestro.exe` | No options | One folder of JPEG frames at quality 85 |
| An animation | `SeaMaestro1500.exe` | `--size 1500` | Numbered JPEGs, long edge 1500 px, Q85 |
| An animation | `SeaMaestro_gif_500.exe` | `--format gif --size 500` | One animated GIF, long edge 500 px |
| Photos and/or animations | `SeaMaestro_gif.exe` | `--format gif` | One GIF per source folder, one second per photo |
| Two or more photos | `SeaMaestro_apng.exe` | `--format apng` | One animated PNG |
| A GIF, animated WebP or APNG | `SeaMaestro_png.exe` | `--format png` | Separate PNG frames |
| An animation | `SeaMaestro_jpg.exe` | `--format jpg` | Separate JPEG frames |
| An animation | `SeaMaestro_webp.exe` | `--format webp` | Separate WebP frames |
| Photos or an animation | `SeaMaestro_animate_webp.exe` | `--animate --format webp` | One animated WebP per clip or photo sequence |
| An animation | `SeaMaestro_animate_png.exe` | `--animate --format png` | One animated PNG |

```powershell
.\SeaMaestro.exe photos\ --format gif
.\SeaMaestro.exe clip.gif --format png --output stills\
.\SeaMaestro.exe clip.gif --output voyage.jpg
.\SeaMaestro.exe clip.gif --animate --output voyage.webp
.\SeaMaestro.exe clip.webp --format apng --size 150pct
.\SeaMaestro.exe photos\ --animate --format webp --lossless --delay 500 --loop 3
.\SeaMaestroCut.exe clip.gif --cut --format apng --size 320
```

**One clip, one name or a numbered series?** For a single animation on disk,
a recognised extension supplies the format if you didn't choose one. A size
alone still exports JPEG frames at Q85. With a name such as `voyage.jpg`,
the frames go beside that path as `voyage_000001.jpg`, `voyage_000002.jpg`
and so on. If a frame already exists, that series stops without overwriting it
or leaving a partial set.

| Options for one clip | Result |
|---|---|
| `--output voyage.png` or `--format png --output voyage.png` | Numbered PNGs |
| `--output voyage.webp` or `--format webp --output voyage.webp` | Numbered WebPs |
| `--animate --output voyage.webp` | One animated WebP |
| `--animate --output voyage.png` or `--output voyage.apng` | One animated PNG |
| `--output voyage.gif` | One GIF |

**Updating scripts from 2.5.9?** Add `--animate` if a single clip should stay
animated when writing to a named `.png` or `.webp` file. With several independent
clips use an output directory. An existing folder or a trailing slash always
means a directory.

- **Slideshows.** The default for photos is **1000 milliseconds (1 second)**
  per image with continuous playback. No delay option is required. A single
  photo converted to GIF stays a single image. Use `--animate` alone for GIF
  or add `--format webp` for animated WebP.
- **One GIF per folder.** Drop folders `Port` and `Sea` onto `SeaMaestro_gif.exe`
  to get `SeaMaestroResized/Port.gif` and `SeaMaestroResized/Sea.gif`. Each
  folder with input files, including a nested folder, gets its own GIF.
  If two folders share a name, SeaMaestro adds the parent name to each GIF.
  For example, `Trip/Day` and `Home/Day` become `Trip_Day.gif` and `Home_Day.gif`
  side by side. If the parents also match, it adds just enough of each path
  to distinguish them. Unique folder names stay short.
  Photos and the frames of existing animations can appear in the same GIF.
  If a clip in a folder is damaged, SeaMaestro names the file and skips that
  album. A previous GIF stays intact. Other complete folders still produce
  their GIFs. With multiple folders, point `--output` to a directory.
- **Order and size.** A folder uses natural order (1, 2, 10). Files listed
  individually keep command-line order within their folder. The first frame
  sets the canvas. Other frames fit inside with transparent padding or your
  chosen `--bg`. An explicit width and height use the usual centre crop.
  Both upscaling and downscaling work.
- **Timing.** Each clip contributes its frames once with the original delays.
  Combined shows loop continuously. A single clip keeps its play count
  unless overridden. `--delay 500` or `delay500` sets half a second per frame.
  Use 1–655350 ms, in steps of 10 ms for GIF. Conversion rounds timing to
  the destination's precision. Viewers may slow down very short frames.
  `--loop 0` repeats forever, `--loop 1` plays once.
- **Extraction.** PNG, JPEG and WebP export numbered, fully composed frames
  into the normal output tree. A lone clip gives `SeaMaestroResized/000001.jpg`,
  `000002.jpg` and so on. With several clips or a mix of photos and clips,
  each clip gets its own subfolder, for example `SeaMaestroResized/Waves/000001.jpg`.
  Photos keep their usual names and locations. `--frames` is a shortcut for PNG.
  Use `--bg` for a JPEG background other than white. To keep a single
  animated PNG, select `apng` (saved as `.png` by default).
  A single clip converted to APNG or animated WebP without an output path
  uses the usual output location with an `_animated` suffix. On a fixed disk
  or network drive the file appears beside the source.
- **Cut.** For animation, explicitly add `--cut` or a separate `_cut` token
  in the Cut edition. Each frame runs through the model independently. Try a
  short clip first. Edges can flicker. Prefer APNG or lossless WebP for soft
  edges. GIF has a palette and only fully transparent or fully opaque pixels.
- **Other controls.** Use `--bw`, `--sharpen`, `--bg`, `--size` and WebP
  quality or lossless mode. Frame export also accepts JPEG quality and
  `--baseline`. Animation uses 8-bit RGBA and does not copy ICC or EXIF.
  The animation decoder cannot read 16-bit APNG. Still 16-bit PNG is supported.
  Use files on disk. Pipes, print dimensions, DPI, `--max`, `--merge`,
  `--trim`, `--scan`, `--crop`, `--exif` and `--preview` are unsupported.
  Extract frames first for separate document processing.
- **Batch safety.** A damaged clip is reported and independent files continue.
  A slideshow needs every input to succeed. Keep the extension consistent
  with the selected format. JPEG cannot store animation. Use `--output pic.jpg`
  to export the whole sequence as numbered photographs.
  To extract frames into an exact destination use `--output stills/` on one clip.

</details>

**Metadata**

- Compatible still-image ICC profiles are preserved for `JPEG`, `PNG`, `JXL`, `WEBP`, `TIFF`, `AVIF`.
  A grayscale profile is omitted when the result uses RGB, and vice versa.
- EXIF is preserved only with `--exif`. It is read from `JPEG`, `PNG`,
  `WEBP`, `JXL`, `AVIF`, `HEIC/HEIF` and written to `JPEG`, `PNG`, `WEBP`,
  `JXL`, `AVIF`.
- Print DPI is written to JPEG (JFIF), PNG (`pHYs`), TIFF (`XResolution` /
  `YResolution`) and BMP (`PelsPerMeter`); WebP, AVIF and JXL carry it in EXIF.
- GIF, ICO and QOI cannot store a DPI value. With a cm size the banner says so
  once, and the file keeps the pixel dimensions only.

## Photographing documents

```powershell
.\SeaMaestro.exe page.jpg --crop --format png
.\SeaMaestro.exe scans\ --crop --scan --merge --max 3MB
```

`--crop` looks for the paper boundary using colour, brightness, printed detail
and edge continuity. It can pick out a small sheet on a large table and helps
avoid cutting down to a table printed inside the page. A fully visible spread
stays together as one image. There is no automatic page splitting.

EXIF orientation is applied before detection. When available, a usable 35 mm
equivalent focal length helps estimate the page proportions. Without it, the
visible proportions guide the correction. The page is never forced to A4.
You can use these corrections without passing `--exif`, which controls what
is saved to the output.

For transparent images, the detector uses a dark backdrop when most of the
outer border is clear. Otherwise it treats transparent areas as white.
Deskew preserves transparency in PNG and other alpha-capable outputs when
the other selected operations retain alpha. A solid background still flattens it.

Leave a little background visible around all four corners when possible.
Clipped edges, low contrast, shadows and overlapping sheets can still lead to
extra background, a missed crop or a clipped margin. Check important documents
before sharing. To keep the entire photo, omit `--crop`.

<a id="max"></a>

## Size limit (`--max`)

Fit an entire run under a target total size — handy for email attachments, upload
portals, and merged document packs.

When you specify both `--max` and `--quality`, SeaMaestro can keep the decoded
photo in memory while it tries smaller dimensions. This is especially useful
for RAW files. Each attempt starts from the original pixels. If memory is
tight or the processing steps depend on the requested size, SeaMaestro
reads the file again.

- **Syntax & units**: pass `--max 17MB`, `--max 500kb`, `--max 1.5` (bare number
  = MB), or the one-word form `--max17mb`. Limits use **decimal** units
  (`1 KB = 1 000 B`, `1 MB = 1 000 000 B`).
- **EXE rename tokens**: `max17`, `max17mb`, `max500kb`, `max1.5mb`, plus glued
  forms such as `SeaMaestro_max17mbwebp.exe`, `SeaMaestro_max500kbw.exe`
  (`max500k` + `bw`), or `SeaMaestro_max10merge.exe` (`max10` + `merge`).
- **Scope**:
  - *Standard mode*: caps the combined size of all output files produced in the
    run.
  - *`--merge` mode*: caps the combined size of all merged PDFs produced in the
    run, reusing unchanged PDFs and page streams where possible.
  - *Multi-drive runs*: inputs spanning multiple drives share one unified
    `--max` budget while each drive still keeps its own output folder.
- **How it reduces size**:
  1. The first pass encodes at your requested (or default) settings into a
     temporary staging folder; if the total is already within the limit, files
     are moved into place immediately.
  2. **Quality first**: for lossy formats (`JPEG`, `WebP`, `AVIF`, `JXL`, and
     lossy `PDF`), when `--quality` / `qN` was not set explicitly, quality steps
     down toward a format floor (`60` for JPEG/PDF/JXL, `55` for WebP, `40` for
     AVIF). SeaMaestro checks whether the full resolution fits at that floor.
     If so, it uses measured sizes to try a higher quality within the budget.
  3. **Resolution second**: if the batch is still over budget — or when using a
     format without a quality control (`PNG`, `TIFF`, `BMP`, `GIF`, `QOI`) or an
     explicitly locked `--quality` — the long edge is capped uniformly down to a
     minimum of `500 px`. If a reduction left significant room, SeaMaestro
     tries a larger image using the original input. It keeps a fitting result
     until a better one fits. The limit is a ceiling. Small inputs and formats
     with fixed dimensions or discrete quality levels may leave unused space.
  4. If even the quality floor and `500 px` long edge cannot reach the limit,
     SeaMaestro saves the smallest result it reached, warns about the overage
     and returns exit code 1. In a script, check the exit code before sending
     the file to a service with a hard size limit.
- **Icons.** ICO keeps its full set of generated layers, up to 256 px.
  If they cannot fit, SeaMaestro reports the overage and returns exit code 1.
- **Restrictions**: `--max` cannot be combined with `--cut`, animation, print sizes in
  `cm`/`mm` (`w20cm`/`w200mm`/`h10cm`), PDF `--lossless` / `--quality 100`, or
  `stdin` pipe input.
  In `SeaMaestroCut.exe` (where `cut` is enabled by the file name), simply add
  `--nocut` — or put `nocut` (or remove `cut`) in the exe name — to use `--max`.

<a id="trim"></a>

## Trim transparent margins (`--trim`)

Auto-crops empty transparent borders around a subject using exact row-wise
alpha hysteresis and adds equal symmetric padding on all four sides: if the
frame has at least one pixel with `alpha >= 128/255`, the bounding box includes
all 8-connected components of `alpha >= 16/255` that contain such a pixel
(keeping soft edges, shadows, smoke, and glass while ignoring detached neural
cutout haze); if no pixel reaches `128/255` (for example, a pale watermark),
the bounding box falls back to all pixels with `alpha >= 16/255` (in that
fallback mode, isolated faint artifacts `>= 16/255` are also included). In
`SeaMaestroCut.exe`, weak (`< 50%`) 1-px outer-border zero-padding spikes from
the BEN2 mask are also suppressed at physical frame edges before upscaling.

- **Default & explicit margins**: bare `--trim` (or `trim` in the exe name) adds
  a **`2%`** margin based on the trimmed subject's long side. Explicit values:
  - `0` — tight crop with no padding,
  - pixels: `20` or `20px` (up to `5000`),
  - percent: `5%`, `5p`, or `5pct` (up to `100%`),
  - millimetres / centimetres: `5mm` (up to `500mm`) or `1cm` / `0.5cm` (up to
    `50cm`, converted using `--dpi`, default 300).
- **CLI & EXE forms**: `--trim`, `--trim=20px`, `--trim 20px`, `--trim 1cm`,
  `--trim20px`; EXE tokens `trim`, `trim0`, `trim20`, `trim20px`, `trim5p`,
  `trim5mm`, `trim1cm` (glued forms such as `SeaMaestroCut_w800_trim_png.exe` or
  `SeaMaestroCuttrim1000x1000bgwhite.exe` work too).
- **Light & Cut builds**: works in `SeaMaestro.exe` (on transparent PNG/WebP/SVG
  and other alpha sources) and in `SeaMaestroCut.exe` (right after background
  cut, before flattening or resize). Opaque images without an alpha channel (and
  without `--cut`) bypass `--trim` and go through the standard resize pipeline
  (including centre cover-crop for `WxH`).
- **Exact fit with `--size` & print sizes in `cm`/`mm`**: when combined with
  `--size` (without `--crop`/`--scan`), margins are held exact in the **final**
  image — for example, `--trim 5mm --size w20cm --dpi 300` (or
  `--trim 0.5cm --size w200mm --dpi 300`) produces an exact 20 cm wide output
  (`2362 px`) with exact 5 mm (`59 px`) borders on all four sides, and
  percentage margins scale proportionally with the trimmed subject. Two-sided
  sizes (`1000x1000`, `w20cm_h10cm`, `w210mm_h297mm`) fit the entire trimmed
  subject centred inside the margin box (**contain / aspect-fit**) without
  clipping edges.
  When `--trim` is combined with `--crop`/`--scan`, padding is applied before
  page deskew/crop, and when `--max` downscales a frame to meet the size limit,
  fixed margins scale proportionally with the reduction.

## Examples

### In the open window

Select the appropriate group, then type the code at the action prompt.

| Code | Result |
|---|---|
| `800 webp q85` | In Light, convert photos to WebP with an 800 px long edge. |
| `nocut crop scan merge` | In SeaMaestroCut, straighten and clean up pages and make one PDF per folder. |
| `gif delay500 loop0` | In the photo menu, make a looping GIF at half a second per photo. |
| `frames jpg` | In existing animations, export numbered JPEG frames. |
| `720 fps15 speed2x` | In video, make one GIF per recording at 720 px on the long edge, 15 fps and double speed. |

### In PowerShell

Run these from the folder containing the portable EXEs. Substitute your own paths.

```powershell
.\SeaMaestro.exe --size 800 --format webp --quality 80 photo.jpg
.\SeaMaestro.exe --size 1024x768 --format jpeg --baseline photo.jpg
.\SeaMaestro.exe --size 50pct --format avif photo.heic
.\SeaMaestro.exe --max 17MB photos\
.\SeaMaestro.exe --merge --max 17MB --scan scans\
.\SeaMaestro.exe --trim 1cm --size w200mm --dpi 300 --format png logo.png
.\SeaMaestroCut.exe --trim 5% --size 800 portrait.jpg
.\SeaMaestro.exe poster.jpg --size w20cm --dpi 150
.\SeaMaestro.exe scan.jpg --size w210mm_h297mm --dpi 300 --format pdf
.\SeaMaestro.exe --size 300 --format png --bw --output result.png photo.jpg
.\SeaMaestro.exe --format pdf photo.jpg
.\SeaMaestro.exe --merge vacation_folder
.\SeaMaestro.exe --format pdf logo.svg
.\SeaMaestro.exe photos\ --format gif --delay 500
.\SeaMaestro.exe clip.gif --animate --format webp
.\SeaMaestro.exe clip.gif --frames --format jpeg
.\SeaMaestro.exe --video demo.mp4 --start 10 --duration 6 --format webp
```

### With redirected input and output

Use the Windows command processor for binary redirection. Choose a new
output path. The shell can overwrite an existing file before SeaMaestro runs.

```powershell
cmd.exe /d /c "SeaMaestro.exe --format webp < photo.jpg > out.webp"
```

<a id="pdf-naming"></a>

## PDF & merge

```text
SeaMaestro.exe --format pdf photo.jpg             → photo_q85.pdf
SeaMaestro.exe --format pdf --lossless photo.jpg  → photo.pdf (FlateDecode)
SeaMaestro.exe --merge scans                      → SeaMaestroMerged\scans_Merged_q85.pdf
SeaMaestro.exe --merge --lossless --bw scans      → SeaMaestroMerged\scans_Merged_bw.pdf
```

The Merge examples use a folder of images with no subfolders and a free
destination. Each command starts with an empty output location. `--merge`
builds one document per folder. One image gives a one-page PDF.

If a missing or unreadable page can be traced to a folder, Merge marks any
partial PDF with the page count, for example `Trip_INCOMPLETE_2-of-3.pdf`.
This keeps the normal filename available for a complete document. Check the
reported source file and rerun the folder before sharing the PDF. The same
rule applies with `--max`.

With a centimetre size the page is exactly that physical size: `--size w20cm_h10cm`
gives a 200×100 mm page (566.929×283.465 pt), and merged pages follow the same
rule. DPI changes the pixel count behind that page, not the page geometry.

Single PDF keeps the normal output name, e.g. `photo_q85.pdf`.
`--merge` rebuilds the folder tree next to the source: each folder becomes one
PDF. **Path Compression** drops the shared prefix, keeps branches with several
children as real subfolders, and folds single-child paths into the PDF name
(`Trip/Day1` can become `Trip_Day1_Merged_q85.pdf`). Over-long names are capped to ~120
characters (`first_..._last_<hash>`), and paths beyond 260 characters are handled
via the `\\?\` prefix. Pages are sorted, generated chunked and in parallel, and
written to a temp file first, so an interrupted run leaves no half-written PDF
behind.

<a id="svg-export"></a>

## SVG & PDF

SVG/SVGZ inputs render two ways:

- **Raster** (all non-PDF outputs, and the PDF fallback): rendered with resvg at
  the target size. Gradients, filters, masks, clip paths, patterns, embedded
  images and text are supported.
- **Vector** (`--format pdf` / `--merge`): flat graphics — solid fill/stroke,
  gradients (PDF shadings), tiling patterns, transforms, opacity, dashes and
  text — are written as native PDF, so they stay sharp at any zoom and produce
  small files.

SeaMaestro checks embedded and locally linked images before export. It
recognizes JPEG, PNG, GIF, WebP and nested SVG/SVGZ by content, regardless
of the filename extension. A missing, invalid or oversized image resource
can stop conversion to avoid silently exporting an incomplete page.
For linked images, use relative paths such as `images/photo.png` below the
SVG's folder. Use forward slashes. Absolute paths, parent traversal,
symlinks and junctions are rejected. SVGs without a source folder and
nested SVGs can embed data but cannot load external image files.
Standard JPEGs retain their compressed image data in vector PDF, including
files that use JPEG marker padding.

The vector engine embeds TrueType and OpenType CFF fonts subsetted to the used
glyphs (`CIDFontType2` / `CIDFontType0C`), including their widths for text selection
and phrase search. When the requested font family or style is unavailable
locally, SeaMaestro prints a warning with the input filename. The system
substitute can change the appearance or spacing. Ordinary text remains
searchable where it can be embedded. Install the original fonts for the
closest match. The warning is never added to the document.

A missing character can use another installed font. For complex color or
bitmap glyphs the affected SVG text element is rendered as an image with
transparency at the target resolution. Other text stays independent. If a
font cannot be subsetted or text uses a non-solid paint, the writer can
use vector outlines. Images and outlines do not support text search.
Compatible 8-bit JPEGs are embedded using `DCTDecode`. For arithmetic-coded
JPEGs and supported lossless JPEGs (8-bit grayscale or explicit RGB with a
single interleaved scan), SeaMaestro decodes the samples first. Unsupported
encodings or damaged JPEG streams detected inside an SVG cause the
document to fail. JPEG and PNG profiles must match the image's color
channels. PNGs retain alpha through `/SMask`. CMYK and YCCK JPEGs use an
opaque RGB copy for raster rendering. Compatible vector PDF pages keep
the original JPEG compression and matching CMYK profile.

SVGZ decompression uses the shared memory budget and has a 256 MiB limit
per document. A malformed or excessively deep SVG is rejected. When an
image inside a document needs memory in use by another worker, SeaMaestro
can release the document, wait for space and reopen it. Keep linked files
available until the conversion finishes.

If an SVG contains anything the vector writer cannot map to PDF (masks, filters,
non-normal blend modes, transparent gradient stops, isolated groups or
overlapping clip shapes), the whole page falls back to raster rendering.
Text on a rasterized page is no longer searchable.

Notes:

- `--sharpen` and cover-crop sizes (`WxH`) always rasterize SVG.
- `--bw` stays vector: grayscale is applied natively to the PDF vector output.
- A single cm side (`w20cm`) keeps the vector path. Two explicit sides
  (`w20cm_h10cm`) use the cover-crop rule and rasterize the SVG, exactly like `WxH`.
- Transparent gradient stops (`stop-opacity < 1`) rasterize the page.
- Animations, scripting and other dynamic SVG features are not supported
  (static SVG subset only).

## EXIF behavior

Default: EXIF is removed.

`--exif` (old spelling `--keep-exif` still works): preserves EXIF (input: JPEG, PNG, WebP, AVIF, JXL, HEIC/HEIF;
output: JPEG, PNG, WebP, AVIF, JXL); normalizes Orientation to 1 (the image
is already auto-rotated) and updates pixel dimensions to the resized size.
Re-encoded images discard the camera preview in EXIF IFD1. If preview
data overlaps retained metadata or the directory is malformed, the app
can omit the EXIF block with a warning. An original JPEG embedded unchanged
in a PDF with `--exif` may still contain its original preview.

When a cm size is set and `--exif` is not used, WebP, AVIF and JXL receive a
minimal three-tag EXIF (XResolution, YResolution, ResolutionUnit=Inch). No
camera, GPS or other personal fields are copied; with `--exif`, the original
tags survive and the resolution/dimensions are updated.

## Languages

English (`en`), Русский (`ru`), Українська (`uk`), Deutsch (`de`), Español
(`es`), Français (`fr`), Ελληνικά (`el`) and Filipino (`fil`).

Both editions offer `[L] Language` on the first screen and after a job.
Only this choice saves a two- or three-letter language code in the user's
local application data (`%LOCALAPPDATA%\SeaMaestro\language.txt` for a
portable copy). No preference is written next to the executable. If saving
fails, the change lasts until you close the program. A Store package may
have its own local data.

At launch, `--lang` takes priority, then the language in the portable EXE
name (including `_en`), then the saved preference. The fallback is English.
Neither a launch override nor a code such as `ru` in a job changes the saved
choice.

## Diagnostics

<details>
<summary>Developer note on Crop comparisons</summary>

Use `SEAMAESTRO_CROP_DEBUG=1` for Crop diagnostics. Combining it with
`SEAMAESTRO_CROP_SCORE=region` can change which page is selected, even in a
standard build. Clear both variables before checking normal output. The other
experimental tuning overrides require a build with the `crop-tuning` feature.
The `SEAMAESTRO_CROP_DBG_HYPS` switch prints candidate diagnostics.

</details>

The two options below only print information. Use them for a bug report
or to compare two machines or two photos.

| what | how |
| --- | --- |
| per-stage timings (decode / inference / refine / encode) | `--profile` |
| ONNX Runtime logs and details of a DirectML startup failure when Cut switches to CPU | set `SEAMAESTRO_ORT_LOG=1` |

`--profile` is hidden from `--help` on purpose. It works in both builds: the light
build prints its own stages, the cut build adds the cut stages.

```text
> SeaMaestroCut.exe portrait.jpg --profile
  ⏱ read | pipeline | encode | preview | total
  ⏱ decode | effects
  ⏱ cut infer | refine
```

If ordinary conversion works but a cut fails to start, check [runtime
requirements](#requirements), available memory and write access to
`%LOCALAPPDATA%\SeaMaestro\ort\`. Windows Security → Protection history can
also show whether antivirus blocked a library during extraction.

## Requirements

- Windows 10 (1903+) or 11, **x64 only** — there is no 32-bit build.
- For ordinary resizing, allow about 4 GB of RAM. Large RAW files and background
  removal can need much more. SeaMaestro checks available RAM and Windows
  commit headroom during processing. It can reduce parallel RAW work, wait
  for memory or stop a file safely if pressure persists. Inference and GPU
  drivers also allocate memory outside the application budget.
- **For Cut, we recommend 8 GiB of RAM or more.** Smaller images can work
  with less. Large images and other running apps can increase memory needs.
- Allow about 290 MiB for Cut and another 40 MiB in
  `%LOCALAPPDATA%\SeaMaestro\ort\` for the runtime on first use. Light takes
  about 38 MiB and does not unpack the inference runtime.
- **Cut runtime.** Cut uses the system's Microsoft Visual C++ x64 libraries
  when they work with the bundled engine. If they are missing or incompatible,
  Cut unpacks a private copy (about 0.9 MiB) into its cache and reuses it.
  No system installation or download is needed.
  Light and ordinary conversion with `--nocut` do not load ONNX Runtime.
  For managed PCs with a trusted, compatible runtime already deployed,
  point `ONNXRUNTIME_DLL` at its full `onnxruntime.dll` path. When it loads
  successfully, Cut skips extraction of the bundled engine.
- **Device selection.** Automatic mode tries DirectML first unless the available
  memory estimate is below 3 GiB. It uses the CPU when memory is low or when
  DirectML initialization fails. Explicit `--epdml` reports an initialization
  failure. Performance varies with the GPU, driver and image.
- **Cut progress.** The console shows elapsed time, the current photo and the
  active device. During edge refinement it also shows the current region.
  On some GPUs, preparing DirectML can take about a minute or longer.
  Later starts are usually faster.
- AVIF encoding needs a CPU with AVX2. On older CPUs the
  tool says so instead of failing with a codec error.
- JPEG encoding uses Jpegli with runtime SIMD selection, including SSE2 on x64.
  Scaled JPEG reads use MozJPEG, while full-size reads retain Zune. Ordinary
  JPEGs, JPEG-compressed PDF pages and `--max` use the same encoder. Quality
  still defaults to 85. File sizes can change, especially for fine text.
- If DirectML runs out of memory or reports a recognized device failure during
  inference, SeaMaestro retries the frame on the CPU. This avoids further GPU
  allocations, but the CPU can still need several GiB of system RAM.
  On machines with frequent GPU failures, use `--epcpu` or put
  `epcpu` in the executable name.
- **Video.** Decoding uses Windows Media Foundation and installed codecs.
  Windows N may need the Media Feature Pack. [Video compatibility](#video)
- **AVIF transparency.** A viewer or Explorer thumbnail can show a white or
  black background. Check the file in another viewer before converting again.

## Benchmark

Historical comparison using **SeaMaestro 2.5.6**. 64 phone JPEGs (433 MB total, including one ~16 MB photo) resized to 800 px wide, WebP quality 85. Warm OS cache, Intel Core Ultra 7 155H (16 cores / 22 threads), 32 GB RAM.

| Scenario | SeaMaestro 2.5.6 | ImageMagick 7.1.2-36 |
|---|---:|---:|
| Single ~16 MB JPEG | **0.23 s** | 0.40 s |
| 64 JPEGs (default run, median of 3) | **1.09 s** | 19.0 s |
| 64 JPEGs (ImageMagick split across 8 processes) | — | 4.89 s |
| Total output size | **5.9 MB** | 7.2 MB |

ImageMagick (`Q8 x64 portable`, libwebp 1.6.0, OpenMP 2.0) runs `mogrify` sequentially by default; splitting the batch across 8 processes cuts it to 4.89 s (4.9–8.7 s across runs), still ~4.5× slower than SeaMaestro's built-in thread pool and scaled-IDCT JPEG fast path. Reproducible script and conditions are in [`bench/`](bench/).

## Build from source

> Only needed if you want to compile SeaMaestro yourself. If you came for the
> ready-made exe, see [Download](#download) and [How it works](#how-it-works).

Requirements:

- Stable Rust for MSVC on Windows. The declared minimum for building from source is 1.89. The portable EXE needs no Rust installation.
- Windows 10/11
- [vcpkg](https://github.com/microsoft/vcpkg) (manifest deps: HEIC/HEIF,
  AVIF, libjxl, Highway, pkgconf)
- Visual C++ with C++17 support for the bundled Jpegli encoder and LibRaw decoder
- For Cut, the x64 CRT redistributable files from Visual Studio 2022 or 2026
  Build Tools. The build verifies their Microsoft signatures using Windows
  PowerShell. Use an x64 Developer Command Prompt to select the toolset.
- [NASM](https://www.nasm.us/) 2.14+ on `PATH` for native SIMD code
- Python 3.11+ for the Cut model preparation and verification steps only

```powershell
# NASM (if not already installed)
winget install --id NASM.NASM -e

$vcpkg = "C:\path\to\vcpkg"
$env:VCPKG_ROOT = $vcpkg
$env:VCPKG_DEFAULT_TRIPLET = "x64-windows-static"
$env:VCPKGRS_TRIPLET = "x64-windows-static"
$env:PKG_CONFIG = "pkgconf"
$env:PKG_CONFIG_PATH = "$vcpkg\installed\x64-windows-static\lib\pkgconfig"

# Build manifest dependencies (static triplet)
& "$vcpkg\vcpkg.exe" install --triplet x64-windows-static --x-install-root="$vcpkg\installed"

# pkgconf from the vcpkg manifest must be discoverable
$env:Path = "$vcpkg\installed\x64-windows-static\tools\pkgconf;$env:Path"

$env:RUSTFLAGS = "-C target-feature=+crt-static"
cargo build --locked --release
```

The executables use the static CRT. The separately loaded inference libraries
have their own requirements. To persist the compiler flag across shells, add
the following to the ignored `.cargo/config.toml` file.

```toml
[target.x86_64-pc-windows-msvc]
rustflags = ["-C", "target-feature=+crt-static"]
```

Output: `target/release/SeaMaestro.exe`

### Two builds

`build_cut.bat` builds both executables: it sets the model and calls
`build_release.bat`, which runs the two cargo builds (light, then the cut build).
The repository includes the inference DLLs. To reproduce the official model
from a clean checkout, run these commands from the repository root in PowerShell.
If you keep a custom model at `models\BEN2_Base.onnx`, use a fresh checkout
for these commands. Preparation replaces the file at the chosen output path.

```powershell
$source = Join-Path $env:TEMP 'BEN2-upstream.onnx'
curl.exe -fL 'https://huggingface.co/PramaLLC/BEN2/resolve/e48a20765fb421d19dcdb0bf3cc61e802ca5ec8f/BEN2_Base.onnx' -o $source
if ($LASTEXITCODE) { throw 'BEN2 download failed' }
python -I .github/scripts/ben2_fp32norm.py $source models/BEN2_Base.onnx
if ($LASTEXITCODE) { throw 'BEN2 verification failed' }
.\build_cut.bat
if ($LASTEXITCODE) { throw 'Build failed' }
python -I .github/scripts/ben2_fp32norm.py models/BEN2_Base.onnx dist/SeaMaestroCut.exe --verify-exe
```

The script checks the original file, converts the three decoder normalization
blocks to FP32, and checks the result before saving it. The model weights stay
unchanged. The final command verifies the model bytes inside the executable.
The local build checks the prepared model before compiling and verifies the
embedded bytes. An explicitly supplied alternative model is identified as
custom. CI and release builds require the pinned FP32 normalization.
No model download or Python installation is needed to run the executable.

To repeat the same offline checks that run on both built EXEs before publication:

```powershell
python -I .github/scripts/smoke_release.py dist/SeaMaestro.exe dist/SeaMaestroCut.exe
```

For local development, `cargo test --locked --all-targets` runs the Light
tests. With a prepared model, `.\test_cut.bat --all-targets` sets the paths
for Cut tests and `.\clippy_cut.bat` does the same for Clippy. Keep the
small [test files](tests/fixtures/) in the checkout. The [regression guide](bench/GATES.md)
covers the console, video, memory and release checks, including which ones
need a private reference set.

Local build commands with a prepared model

```bat
build_cut.bat                     -> dist\SeaMaestro.exe + dist\SeaMaestroCut.exe
build_cut.bat models\Other.onnx   -> the same, with another model
build_release.bat                 -> the worker: both cargo builds (needs SEAMAESTRO_CUT_MODEL)
```

Pinned inputs (their SHA-256 is verified on every CI build):

- [Upstream BEN2](https://huggingface.co/PramaLLC/BEN2) (MIT), 222,932,053 bytes, SHA-256
  `22cea62108ff53b7ccc20f7a008bf30494228d84b1687f29ecbe76936a998101`
- Prepared `models\BEN2_Base.onnx` (fp32norm), 222,932,029 bytes, SHA-256
  `ef3a7961f4c4013a1fd1c9de39799143e76791e2b778e6a7a9dcc72bbc1af406`
- `runtime\onnxruntime.dll`, `runtime\DirectML.dll`,
  `runtime\onnxruntime_providers_shared.dll` — the runtime that is embedded into
  the cut build (the `runtime\` folder of this repository)

Both executables carry the same version, but their file metadata differs:
`SeaMaestroCut.exe` reports *SeaMaestro Multiformat Image Resizer + Background
Cut*, so the two builds can be told apart in Explorer.

On a branch push, [CI](.github/workflows/ci.yml) builds and tests Light.
A push to `main` or a manual CI run also builds and checks the pair. The
[release workflow](.github/workflows/release.yml) runs on `v*` tags and checks
both executables before publishing them with checksums and license notices.

## License

SeaMaestro is licensed under the MIT License.

## Code signing policy

Release binaries are currently unsigned. Windows SmartScreen may show an
"Unknown publisher" warning on first run. The release workflow can submit the
published executables to VirusTotal when a scan key is configured. A link
based on a checksum alone does not confirm that a scan has completed.

- **Committers and reviewers**: [Volodymyr Gumanyuk](https://github.com/SeaMaestro)
- **Approvers**: [Volodymyr Gumanyuk](https://github.com/SeaMaestro)
- [Privacy policy for SeaMaestro and SeaMaestroCut](PRIVACY.md)

## Third-party codecs

This project links several codec libraries, each under its own license
(mostly permissive BSD/MIT/Apache): libjxl, libavif, libheif, libde265,
libwebp, Jpegli, Rawler, LibRaw, mozjpeg (libjpeg-turbo), dav1d, svt-av1, oxipng, zune-jpeg,
and others.

HEIC/HEIF support uses libheif and libde265, both licensed under LGPL-3.0.
When distributing the binary you must comply with LGPL-3.0 — in particular,
make the libheif and libde265 source available and allow relinking.
For SeaMaestro itself, the LGPL-3.0 relinking requirement is satisfied by the open source code and [`vcpkg.json`](vcpkg.json) in this repository.

mimalloc (MIT) is used as the global allocator.

The full list of third-party licenses is in
[THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).

## Author

Captain Volodymyr Gumanyuk — seamaestro@proton.me

[MIT License](LICENSE) · [Third-party notices](THIRD_PARTY_LICENSES.md) · [Captain Volodymyr Gumanyuk](https://github.com/SeaMaestro)
