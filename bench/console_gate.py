"""Exercise the real no-argument Windows console without touching another console.
Use an empty output directory. No file dialogs or user desktop input are needed.
"""
import ctypes as ct
from ctypes import wintypes as wt
import hashlib
import os
from pathlib import Path
import subprocess as sp
import sys
import time
from PIL import Image

ROOT = Path(__file__).resolve().parents[1]


def media_cases(send, src, files):
    """Exercise input overlap, three media groups, a full batch and explicit clips."""
    from PIL import ImageSequence
    movie = ROOT / "tests/fixtures/video/clock.mp4"
    (src / "long.mp4").write_bytes(movie.read_bytes())
    gif = src / "Парус.gif"
    a, b = [Image.new("RGB", (64, 48), c) for c in ("red", "blue")]
    a.save(gif, save_all=True, append_images=[b], duration=[100, 300], loop=0)
    files.update({p: hashlib.sha256(p.read_bytes()).digest() for p in src.iterdir()})

    def view(line):
        return send(line).rsplit("⚓", 1)[-1]

    def check(path, size, ms):
        with Image.open(path) as im:
            assert im.size == size, (path, im.size)
            delays = []
            for frame in ImageSequence.Iterator(im):
                frame.load()
                delays.append(frame.info["duration"])
            assert sum(delays) == ms, (path, sum(delays), ms)
            return delays

    Path("notes.txt").write_text("unsupported", "utf8")
    assert "Неподдерживаемый формат" in send("notes.txt")
    selection = '"Порт 1\\long.mp4""Порт 1\\0.png" "Порт 1\\"'
    mixed = send(selection)
    assert "Повторы учтены один раз" in mixed
    for item in ["Фото: 2 (PNG)", "Видео: 2 (MP4)", "Готовые анимации: 1 (GIF)", "Кадров: 2"]:
        assert item in mixed, (item, mixed)
    preview = view("5")
    assert "Кадров: 4" in preview and "1000 мс" in preview and "∞" in preview
    assert "Как в исходнике" in preview and "[4] Только фото" in preview
    assert "Кадров: 2" in view("4")
    assert "Кадров: 4" in view("-")
    assert "Видео: 2" in view("-")
    menu = view("2")
    assert "Фото" not in menu and "Папки:" not in menu and "Файлы:" not in menu
    assert "00:00:36.500" in menu and "10 кадров/с" in menu, menu
    assert "Введите номер или свои параметры из справки" in menu
    for label in ("[Enter] 2 GIF", "[1] 2 GIF", "Длинная сторона: 1280 px",
                  "[2] 2 WebP", "[3] 2 APNG", "[4] Выбрать фрагмент"):
        assert label in menu, menu
    assert set(src.iterdir()) == set(files)
    result = send("").rsplit("›", 2)[-2]
    assert "[4] Обработать другую группу" in result
    assert result.count("Вывод:") == result.count("Груз до:") == 1, result
    assert result.index("Плавание завершено") < result.index("Груз до:") < result.index("Вывод:") < result.index("Ещё один рейс?"), result
    assert "2 GIF" in result.partition("Плавание завершено")[2] and "Кадров:" in result, result
    assert "Ctrl+V" not in result and "[8]" not in result
    assert len(list(Path(".").rglob("*.gif"))) == 3
    check(next(Path(".").rglob("long.gif")), (160, 90), 35500)
    check(next(Path(".").rglob("movie.gif")), (320, 180), 1000)

    assert "Готовые анимации: 1" in view("4")
    clips = view("3")
    assert "1 WebP" in clips and "2 PNG" in clips and "2 JPEG" in clips, clips
    send("")
    result, = list(Path(".").rglob("*.webp"))
    assert check(result, (64, 48), 400) == [100, 300]
    send("4")
    send("5")
    send("")
    album, = [p for p in Path(".").rglob("*.gif") if p.name not in ("long.gif", "movie.gif", gif.name)]
    assert check(album, (240, 160), 2400) == [1000, 1000, 100, 300]
    assert "1 GIF" in view('"Порт 1\\long.mp4"')
    assert "Введите all" in send("4", ">")
    assert "1 GIF" in view("-")
    send("4", ">")
    send("10", ">")
    guide = send("?", ">")
    assert "800x600" in guide and "fps15" in guide and "--size" not in guide
    assert "1 GIF" in view("-")
    send("4", ">")
    send("10", ">")
    assert "00:00:10.000 → 00:00:16.000" in view("6")
    report = send("3").rsplit("›", 2)[-2]
    assert "1 APNG" in report and "Вывод:" in report and "Плавание завершено" in report
    assert "Груз до:" not in report and "Исходный файл" in report, report
    clip, = [p for p in src.glob("*.png") if p not in files]
    check(clip, (160, 90), 6000)
    assert "Целиком" in view('"Порт 1\\movie.mp4"')
    send("1")
    check(next(p for p in src.glob("*.gif") if p != gif),
          (1280, 720), 1000)

    # Two existing clips from one folder must not silently become one album.
    other = src / "Волна.png"
    b.save(other, save_all=True, append_images=[a], duration=[200, 400], loop=0)
    files[other] = hashlib.sha256(other.read_bytes()).digest()
    both = '"Порт 1\\Парус.gif" "Порт 1\\Волна.png"'
    for option, ext in [("1", "gif"), ("2", "png"), ("3", "png"), ("4", "jpg")]:
        before = set(Path(".").rglob("*." + ext))
        group = view(both)
        assert "Готовые анимации: 2" in group and "Кадров: 4" in group, group
        assert "2 GIF" in group and "2 APNG" in group and "4 PNG" in group and "4 JPEG" in group
        send(option)
        outputs = set(Path(".").rglob("*." + ext)) - before
        if option in ("1", "2"):
            assert len(outputs) == 2, outputs
            for path in outputs:
                size = (1280, 960) if option == "1" else (64, 48)
                expected = [100, 300] if "Парус" in path.name else [200, 400]
                assert check(path, size, sum(expected)) == expected
        else:
            assert len(outputs) == 4, outputs
            for path in outputs:
                with Image.open(path) as frame:
                    assert frame.size == (64, 48) and getattr(frame, "n_frames", 1) == 1

    # Reset a requested interval explicitly, including after a corrected typo.
    view('"Порт 1\\long.mp4"')
    send("4", ">")
    send("wrong", ">")
    send("12", ">")
    assert "00:00:12.000" in view("all")
    send("4", ">")
    assert "Целиком" in view("all")
    send("2")
    check(next(src.glob("long*.webp")), (160, 90), 35500)


