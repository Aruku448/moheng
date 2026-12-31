"""Exercise the native opt-in boundary with a synthetic note and fake Unix
socket. Run with xvfb-run, a software Vulkan driver and a built moheng.
No call to a real model or a user's workspace is required.
"""
import http.server
import json
import os
import pathlib
import socketserver
import subprocess
import sys
import tempfile
import threading
import time

program = pathlib.Path(sys.argv[1]).resolve(strict=True)
assert os.environ.get("DISPLAY") and os.environ.get("MOHENG_TEST_XVFB") == "1"
calls = []
answered = threading.Event()


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        calls.append((self.path, request))
        outcome = {"guess": "可能是想让桥的轮廓在雨中更分明。", "evidence": [1]}
        item = {"message": {"content": json.dumps(outcome)}, "finish_reason": "stop"}
        if len(calls) == 2:
            item["finish_reason"] = "length"
        if len(calls) == 3:
            outcome["evidence"] = [99]
            item["message"]["content"] = json.dumps(outcome)
        if len(calls) == 4:
            item["message"]["content"] = "未按约定给出原文编号"
        body = json.dumps({"choices": [item]}).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
        answered.set()


def command(*args):
    return subprocess.check_output(["xdotool", *map(str, args)], timeout=15).decode().strip()


def wait_title(window, title):
    end = time.monotonic() + 10
    while title not in command("getwindowname", window):
        assert time.monotonic() < end, title
        time.sleep(0.1)
    time.sleep(0.4)


def main(home):
    (home / ".cache").mkdir()
    env = dict(os.environ, HOME=str(home), XDG_DATA_HOME=str(home / "data"),
               XDG_CONFIG_HOME=str(home / "config"), XDG_CACHE_HOME=str(home / ".cache"),
               XDG_RUNTIME_DIR=str(home), WINIT_UNIX_BACKEND="x11", XDG_SESSION_TYPE="x11")
    env.pop("WAYLAND_DISPLAY", None)
    env.pop("DBUS_SESSION_BUS_ADDRESS", None)
    root = home / "assets"
    root.mkdir()
    note = root / "说明.md"
    note.write_text("# 试作\n\n决定保留桥的轮廓。代价是桥面略暗。\n\n私密旁注仅用于测试。\n\n## AI 推测\n保留旧预测仅用于测试。\n")
    with socketserver.UnixStreamServer(str(home / ".cache/minicpm-v.sock"), Handler) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        subprocess.run([program, "--lineage-index", f"Art={root}"], env=env, check=True)
        args = [program, "--decisions", "Art/说明.md"]
        original = subprocess.check_output(args + ["--json"], env=env)
        proc = subprocess.Popen(args, env=env, cwd=home)
        try:
            window = command("search", "--sync", "--onlyvisible", "--pid", proc.pid, "--name", ".").splitlines()[0]
            command("windowfocus", window)
            command("windowsize", "--sync", window, 1460, 932)
            wait_title(window, "创作取舍")

            def key(k):
                command("key", "--window", window, k)
                time.sleep(0.35)

            def click(x, y):
                command("mousemove", "--window", window, x, y)
                time.sleep(0.12)
                command("click", 1)
                time.sleep(0.35)

            for k in ["2", "3", "Return", "1", "r", "3"]:
                key(k)
            assert not calls, "reading, switching tabs, refresh and Enter must never contact the model"
            click(1130, 172)
            assert answered.wait(5), "one explicit click must reach the local test service"
            assert len(calls) == 1
            endpoint, req = calls[0]
            assert endpoint == "/v1/chat/completions"
            assert req["model"] == "MiniCPM-V-4_5-Q4_K_M.gguf"
            assert req["chat_template_kwargs"] == {"enable_thinking": False}
            sent = json.dumps(req["messages"], ensure_ascii=False)
            assert "保留桥的轮廓" in sent and "桥面略暗" in sent
            for s in ("私密旁注", "旧预测", "说明.md", "Art/", "/home/", "/tmp/", "image_url"):
                assert s not in sent, s
            time.sleep(0.6)
            if os.getenv("MOHENG_TEST_SHOT"):
                subprocess.run(["import", "-window", window, os.environ["MOHENG_TEST_SHOT"]], check=True)
            click(1130, 172)
            assert len(calls) == 1, "a completed result has no click-through to another inference"
            click(1160, 285)
            wait_title(window, "说明.md:3")
            key("Escape")
            wait_title(window, "创作取舍 · 试作")
            assert len(calls) == 1, "following the model's citation must not start another request"
            for k in ["1", "3", "r", "3"]:
                key(k)
            assert len(calls) == 1, "no replay, even on refresh"
            assert original == subprocess.check_output(args + ["--json"], env=env)
            assert all("雨中更分明".encode() not in p.read_bytes() for p in home.rglob("*") if p.is_file())
            socket_path = home / ".cache/minicpm-v.sock"
            moved = socket_path.rename(socket_path.with_suffix(".absent"))
            click(1130, 172)
            assert len(calls) == 1, "missing local service has no remote fallback"
            moved.rename(socket_path)
            click(1130, 172)
            assert len(calls) == 3, "only a truncated reply gets a single retry"
            assert calls[2][1]["max_tokens"] > calls[1][1]["max_tokens"]
            assert calls[2][1]["messages"] == req["messages"]
            click(1130, 172)
            assert len(calls) == 4, "unsupported citation must leave a retry button"
            click(1130, 172)
            assert len(calls) == 5, "free text without citations must be discarded"
            key("r")
            key("3")
            note.write_text("# 新版本\n")
            click(1130, 172)
            assert len(calls) == 5, "stale notes must be re-read, never sent"
            # Q closes immediately. A second XSendEvent for keyup can race its teardown.
            command("keydown", "--window", window, "q")
            assert proc.wait(5) == 0
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(5)
            server.shutdown()


with tempfile.TemporaryDirectory() as tmp:
    main(pathlib.Path(tmp))
print("Native opt-in, minimal context, no replay, absent service, truncated reply, wrong citation, stale source and no persisted inference passed.")
