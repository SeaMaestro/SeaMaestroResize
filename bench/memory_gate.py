"""Windows batch memory regression. Use ten distinct large, opaque JPEGs.

Keep the reference and candidate separate. Test all requested operations
against complete auto-budget output. Under the deliberate 400 MiB stress,
also compare incomplete scans with separate executions of individual files.
"""
import argparse
import ctypes as ct
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import threading
import time

from PIL import Image


CASES = {
    'sharp': '--sharpen',
    'scan-sharp': '--scan --sharpen',
    'crop': '--crop',
    'scan': '--scan',
    'crop-scan': '--crop --scan --size 1500',
    'combined': '--crop --scan --sharpen',
    'svg': '--format pdf',
}
BUDGETS = (1024, 2048, 1060, 1280, 400, None)


def sha(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def check(ok, message):
    if not ok:
        raise ValueError(message)


def pdf_hash(path):
    b = path.read_bytes()
    m = re.search(rb'\ntrailer\n<< /Size \d+ /Root 1 0 R /ID \[<([0-9a-f]{32})> '
                  rb'<([0-9a-f]{32})>\] >>\nstartxref\n\d+\n%%EOF\n\Z', b)
    check(m and m[1] == m[2] and b.count(b'/Subtype /Image') == 1, 'Invalid PDF or absent photograph')
    return hashlib.sha256(b[:m.start(1)] + b[m.end(1):m.start(2)] + b[m.end(2):]).hexdigest()


def fixtures(folder, dest):
    files = sorted(p for p in folder.iterdir() if p.suffix.lower() in ('.jpg', '.jpeg'))
    check(len(files) == 10 and len({sha(p) for p in files}) == 10, 'Expected ten different JPEGs')
    dest.mkdir()
    for index, path in enumerate(files):
        with Image.open(path) as im:
            check(im.mode == 'RGB' and 25_000_000 <= im.width * im.height <= 27_000_000,
                  'Use RGB JPEGs around 26 MP for the 256 MiB one-file boundary')
        shutil.copyfile(path, dest / f'{index:02}.jpg')
        (dest / f'{index:02}.svg').write_text(
            '<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" '
            'width="480" height="640"><image xlink:href="00.jpg" width="480" height="640"/>'
            f'<rect fill="orange" width="{10+index}" height="10"/></svg>', encoding='utf8')
    return {p.name: sha(p) for p in dest.iterdir()}


def execute(app, inputs, case, mb, work):
    work.mkdir()
    dest = work / 'out'
    dest.mkdir()
    env = os.environ.copy()
    env.pop('SEAMAESTRO_RAM_MB', None)
    if mb:
        env['SEAMAESTRO_RAM_MB'] = str(mb)
    options = ['--nocut', '--nopause', '--lang', 'en', *CASES[case].split()]
    cmd = [app, *inputs, *options, '--output', str(dest) + os.sep]
    log = work / 'console.txt'
    start = time.perf_counter()
    # PROCESS_MEMORY_COUNTERS, including the peak since process creation.
    class Memory(ct.Structure):
        _fields_ = [('cb', ct.c_uint32), ('faults', ct.c_uint32), ('peak', ct.c_size_t),
                    ('other', ct.c_size_t * 7)]

    read = ct.WinDLL('psapi').GetProcessMemoryInfo
    read.argtypes = [ct.c_void_p, ct.POINTER(Memory), ct.c_uint32]
    info = Memory()
    info.cb = ct.sizeof(info)
    with subprocess.Popen(cmd, cwd=work, env=env, stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as proc:
        result = []
        reader = threading.Thread(target=lambda: result.append(proc.communicate()[0]))
        reader.start()
        peak = 0
        while reader.is_alive():
            if read(int(proc._handle), ct.byref(info), info.cb):
                peak = max(peak, info.peak)
            if time.perf_counter() - start > 240:
                proc.kill()
                reader.join()
                raise RuntimeError(f'Timeout in {work.name}')
            reader.join(.015)
        check(peak and result, 'No working set reading')
        raw = result[0]
    elapsed = time.perf_counter() - start
    text = raw.decode('utf8').replace(str(work.parent), '<run>')
    log.write_text(text, encoding='utf8')
    hashes = {}
    for f in dest.rglob('*'):
        if not f.is_file():
            continue
        key = f.name[:2]
        check(key not in hashes, 'Duplicate output')
        if case == 'svg':
            check(f.suffix.lower() == '.pdf', 'Unexpected PDF extension')
            hashes[key] = pdf_hash(f)
        else:
            check(f.suffix.lower() == '.jpg', 'Unexpected photo extension')
            with Image.open(f) as im:
                im.load()
            hashes[key] = sha(f)
    row = dict(run=work.name, args=options, inputs=[p.name for p in inputs], ram_mb=mb,
               seconds=round(elapsed, 3), peak_ws_mib=round(peak / 2**20, 2),
               exit=proc.returncode, outputs=hashes)
    (work / 'data.json').write_text(json.dumps(row, indent=2), encoding='utf8')
    print(work.name, 'exit', row['exit'], 'outputs', len(hashes), 's', row['seconds'],
          'MiB', row['peak_ws_mib'], flush=True)
    return row, text


def compare(row, text, expected, partial):
    check(row['exit'] == int(bool(partial)), 'Unexpected exit code')
    check(row['outputs'] == expected, 'Missing or changed images')
    check('Crop skipped' not in text, 'An entire frame was kept under contention')
    check('MAYDAY!' not in text, 'Failure in the batch')
    reason = 'Scan skipped colour noise reduction'
    check(text.count(reason) == 2 * len(partial), 'Wrong number of skipped filters')
    check(text.count('🌊 Skipped one manoeuvre') == 2 * len(partial), 'Missing nautical warning')
    check(('Incomplete operations' in text) == bool(partial), 'Unexpected partial summary')
    if partial:
        check(f'Incomplete operations · {len(partial)}' in text, 'Missing partial count')
        for key in partial:
            message = f'{key}.jpg — {reason}'
            first, last = text.split('Incomplete operations', 1)
            check(first.count(message) == last.count(message) == 1, 'Missing file detail')


def run(args):
    root = args.output.resolve()
    root.mkdir(parents=True)
    source = root / 'inputs'
    manifest = fixtures(args.photos, source)
    exe, base = args.exe.resolve(), args.reference.resolve()
    control = dict(candidate=sha(exe), reference=sha(base), sources=manifest)
    (root / 'inputs.json').write_text(json.dumps(control, indent=2), encoding='utf8')
    for case in CASES:
        if case not in args.cases:
            continue
        inputs = sorted(source.glob('*.svg' if case == 'svg' else '*.jpg'))
        ref, log = execute(base, inputs, case, None, root / f'{case}-reference')
        expected = ref['outputs']
        check(set(expected) == {p.stem for p in inputs}, 'Incomplete reference')
        compare(ref, log, expected, set())
        for mb in BUDGETS:
            label = mb or 'auto'
            partial = set()
            goal = expected.copy()
            # A 26 MP RGB8 denoise operation alone exceeds the 256 MiB floor.
            # Compare each constrained result with the same effective budget.
            if mb == 400 and '--scan' in CASES[case]:
                for file in inputs:
                    key = file.stem
                    row, text = execute(exe, [file], case, mb, root / f'{case}-{mb}-single-{key}')
                    check(set(row['outputs']) == {key}, 'Missing individual output')
                    if row['exit'] == 1:
                        check('Scan skipped' in text, 'Unexpected single-file error')
                        goal[key] = row['outputs'][key]
                        partial.add(key)
                    compare(row, text, {key: goal[key]}, partial & {key})
                if '--crop' not in CASES[case]:
                    check(len(partial) == len(inputs), 'Expected the one-file memory limit')
            for trial in range(2 if mb in (1024, 2048) else 1):
                name = f'{case}-{label}-{trial+1}'
                row, text = execute(exe, inputs, case, mb, root / name)
                if mb == 400 and case == 'svg':
                    # One 26 MP JPEG requires more than the vector resource cap.
                    check(row['exit'] == 1 and not row['outputs'], 'Oversize SVG must be refused')
                    check(text.count('oversized SVG image resource') == len(inputs),
                          'Wrong SVG rejection reason')
                else:
                    compare(row, text, goal, partial)
    check(control['candidate'] == sha(exe) and control['reference'] == sha(base), 'Binary changed')
    check(manifest == {p.name: sha(p) for p in source.iterdir()}, 'Source changed')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('exe', type=Path)
    for option in ('reference', 'photos', 'output'):
        parser.add_argument('--' + option, type=Path, required=True)
    parser.add_argument('--cases', choices=list(CASES), nargs='+', default=list(CASES))
    run(parser.parse_args())
