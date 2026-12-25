[Regression gates and release checks](GATES.md)

# Benchmarks: SeaMaestro vs ImageMagick

Reproduction script for the numbers quoted in the SeaMaestro article. Only the script and the measured conditions live here; the input photographs are not in the repository.

## Measured conditions

- Machine: laptop, Intel Core Ultra 7 155H (16 cores / 22 threads), 32 GB (31.4 GiB usable) RAM, Windows 11, power plan "Balanced".
- SeaMaestro: 2.5.6, regular (non-Cut) build `SeaMaestro.exe`, 36 069 888 bytes, no config file, no environment overrides.
- ImageMagick: 7.1.2-36 Q8 x64 (portable), build stamp `dcec873:20261116`, delegates include `libwebp 1.6.0`, OpenMP 2.0 enabled. Used as shipped, no `policy.xml` edits, no extra defines.
- Task: resize to 800 px width and encode WebP at quality 85.
  - SeaMaestro: `--size w800 --format webp --quality 85`
  - ImageMagick: `mogrify -path <out> -format webp -resize 800x -quality 85 *.jpg`
- Corpus: 64 phone JPEGs, 433.6 MB in total, resolutions vary, the largest file is 15.9 MB (`1 (106).jpg`).
- Every file set already sat in the OS file cache before the runs (warm cache). Batch scenarios: three runs back to back, median reported. Single-file scenarios: one run each. Timing is `Measure-Command`, so process start-up is included on both sides.
- Both tools wrote into empty output directories; each run wrote 64 files.

## Results

| Scenario | SeaMaestro | ImageMagick |
|---|---:|---:|
| One large JPEG (15.9 MB) | 0.23 s | 0.40 s |
| 64 JPEG, plain run | 1.09 s | 18.97 s |
| 64 JPEG, ImageMagick in 8 processes | — | 4.89 s |
| Total output size | 5.9 MB | 7.20 MB |

Raw runs:

- SeaMaestro, 64 files: 1.31 s / 0.96 s / 1.09 s, median 1.09 s.
- ImageMagick, 64 files: 18.04 s / 18.97 s / 19.04 s, median 18.97 s.
- Ratios: 18.97 / 1.09 = 17.4x, 18.97 / 4.89 = 3.9x, 4.89 / 1.09 = 4.5x.
- Output size difference: 5.9 / 7.20 = 0.82, i.e. about 18 % smaller.

## Caveats

- SeaMaestro parallelises the batch across worker threads; plain `mogrify` walks the file list sequentially. The 17x figure compares two different execution models, not two codecs. The 8-process run (4.89 s) is the fairer single-machine comparison and still leaves SeaMaestro 3.9x ahead.
- Both sides use libwebp 1.6.0, but not the same encoder settings: SeaMaestro calls libwebp's simple API (`WebPEncode` defaults with quality 85), ImageMagick maps `-quality 85` onto its own WebP configuration (method, filter strength, SNS). Part of the 18 % size difference comes from those settings, not from a "better" codec. No objective quality metric was measured; the visual comparison in the article is subjective.
- Accelerated decode of large JPEGs (scaled IDCT) is a plausible part of the single-file gap, but it was not isolated in a separate experiment.
- One input file has a broken ICC profile; SeaMaestro prints `Corrupt JPEG data: bad ICC marker` and converts it anyway. The portable ImageMagick build prints `ParseError missing > @ warning/xml-tree.c/NewXMLTree/1817` once per run while loading its XML configuration; it does not affect the WebP output (64 of 64 files written both times).
- Numbers are specific to this machine, this corpus and these builds. Different CPU core counts, storage or ImageMagick builds will shift them.
- The 8-process number is the most sensitive figure in the table. It depends on how fast processes are spawned and on how much thermal headroom and antivirus activity the machine has at that moment: re-runs of the very same scenario on this laptop ranged from 4.9 s to 8.7 s. The sequential batch and the single-file numbers stayed within roughly 10 %, the 8-process run did not.
- Re-running `bench.ps1` on a warm, busy machine reproduced the sizes byte for byte (5.9 MB vs 7.2 MB) and the batch numbers within ~10 % (SeaMaestro 1.30 s, ImageMagick 20.33 s), while the 8-process figure came out at 8.67 s instead of 4.89 s.

## Reproducing

```powershell
New-Item -ItemType Directory -Force .\bench\input | Out-Null
Copy-Item <your-jpegs>\*.jpg .\bench\input
.\bench\bench.ps1 -InputDir .\bench\input -SeaMaestro .\dist\SeaMaestro.exe -Magick .\bench\ImageMagick-7.1.2-36-portable-Q8-x64\magick.exe
```

If the machine blocks unsigned scripts, start the same command through a bypassed host:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\bench\bench.ps1 -InputDir .\bench\input -Magick .\bench\ImageMagick-7.1.2-36-portable-Q8-x64\magick.exe
```

Note for anyone editing the script: timing must stay a direct call wrapped in `Stopwatch`. `Start-Process -Wait` looks equivalent but adds about one second of its own overhead per call (measured with `cmd /c exit` on Windows 11), which silently ruins single-file numbers.

Optional parameters: `-Workers` (default 8), `-Runs` (default 3), `-OutRoot` (default `bench\out`), `-Pattern` (default `*.jpg`).

The script prints per-run times, medians, ratios and output sizes, then writes `out\results.csv`. It stops with an error if either binary is missing or the input directory is empty.
