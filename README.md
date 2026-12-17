# 🔱 SeaMaestro

Multiformat image resizer and converter + background remover for Windows.
A single static executable — no installer, no external DLLs, no MSVC runtime.
Download, run, done.

> Relax, SeaMaestro is doing the heavy lifting...

Drop photos on `SeaMaestro.exe` and they are resized and converted — or fitted to a real print size in centimetres or millimetres.
Drop a photo on `SeaMaestroCut.exe` and the background is gone.
Rename the exe (`SeaMaestro_w800_webp.exe`) and those settings are baked in.

**`SeaMaestro.exe`** — resize and convert.

<img src="docs/Resize.gif" width="720" alt="Drop photos on SeaMaestro.exe, get converted files">

**`SeaMaestroCut.exe`** — the same, plus the background removed.

<img src="docs/Cut.gif" width="720" alt="Drop a photo on SeaMaestroCut.exe, background removed">

## Download

| Build | File | Size | What you get |
|---|---|---|---|
| Light | [SeaMaestro.exe](https://github.com/SeaMaestro/SeaMaestroResize/releases/latest/download/SeaMaestro.exe) | ~35 MB | Resize, convert, print sizes, PDF |
| Cut | [SeaMaestroCut.exe](https://github.com/SeaMaestro/SeaMaestroResize/releases/latest/download/SeaMaestroCut.exe) | ~285 MB | The same, plus background removal |

One static exe. Nothing to install. Windows SmartScreen will warn on the first run: More info, then Run anyway. The binaries are unsigned; hashes and VirusTotal links are on the release page.

Questions, feedback or a print-size result to share? [Open a discussion](https://github.com/SeaMaestro/SeaMaestroResize/discussions).

## Benchmark

64 phone JPEGs (433 MB total, including one ~16 MB photo) resized to 800 px wide, WebP quality 85. Warm OS cache, Intel Core Ultra 7 155H (16 cores / 22 threads), 32 GB RAM.

| Scenario | SeaMaestro 2.5.6 | ImageMagick 7.1.2-36 |
|---|---:|---:|
| Single ~16 MB JPEG | **0.23 s** | 0.40 s |
| 64 JPEGs (default run, median of 3) | **1.09 s** | 19.0 s |
| 64 JPEGs (ImageMagick split across 8 processes) | — | 4.89 s |
| Total output size | **5.9 MB** | 7.2 MB |

ImageMagick (`Q8 x64 portable`, libwebp 1.6.0, OpenMP 2.0) runs `mogrify` sequentially by default; splitting the batch across 8 processes cuts it to 4.89 s (4.9–8.7 s across runs), still ~4.5× slower than SeaMaestro's built-in thread pool and scaled-IDCT JPEG fast path. Reproducible script and conditions are in [`bench/`](bench/).

## What it does not do

- Windows only. No macOS or Linux build.
- Not code-signed.
- The Cut build is ~285 MB because the model is inside the exe.
- No GUI. Drag-and-drop, a renamed exe, or the command line.

## Merge to PDF

Put `merge` in the exe name, or pass `--merge`. One PDF per folder, folder tree preserved.

<img src="docs/Merge.gif" width="720" alt="A folder of images becomes one PDF">

## Print size in cm

Ask for the physical size instead of pixels: put `w20cm`, `w200mm`, `h10cm` or
`w210mm_h297mm` (or `w20cm_h10cm`, mixed `cm`/`mm` included) in the exe name, or
pass the same tokens to `--size`. `--dpi` (default 300, range 1..10000) — or
`dpi150` in the exe name — sets the print resolution.

```text
SeaMaestro.exe poster.jpg --size w20cm --dpi 150
SeaMaestro_w20cm_h10cm.exe poster.jpg
SeaMaestro.exe scan.jpg --size w210mm_h297mm --dpi 300 --format pdf
```

One side follows the image ratio; two sides give exactly that physical size with
a centre crop. Pixel dimensions are rounded to the nearest integer (`round`, as
in Photoshop/GIMP); if a print shop requires a strict minimum pixel count, check
the resulting size or pass exact pixels directly. JPEG, PNG, TIFF and BMP carry
the DPI in their headers; WebP, AVIF and JXL carry it in EXIF. PDF pages are
exactly the requested size, and GIF, ICO and QOI have no DPI field — the banner
says so once.

## How it works

SeaMaestro is designed to be as simple or as advanced as you need. There are no
config files, no install, no dependencies. Three ways to use it:

**1. Drag and drop.** Drop a photo onto the exe — it is resized in the same
folder. Drop several photos — they land in a `SeaMaestroResized` folder next to
them. Drop a folder — the whole tree is rebuilt under `SeaMaestroResized`,
preserving the folder structure.

**2. Rename the exe.** Bake your settings into the file name. Rename
`SeaMaestro.exe` to `SeaMaestro_q80_w800_webp.exe`, drop a photo on it — you get
an 800px wide WebP at quality 80. Same exe, different name, different output.

**3. Command line.** Full control, plus `stdin → stdout` piping:

```text
SeaMaestro.exe holiday.jpg --size 1600 --format webp --quality 90
SeaMaestroCut.exe portrait.jpg --format png        # transparent PNG
SeaMaestro.exe scans\ --format pdf --scan --merge  # documents -> one PDF
type photo.jpg | SeaMaestro.exe --format webp > out.webp
```

<details>
<summary><b><ins>Full reference — features, formats, every CLI flag, examples, PDF & merge, SVG, EXIF, languages, diagnostics, requirements, build from source</ins></b></summary>

## Contents

**The short version**

- [How it works](#how-it-works)
- [Print size in cm](#print-size-in-cm)
- [Benchmark](#benchmark)

**Reference**

- [Features](#features) · [Supported formats](#supported-formats)
- [CLI options & EXE rename](#cli-options--exe-rename) — every flag
- [Size limit (`--max`)](#size-limit---max) · [Trim transparent margins (`--trim`)](#trim-transparent-margins---trim)
- [Examples](#examples)
- [PDF & merge](#pdf--merge)
- [SVG & PDF](#svg--pdf)
- [EXIF behavior](#exif-behavior) · [Languages](#languages)
- [Diagnostics](#diagnostics) — timings and cut runtime logs
- [Requirements](#requirements) — RAM, GPU and codec notes

**For developers**

- [Build from source](#build-from-source)
- [License](#license) · [Code signing policy](#code-signing-policy) · [Third-party codecs](#third-party-codecs) · [Author](#author)

## Cut build behaviour

The cut build removes the background by default, and it is the **file name** that
switches it on (`cut` inside `SeaMaestroCut.exe`). Renaming the light build to a
name containing `cut` enables nothing: the light build has no cut engine inside, it
only reminds you to take the cut build instead. To make the cut build behave
exactly like the light one, rename it without `cut`/`cutout` (`SeaMaestroRenamed.exe`)
or pass `--nocut` — then the pipeline and the output are identical, and the
inference runtime is never unpacked from the executable.

## Features

- **Batch & parallel** processing with recursive directory scan (Rayon).
- **Resize modes**: long edge (`800`), exact width (`w800`), exact height
  (`h600`), cover crop (`800x600`), percentage (`50pct`).
  - **Fast JPEG downscale**: JPEG→JPEG downscaling uses a scaled-IDCT fast path
    (no full decode), so percentage/width/height downscales of JPEG run faster,
    with the ICC profile preserved.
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
  sorted, generated chunked and in parallel, so memory stays constant.
- **Multi-drive & USB routing** — inputs are grouped by drive/network prefix,
  each disk keeps its own output; removable USB drives are never written back
  (output lands next to the program).
- **Size limit (`--max`)**: fit a single file, batch (including multi-drive runs),
  or `--merge` PDF set under a decimal KB/MB cap by stepping down lossy quality
  first and capping the long edge second.
- **Trim transparent margins (`--trim`)**: auto-crop empty alpha borders using
  hysteresis detection (drops detached background haze while keeping soft
  shadows, smoke and pale watermarks) with equal symmetric padding (`2%`
  default, or `0`, `px`, `%`, `mm`, `cm`) in both Light and Cut builds.
- **Quality control** for lossy formats, lossless WebP/JXL/PDF, progressive JPEG.
- **Grayscale** (`--bw`), **sharpen** (`--sharpen`), and **Smart Scan** (`--scan`).
- **Background cut** (`SeaMaestroCut.exe`, `--cut`): AI matting (BEN2) on the GPU
  via DirectML. The inference runtime (~38 MB) is embedded in the executable and
  unpacks once into `%LOCALAPPDATA%\SeaMaestro\ort\` — nothing is installed and
  no DLL sits next to the program.
- **Two cut looks**: `--soft` (default, raw model alpha — best for photos) and
  `--hard` (crisp, old look — best for flat art, logos and screenshots), plus
  `--plain` to keep the raw edge colour without the halo cleanup.
- **ICC color profile passthrough** for JPEG, PNG, JXL, WebP, TIFF, AVIF.
- **EXIF passthrough** (`--exif`) with orientation normalization and
  resized pixel-dimension update; EXIF is cleared by default.
- **Auto-rotation** from EXIF `Orientation`.
- **Drag-and-drop / EXE rename**: bake settings into the executable name.
- **stdin → stdout** pipe mode.
- **8 languages**: English, Русский, Українська, Deutsch, Español, Français,
  Ελληνικά, Filipino.
- **Sea shanties** while it works (`--shanty`).

## Supported formats

**Input**

- Standard: `JPEG`, `PNG`, `GIF`, `WEBP`, `AVIF`, `JXL`, `HEIC/HEIF/HIF`,
  `TIFF`, `ICO`, `BMP`, `QOI`
- Vector: `SVG`, `SVGZ`
- Specialized: `TGA`, `HDR`, `EXR`, `DDS`, `PNM/PBM/PGM/PPM/PAM`,
  `Farbfeld (FF)`
- RAW: `CR2`, `CR3`, `CRW`, `NEF`, `NRW`, `ARW`, `SRF`, `SR2`, `DNG`, `RAF`,
  `ORF`, `PEF`, `RW2`, `MRW`, `MEF`, `ERF`, `KDC`, `DCS`, `DCR`, `SRW`, `IIQ`,
  `3FR`, `MOS`, `X3F`, `ARI`

**Output**

`jpeg`/`jpg` (default), `webp`, `avif`, `png`, `jxl`, `ico`, `tiff`/`tif`,
`qoi`, `bmp`, `gif`, `pdf`.

**Metadata**

- ICC color profiles are preserved for `JPEG`, `PNG`, `JXL`, `WEBP`, `TIFF`, `AVIF`.
- EXIF is preserved only with `--exif`. It is read from `JPEG`, `PNG`,
  `WEBP`, `JXL`, `AVIF`, `HEIC/HEIF` and written to `JPEG`, `PNG`, `WEBP`,
  `JXL`, `AVIF`.
- Print DPI is written to JPEG (JFIF), PNG (`pHYs`), TIFF (`XResolution` /
  `YResolution`) and BMP (`PelsPerMeter`); WebP, AVIF and JXL carry it in EXIF.
- GIF, ICO and QOI cannot store a DPI value. With a cm size the banner says so
  once, and the file keeps the pixel dimensions only.

## CLI options & EXE rename

Every option has two spellings: a CLI flag (`--flag`) and an exe-name token
(no `--`). Drop the `--` and write the word into the file name — that is all.
Tokens may be separated by `_`, `-`, or glued together.

| CLI flag | EXE token | Description |
| --- | --- | --- |
| `--size 800` / `l800` / `w800` / `h600` / `800x600` / `w800_h600` / `50pct` / `w20cm` / `w200mm` / `w210mm_h297mm` / `0` | same tokens (`50p`, `50%` too) | 800/l800 = long edge, w800 = width, h600 = height, 800x600 / w800_h600 = cover crop, 50pct = percentage, 0 = original; w20cm/w200mm/h10cm = one side in cm/mm (the other follows the ratio); w20cm_h10cm / w210mm_h297mm = exact physical size with a centre crop |
| `--max <SIZE>` | `max17`, `max17mb`, `max500kb`, `max1.5mb` | Max total output size in decimal KB/MB (bare number = MB; also `--max17mb`) — see [Size limit (`--max`)](#size-limit---max) |
| `--dpi <1..10000>` | `dpi150` | Print resolution used by cm/mm sizes and `--trim` mm/cm margins (default 300) |
| `--quality <1..100>` | `q85` | Lossy quality, default 85 |
| `--format webp\|jpg\|png\|avif\|jxl\|ico\|tiff\|qoi\|bmp\|gif\|pdf` | same token (`jpeg`, `tif` too) | Output format; jpeg by default, png with `cut` |
| `--bw` | `bw`, `gray`, `grey`, `mono`, `grayscale` | Grayscale |
| `--lossless` | `lossless` | Lossless WebP / JXL / PDF (JPEG & AVIF stay lossy) |
| `--progressive` | `progressive`, `prog` | Progressive JPEG |
| `--sharpen` | `sharp` | Sharpen after resize (sigma 1.0, threshold 3) |
| `--scan` | `scan` | Smart Scan filter for document photos (combine with `pdf`/`merge`) |
| `--crop` | `crop` | Auto-crop & deskew a scanned page |
| `--trim` / `--trim=<MARGIN>` | `trim`, `trim0`, `trim20`, `trim20px`, `trim5p`, `trim5mm`, `trim1cm` | Auto-trim transparent margins with symmetric padding (default `2%`; also `--trim 20px`, `--trim 1cm`, `--trim20px`) — see [Trim transparent margins (`--trim`)](#trim-transparent-margins---trim) |
| `--cut` | `cut`, `cutout` | Background cut (cut build): remove background, keep transparency |
| `--soft` / `--hard` | `soft` / `hard` | Edge style: soft = raw model alpha (default; alias `--raw-alpha`), hard = crisp flat art (alias `--alpha-levels`) |
| `--plain` | `plain` | Keep raw edge colour, no halo cleanup (alias `--no-de-fringe`) |
| `--nocut` | `nocut` | Resize only, even when the exe name or a flag asks for a cut |
| `--tile` | `tile` | Tiled inference for very large frames (off by default) |
| `--norefine` | `norefine` | Skip the edge refine: global mask only — nets, webbing, thin strands (alias `--no-refine`) |
| `--epauto` / `--epcpu` / `--epdml` | `epauto` / `epcpu` / `epdml` | Inference provider: auto (default), CPU, DirectML |
| `--threads4` | `threads4` | CPU threads for the cut — put your core count in place of `4` (0 = all cores) |
| `--bgwhite` / `--bgnone` / `--bg#rrggbb` | same tokens | Backdrop: needed for jpeg/pdf, mattes any format once set; `bgnone` keeps alpha |
| `--exif` | `exif` | Keep EXIF metadata (cleared by default; alias `--keep-exif`) |
| `--merge` | `merge` | One PDF per folder, mirroring the tree (Path Compression; implies `--format pdf`) |
| `--name` | `name` | Keep the original file names — no `_cut`/`_w800`/`_q85` suffix (a clash gets `_1`) |
| `--output <FILE\|DIR>` | — | Output file path (single file; existing folder or trailing `\`/`/` uses directory mode) or destination directory (batches, folders, and `--merge` relocate the normal output tree under `DIR`) |
| `--preview <DIR>` | — | Also write a print preview per frame into `DIR` (matted, max 2000 px, no upscale) |
| `--nopause` | `nopause` | Do not wait for Enter on exit (alias `--no-pause`) |
| `--shanty` | `shanty` | Sea shanties while working |
| `--lang <CODE>` | `_en`, `_ru`, `_uk`, `_de`, `_es`, `_fr`, `_el`, `_fil` | Interface language (default English) |
| `-h`, `--help` | — | Print CLI usage and options |
| `-V`, `--version` | — | Print program version |
| `--profile` | `profile` *(hidden)* | Print per-stage timings — see [Diagnostics](#diagnostics) |

Spaced and one-word forms (`--bg white`, `--ep cpu`, `--threads 4`, `--max17mb`, `--trim 20px`, `--trim=20px`) all work.

Usage:

```text
SeaMaestro [OPTIONS] <FILES...>
```

For transparent images, the detector uses a dark backdrop when most of the
outer border is clear. Otherwise it treats transparent areas as white.
Deskew preserves transparency in PNG and other alpha-capable outputs when
the other selected operations retain alpha. A solid background still flattens it.

**Auto-crop shooting advice.** `--crop` looks for the edge of the sheet, so it
works best when the paper lies on a plain, contrasting surface. Two cases are
outside what the detector can promise:

- the sheet fills the whole frame (no background left to detect), and
- paper and background share the same tone (white sheet on white cloth) — there
  is no edge to find in brightness, so the crop keeps the full frame or trims
  inside the sheet.

Sheet orientation is never forced: the output keeps the way the photo was taken
(EXIF `Orientation` is applied before cropping, so a page shot sideways stays
sideways).

## Size limit (`--max`)

Fit an entire run under a target total size — handy for email attachments, upload
portals, and merged document packs.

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
     AVIF), jumping straight to resize when far over budget and recovering via a
     midpoint check if a jump overshoots below 80% of the cap.
  3. **Resolution second**: if the batch is still over budget — or when using a
     lossless format (`PNG`, `TIFF`, `BMP`, `GIF`, `QOI`, `ICO`) or an
     explicitly locked `--quality` — the long edge is capped uniformly down to a
     minimum of `500 px`.
  4. If even the quality floor and `500 px` long edge cannot reach the limit,
     SeaMaestro writes the smallest achieved result and prints a clear warning
     with the overage.
- **Restrictions**: `--max` cannot be combined with `--cut`, print sizes in
  `cm`/`mm` (`w20cm`/`w200mm`/`h10cm`), PDF `--lossless` / `--quality 100`, or
  `stdin` pipe input.
  In `SeaMaestroCut.exe` (where `cut` is enabled by the file name), simply add
  `--nocut` — or put `nocut` (or remove `cut`) in the exe name — to use `--max`.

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

```powershell
SeaMaestro.exe --size 800 --format webp --quality 80 photo.jpg
SeaMaestro.exe --size 1024x768 --format jpeg --progressive *.jpg
SeaMaestro.exe --size 50pct --format avif photo.heic
SeaMaestro.exe --max 17MB photos\
SeaMaestro.exe --merge --max 17MB --scan scans\
SeaMaestro.exe --trim 1cm --size w200mm --dpi 300 --format png logo.png
SeaMaestroCut.exe --trim 5% --size 800 portrait.jpg
SeaMaestro.exe poster.jpg --size w20cm --dpi 150
SeaMaestro.exe scan.jpg --size w210mm_h297mm --dpi 300 --format pdf
SeaMaestro.exe --size 300 --format png --bw --output result.png photo.jpg
SeaMaestro.exe --format pdf photo.jpg
SeaMaestro.exe --merge vacation_folder
type photo.jpg | SeaMaestro.exe --format webp > out.webp
SeaMaestro.exe --format pdf logo.svg
```

## PDF & merge

```text
SeaMaestro.exe --format pdf photo.jpg             → photo_q85.pdf
SeaMaestro.exe --format pdf --lossless photo.jpg  → photo.pdf (FlateDecode)
SeaMaestro.exe --merge vacation_folder             → vacation_folder_Merged\ (one PDF per folder)
SeaMaestro.exe --merge --lossless --bw folder      → folder_Merged\ (FlateDecode, grayscale)
```

`--merge` builds one document per folder; a folder that contains a single image
simply produces a one-page PDF (it does not need the merge path).

With a centimetre size the page is exactly that physical size: `--size w20cm_h10cm`
gives a 200×100 mm page (566.929×283.465 pt), and merged pages follow the same
rule. DPI changes the pixel count behind that page, not the page geometry.

Single PDF keeps the normal output name, e.g. `photo_q85.pdf`.
`--merge` rebuilds the folder tree next to the source: each folder becomes one
PDF. **Path Compression** drops the shared prefix, keeps branches with several
children as real subfolders, and folds single-child paths into the PDF name
(`Trip`/`Day1` → `Trip_Day1_q85.pdf`). Over-long names are capped to ~120
characters (`first_..._last_<hash>`), and paths beyond 260 characters are handled
via the `\\?\` prefix. Pages are sorted, generated chunked and in parallel, and
written to a temp file first, so an interrupted run leaves no half-written PDF
behind.

## SVG & PDF

SVG/SVGZ inputs render two ways:

- **Raster** (all non-PDF outputs, and the PDF fallback): rendered with resvg at
  the target size. Gradients, filters, masks, clip paths, patterns, embedded
  images and text are supported.
- **Vector** (`--format pdf` / `--merge`): flat graphics — solid fill/stroke,
  gradients (PDF shadings), tiling patterns, transforms, opacity, dashes and
  text — are written as native PDF, so they stay sharp at any zoom and produce
  small files.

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
Embedded JPEGs are passed through as `DCTDecode`. PNGs
are decoded and re-encoded with `/SMask` for alpha and ICC preserved when
present.

If an SVG contains anything the vector writer cannot map to PDF (masks, filters,
non-normal blend modes, transparent gradient stops, isolated groups), the whole
page falls back to raster automatically — correct output, just not vector.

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

When a cm size is set and `--exif` is not used, WebP, AVIF and JXL receive a
minimal three-tag EXIF (XResolution, YResolution, ResolutionUnit=Inch). No
camera, GPS or other personal fields are copied; with `--exif`, the original
tags survive and the resolution/dimensions are updated.

## Languages

`en` (default), `ru`, `uk`, `de`, `es`, `fr`, `el`, `fil`.

## Diagnostics

These switches only print information — they never change the pixels. Handy for
a bug report, or for comparing two machines or two photos.

| what | how |
| --- | --- |
| per-stage timings (decode / inference / refine / encode) | `--profile` |
| the ONNX Runtime's own log lines (cut build) | set `SEAMAESTRO_ORT_LOG=1` |

`--profile` is hidden from `--help` on purpose. It works in both builds: the light
build prints its own stages, the cut build adds the cut stages.

```text
> SeaMaestroCut.exe portrait.jpg --profile
  ⏱ read | pipeline | encode | preview | total
  ⏱ decode | effects
  ⏱ cut infer | refine
```

If the cut build refuses to start, check the two usual causes first: the inference
runtime unpacks itself into `%LOCALAPPDATA%\SeaMaestro\ort\` on first use (an
unsigned exe that drops DLLs can look suspicious to antivirus — see Windows
Security → Protection history), and SmartScreen may show "Unknown publisher" on
the very first run (see [Code signing policy](#code-signing-policy)).

## Requirements

- Windows 10 (1903+) or 11, **x64 only** — there is no 32-bit build.
- ~4 GB RAM minimum, 8 GB comfortable. The tool keeps its own memory budget at
  60 % of the free RAM (never below 256 MB) and caps a single allocation at 8 GB —
  a frame that cannot fit is refused instead of silently oversubscribing memory.
- ~300 MB for `SeaMaestroCut.exe`, plus ~40 MB in
  `%LOCALAPPDATA%\SeaMaestro\ort\` after the first cut run. The resizer build is
  ~35 MB and writes nothing to AppData.
- The background cut uses the GPU through DirectML when available and falls back
  to the CPU automatically. On the CPU expect several seconds per frame; a
  DirectML-capable GPU (Intel HD 5000+, any 2015+ NVIDIA/AMD) is far faster.
- AVIF encoding needs a CPU with AVX2. On older CPUs the
  tool says so instead of failing with a codec error.
- JPEG encoding uses Jpegli with runtime SIMD selection, including SSE2 on x64.
  Scaled JPEG reads use MozJPEG, while full-size reads retain Zune. Ordinary
  JPEGs, JPEG-compressed PDF pages and `--max` use the same encoder. Quality
  still defaults to 85. File sizes can change, especially for fine text.
- **Intel UHD and DirectML.** The built-in Intel UHD graphics is the least stable
  DirectML backend: on some drivers the GPU backend runs out of memory
  (`8007000E`) or the driver itself fails (`887A0020`, `887A0005`). SeaMaestro
  detects both and continues on the CPU automatically (you will see a note), so
  the job still finishes — but on the CPU a cut frame takes seconds instead of
  fractions of a second. Nothing has to be configured for this: the fallback is
  automatic. If a machine is known to fail on the GPU every single time, the
  attempt can be skipped altogether with `epcpu` in the exe name or `--epcpu`.
- **AVIF alpha in viewers.** Some system viewers on Windows (including some
  versions of *Photos* and Explorer thumbnails) draw AVIF on a white or black
  background and do not show the transparency, while the file itself carries a
  correct alpha channel — check it in Chrome, Edge or Firefox, which render AVIF
  transparency correctly. PNG and WebP are always shown as expected.

## Build from source

> Only needed if you want to compile SeaMaestro yourself. If you came for the
> ready-made exe, use **How it works** and **Download** at the top
> of this page.

Requirements:

- Stable Rust for MSVC on Windows. The declared minimum for building from source is 1.89. The portable EXE needs no Rust installation.
- Windows 10/11
- [vcpkg](https://github.com/microsoft/vcpkg) (manifest deps: HEIC/HEIF,
  AVIF, libjxl, Highway, pkgconf)
- Visual C++ with C++17 support for the bundled Jpegli encoder
- [NASM](https://www.nasm.us/) 2.14+ on `PATH` (dav1d/aom AV1 assembly)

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

cargo build --release
```

The release binary is built as a single static executable (static CRT). To
enable static CRT on a fresh clone, create a local `.cargo/config.toml`
(already gitignored) or export the flag:

```toml
[target.x86_64-pc-windows-msvc]
rustflags = ["-C", "target-feature=+crt-static"]
```

Output: `target/release/SeaMaestro.exe`

### Two builds

`build_cut.bat` builds both executables: it sets the model and calls
`build_release.bat`, which runs the two cargo builds (light, then the cut build).
The cut build needs the model and the inference runtime, which are **not** stored
in the repository:

```bat
build_cut.bat                     -> dist\SeaMaestro.exe + dist\SeaMaestroCut.exe
build_cut.bat models\Other.onnx   -> the same, with another model
build_release.bat                 -> the worker: both cargo builds (needs SEAMAESTRO_CUT_MODEL)
```

Pinned inputs (their SHA-256 is verified on every CI build):

- `models\BEN2_Base.onnx` — BEN2 matting model (MIT),
  <https://huggingface.co/PramaLLC/BEN2> — 222 932 053 B, sha256
  `22cea62108ff53b7ccc20f7a008bf30494228d84b1687f29ecbe76936a998101`
- `runtime\onnxruntime.dll`, `runtime\DirectML.dll`,
  `runtime\onnxruntime_providers_shared.dll` — the runtime that is embedded into
  the cut build (the `runtime\` folder of this repository)

Both executables carry the same version, but their file metadata differs:
`SeaMaestroCut.exe` reports *SeaMaestro Multiformat Image Resizer + Background
Cut*, so the two builds can be told apart in Explorer.

GitHub Actions builds both: run the `CI` workflow manually to get the two
binaries with their SHA-256 in the job summary and as artifacts; pushing a `v*`
tag creates a release with both files and `checksums.txt`.

</details>

## License

SeaMaestro is licensed under the MIT License.

## Code signing policy

Release binaries are currently unsigned. Each release is built locally or by the GitHub workflow and scanned with VirusTotal before upload; Windows SmartScreen may show an
"Unknown publisher" warning on first run.

- **Committers and reviewers**: [Volodymyr Gumanyuk](https://github.com/SeaMaestro)
- **Approvers**: [Volodymyr Gumanyuk](https://github.com/SeaMaestro)
- **Privacy policy**: This program will not transfer any information to other
  networked systems unless specifically requested by the user or the person
  installing or operating it.

## Third-party codecs

This project links several codec libraries, each under its own license
(mostly permissive BSD/MIT/Apache): libjxl, libavif, libheif, libde265,
libwebp, Jpegli, mozjpeg (libjpeg-turbo), dav1d, svt-av1, oxipng, zune-jpeg,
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