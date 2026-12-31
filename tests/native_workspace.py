"""Opt-in acceptance through the native window. Run on a disposable Xvfb
display with MOHENG_TEST_XVFB=1 and MOHENG_ART_SAMPLE set to a read-only
copy or mount. All state, including the project index, lives in a temp dir.
"""
from contextlib import contextmanager
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time


program = Path(sys.argv[1]).resolve(strict=True)
assert os.environ.get("DISPLAY") and os.environ.get("MOHENG_TEST_XVFB") == "1"
lamp = "美术小样/山印提灯_第六版/预览/同光_点灯.png"
stone = "美术小样/石灯续作_西ノ屋与三角雪見/审阅/月窗对照.png"
casebook = "造型与克制_四层手册/C_案例档案.md"


def x(*args):
    return subprocess.check_output(["xdotool", *map(str, args)], timeout=15).decode().strip()


class Window:
    def __init__(self, pid):
        self.id = x("search", "--sync", "--onlyvisible", "--pid", pid, "--name", ".").splitlines()[0]
        x("windowfocus", self.id)
        self.size(1120, 957)
        time.sleep(0.55)

    def size(self, width, height):
        x("windowsize", "--sync", self.id, width, height)
        time.sleep(0.35)

    def key(self, name):
        x("key", "--window", self.id, name)
        time.sleep(0.31)

    def pixels(self, geometry):
        return subprocess.check_output(
            ["import", "-silent", "-window", self.id, "-depth", "8", "-crop", geometry, "rgb:-"],
            timeout=10)

    def click(self, left, top):
        x("mousemove", "--window", self.id, left, top)
        time.sleep(0.11)
        x("click", 1)
        time.sleep(0.32)

    def expect(self, *parts, absent=()):
        deadline = time.monotonic() + 6
        while True:
            title = x("getwindowname", self.id)
            if all(p in title for p in parts) and all(p not in title for p in absent):
                time.sleep(0.18)
                return
            assert time.monotonic() < deadline, (parts, absent, title)
            time.sleep(0.08)


@contextmanager
def opened(env, *args):
    proc = subprocess.Popen([program, *args], cwd=env["HOME"], env=env)
    try:
        window = Window(proc.pid)
        yield window
        x("keydown", "--window", window.id, "q")
        assert proc.wait(6) == 0
    finally:
        x("keyup", "q")
        if proc.poll() is None:
            proc.terminate()
            proc.wait(5)


def toggle_inspector(env):
    with opened(env, "--decisions", lamp) as window:
        window.expect("创作取舍", "山印提灯")
        window.key("h")
        window.expect("作品", "山印提灯", absent=("创作取舍",))
        window.click(1030, 42)
        window.expect("创作取舍", "山印提灯")
        window.size(960, 820)
        window.click(870, 42)
        window.expect("作品", "山印提灯", absent=("创作取舍",))
        window.key("h")
        window.expect("创作取舍", "山印提灯")


def read_proof_in_place(env):
    with opened(env, "--decisions", lamp) as window:
        window.click(893, 180)
        window.expect("山印提灯 · 灯火", "说明.md:5")
        window.click(42, 42)
        window.expect("创作取舍", "山印提灯", absent=("说明.md:5",))
        window.click(893, 180)
        window.expect("山印提灯", "说明.md:5")
        window.key("Escape")
        window.expect("创作取舍", "山印提灯", absent=("说明.md:5",))
        window.key("Escape")
        window.expect("作品", "山印提灯", absent=("创作取舍",))


def carry_focus_and_citation(env):
    for target, work, shot, tabs in [
        (lamp, "山印提灯", "仰视", ["v", "g", "c"]),
        (stone, "三角雪見", "通窗对照", ["g", "c"]),
    ]:
        with opened(env, "--decisions", target) as window:
            window.key("Right")
            window.click(895, 182)
            window.expect(work, ".md:")
            source = x("getwindowname", window.id).split(".md:")[-1]
            for key in tabs:
                view = {"v": "版本脉络", "g": "创作树", "c": "局部画布"}[key]
                window.key(key)
                window.expect(work, shot, view, ".md:" + source)
                window.key(key)
                window.expect(work, shot, view, ".md:" + source)
            window.click(429, 42)
            window.expect("作品", work, shot, ".md:" + source)
            window.click(42, 42)
            window.expect("创作取舍", work, shot, absent=(".md:",))
            window.key("Escape")
            window.expect("作品", work, shot, absent=("创作取舍",))


def inspector_does_not_replace_local_canvas(env):
    with opened(env, "--canvas", lamp) as window:
        window.expect("局部画布")
        window.key("h")
        window.expect("局部画布", "创作取舍", "山印提灯")
        window.click(583, 42)
        window.expect("版本脉络", "创作取舍", "山印提灯")
        window.click(1030, 42)
        window.expect("版本脉络", absent=("创作取舍",))
        window.click(497, 42)
        window.expect("创作树", "山印提灯")
        window.key("h")
        window.expect("创作树", "创作取舍", "山印提灯")
        window.click(676, 42)
        window.expect("局部画布", "创作取舍", "山印提灯")


