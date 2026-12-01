[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$InputDir,
    [string]$SeaMaestro = '',
    [string]$Magick = '',
    [string]$OutRoot = '',
    [string]$Pattern = '*.jpg',
    [int]$Runs = 3,
    [int]$Workers = 8
)

$ErrorActionPreference = 'Stop'

function Quote-Arg([string]$value) {
    return '"' + $value + '"'
}

function Get-Median([double[]]$values) {
    $sorted = @($values | Sort-Object)
    if ($sorted.Count -eq 0) { return 0.0 }
    $mid = [int][math]::Floor($sorted.Count / 2)
    if ($sorted.Count % 2 -eq 1) { return [double]$sorted[$mid] }
    return ([double]$sorted[$mid - 1] + [double]$sorted[$mid]) / 2
}

function Get-DirBytes([string]$path) {
    if (-not (Test-Path -LiteralPath $path)) { return [int64]0 }
    $items = @(Get-ChildItem -LiteralPath $path -File)
    if ($items.Count -eq 0) { return [int64]0 }
    return [int64]($items | Measure-Object -Property Length -Sum).Sum
}

function Get-OutBytes([string]$path) {
    if (Test-Path -LiteralPath $path -PathType Leaf) { return [int64](Get-Item -LiteralPath $path).Length }
    return Get-DirBytes $path
}

function Invoke-Timed([string]$exe, [string[]]$argList) {
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    $watch = [System.Diagnostics.Stopwatch]::StartNew()
    try {
        & $exe @argList 2>$null | Out-Null
    } finally {
        $watch.Stop()
        $ErrorActionPreference = $previous
    }
    return [double]$watch.Elapsed.TotalSeconds
}

if (-not $SeaMaestro) {
    $SeaMaestro = Join-Path (Split-Path -Parent $PSScriptRoot) 'dist\SeaMaestro.exe'
}

if (-not $Magick) {
    $portable = @(Get-ChildItem -LiteralPath $PSScriptRoot -Directory -Filter 'ImageMagick-*' | Select-Object -First 1)
    if ($portable.Count -eq 1) { $Magick = Join-Path $portable[0].FullName 'magick.exe' }
}

if (-not (Test-Path -LiteralPath $SeaMaestro)) { throw "SeaMaestro.exe not found: $SeaMaestro" }
if (-not $Magick -or -not (Test-Path -LiteralPath $Magick)) { throw 'magick.exe not found: put the portable build into bench\ImageMagick-* or pass -Magick <path>' }

$InputDir = (Resolve-Path -LiteralPath $InputDir).Path
$SeaMaestro = (Resolve-Path -LiteralPath $SeaMaestro).Path
$Magick = (Resolve-Path -LiteralPath $Magick).Path

if (-not $OutRoot) { $OutRoot = Join-Path $PSScriptRoot 'out' }
New-Item -ItemType Directory -Force -Path $OutRoot | Out-Null
$OutRoot = (Resolve-Path -LiteralPath $OutRoot).Path

$files = @(Get-ChildItem -LiteralPath $InputDir -Filter $Pattern -File)
if ($files.Count -eq 0) { throw "no files matching $Pattern in $InputDir" }

$inputBytes = [int64]($files | Measure-Object -Property Length -Sum).Sum
$biggest = $files | Sort-Object -Property Length -Descending | Select-Object -First 1
$wildcard = Join-Path $InputDir $Pattern

Write-Host ('Corpus:      {0} files, {1:N1} MB' -f $files.Count, ($inputBytes / 1MB))
Write-Host ('Biggest:     {0} ({1:N2} MB)' -f $biggest.Name, ($biggest.Length / 1MB))
Write-Host ('SeaMaestro:  {0}' -f $SeaMaestro)
Write-Host ('ImageMagick: {0}' -f $Magick)
Write-Host ''

$results = New-Object System.Collections.ArrayList

$smTimes = @()
for ($i = 1; $i -le $Runs; $i++) {
    $out = Join-Path $OutRoot ('sm_batch_{0}' -f $i)
    New-Item -ItemType Directory -Force -Path $out | Out-Null
    $elapsed = Invoke-Timed $SeaMaestro @('--size', 'w800', '--format', 'webp', '--quality', '85', '--nopause', '--output', (Quote-Arg $out), (Quote-Arg $InputDir))
    $smTimes += $elapsed
    Write-Host ('SeaMaestro batch run {0}: {1:N2} s' -f $i, $elapsed)
}
$smBatchMedian = Get-Median $smTimes
$smBytes = Get-DirBytes (Join-Path $OutRoot ('sm_batch_{0}' -f $Runs))
$null = $results.Add([pscustomobject]@{ Scenario = 'seamaestro_64_files'; Seconds = [math]::Round($smBatchMedian, 3); Runs = $Runs; OutputBytes = $smBytes })