def folder_cases(mode, send, files, kernel):
    """Use only private fixtures. Deny sharing by handle, never change ACLs."""
    root = Path("Mix")
    a, b = root / "A", root / "B"
    for folder in [a, b]:
        folder.mkdir(parents=True)
        Image.new("RGB", (64, 48), "red").save(folder / "a.png")
        Image.new("RGB", (64, 48), "blue").save(folder / "b.jpg")
    (a / "movie.mp4").write_bytes((ROOT / "tests/fixtures/video/chart.mp4").read_bytes())

    def view(s):
        # Ignore messages from the preceding prompt, including old errors.
        current = send(s).rsplit("›", 2)[-2]
        print(current.strip().replace(str(Path.cwd()), "<test>"), flush=True)
        return current

    def remember():
        files.update({p: hashlib.sha256(p.read_bytes()).digest()
                      for p in root.rglob("*") if p.is_file()})

    if mode == "blocked":
        remember()
        kernel.CreateFileW.argtypes = (wt.LPCWSTR, wt.DWORD, wt.DWORD, wt.LPVOID,
                                       wt.DWORD, wt.DWORD, wt.HANDLE)
        kernel.CreateFileW.restype = wt.HANDLE
        for target in [a / "a.png", b]:
            is_dir = target.is_dir()
            handle = kernel.CreateFileW(str(target), 1 if is_dir else 0x80000000, 0, None,
                                        3, 0x02000000 if is_dir else 0, None)
            assert handle != wt.HANDLE(-1).value, ct.get_last_error()
            try:
                if is_dir:
                    top = view('"Mix\\A" "Mix\\B"')
                    assert "Нет доступа" in top and "[1] Выбрать файлы…" in top and "[2] Выбрать папки…" in top
                batch = view("Mix")
                assert str(target) in batch and "Видео: 1" in batch, batch
                if not is_dir:
                    assert "Фото: 3" in batch
                    view("-")
                    continue
                assert "Фото: 2" in batch
                view("1")
                for option in ["5", "nocut merge", "nocut gif"]:
                    assert "Обход папки неполный" in view(option)
                    assert not list(Path(".").rglob("*.pdf")) and not list(Path(".").rglob("*.gif"))
                view("nocut webp")
                assert len(list(Path(".").rglob("*.webp"))) == 2
            finally:
                assert kernel.CloseHandle(wt.HANDLE(handle))
        whole = view("Mix")
        assert "Фото: 4" in whole and "Обход папки неполный" not in whole
        view("-")
        return

    broken = a / "broken.gif"
    broken.write_bytes(b"GIF89a\x01\x00\x01\x00\x80\x00\x00")
    remember()
    if mode == "albums":
        # A broken sibling must not change the number of frames or timing in B.
        for folder in (a, b):
            clip = folder / "wave.gif"
            red = Image.new("RGB", (64, 48), "green")
            blue = Image.new("RGB", (64, 48), "orange")
            red.save(clip, save_all=True, append_images=[blue], duration=[120, 180], loop=0)
            files[clip] = hashlib.sha256(clip.read_bytes()).digest()
        view("Mix\\A")
        view("1")
        for cmd in ("5", "nocut gif"):
            assert "Неполные папки" in view(cmd)
        view("-")
        view("-")
        batch = view('Mix "Mix\\A\\broken.gif"')
        assert "Готовые анимации: 2" in batch and "Кадров: 4" in batch
        full = view("5")
        assert "Фото: 2 → 1 GIF" in full and "Кадров: 4" in full and "Неполные папки" in full
        assert "Кадров: 2" in view("4")
        assert "Кадров: 4" in view("-")
        view("")
        gif, = [p for p in Path(".").rglob("*.gif") if p not in files]
        assert gif.name == "B.gif", gif
        from PIL import ImageSequence
        with Image.open(gif) as im:
            assert [frame.info["duration"] for frame in ImageSequence.Iterator(im)] == [1000, 1000, 120, 180]
        view("4")
        view("3")
        view("")
        outputs = list(Path(".").rglob("*.webp"))
        assert len(outputs) == 2, outputs
        for file in outputs:
            with Image.open(file) as im:
                assert im.n_frames == 2
        return

    if mode == "independent":
        missing = view('"Mix" "DoesNotExist"')
        unreadable = view(str(broken))
        assert "Нет доступа" in missing and "DoesNotExist" in missing
        for prompt in (missing, unreadable):
            assert "⚠" in prompt and "[1] Выбрать файлы…" in prompt and "[2] Выбрать папки…" in prompt
        assert "Видео: 1" in view("Mix")
        view("-")
        tiny = a / "short.gif"
        tiny.write_bytes(b"GIF89a")
        files[tiny] = hashlib.sha256(tiny.read_bytes()).digest()
        batch = view('Mix "Mix\\A\\short.gif"')
        diagnostics = batch.partition("\n")[2]
        assert diagnostics.count("short.gif") == 1 and "Фото: 4" in batch, batch
        assert "Видео: 1" in batch and "broken.gif" in batch
        assert "1 GIF" in view("2")
        view("")
        gif, = [p for p in Path(".").rglob("*.gif") if p not in files]
        with Image.open(gif) as im:
            assert im.n_frames > 1 and im.size == (320, 180)
        return

    batch = view('Mix "Mix\\A\\broken.gif"')
    assert "Фото: 4" in batch and "Видео: 1" in batch and "broken.gif" in batch
    view("1")
    view("nocut webp")
    outputs = list(Path(".").rglob("*.webp"))
    assert len(outputs) == 4
    for path in outputs:
        with Image.open(path) as im:
            im.load()
            assert im.size == (64, 48)
    assert "Фото: 4" in view("4")
    view("1")
    view("nocut merge")
    pdfs = list(Path(".").rglob("*.pdf"))
    assert len(pdfs) == 2 and all(p.read_bytes().startswith(b"%PDF-") for p in pdfs)
    partial, = [p for p in pdfs if "INCOMPLETE" in p.name]
    assert "_A_" in partial.name and "2-of-3" in partial.name, pdfs
    view("4")
    view("1")
    album = view("5")
    assert "→ 1 GIF" in album and "Кадров: 2" in album and "Неполные папки" in album, album
    view("")
    gif, = [p for p in Path(".").rglob("*.gif") if p not in files]
    assert gif.name == "B.gif", gif
    with Image.open(gif) as im:
        assert im.n_frames == 2