def project_tools_stay_put(env):
    with opened(env, "--decisions", lamp) as window:
        window.click(102, 26)
        window.expect("项目全景", "山印提灯", "创作取舍")
        window.click(852, 42)
        window.expect("作品墙", "山印提灯", "创作取舍")
        window.click(892, 42)
        window.expect("项目资料", "山印提灯", "创作取舍")
        window.key("g")
        window.expect("创作树", "山印提灯", "创作取舍")
        window.click(42, 42)
        window.expect("创作树", "山印提灯", absent=("创作取舍",))
        window.key("Escape")
        window.expect("作品 · 山印提灯", absent=("创作树",))


def buttons_give_feedback_and_cancel(env):
    with opened(env, "--decisions", stone) as window:
        window.expect("三角雪見", "创作取舍")
        area = "134x38+962+23"
        x("mousemove", "--window", window.id, 55, 210)
        time.sleep(0.35)
        normal = window.pixels(area)
        x("mousemove", "--window", window.id, 1030, 43)
        time.sleep(0.35)
        hovered = window.pixels(area)
        assert normal != hovered, "inspector needs visible hover feedback"
        x("mousedown", 1)
        try:
            time.sleep(0.35)
            pressed = window.pixels(area)
            assert pressed not in (normal, hovered), "pressed must differ from hover and selection"
            x("mousemove", "--window", window.id, 497, 43)
            time.sleep(0.22)
        finally:
            x("mouseup", 1)
        window.expect("作品", "三角雪見", "创作取舍", absent=("创作树",))


def choose_a_different_edition(env):
    with opened(env, "--decisions", lamp) as window:
        window.click(895, 180)
        window.expect("灯火", "说明.md:5")
        window.key("v")
        window.expect("版本脉络", "灯火", "说明.md:5")
        window.key("Left")
        window.expect("版本脉络", "创作取舍", "山印提灯 · 浓墨", absent=("说明.md:5",))
        window.key("c")
        window.expect("局部画布", "山印提灯 · 浓墨", absent=("说明.md:5",))
        window.key("v")
        window.expect("版本脉络", "山印提灯 · 浓墨")
        window.key("Right")
        window.expect("版本脉络", "创作取舍", "山印提灯 · 灯火")


def header_uses_srgb_on_sdr(env):
    # A linear floating-point swapchain is not a guarantee of an HDR desktop.
    # The theme's #101012 ground must not be crushed to black on X11.
    with tempfile.TemporaryDirectory() as cfg:
        settings = Path(cfg) / "moheng" / "config.toml"
        settings.parent.mkdir()
        settings.write_text('theme = "night"\n')
        with opened(dict(env, XDG_CONFIG_HOME=cfg), "--decisions", lamp) as window:
            window.expect("山印提灯")
            pixel = window.pixels("1x1+8+8")
            assert len(pixel) == 3 and all(12 <= c <= 23 for c in pixel), pixel


def inspect_two_sources_of_the_selected_edition(env):
    # On a fresh project the two incoming arrows should be legible and
    # individually targetable next to the artwork, even with H open.
    with opened(env, "--decisions", lamp) as window:
        window.key("v")
        window.expect("版本脉络", "灯火")
        time.sleep(0.6)
        window.click(358, 418)
        window.expect("版本脉络", "灯火", "说明.md:5", "底本")
        window.click(358, 578)
        window.expect("版本脉络", "灯火", "说明.md:5", "高度通道", absent=("底本",))
        window.key("c")
        window.expect("局部画布", "说明.md:5", "高度通道")
        window.key("Escape")
        window.expect("局部画布", "创作取舍", absent=("说明.md:5",))


def keep_recording_and_pane(env):
    import wave

    def position(window):
        # Actual native seek bar, in logical pixel order. A jump back to
        # zero, a second playback, and a paused clock are all observable.
        row = window.pixels("346x1+480+937")
        return sum(row[i] > row[i + 2] + 25 for i in range(0, len(row), 3))

    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp)
        root = home / "assets"
        root.mkdir()
        with wave.open(str(root / "静音测试.wav"), "wb") as output:
            output.setparams((1, 2, 16000, 0, "NONE", ""))
            output.writeframes(bytes(2 * 16000 * 80))
        (root / "说明.md").write_text("# 留白\n\n[片段](静音测试.wav)\n\n决定保留开头的停顿。代价是需要更久的等待。\n")
        test = dict(env, HOME=tmp, XDG_DATA_HOME=str(home / "data"), MOHENG_AUDIO_NULL="1")
        subprocess.run([program, "--lineage-index", f"试验={root}"], env=test, check=True)
        with opened(test, "--canvas", "试验/静音测试.wav") as window:
            window.key("Return")
            time.sleep(1.3)
            window.key("Escape")
            window.expect("局部画布", "静音测试")
            first = position(window)
            assert first > 1, first
            window.key("g")
            window.expect("创作树", "静音测试")
            window.key("h")
            window.expect("创作树", "静音测试", "创作取舍")
            window.click(865, 183)
            window.expect("创作树", "静音测试", "说明.md:5")
            second = position(window)
            assert second > first, (first, second)
            window.key("space")
            time.sleep(0.45)
            paused = position(window)
            for key, view in [("c", "局部画布"), ("g", "创作树")]:
                window.key(key)
                window.expect(view, "静音测试", "说明.md:5")
                assert position(window) == paused, "paused media cannot resume on tab change"
            window.click(429, 42)
            window.expect("作品", "静音测试", "说明.md:5")
            window.key("y")
            window.expect("局部画布", "静音测试", "说明.md:5")
            window.click(676, 42)
            window.expect("局部画布", "静音测试", "说明.md:5")
            assert position(window) == paused
            window.key("space")
            time.sleep(1)
            assert position(window) > paused
            window.key("shift+space")
            assert position(window) < 2