$smSingleOut = Join-Path $OutRoot 'sm_single.webp'
$smSingle = Invoke-Timed $SeaMaestro @('--size', 'w800', '--format', 'webp', '--quality', '85', '--nopause', '--output', (Quote-Arg $smSingleOut), (Quote-Arg $biggest.FullName))
Write-Host ('SeaMaestro single: {0:N2} s' -f $smSingle)
$null = $results.Add([pscustomobject]@{ Scenario = 'seamaestro_single'; Seconds = [math]::Round($smSingle, 3); Runs = 1; OutputBytes = (Get-OutBytes $smSingleOut) })

$imTimes = @()
for ($i = 1; $i -le $Runs; $i++) {
    $out = Join-Path $OutRoot ('im_batch_{0}' -f $i)
    New-Item -ItemType Directory -Force -Path $out | Out-Null
    $elapsed = Invoke-Timed $Magick @('mogrify', '-path', (Quote-Arg $out), '-format', 'webp', '-resize', '800x', '-quality', '85', (Quote-Arg $wildcard))
    $imTimes += $elapsed
    Write-Host ('ImageMagick batch run {0}: {1:N2} s' -f $i, $elapsed)
}
$imBatchMedian = Get-Median $imTimes
$imBytes = Get-DirBytes (Join-Path $OutRoot ('im_batch_{0}' -f $Runs))
$null = $results.Add([pscustomobject]@{ Scenario = 'imagemagick_64_files'; Seconds = [math]::Round($imBatchMedian, 3); Runs = $Runs; OutputBytes = $imBytes })

$imSingleOut = Join-Path $OutRoot 'im_single.webp'
$imSingle = Invoke-Timed $Magick @((Quote-Arg $biggest.FullName), '-resize', '800x', '-quality', '85', (Quote-Arg $imSingleOut))
Write-Host ('ImageMagick single: {0:N2} s' -f $imSingle)
$null = $results.Add([pscustomobject]@{ Scenario = 'imagemagick_single'; Seconds = [math]::Round($imSingle, 3); Runs = 1; OutputBytes = (Get-OutBytes $imSingleOut) })

$imParOut = Join-Path $OutRoot 'im_parallel'
New-Item -ItemType Directory -Force -Path $imParOut | Out-Null
$running = New-Object System.Collections.ArrayList
$imParallel = (Measure-Command {
    $n = 0
    foreach ($file in $files) {
        while ($running.Count -ge $Workers) {
            for ($k = $running.Count - 1; $k -ge 0; $k--) {
                if ($running[$k].HasExited) { $running.RemoveAt($k) }
            }
            if ($running.Count -ge $Workers) { Start-Sleep -Milliseconds 20 }
        }
        $n++
        $outPath = Join-Path $imParOut ($file.BaseName + '.webp')
        $errPath = Join-Path $env:TEMP ('bench_im_err_{0}.txt' -f $n)
        $arguments = (Quote-Arg $file.FullName) + ' -resize 800x -quality 85 ' + (Quote-Arg $outPath)
        $null = $running.Add((Start-Process -FilePath $Magick -ArgumentList $arguments -PassThru -NoNewWindow -RedirectStandardError $errPath))
    }
    $running | Wait-Process
}).TotalSeconds
Write-Host ('ImageMagick {0} processes: {1:N2} s' -f $Workers, $imParallel)
$null = $results.Add([pscustomobject]@{ Scenario = ('imagemagick_{0}_processes' -f $Workers); Seconds = [math]::Round($imParallel, 3); Runs = 1; OutputBytes = (Get-DirBytes $imParOut) })

Write-Host ''
Write-Host ('SeaMaestro 64 files: {0:N2} s (runs {1})' -f $smBatchMedian, (($smTimes | ForEach-Object { '{0:N2}' -f $_ }) -join ', '))
Write-Host ('ImageMagick 64 files: {0:N2} s (runs {1})' -f $imBatchMedian, (($imTimes | ForEach-Object { '{0:N2}' -f $_ }) -join ', '))
Write-Host ('Speedup: {0:N2}x vs sequential, {1:N2}x vs {2} processes' -f ($imBatchMedian / $smBatchMedian), ($imParallel / $smBatchMedian), $Workers)
Write-Host ('Output size: SeaMaestro {0:N1} MB, ImageMagick {1:N1} MB' -f ($smBytes / 1MB), ($imBytes / 1MB))
Write-Host ''

$results | Format-Table -AutoSize | Out-String | Write-Host
$csv = Join-Path $OutRoot 'results.csv'
$results | Export-Csv -LiteralPath $csv -NoTypeInformation -Encoding UTF8
Write-Host ('Saved: {0}' -f $csv)

