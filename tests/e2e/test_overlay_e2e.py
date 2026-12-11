import ctypes
import ctypes.wintypes as wt
import json
import os
import socket
import struct
import subprocess
import time
from pathlib import Path

import requests
from PIL import Image, ImageDraw

ROOT_DIR = Path(__file__).resolve().parents[2]
EXE_PATH = Path(os.environ.get("CHATOVERLAY_EXE") or (ROOT_DIR / "target" / "release" / "ChatOverlay.exe"))
SERVER_EXE_PATH = Path(os.environ.get("CHATOVERLAY_SERVER_EXE") or (ROOT_DIR / "target" / "release" / "chatoverlay-server.exe"))
LOG_PATH = EXE_PATH.parent / "ChatOverlay.log"
ARTIFACT_DIR = Path(__file__).resolve().parent / "artifacts"


def find_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def wait_http_ready(url: str, timeout: float = 10.0):
    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            r = requests.get(url, timeout=1.0)
            if r.status_code == 200:
                return
        except Exception:
            pass
        time.sleep(0.15)
    raise AssertionError(f"Server did not become ready at {url}")

user32 = ctypes.windll.user32
GWL_EXSTYLE = -20
WS_EX_TRANSPARENT = 0x00000020
WS_EX_TOPMOST = 0x00000008


class RECT(ctypes.Structure):
    _fields_ = [("left", wt.LONG), ("top", wt.LONG), ("right", wt.LONG), ("bottom", wt.LONG)]


def enum_windows_for_pid(pid: int):
    matches = []

    @ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def cb(hwnd, _lp):
        proc_id = wt.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(proc_id))
        if proc_id.value == pid:
            buf = ctypes.create_unicode_buffer(256)
            user32.GetWindowTextW(hwnd, buf, 256)
            r = RECT()
            user32.GetWindowRect(hwnd, ctypes.byref(r))
            vis = bool(user32.IsWindowVisible(hwnd))
            ex = user32.GetWindowLongW(hwnd, GWL_EXSTYLE)
            matches.append((hwnd, buf.value, vis, (r.left, r.top, r.right, r.bottom), ex))
        return True

    user32.EnumWindows(cb, 0)
    return matches


def find_main_overlay_window(pid: int):
    for hwnd, title, vis, rect, ex in enum_windows_for_pid(pid):
        w = rect[2] - rect[0]
        h = rect[3] - rect[1]
        if "ChatOverlay" in title and w >= 100 and h >= 100:
            return hwnd, title, vis, rect, ex
    return None


def wait_until(pred, timeout=10.0, interval=0.1, desc="condition"):
    deadline = time.time() + timeout
    last_err = None
    while time.time() < deadline:
        try:
            res = pred()
            if res:
                return res
        except Exception as exc:
            last_err = exc
        time.sleep(interval)
    raise AssertionError(f"Timed out waiting for {desc} (last_err={last_err})")


def composite_rgba_over_mock_game(rgba_path: Path, out_png: Path):
    data = rgba_path.read_bytes()
    w, h = struct.unpack("<II", data[:8])
    fg = Image.frombytes("RGBA", (w, h), data[8:])

    # Render realistic bright/sky mock Roblox viewport behind the transparent overlay
    bg = Image.new("RGBA", (max(w + 40, 620), max(h + 80, 660)), (118, 162, 208, 255))
    draw = ImageDraw.Draw(bg)
    # Mock Roblox top-left [R] and [= chat] pills (44px tall at y=11..55)
    draw.ellipse([16, 11, 59, 55], fill=(18, 18, 22, 232))
    draw.rounded_rectangle([68, 11, 164, 55], radius=22, fill=(18, 18, 22, 232))
    # Mock bright UI card in background to verify text readability / outline
    draw.rounded_rectangle([40, 120, 440, 200], radius=24, fill=(235, 238, 244, 255))
    draw.text((160, 152), "Dealership", fill=(60, 65, 75, 255))

    bg.alpha_composite(fg, (8, 8))
    bg.save(out_png)