def keep_branch_and_cameras(env):
    # Compare visible content, not only tab titles. Place the pointer in
    # the empty header to keep transient hover styling out of the crops.
    with opened(env, "--decisions", lamp) as window:
        def crop():
            x("mousemove", "--window", window.id, 200, 10)
            time.sleep(0.85)
            return window.pixels("680x761+18+139")

        def adjust():
            window.key("equal")
            x("mousemove", "--window", window.id, 129, 190)
            x("mousedown", 1)
            try:
                time.sleep(0.11)
                x("mousemove", "--window", window.id, 207, 237)
                time.sleep(0.18)
            finally:
                x("mouseup", 1)

        window.key("g")
        window.expect("创作树", "山印提灯")
        time.sleep(0.85)
        first = crop()
        window.click(650, 105)
        folded = crop()
        assert first != folded, "branch should change the visible graph"
        adjust()
        tree = crop()
        assert folded != tree, "zoom and pan should visibly move the branch"
        window.key("c")
        window.expect("局部画布", "山印提灯")
        first = crop()
        adjust()
        local = crop()
        assert local != first, "local camera must be adjustable"
        window.key("v")
        window.expect("版本脉络")
        window.key("p")
        window.expect("项目全景")
        window.key("g")
        window.expect("创作树")
        assert tree == crop(), "returning should preserve the branch and its camera"
        window.key("c")
        window.expect("局部画布")
        assert local == crop(), "local pan and zoom were lost"


def proof_without_a_preopened_notebook(env):
    with tempfile.TemporaryDirectory() as tmp:
        isolated = dict(env, XDG_DATA_HOME=tmp)
        subprocess.run([program, "--lineage-index", "美术小样=" + env["MOHENG_ART_SAMPLE"]],
                       env=isolated, check=True)
        with opened(isolated, "--canvas", lamp) as window:
            window.key("v")
            window.expect("版本脉络", "山印提灯", absent=("创作取舍",))
            time.sleep(0.65)
            window.click(560, 386)
            window.expect("版本脉络", "山印提灯", "说明.md:5", "底本")
            window.click(42, 42)
            window.expect("版本脉络", "山印提灯", absent=(".md:", "创作取舍"))
            window.key("h")
            window.expect("版本脉络", "山印提灯", "创作取舍")


def artwork_focus_and_feedback(env):
    with opened(env, "--decisions", lamp) as window:
        window.expect("灯火", "同光点灯", "创作取舍")
        time.sleep(0.4)
        # Tooltip under the tab, not over the artwork.
        x("mousemove", "--window", window.id, 174, 32)
        time.sleep(0.22)
        box = "110x26+441+66"
        idle = window.pixels(box)
        x("mousemove", "--window", window.id, 497, 42)
        time.sleep(0.7)
        assert idle != window.pixels(box), "header should explain the G shortcut on hover"
        window.click(180, 704)
        window.expect("灯火", "仰视")
        window.click(320, 454)
        window.expect("灯火", "仰视", absent=("创作取舍",))
        window.key("Escape")
        window.expect("灯火", "仰视", "创作取舍")
        window.key("f")
        window.expect("灯火", "仰视", absent=("创作取舍",))
        window.click(42, 42)
        window.expect("灯火", "仰视", "创作取舍")


def wall_follows_the_selected_picture(env):
    with opened(env, "--decisions", lamp) as window:
        window.key("Right")
        window.key("a")
        window.expect("作品墙", "灯火", "仰视", "创作取舍")
        time.sleep(0.55)
        # Look for the accent on the selected list row, outside all thumbnails.
        band = window.pixels("118x609+532+267")
        marked = sum(band[i] > band[i+2] + 42 for i in range(0, len(band), 3))
        assert marked > 90, "the active picture must be visible among thousands of rows"
        x("mousemove", "--window", window.id, 624, 526)
        x("click", 5)
        x("mousemove", "--window", window.id, 503, 12)
        time.sleep(0.7)
        scrolled = window.pixels("118x609+532+267")
        assert band != scrolled, "scroll test must actually change the visible rows"
        window.key("g")
        window.expect("创作树", "仰视")
        window.key("a")
        window.expect("作品墙", "仰视")
        time.sleep(0.4)
        assert scrolled == window.pixels("118x609+532+267"), "an unchanged selection must keep manual scroll"