def quick_start(screen):
    # The prompt repeats after the frame. Check the table and the live
    # navigation separately so the menu cannot satisfy a help assertion.
    _, opening, body = screen.rpartition("╔")
    help_table, closing, menu = body.partition("╝")
    assert opening and closing and "БЫСТРЫЙ СТАРТ" in help_table
    assert "[3] Вставить всё из Проводника (Ctrl+C → 3 → Enter)" in menu
    for removed in ("[3]", "Ctrl+C", "Ctrl+V", "[+]", "Разделяйте коды", "[?]", "[-]", "[L]", "Действие, указанное рядом"):
        assert removed not in help_table, removed
    for key in ("[L] Language", "[?] Справка", "[Enter] Выход", "[3] Вставить всё"):
        assert key in menu, key
    assert "[+]" not in menu and "[7]" in help_table
    return help_table


def location_cases(send, src, files):
    """Verify automatic placement without opening a picker or reading the clipboard."""
    def view(line):
        chunk = send(line).rsplit("›", 2)[-2].partition("\n")[2]
        return chunk.replace("\n", "")

    def placement(menu, action):
        # Directory and its control belong after the actions and before Back.
        positions = [menu.index(label) for label in
                     ("Откуда:", "⚓", action, "Папка сохранения:", "[8]", "[-]", "[?]")]
        assert positions == sorted(positions), menu
        assert menu.count("[8]") == menu.count("Папка сохранения:") == 1, menu

    folder = str(src.resolve())
    root = str(src.resolve().parent)
    mixed = view(r'"Порт 1\0.png" "Порт 1"')
    placement(mixed, "[2]")
    assert "На борту 3 файла. С чего начнём, капитан?" in mixed, mixed
    assert f"Откуда: {folder}" in mixed and "Повторы учтены один раз" in mixed
    assert f"Папка сохранения: {root} · автоматически" in mixed, mixed
    assert "[8] Выбрать другую папку" in mixed and "[9]" not in mixed
    assert not Path("SeaMaestroResized").exists()
    help_text = view("?")
    assert "[8]" in help_text and "[9]" in help_text and "--output" not in help_text
    assert "Выбрать другую папку" in help_text and "Сохранять автоматически" in help_text
    for choice, last in [("1", "[6]"), ("5", "[3]"), ("-", "[6]"), ("6", "[6]"), ("-", "[2]")]:
        menu = view(choice)
        if last == "[2]":
            placement(menu, last)
            assert f"Папка сохранения: {root} · автоматически" in menu, menu
        else:
            assert last in menu and menu.index(last) < menu.index("[-]") < menu.index("[?]"), menu
            assert not any(x in menu for x in ("[8]", "[9]", "Папка сохранения:", "Откуда:")), menu
        assert "[9]" not in menu, menu
    assert not Path("SeaMaestroResized").exists()
    view("-")
    single = view(r'"Порт 1\0.png"')
    placement(single, "[3]")
    assert "[+]" not in single and "Вставить весь набор" not in single
    # An obsolete action must never start a conversion or replace this source.
    retry = view("+")
    assert "Неизвестный параметр" in retry and "«+»" in retry, retry
    assert f"Откуда: {src.resolve() / '0.png'}" in retry and "[+]" not in retry
    assert "[+]" not in mixed
    assert f"Откуда: {src.resolve() / '0.png'}" in single
    assert f"Папка сохранения: {folder} · автоматически" in single, single
    view("-")
    occupied = Path("SeaMaestroResized")
    occupied.mkdir()
    marker = occupied / "original.txt"
    marker.write_bytes(b"keep")
    files[marker] = hashlib.sha256(marker.read_bytes()).digest()
    view("Порт 1")
    view("1")
    report = view("nocut webp")
    a, b = sorted(Path(".").rglob("*.webp"))
    assert a.parent == b.parent and a.parent != occupied
    assert report.count("Вывод:") == 1, report
    assert str(a.parent.resolve()) in report.partition("Плавание завершено")[2], report
    assert list(occupied.iterdir()) == [marker]
    for item in (a, b):
        with Image.open(item) as im:
            im.load()
            assert im.format == "WEBP" and im.size == (240, 160)
    print("Automatic folder, menu navigation, overlap, help, collision", a.parent)