MOCK_GAME_SCRIPT = r'''
import tkinter as tk
root = tk.Tk()
root.title("MockRobloxWindow")
root.geometry("960x640+80+80")
root.configure(bg="#2b4c7e")
root.mainloop()
'''


def test_overlay_lifecycle_and_visual_stages(tmp_path):
    assert EXE_PATH.exists(), f"Missing release binary: {EXE_PATH}"
    server_exe = SERVER_EXE_PATH if SERVER_EXE_PATH.exists() else (ROOT_DIR / "target" / "debug" / "chatoverlay-server.exe")
    assert server_exe.exists(), f"Missing server binary: {server_exe}"
    if LOG_PATH.exists():
        try:
            LOG_PATH.unlink()
        except OSError:
            pass

    ARTIFACT_DIR.mkdir(parents=True, exist_ok=True)
    e2e_shot_dir = tmp_path / "shots"
    e2e_shot_dir.mkdir(parents=True, exist_ok=True)

    port = find_free_port()
    base_url = f"http://127.0.0.1:{port}"
    ws_url = f"ws://127.0.0.1:{port}/ws"
    db_path = tmp_path / "overlay_e2e.db"

    server_env = os.environ.copy()
    server_env["BIND_ADDR"] = f"127.0.0.1:{port}"
    server_env["DATABASE_URL"] = f"sqlite://{db_path.as_posix()}"
    server_env["JWT_SECRET"] = "e2e-jwt-secret-must-be-at-least-32bytes!"
    server_env["IP_HASH_SALT"] = "e2e-ip-salt"
    server_env["ADMIN_API_KEY"] = "e2e-super-secret-admin-key-32bytes!!"

    appdata = tmp_path / "AppData" / "Roaming"
    localappdata = tmp_path / "AppData" / "Local"
    tempdir = tmp_path / "Temp"
    cfg_dir = appdata / "ChatOverlay" / "ChatOverlay" / "config"
    rblx_logs = localappdata / "Roblox" / "logs"
    rblx_ls = localappdata / "Roblox" / "LocalStorage"
    for p in (cfg_dir, rblx_logs, rblx_ls, tempdir):
        p.mkdir(parents=True, exist_ok=True)

    (rblx_ls / "appStorage.json").write_text(
        json.dumps({"UserId": "999000111", "Username": "e2e_tester", "DisplayName": "e2e_tester"}),
        encoding="utf-8",
    )
    (rblx_logs / "0.748.0_Player_test_last.log").write_text(
        "2026-11-28T19:05:50Z [FLog::LogWin32BTId] cookie => rbxuid=999000111\n"
        "2026-11-28T19:05:59Z [FLog::Output] ! Joining game 'e2e-test-job-0001' place 891852901 at 128.116.5.33\n",
        encoding="utf-8",
    )

    mock_script_path = tmp_path / "mock_game.py"
    mock_script_path.write_text(MOCK_GAME_SCRIPT, encoding="utf-8")

    (cfg_dir / "config.json").write_text(
        json.dumps(
            {
                "api_base": base_url,
                "ws_url": ws_url,
                "rp_mode": True,
                "rp_color": "#C2A2DA",
                "only_when_game_active": False,
                "target_process_name": "python.exe",
                "bare_slash_hotkey": True,
                "auto_layout_fix": False,
                "ui_scale": 1.0,
            }
        ),
        encoding="utf-8",
    )

    env = os.environ.copy()
    env["APPDATA"] = str(appdata)
    env["LOCALAPPDATA"] = str(localappdata)
    env["TEMP"] = str(tempdir)
    env["TMP"] = str(tempdir)
    env["CHATOVERLAY_E2E_DIR"] = str(e2e_shot_dir)

    server_proc = None
    game_proc = None
    overlay_proc = None
    try:
        server_proc = subprocess.Popen([str(server_exe)], env=server_env)
        wait_http_ready(f"{base_url}/health")

        game_proc = subprocess.Popen([os.sys.executable, str(mock_script_path)])
        wait_until(
            lambda: next(
                (w for w in enum_windows_for_pid(game_proc.pid) if "MockRobloxWindow" in w[1] and w[2]),
                None,
            ),
            desc="mock game window",
        )

        overlay_proc = subprocess.Popen([str(EXE_PATH)], env=env)
        wait_until(
            lambda: (lambda w: w if (w and w[2]) else None)(find_main_overlay_window(overlay_proc.pid)),
            timeout=10.0,
            desc="ChatOverlay visible and anchored to mock game",
        )

        # Wait for all 7 E2E visual stage captures (passive, input, settings, collapsed, emoji_large, emoji_shrunk, blur_tabs_typing)
        wait_until(
            lambda: all((e2e_shot_dir / f"stage_{i}.rgba").exists() for i in range(7)),
            timeout=15.0,
            desc="all 7 rendered RGBA frames captured",
        )

        ov_hwnd, _, ov_vis, ov_rect, ov_ex = find_main_overlay_window(overlay_proc.pid)
        assert ov_vis, "Overlay should be visible"
        assert ov_ex & WS_EX_TOPMOST, f"Missing WS_EX_TOPMOST (ex=0x{ov_ex:x})"
        assert ov_ex & WS_EX_TRANSPARENT, f"Missing WS_EX_TRANSPARENT outside UI (ex=0x{ov_ex:x})"
        assert ov_rect[0] >= 80 and ov_rect[1] >= 110, f"Overlay did not anchor to mock game: {ov_rect}"

        names = [
            "01_passive_chat.png",
            "02_input_active.png",
            "03_settings_open.png",
            "04_collapsed_pill.png",
            "05_emoji_large.png",
            "06_emoji_shrunk.png",
            "07_blur_tabs_typing.png",
        ]
        for idx, name in enumerate(names):
            composite_rgba_over_mock_game(e2e_shot_dir / f"stage_{idx}.rgba", ARTIFACT_DIR / name)

        # Verify admin panel UI + gradient tag API on the live test server
        adm_html = requests.get(f"{base_url}/admin", timeout=3.0).text
        assert "modalTagsFollowColor" in adm_html
        assert "btnModalSaveAppearance" in adm_html
        sess = requests.Session()
        r_login = sess.post(
            f"{base_url}/api/admin/session",
            json={"admin_key": server_env["ADMIN_API_KEY"]},
            timeout=3.0,
        )
        assert r_login.status_code == 200, r_login.text
        csrf = r_login.json()["csrf_token"]
        r_tags = sess.post(
            f"{base_url}/api/admin/user-tags",
            headers={"X-CSRF-Token": csrf},
            json={
                "external_user_id": "999000111",
                "custom_prefix": "[ADMIN]",
                "custom_prefix_color": "grad:#64B5F6,#C084FC",
                "custom_nick": "TesterPrime",
                "custom_suffix": "[VIP]",
                "custom_suffix_color": "shimmer:#64B5F6,#F472B6",
            },
            timeout=3.0,
        )
        assert r_tags.status_code == 200, r_tags.text
        r_detail = sess.get(f"{base_url}/api/admin/user-detail?q=999000111", timeout=3.0)
        assert r_detail.status_code == 200
        detail = r_detail.json()
        assert detail["custom_prefix_color"] == "grad:#64B5F6,#C084FC"
        assert detail["custom_suffix_color"] == "shimmer:#64B5F6,#F472B6"

        assert LOG_PATH.exists() and LOG_PATH.stat().st_size > 200, "ChatOverlay.log missing or empty"
        log_text = LOG_PATH.read_text(encoding="utf-8", errors="replace")
        for expected in [
            "ChatOverlay started",
            "Win32 overlay window initialized",
            "Target game window bound",
            "Authenticated",
            "WebSocket connected",
            "Subscribing to detected room",
            "E2E screenshot saved",
        ]:
            assert expected in log_text, f"Expected log entry missing: {expected}"
    finally:
        for p in (overlay_proc, game_proc, server_proc):
            if p and p.poll() is None:
                p.kill()