def return_from_reader(env):
    with opened(env, "--decisions", stone) as window:
        window.key("Right")
        window.key("g")
        window.expect("创作树", "三角雪見", "通窗对照")
        window.key("equal")
        time.sleep(0.51)
        window.click(429, 42)
        window.expect("作品", "三角雪見", "通窗对照")
        window.click(895, 181)
        window.expect("说明.md:")
        window.click(881, 920)
        window.expect("创作取舍 · 美术小样/", "说明.md:", absent=("作品 ·",))
        window.click(97, 928)
        window.expect("作品", "三角雪見", "通窗对照", "创作取舍", "说明.md:")
        window.click(881, 920)
        window.expect("创作取舍 · 美术小样/", "说明.md:", absent=("作品 ·",))
        window.key("g")
        window.expect("创作树", "三角雪見", "通窗对照", "创作取舍", "说明.md:")
        window.key("Escape")
        window.expect("创作树", "通窗对照", "创作取舍", absent=(".md:",))


def fresh_proof_and_rapid_switches(env):
    with opened(env, "--decisions", lamp) as window:
        window.key("Right")
        window.click(895, 178)
        window.expect("仰视", "说明.md:5")
        window.key("r")
        window.expect("作品", "创作取舍", "仰视", absent=(".md:", "正在核对"))
        window.click(895, 178)
        window.expect("仰视", "说明.md:5")
        x("key", "--window", window.id, "v")
        x("mousemove", "--window", window.id, 429, 42)
        x("click", 1)
        time.sleep(1.8)
        window.expect("作品", "仰视", "说明.md:5", absent=("版本脉络", "正在核对"))
        x("key", "--window", window.id, "v", "g", "c")
        window.expect("局部画布", "仰视", "说明.md:5", absent=("正在核对",))
        window.key("g")
        window.expect("创作树", "仰视", "说明.md:5")
        window.key("r")
        window.expect("创作树", "仰视", "创作取舍", absent=(".md:", "正在核对"))


def comfortable_small_controls(env):
    with opened(env, "--decisions", stone) as window:
        window.size(960, 820)
        window.key("Right")  # The comparison sheet is a leaf. Its second image has a branch.
        window.expect("通窗对照")
        window.key("g")
        window.expect("创作树", "三角雪見")
        time.sleep(1.4)
        x("mousemove", "--window", window.id, 38, 180)
        time.sleep(0.26)
        control = "122x39+480+88"
        before = window.pixels(control)
        window.click(496, 111)
        x("mousemove", "--window", window.id, 38, 180)
        time.sleep(0.8)
        assert before != window.pixels(control), "small window branch action should keep its hit area"
        window.key("v")
        window.expect("创作树", "三角雪見", absent=("山印提灯", "版本脉络"))


def leaf_has_no_false_fold(env):
    # The comparison sheet has no indexed branch. Its root should open
    # the same local view as Enter instead of pretending it can unfold.
    with opened(env, "--decisions", stone) as window:
        window.size(960, 820)
        window.key("g")
        window.expect("创作树", "三角雪見", "月窗对照")
        time.sleep(1.)
        window.click(307, 414)
        window.expect("局部画布", "月窗对照", "创作取舍")
        window.key("g")
        window.expect("创作树", "三角雪見", "月窗对照")


def video_cue_in_wall(env):
    # A silent solid frame, no external footage or audio. This exercises
    # the real video transport and an actual versioned timeline citation.
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp)
        root = home / "video"
        root.mkdir()
        subprocess.run([
            "ffmpeg", "-nostdin", "-loglevel", "error", "-f", "lavfi", "-i",
            "color=c=0x394049:s=320x180:r=8", "-t", "90", "-an", "-c:v", "mpeg4",
            str(root / "留白.mp4")], check=True, timeout=14)
        (root / "脚本.md").write_text("# 试映记录\n\n[视频](留白.mp4)\n\n00:00 至 01:29 采用了[镜头](镜头.md)。\n")
        (root / "镜头.md").write_text("# 镜头\n\n决定保留这个停顿。\n")
        test = dict(env, HOME=tmp, XDG_DATA_HOME=str(home / "data"), MOHENG_AUDIO_NULL="1")
        subprocess.run([program, "--lineage-index", f"试验={root}"], env=test, check=True)
        with opened(test, "--canvas", "试验/留白.mp4") as window:
            window.key("Return")
            time.sleep(1.2)
            window.key("a")
            window.expect("作品墙", "留白")
            window.key("space")
            window.key("e")
            window.expect("作品墙", "留白", "脚本.md:5")
            window.key("Escape")
            window.key("c")
            window.expect("局部画布", "试映记录", absent=("创作取舍",))
            window.key("alt+Left")
            window.expect("作品墙", "留白")
            window.click(676, 42)
            window.expect("局部画布", "试映记录", absent=("创作取舍",))
            time.sleep(0.35)
            paused = window.pixels("343x29+480+913")
            window.key("g")
            window.expect("创作树", "试映记录")
            window.key("c")
            window.expect("局部画布", "试映记录")
            assert window.pixels("343x29+480+913") == paused
            window.key("space")
            time.sleep(1.25)
            assert window.pixels("343x29+480+913") != paused
            window.key("shift+space")


