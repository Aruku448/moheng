"""Exercise the actual image pipeline on Xvfb, with no live HTTP requests.

Run MOHENG_TEST_XVFB=1 xvfb-run -a python3 tests/native_reader.py target/release/moheng
Requires xdotool and ImageMagick. Fixtures, XDG home and cache are temporary.
"""
from pathlib import Path
import os
import subprocess
import sys
import tempfile
import time


assert os.environ.get("DISPLAY") and os.environ.get("MOHENG_TEST_XVFB") == "1"
program = Path(sys.argv[1]).resolve(strict=True)
colors = {"first": "e71085", "second": "30bb71", "third": "de742e", "end": "146aba"}


def x(*args):
    return subprocess.check_output(["xdotool", *map(str, args)], timeout=12).decode().strip()


def wait_for_photos(window, names):
    until = time.monotonic() + 5
    while True:
        pixels = subprocess.check_output(
            ["import", "-silent", "-window", window, "-depth", "8", "rgb:-"], timeout=5)
        counts = {name: pixels.count(bytes.fromhex(colors[name])) for name in colors}
        if all(counts[name] > 4500 for name in names):
            return pixels
        assert time.monotonic() < until, (names, counts)
        time.sleep(0.12)


def check(home, online):
    policy = "allow" if online else "cache_only"
    (home / "config/moheng/config.toml").write_text(f'remote_images = "{policy}"\n')
    env = dict(os.environ, HOME=str(home), XDG_CACHE_HOME=str(home / "cache"),
               XDG_CONFIG_HOME=str(home / "config"), XDG_DATA_HOME=str(home / "data"),
               PATH=f"{home}:{os.environ['PATH']}", READER_TEMP=str(home))
    proc = subprocess.Popen([program, home / "reader.md"], cwd=home, env=env)
    try:
        window = x("search", "--sync", "--onlyvisible", "--pid", proc.pid, "--name", ".").splitlines()[0]
        x("windowfocus", window)
        x("windowsize", "--sync", window, 984, 768)
        time.sleep(0.45)
        if online:
            (home / "release-first").touch()
            wait_for_photos(window, ["first"])
            print("First photo is visible. Delivering the second with no user input.", flush=True)
            (home / "release-second").touch()
            before_error = wait_for_photos(window, ["first", "second"])
            (home / "release-third").touch()
            until = time.monotonic() + 5
            while before_error == wait_for_photos(window, ["first", "second"]):
                assert time.monotonic() < until, "failure label was not repainted"
                time.sleep(0.08)
            (home / "recovered").touch()
            x("key", "--window", window, "r")
        first_row = ["first", "second", "third"]
        wait_for_photos(window, first_row)
        for key, names in [("End", ["end"]), ("Home", first_row), ("ctrl+equal", first_row)]:
            x("key", "--window", window, key)
            time.sleep(0.4)
            wait_for_photos(window, names)
        x("keydown", "--window", window, "q")
        assert proc.wait(timeout=8) == 0
    finally:
        x("keyup", "q")
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=5)


def main(home):
    (home / "config/moheng").mkdir(parents=True)
    for name, color in colors.items():
        subprocess.run(["magick", "-size", "172x94", f"xc:#{color}", home / f"{name}.png"], check=True)
    # Separate completion gates force the second event to occur after a frame
    # has been presented. Both pictures have the same height.
    curl = home / "curl"
    curl.write_text(r"""#!/bin/sh
cd "$READER_TEMP" || exit 1
while [ "$#" -gt 0 ]; do
    case "$1" in
        -o) target=$2; shift ;;
        https://example.invalid/first) photo=first ;;
        https://example.invalid/second) photo=second ;;
        https://example.invalid/third) photo=third ;;
        https://example.invalid/end) photo=end ;;
    esac
    shift
done
[ -n "$photo" ] && [ -n "$target" ] || exit 22
if [ -e offline ]; then touch prohibited; exit 22; fi
while [ ! -e "release-$photo" ] && [ -d "$READER_TEMP" ]; do sleep 0.04; done
if [ "$photo" = third ] && [ ! -e recovered ]; then exit 22; fi
cat "$photo.png" > "$target"
""")
    curl.chmod(0o700)
    (home / "release-end").touch()
    (home / "reader.md").write_text(
        "# 图录\n\n| 第一处 | 第二处 | 第三处 |\n|---|---|---|\n"
        "| ![一](https://example.invalid/first) | ![二](https://example.invalid/second) | "
        "![三](https://example.invalid/third) |\n"
        "| 桥下的河流 | 门前的街市 | 山顶的灯塔 |\n\n"
        + "隔开首尾两页的文字。\n\n" * 12000
        + "![末尾单图](https://example.invalid/end)\n")
    check(home, True)
    (home / "offline").touch()
    check(home, False)
    assert not (home / "prohibited").exists()
    print("Reader photo checks passed.")


with tempfile.TemporaryDirectory() as folder:
    main(Path(folder))