def child(exe, mode):
    k = ct.WinDLL("kernel32", use_last_error=True)
    ids = (wt.DWORD * 6)()

    def console():
        n = k.GetConsoleProcessList(ids, len(ids))
        assert 0 < n < len(ids)
        return set(ids[:n])

    assert console() == {os.getpid()}

    class Coord(ct.Structure):
        _fields_ = [("x", ct.c_short), ("y", ct.c_short)]

    class Info(ct.Structure):
        _fields_ = [("size", Coord), ("cursor", Coord), ("attr", wt.WORD),
                    ("window", ct.c_short * 4), ("maximum", Coord)]

    class Key(ct.Structure):
        _fields_ = [("event", wt.WORD), ("down", wt.BOOL), ("count", wt.WORD),
                    ("vk", wt.WORD), ("scan", wt.WORD), ("char", wt.WCHAR), ("state", wt.DWORD)]

    k.GetStdHandle.restype = wt.HANDLE
    out = wt.HANDLE(k.GetStdHandle(-12))
    inp = wt.HANDLE(k.GetStdHandle(-10))
    assert ct.sizeof(Key) == 20

    def output_mode():
        value = wt.DWORD()
        assert k.GetConsoleMode(out, ct.byref(value))
        return value.value

    initial_mode = output_mode()

    def screen():
        inf = Info()
        assert k.GetConsoleScreenBufferInfo(out, ct.byref(inf))
        width = inf.size.x
        y = max(0, inf.cursor.y - 350)
        lines = []
        for row in range(y,inf.cursor.y+1):
            buf = ct.create_unicode_buffer(width+1)
            got = wt.DWORD()
            assert k.ReadConsoleOutputCharacterW(out, buf, width, Coord(0, row), ct.byref(got))
            lines.append(buf.value.rstrip())
        # A blank row following Enter can push the previous prompt up an
        # entire line in the scrollback window. Only match the live cursor row.
        return "\n".join(lines)

    def ink(label, plain):
        """Inspect actual console attributes, including the characters after the link."""
        info = Info()
        assert k.GetConsoleScreenBufferInfo(out, ct.byref(info))
        width = info.size.x
        got = wt.DWORD()
        for row in range(info.cursor.y, max(-1, info.cursor.y-36), -1):
            buf = ct.create_unicode_buffer(width+1)
            assert k.ReadConsoleOutputCharacterW(out, buf, width, Coord(0,row), ct.byref(got))
            i = buf.value.rfind(label)
            if i < 0:
                continue
            col = len(buf.value[:i].encode("utf-16-le")) // 2
            attrs = (wt.WORD * len(label))()
            assert k.ReadConsoleOutputAttribute(out, attrs, len(label), Coord(col,row), ct.byref(got))
            colors = {a & 15 for a in attrs}
            normal = info.attr & 15
            print(label, "foreground", colors, "prompt", normal, flush=True)
            assert normal != 10 and colors == {normal if plain else 10}, (label, colors, normal)
            return
        raise AssertionError(label)

    def wait_for(expected, old=""):
        until = time.monotonic() + (180 if mode == "engine" else 55)
        while p.poll() is None and time.monotonic() < until:
            text = screen()
            if text != old and text.endswith(expected):
                return text
            time.sleep(.065)
        raise RuntimeError((p.poll(), expected, screen()[-460:]))

    def send(s, prompt="›"):
        assert console() == {os.getpid(), p.pid}
        old = screen()
        print("input", repr(s), flush=True)
        pairs = [Key(1, d, 1, 13 if ch == "\r" else 0xe7, 0, ch, 0)
                 for ch in s + "\r" for d in (1, 0)]
        data = (Key * len(pairs))(*pairs)
        written = wt.DWORD()
        assert k.WriteConsoleInputW(inp, data, len(data), ct.byref(written))
        assert written.value == len(data)
        if prompt:
            return wait_for(prompt, old)

    src = Path("Порт 1")
    src.mkdir()
    for i, color in enumerate(["orange", "royalblue"]):
        Image.new("RGB", (240, 160), color).save(src / f"{i}.png")
    (src/"movie.mp4").write_bytes((ROOT/"tests/fixtures/video/chart.mp4").read_bytes())
    files = {f: hashlib.sha256(f.read_bytes()).digest() for f in src.iterdir()}
    env = dict(os.environ, SEAMAESTRO_RUNTIME_DIR=str(Path("runtime").resolve()))
    # Language changes must never write the tester's actual preferences.
    env["LOCALAPPDATA"] = str(Path("profile").resolve())
    if mode == "language":
        assert exe.stem in ("SeaMaestro", "SeaMaestroCut")
        Path("profile").mkdir()
    if mode in ("color", "plain", "dumb"):
        env.pop("NO_COLOR", None)
        env["TERM"] = "xterm-256color"
    if mode == "plain":
        env["NO_COLOR"] = "1"
    if mode == "dumb":
        env["TERM"] = "dumb"
    with sp.Popen([exe], env=env) as p:
        try:
            first = wait_for("›")
            assert "[?]" in first and "[1]" in first and "[2]" in first
            if mode in ("color", "plain", "dumb"):
                plain = mode != "color"
                ink("[?] Справка", plain)
                send("?")
                ink("ПРИМЕРЫ", plain)
                ink("[?] Справка", plain)
                send("Порт 1")
                ink("[?] Справка", plain)
                send("1")
                ink("справки", plain)
                ink("[?] Справка", plain)
                send("5")
                ink("справки", plain)
                ink("[?] Справка", plain)
                send("-")
                send("6")
                ink("справки", plain)
                send("4", ">")
                ink("[?] Справка", plain)
                send("-")
                send("-")
                send("-")
            elif mode in ("folders", "blocked", "albums", "independent"):
                folder_cases(mode, send, files, k)
            elif mode == "language":
                def view(line):
                    return send(line).rsplit("›", 2)[-2]
                def cli(*args):
                    r = sp.run([exe, *args, "--help"], env=env, capture_output=True, timeout=35, check=True)
                    return r.stdout.decode("utf8")
                pref = Path("profile/SeaMaestro/language.txt")
                assert "[L] Language" in first and "[L] Language /" not in first
                options = view("l")
                for name in ("English", "Русский", "Українська", "Deutsch", "Español", "Français", "Ελληνικά", "Filipino"):
                    assert name in options, name
                assert "[8]" in view("9") and "[8]" in view("?")
                assert "[L] Language" in view("") and not pref.exists()
                for code in ("de", "es", "fr", "el", "fil", "en"):
                    view("L")
                    assert "[L] Language" in view(code)
                    assert pref.read_bytes() == code.encode("ascii")
                    assert cli() == cli("--lang", code)
                    assert "fps15" in view("?")
                view("L")
                assert "Капитан, что берём" in view("2")
                assert pref.read_bytes() == b"ru"
                assert "БЫСТРЫЙ СТАРТ" in cli() and "--output PATH" in cli()
                assert "БЫСТРЫЙ СТАРТ" not in cli("--lang", "fr")
                assert pref.read_bytes() == b"ru"
                # Test editor endings on a fresh process, including the longest
                # language code and a ninth byte after a valid-looking prefix.
                for data, expected in ((b"ru\r\n", "ru"), (b"\xef\xbb\xbffil\r\n", "fil"),
                                       (b"ru      x", "en"), (b"ru\xff", "en")):
                    pref.write_bytes(data)
                    assert cli() == cli("--lang", expected)
                    assert pref.read_bytes() == data
                pref.write_bytes(b"ru")
                guide = view("?")
                Path("guide.txt").write_text(guide, encoding="utf8")
                assert "Пункт [5]" in guide and "SeaMaestroCut" in guide
                assert "Слайд-шоу · 1 GIF на папку" in guide
                assert "Разобрать на кадры → PNG" in guide
                quick_start(guide)
                rows = [" ".join(line.strip(" ║").split()) for line in guide.splitlines()]
                assert rows.count("ДОКУМЕНТЫ") == 1 and rows.count("Документы PDF") == 1
                example = "nocut " if "Cut" in exe.name else ""
                assert rows.count(f"Документы {example}scan crop merge → PDF") == 1
                assert "ВИДЕО → АНИМАЦИЯ" in guide and "--" not in guide
                assert "HDR" in guide and "MP4" in guide and "H.264" in guide
                for fmt in ("webp", "png"):
                    pair = '"Порт 1\\0.png" "Порт 1\\1.png"'
                    view(pair)
                    view("5")
                    assert "⚠" in view("animate " + fmt)
                    assert "[5]" in view("-")
                    before = set(Path(".").rglob("*." + fmt))
                    result = view("animate " + fmt)
                    assert "Плавание завершено" in result, result
                    output, = set(Path(".").rglob("*." + fmt)) - before
                    with Image.open(output) as im:
                        assert im.n_frames == 2 and im.size == (240, 160)
                view("L")
                assert "Ще один рейс?" in view("uk")
                assert pref.read_bytes() == b"uk" and "ПАРАМЕТРИ" in cli()
                send("", None)
                assert p.wait(timeout=10) == 0
                p = sp.Popen([exe], env=env)
                assert "Капітане, що беремо" in wait_for("›").rsplit("›", 2)[-2]
                assert "ПАРАМЕТРИ" in view("?")
                # A file in place of the preferences directory simulates a write failure.
                pref.parent.rename("original-profile")
                pref.parent.write_bytes(b"occupied")
                view("L")
                assert "Не удалось сохранить язык" in view("ru")
                assert "БЫСТРЫЙ СТАРТ" in view("?")
                assert pref.parent.read_bytes() == b"occupied"
            elif mode == "location":
                intro = first.split("╝", 1)[1]
                assert intro.startswith("\n\n  ⚓ Капитан, что берём на борт?\n"), intro
                assert "\n\n  [1]" in intro and "\n\n  [Enter] Выход" in intro and "\n\n  Ваш выбор" in intro
                assert "Ctrl+C" in intro and "[3]" in intro and "3 → Enter" in intro
                assert ".lnk" not in intro
                guide = send("?")
                quick_start(guide)
                assert guide.count(".lnk") == 1
                assert "[L] Language" in intro and "[3]" in intro and "[7]" in guide
                assert "[+]" not in guide and "[+]" not in intro
                assert exe.name in guide and "⚠" in guide
                r = sp.run([exe, "--help"], env=env, capture_output=True, check=True, timeout=30)
                manual = r.stdout.decode("utf8")
                assert "--output PATH" in manual and "--size 800" in manual
                assert "_video_1280_fps15.exe" in manual and "[8]" not in manual
                assert manual.count(".lnk") == 1
                location_cases(send, src, files)
            elif mode == "media":
                media_cases(send, src, files)
            elif mode == "summary":
                assert "[Enter] Выход" in first
                assert "github.com/SeaMaestro" in first
                assert "Размер:" not in first and "Качество:" not in first and "Формат:" not in first
                for name in ("Море", "Пляж"):
                    Path(name).mkdir()
                    Image.new("RGB", (120, 80), "yellow").save(Path(name) / "test.png")
                for name in ("вход.jpg", "фото.jpeg", "кадр.png", "парус.webp"):
                    Image.new("RGB", (2500, 1250), "teal").save(name)
                batch = send("вход.jpg фото.jpeg кадр.png парус.webp").rsplit("⚓", 1)[-1]
                assert "вход.jpg" not in batch and "Фото: 4" in batch, batch
                for label in ("2 JPEG", "1 PNG", "1 WebP"):
                    assert label in batch, batch
                if "Cut" in exe.name:
                    assert "[7]" not in batch
                    for key in ("Enter", "1", "2", "4"):
                        assert "оригинальный размер" in batch.split(f"[{key}]")[-1].splitlines()[0], batch
                    assert "оригинальный размер" not in batch.split("[3]")[-1].splitlines()[0]
                else:
                    assert "[3] AVIF (Q85) · оригинальный размер" in batch, batch
                send("-")
                group = send("Море Пляж").rsplit("›", 2)[-2].partition("\n")[2]
                assert "Папки: 2" in group and "Фото: 2" in group and "Море" not in group, group
                send("-")
                one = send("Море").rsplit("›", 2)[-2].partition("\n")[2]
                assert "Море" in one and "Фото: 1" in one
                send("-")
                entry = send("вход.jpg").rsplit("›", 2)[-2].partition("\n")[2]
                assert "вход.jpg" in entry and "Как в шапке" not in entry
                if "Cut" in exe.name:
                    assert "оригинальный размер" in entry.split("[Enter]")[-1].splitlines()[0]
                    assert "Удалить фон → PNG" in entry.split("[Enter]")[-1].splitlines()[0]
                    assert "Обрезать пустые поля → PNG" in entry
                    assert "nocut scan crop merge" in send("?")
                    send("4")
                    targets = list(Path(".").glob("вход_*.jpg"))
                else:
                    assert "оригинальный размер" in entry.split("[Enter]")[-1].splitlines()[0]
                    assert "[7] Параметры из имени EXE" in entry
                    assert "2000" in entry.split("[7]")[-1].splitlines()[0]
                    assert "оригинальный размер" in entry.split("[1]")[-1].splitlines()[0]
                    assert "[3] AVIF (Q85) · оригинальный размер" in entry
                    send("1")
                    targets = list(Path(".").glob("вход*.webp"))
                assert len(targets) == 1, targets
                with Image.open(targets[0]) as im:
                    assert im.size == (2500, 1250)
                after = screen().rsplit("╔", 1)[-1]
                assert "оригинальный размер" in after and "2000 px" not in after, after
                assert "[Enter] Выход" in after
                for n, token in enumerate(("800 WEBP", "800_wEbP", "800-webp", "800WEBP")):
                    send("кадр.png")
                    old = set(Path(".").glob("кадр*.webp"))
                    result = send(token + (" nocut" if "Cut" in exe.name else ""))
                    output, = set(Path(".").glob("кадр*.webp")) - old
                    with Image.open(output) as im:
                        assert im.size == (800, 400) and im.format == "WEBP"
                    assert "800 px" in result.rsplit("╔", 1)[-1]
                if "Cut" not in exe.name:
                    for token, expected in (("2000 webp", "WEBP"), ("7", "JPEG"), ("", "JPEG")):
                        entry = send("вход.jpg").rsplit("›", 2)[-2].partition("\n")[2]
                        assert "оригинальный размер" in entry.split("[Enter]")[-1].splitlines()[0]
                        assert "[7] Параметры из имени EXE" in entry
                        assert "2000" in entry.split("[7]")[-1].splitlines()[0]
                        old = set(Path(".").glob("вход*"))
                        result = send(token)
                        output, = set(Path(".").glob("вход*")) - old
                        with Image.open(output) as im:
                            assert im.format == expected
                            assert im.size == ((2000, 1000) if token else (2500, 1250))
                        assert ("2000 px" in result.rsplit("╔", 1)[-1]) == bool(token)
            elif mode == "preset":
                for i in (0, 1):
                    menu = send(f'"Порт 1\\{i}.png"')
                    label = menu.rsplit("[Enter]",1)[-1].splitlines()[0]
                    assert "JPEG" in label and "оригинальный размер" in label, label
                    named = menu.rsplit("[7]", 1)[-1].splitlines()[0]
                    assert "WEBP" in named.upper() and "90" in named, named
                    send("png nocut" if i == 0 else "7")
                send('"Порт 1\\1.png"')
                send("")
                jpg, = src.glob("*.jpg")
                with Image.open(jpg) as im:
                    assert im.size == (240, 160) and im.format == "JPEG"
                webps = list(Path(".").rglob("*.webp"))
                assert len(webps) == 1
                with Image.open(webps[0]) as im:
                    assert im.size == (90,60)
            elif mode == "engine":
                for i in (0, 1):
                    send(f'"Порт 1\\{i}.png"')
                    result = send("epcpu png")
                    assert "BEN2" in result or "CPU" in result
                outputs = [f for f in src.glob("*.png") if f not in files]
                assert len(outputs) == 2, outputs
                for f in outputs:
                    with Image.open(f) as im:
                        assert im.size == (240,160)
                        assert "A" in im.getbands() or "transparency" in im.info
                        assert im.convert("RGBA").getchannel("A").getextrema()[0] < 255
                assert result.count("Engine ready: CPU") == 1, "expected one CPU warm-up"
                assert result.count("Separating subject from background") >= 2
            else:
                mixed = send('"Порт 1"').rsplit("⚓", 1)[-1]
                assert "[1]" in mixed and "[2]" in mixed and "MP4" in mixed and "PNG" in mixed
                menu = send("1")
                assert "[6]" in menu and "[7]" not in menu
                original = "оригинальный размер" if "_ru" in exe.stem else "original size"
                assert original in menu.rsplit("[Enter]", 1)[-1].splitlines()[0], menu
                if "Cut" not in exe.name:
                    assert f"[3] AVIF (Q85) · {original}" in menu
                    assert "[3] AVIF (Q85)" in menu and "[4] Merge" in menu and "[5]" in menu
                text = send("800 wepb")
                assert "«wepb»" in text
                assert set(src.rglob("*.*")) == set(files) and not list(src.parent.glob("SeaMaestroResized*"))
                if "_ru" in exe.stem:
                    assert "Неизвестный параметр «wepb»" in text
                    assert "Введите номер или свои параметры из справки" in text
                    assert "Возможно" not in text
                text = send("?")
                assert 0 <= text.rfind("800x600") < text.rfind("[6]") and "--size" not in text
                assert "«wepb»" in text and ("800 webp" in text or "1024 webp" in text)
                assert "1280" in send("6").split("[Enter]")[-1]
                mixed = send("-").rsplit("⚓", 1)[-1]
                assert "PNG" in mixed and "MP4" in mixed, mixed
                assert "[6]" in send("1").rsplit("⚓", 1)[-1]
                send("-")
                send("-")
                send('"Порт 1\\0.png" "Порт 1\\1.png"')
                send("120 webp nocut")
                webps = list(Path(".").rglob("*.webp"))
                assert len(webps) == 2, webps
                for f in webps:
                    with Image.open(f) as im:
                        assert im.size == (120,80) and im.format == "WEBP"
                send("Порт 1")
                send("2")
                send("")
                gifs = list(Path(".").rglob("*.gif"))
                assert len(gifs) == 1, gifs
                with Image.open(gifs[0]) as im:
                    assert im.size == (320,180) and im.n_frames >= 6
                again = send('"Порт 1\\0.png"')
                label = again.rsplit("[Enter]",1)[-1].splitlines()[0]
                assert original in label, label
                assert "120 px" not in label
                if "Cut" in exe.name:
                    assert "PNG" in label
                    send("4")
                else:
                    assert "JPEG" in label
                    send("")
                jpgs = list(src.glob("*.jpg"))
                assert len(jpgs)==1, jpgs
                with Image.open(jpgs[0]) as im:
                    assert im.size == (240,160)
                if "Cut" not in exe.name:
                    pair = '"Порт 1\\0.png" "Порт 1\\1.png"'
                    send(pair)
                    settings = send("5").rsplit("⚓", 1)[-1]
                    assert "1000" in settings and "1280" in settings and "∞" in settings
                    assert set(Path(".").rglob("*.gif")) == set(gifs)
                    send("")
                    albums = [g for g in Path(".").rglob("*.gif") if g not in gifs]
                    assert len(albums) == 1, albums
                    with Image.open(albums[0]) as im:
                        assert im.n_frames == 2 and im.size == (240,160)
                    send(pair)
                    send("4")
                    pdfs = list(Path(".").rglob("*.pdf"))
                    assert len(pdfs) == 1 and pdfs[0].read_bytes().startswith(b"%PDF-")
                    send('"Порт 1\\0.png"')
                    send("3")
                    avifs = list(Path(".").rglob("*.avif"))
                    assert len(avifs) == 1 and b"ftypavif" in avifs[0].read_bytes()[:32]
            send("", None)
            expected = 1 if mode in ("folders", "blocked", "albums") else 0
            status = p.wait(timeout=10)
            print("exit", status)
            assert status == expected, status
            if mode in ("color", "plain", "dumb"):
                print("console output mode", initial_mode, "→", output_mode())
                assert output_mode() == initial_mode
            assert console() == {os.getpid()}
            for f, h in files.items():
                assert hashlib.sha256(f.read_bytes()).digest()==h
            assert not list(Path(".").rglob("*.tmp"))
        finally:
            Path("console.txt").write_text(screen().replace(str(Path.cwd()), "<test>"),"utf-8")
            if p.poll() is None:
                p.kill()


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve(strict=True)
    mode = sys.argv[2]
    assert mode in ("menu", "engine", "preset", "summary", "media", "folders", "blocked", "albums", "independent", "color", "plain", "dumb", "location", "language") and sys.platform == "win32"
    if len(sys.argv)==4:
        work = Path(sys.argv[3]).resolve()
        work.mkdir(parents=True, exist_ok=False)
        si = sp.STARTUPINFO()
        si.dwFlags |= sp.STARTF_USESHOWWINDOW
        si.wShowWindow = sp.SW_HIDE
        rc = sp.run([sys.executable, "-I", "-B", "-X", "utf8", Path(__file__).resolve(),
                     binary, mode], startupinfo=si, creationflags=sp.CREATE_NEW_CONSOLE,
                    cwd=work, timeout=440).returncode
        print(binary.name, mode, rc)
        if rc:
            print((work/"summary.txt").read_text("utf8")[-1200:])
        sys.exit(rc)
    sys.stderr = sys.stdout = open("summary.txt", "x", encoding="utf8", buffering=1)
    child(binary, mode)