def leave_search_in_place(env):
    with opened(env, "--decisions", stone) as window:
        window.key("Right")
        window.click(899, 182)
        window.expect("通窗对照", "说明.md:")
        window.click(932, 42)
        window.expect("项目资料", "通窗对照", "说明.md:")
        window.key("g")  # text entered in the search field
        window.expect("项目资料", "通窗对照")
        window.key("Escape")
        window.expect("作品 · 创作取舍", "通窗对照", "说明.md:")
        window.key("ctrl+f")
        window.expect("项目资料", "通窗对照")
        window.click(42, 42)
        window.expect("作品 · 创作取舍", "通窗对照", "说明.md:")


def return_from_a_leaf_view(env):
    with opened(env, "--canvas", stone) as window:
        window.key("g")
        window.expect("创作树", "月窗对照", absent=("创作取舍",))
        window.click(676, 42)
        window.expect("局部画布", "月窗对照", absent=("创作取舍",))
        window.click(42, 42)
        window.expect("创作树", "月窗对照")
        window.click(429, 42)
        window.expect("作品", "月窗对照", absent=("创作取舍",))
        window.key("Escape")
        window.expect("创作树", "月窗对照")


def pick_a_cover_in_the_chain(env):
    # Picking the other cover via its notebook badge must also move the
    # keyboard focus, without unfolding an unrelated branch or moving a pin.
    with tempfile.TemporaryDirectory() as tmp:
        isolated = dict(env, XDG_DATA_HOME=tmp)
        subprocess.run([program, "--lineage-index", "美术小样=" + env["MOHENG_ART_SAMPLE"]],
                       env=isolated, check=True)
        with opened(isolated, "--decisions", lamp) as window:
            window.key("v")
            window.expect("版本脉络", "灯火")
            time.sleep(0.65)
            window.click(226, 280)
            window.expect("版本脉络", "朱漆", "创作取舍")
            window.key("Right")
            window.expect("版本脉络", "浓墨", "创作取舍")


def drag_reader_scrollbar(env):
    # Short numbered lines keep the fixture in one layout chunk and make
    # every position distinct. Exclude the track and its hover state.
    document = Path(env["HOME"]) / "滚动测试.md"
    document.write_text("# 开头\n\n" + "".join(f"第 {i:03} 段。\n\n" for i in range(200)) + "末尾\n")
    with opened(env, document) as window:
        def body():
            time.sleep(0.2)
            return window.pixels("480x790+200+72")

        def move(y):
            x("mousemove", "--window", window.id, 1113, y)

        top = body()
        window.key("End")
        bottom = body()
        assert bottom != top, "End did not reach distinct text"
        window.key("Home")
        assert body() == top

        move(18)
        x("mousedown", 1)
        try:
            move(465)
            middle = body()
            assert middle not in (top, bottom), "text did not follow the thumb while held"
            move(950)
            assert body() == bottom, "dragging to the end disagrees with End"
        finally:
            x("mouseup", 1)
        move(280)
        assert body() == bottom, "moving after release still dragged the document"

        move(938)
        x("mousedown", 1)
        try:
            move(6)
        finally:
            x("mouseup", 1)
        assert body() == top, "dragging back disagrees with Home"
        window.click(1113, 635)
        jumped = body()
        assert jumped not in (top, bottom), "track click did not navigate within the document"
        x("click", 5)
        assert body() != jumped, "wheel input over the track did not scroll the document"
        window.key("Home")
        x("mousemove", "--window", window.id, 209, 143)
        x("mousedown", 1)
        try:
            x("mousemove", "--window", window.id, 440, 226)
        finally:
            x("mouseup", 1)
        window.expect("已选中")
        selection = x("getwindowname", window.id)
        selected_page = body()
        move(22)
        x("keydown", "Shift_L")
        x("mousedown", 1)
        try:
            x("mousemove", "--window", window.id, 250, 400)
        finally:
            x("mouseup", 1)
            x("keyup", "Shift_L")
        assert body() != selected_page
        assert x("getwindowname", window.id) == selection, "drag replaced text selection with a crop"


def read_markdown_from_tree_and_return(env):
    # A proof, a relationship report and a Markdown document all contain
    # the filename. Compare the actual table of contents and first table.
    def first_page(window):
        window.expect("墨衡 · C_案例档案.md")
        x("mousemove", "--window", window.id, 12, 12)
        window.key("Home")
        time.sleep(0.4)
        return window.pixels("734x820+193+65")

    def sixth_edition(window):
        window.click(610, 278)  # C07 · 第六版
        x("mousemove", "--window", window.id, 12, 12)
        time.sleep(1.2)
        return window.pixels("734x820+193+65")

    with opened(env, Path(env["MOHENG_ART_SAMPLE"]) / casebook) as reader:
        expected = first_page(reader)
        chapter = sixth_edition(reader)
        assert chapter != expected, "chapter link did not navigate"

    with opened(env, "--decisions", lamp) as window:
        def tree():
            x("mousemove", "--window", window.id, 200, 10)
            time.sleep(0.9)
            return window.pixels("700x852+8+92")

        window.key("g")
        window.expect("创作树", "山印提灯", "灯火", "同光点灯")
        time.sleep(0.75)
        window.click(521, 594)  # The label on the edge opens the proof in place.
        window.expect("创作树", "灯火", "创作取舍", "C_案例档案.md:217")
        proof = window.pixels("366x609+734+148")
        original = tree()
        window.click(655, 665)  # The document icon on C opens the entire file.
        assert first_page(window) == expected, "the preview did not open the Markdown reader"
        # Use the same fresh layout for the End reference and the later drag.
        # Visiting C07 first changes the measured prefix of the last image.
        window.key("End")
        deadline = time.monotonic() + 5
        while (last_page := window.pixels("734x820+193+65")) == expected:
            assert time.monotonic() < deadline, "End did not reach the last page"
            time.sleep(0.08)
        window.click(97, 928)
        window.expect("创作树", "灯火", "创作取舍", "C_案例档案.md:217")
        assert tree() == original, "return lost the tree that owned the proof"
        assert window.pixels("366x609+734+148") == proof, "return changed the selected proof"

        window.click(1051, 166)  # 阅读原文 on the proof, not 完整证据.
        assert first_page(window) == expected
        window.click(431, 157)  # A relative link uses the real document directory.
        window.expect("墨衡 · B_制作教材.md")
        window.key("alt+Left")
        assert first_page(window) == expected
        assert sixth_edition(window) == chapter, "chapter or its relative image was lost"
        window.key("Escape")
        assert first_page(window) == expected
        window.key("Escape")
        window.expect("创作树", "灯火", "C_案例档案.md:217")
        assert tree() == original
        assert window.pixels("366x609+734+148") == proof

        # Expand C, then explicitly move the viewport away from both the
        # default and the automatic position before entering the reader.
        window.click(605, 628)
        window.expect("创作树", "案例档案")
        window.key("Home")
        expanded = tree()
        assert expanded != original
        window.key("equal")
        x("mousemove", "--window", window.id, 370, 207)
        x("mousedown", 1)
        try:
            x("mousemove", "--window", window.id, 160, 184)
        finally:
            x("mouseup", 1)
        moved = tree()
        assert moved != expanded, "the pan and zoom must visibly move the tree"
        window.click(493, 665)
        assert first_page(window) == expected
        # A drag can leave the thin thumb, cross the page and end on top of
        # the back button. Only the scrollbar should own the release.
        gutter = "6x40+1110+851"
        initial = window.pixels(gutter)
        x("mousemove", "--window", window.id, 1119, 18)
        x("mousedown", 1)
        try:
            x("mousemove", "--window", window.id, 97, 928)
            deadline = time.monotonic() + 1
            while window.pixels(gutter) == initial:
                assert time.monotonic() < deadline, "thumb did not reach the end above the dock"
                time.sleep(0.03)
            # Cold layout and lazy image decoding can outlast the drag.
            deadline = time.monotonic() + 5
            while window.pixels("734x820+193+65") != last_page:
                assert time.monotonic() < deadline, "dragging the document did not reach its final page"
                time.sleep(0.08)
        finally:
            x("mouseup", 1)
        window.expect("墨衡 · C_案例档案.md")
        window.key("End")
        time.sleep(0.45)
        assert window.pixels("734x820+193+65") == last_page, "drag missed the bottom above the dock"
        x("mousemove", "--window", window.id, 1113, 885)
        x("mousedown", 1)
        try:
            for y in (112, 671, 443, 7):
                x("mousemove", "--window", window.id, 1113, y)
        finally:
            x("mouseup", 1)
        deadline = time.monotonic() + 5
        while window.pixels("734x820+193+65") != expected:
            assert time.monotonic() < deadline, "rapid reverse lost the beginning"
            time.sleep(0.08)
        window.key("Page_Down")
        window.key("g")
        window.expect("创作树", "案例档案")
        # The background gradient can round a channel up or down by one
        # after recreating the GPU batch. Compare every pixel without
        # allowing any positional offset, including the 116% zoom label.
        returned = tree()
        assert len(returned) == len(moved)
        assert all(abs(a - b) <= 1 for a, b in zip(moved, returned)), (
            "G lost the expanded branch, pan or zoom")


def read_markdown_from_local_canvas(env):
    with opened(env, "--canvas", "美术小样/" + casebook) as window:
        window.expect("局部画布", "案例档案")
        window.key("Return")
        window.expect("墨衡 · C_案例档案.md")
        window.click(97, 928)
        window.expect("局部画布", "案例档案")


def text_work_uses_its_existing_preview(env):
    # A text-only work has a document cover and a link to the source.
    # The artwork tab must not drop the user into an empty photo viewer.
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp)
        root = home / "draft"
        root.mkdir()
        (root / "起稿.md").write_text("# 杯中月\n\n正文中的第一句话。\n")
        test = dict(env, HOME=tmp, XDG_DATA_HOME=str(home / "data"))
        subprocess.run([program, "--lineage-index", f"试验={root}"], env=test, check=True)
        with opened(test, "--canvas", "试验/起稿.md") as window:
            window.click(429, 42)
            window.expect("作品", "杯中月")
            window.key("Return")
            window.expect("墨衡 · 起稿.md")
            window.click(97, 928)
            window.expect("作品", "杯中月", absent=("创作取舍",))
            window.key("h")
            window.expect("作品", "杯中月", "创作取舍")
            window.key("c")
            window.expect("局部画布", "杯中月", "创作取舍")


def reader_keeps_origin_and_verified_revision(env):
    # Only edit this disposable fixture. The configured art sample stays read-only.
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp)
        draft, notes = home / "draft", home / "notes"
        draft.mkdir()
        notes.mkdir()
        path = draft / "稿本.md"
        path.write_text("# 纸上山色\n\n[跨项目笔记](../notes/笔记.md)\n\n初次核对的原文。\n")
        (notes / "笔记.md").write_text("# 另一个项目\n\n背景资料。\n")
        test = dict(env, HOME=tmp, XDG_DATA_HOME=str(home / "data"))
        subprocess.run([program, "--lineage-index", f"画稿={draft}", f"资料={notes}"],
                       env=test, check=True)
        with opened(test, "--canvas", "画稿/稿本.md") as window:
            window.key("g")
            window.expect("创作树", "纸上山色")
            window.click(429, 42)
            window.expect("作品", "纸上山色")
            window.key("Return")
            window.expect("墨衡 · 稿本.md")
            x("mousemove", "--window", window.id, 12, 12)
            time.sleep(0.5)
            area = "690x230+214+65"
            before = window.pixels(area)
            window.click(250, 156)
            window.expect("墨衡 · 笔记.md")
            window.key("g")
            window.expect("创作树", "纸上山色")
            path.write_text("# 已替换\n\n文稿发生变化。\n")
            window.key("alt+Right")
            window.expect("墨衡 · 稿本.md")
            x("mousemove", "--window", window.id, 12, 12)
            time.sleep(0.5)
            assert window.pixels(area) == before, "history replaced the verified revision"
            window.key("r")
            time.sleep(0.5)
            assert window.pixels(area) != before, "explicit reload should read the changed file"


def keep_work_path_when_its_guide_has_pictures(env):
    # The project opens on the grouped work. Its guide contains a picture.
    # Merely reading that guide must not silently re-root G on the PNG.
    with opened(env, "--overview", "美术小样") as window:
        window.expect("项目全景", "山印提灯")
        window.key("g")
        window.expect("创作树", "山印提灯")
        x("mousemove", "--window", window.id, 220, 10)
        time.sleep(1.55)
        crop = "955x665+82+158"
        branch = window.pixels(crop)
        window.key("h")
        window.expect("创作树", "山印提灯", "创作取舍")
        time.sleep(1.1)
        window.key("v")
        window.expect("版本脉络", "山印提灯", "创作取舍")
        window.key("h")
        window.key("g")
        window.expect("创作树", "山印提灯", absent=("创作取舍",))
        time.sleep(1.0)
        assert window.pixels(crop) == branch, "guide preview changed the root or branch"


def switch_while_fetching_notes(env):
    with opened(env, "--canvas", lamp) as window:
        x("key", "--window", window.id, "--delay", 18, "h", "g", "v")
        window.expect("版本脉络", "创作取舍")
        window.expect("灯火", "同光点灯", "创作取舍", absent=("正在核对",))
        window.click(895, 182)
        window.expect("版本脉络", "说明.md:5", "创作取舍")


def reverse_inspector_on_the_selected_proof(env):
    with opened(env, "--decisions", stone) as window:
        window.key("Right")
        window.click(895, 182)
        window.expect("三角雪見", "通窗对照", "说明.md:9")
        area = "365x600+735+137"
        x("mousemove", "--window", window.id, 1030, 42)
        time.sleep(0.45)
        proof = window.pixels(area)
        # Two clicks on the same physical target before the close settles.
        # Observe the end state, not the number of frames Xvfb produced.
        x("mousedown", 1, "mouseup", 1, "sleep", 0.045, "mousedown", 1, "mouseup", 1)
        time.sleep(0.55)
        window.expect("创作取舍", "三角雪見", "通窗对照", "说明.md:9")
        assert window.pixels(area) == proof, "reversing the pane lost the selected quotation"
        window.click(42, 42)
        window.expect("创作取舍", "通窗对照", absent=("说明.md:",))
        window.click(895, 182)
        window.expect("通窗对照", "说明.md:9")

        # The pointer stays still across the relayout. Pressing the same
        # button again must paint a press even without another MouseMove.
        window.click(1030, 42)
        window.expect("作品", "通窗对照", absent=("创作取舍",))
        button = "134x38+962+23"
        idle = window.pixels(button)
        x("mousedown", 1)
        try:
            time.sleep(0.25)
            assert window.pixels(button) != idle, "stationary second press had no feedback"
        finally:
            x("mouseup", 1)
        window.expect("通窗对照", "说明.md:9", "创作取舍")


def reverse_branch_then_change_tabs(env):
    with opened(env, "--decisions", lamp) as window:
        def settled_tree():
            x("mousemove", "--window", window.id, 200, 10)
            time.sleep(0.85)
            return window.pixels("680x761+18+139")

        window.click(895, 182)
        window.expect("灯火", "说明.md:5")
        window.key("g")
        window.expect("创作树", "同光点灯", "说明.md:5")
        opened_tree = settled_tree()
        tabs = "324x43+398+21"
        selected = window.pixels(tabs)
        # The toolbar and the cover both fold the root. Only the control
        # under the pointer can receive hover or release feedback.
        x("mousemove", "--window", window.id, 650, 105)
        time.sleep(0.3)
        assert window.pixels("680x761+18+139") == opened_tree, "hover leaked to another fold control"
        window.click(650, 105)
        folded = settled_tree()
        assert folded != opened_tree, "the branch button did not change the graph"

        # Interrupt the opening from the same occurrence, then switch tabs
        # before the previous underline has had time to settle.
        x("key", "--window", window.id, "--delay", 45, "Return", "Return")
        assert settled_tree() == folded, "reversing a branch changed the final layout"
        x("key", "--window", window.id, "--delay", 32, "v", "g", "v")
        window.expect("版本脉络", "灯火", "说明.md:5")
        assert window.pixels(tabs) != selected, "navigation did not show the new selection"
        window.click(497, 42)
        window.expect("创作树", "同光点灯", "说明.md:5")
        assert settled_tree() == folded, "navigation lost the folded branch"
        assert window.pixels(tabs) == selected, "navigation did not return to the tree"
        window.click(650, 105)
        assert settled_tree() == opened_tree, "branch no longer clickable after reversal"


def main(home):
    env = dict(os.environ, HOME=str(home), XDG_DATA_HOME=str(home / "data"),
               XDG_CONFIG_HOME=str(home / "config"), XDG_CACHE_HOME=str(home / ".cache"),
               XDG_RUNTIME_DIR=str(home), WINIT_UNIX_BACKEND="x11", XDG_SESSION_TYPE="x11")
    env.pop("WAYLAND_DISPLAY", None)
    env.pop("DBUS_SESSION_BUS_ADDRESS", None)
    groups = {
        "art": (header_uses_srgb_on_sdr, toggle_inspector, artwork_focus_and_feedback,
                buttons_give_feedback_and_cancel, read_proof_in_place),
        "selection": (inspect_two_sources_of_the_selected_edition, choose_a_different_edition,
                      inspector_does_not_replace_local_canvas, proof_without_a_preopened_notebook),
        "navigation": (project_tools_stay_put, wall_follows_the_selected_picture, return_from_reader),
        "focus": (carry_focus_and_citation, keep_branch_and_cameras),
        "return": (leave_search_in_place, return_from_a_leaf_view, pick_a_cover_in_the_chain),
        "document": (text_work_uses_its_existing_preview, reader_keeps_origin_and_verified_revision),
        "reader": (read_markdown_from_tree_and_return, read_markdown_from_local_canvas),
        "scrollbar": (drag_reader_scrollbar,),
        "overview": (keep_work_path_when_its_guide_has_pictures, switch_while_fetching_notes),
        "player": (keep_recording_and_pane, video_cue_in_wall),
        "lifecycle": (fresh_proof_and_rapid_switches, comfortable_small_controls, leaf_has_no_false_fold),
        "motion": (reverse_inspector_on_the_selected_proof, reverse_branch_then_change_tabs),
    }
    # Saved layouts are a feature. Start every group with its own index,
    # so a prior check cannot silently supply its camera or selected work.
    for group in sys.argv[2:] or groups:
        checks = groups[group]
        env["XDG_DATA_HOME"] = str(home / "data" / group)
        if group not in {"document", "player", "scrollbar"}:
            art = Path(os.environ["MOHENG_ART_SAMPLE"]).resolve(strict=True)
            subprocess.run([program, "--lineage-index", f"美术小样={art}"], env=env, check=True)
        for check in checks:
            print(check.__name__, flush=True)
            check(env)


with tempfile.TemporaryDirectory() as tmp:
    main(Path(tmp))
print("Native workspace checks passed.")
