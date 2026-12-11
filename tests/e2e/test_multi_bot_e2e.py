import asyncio
import os
import socket
import subprocess
import time
from pathlib import Path

import aiohttp
import msgspec
import pytest
import requests

ROOT_DIR = Path(__file__).resolve().parents[2]


def find_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def find_server_exe() -> Path:
    env_path = os.environ.get("CHATOVERLAY_SERVER_EXE")
    if env_path:
        p = Path(env_path)
        if p.exists():
            return p
    for cand in (
        ROOT_DIR / "target" / "release" / "chatoverlay-server.exe",
        ROOT_DIR / "target" / "debug" / "chatoverlay-server.exe",
    ):
        if cand.exists():
            return cand
    raise AssertionError("chatoverlay-server.exe not found; set CHATOVERLAY_SERVER_EXE or build server")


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


async def ws_recv_until(ws, pred, timeout: float = 5.0):
    deadline = time.time() + timeout
    seen = []
    while time.time() < deadline:
        rem = max(0.1, deadline - time.time())
        msg = await ws.receive(timeout=rem)
        if msg.type == aiohttp.WSMsgType.BINARY:
            pkt = msgspec.msgpack.decode(msg.data)
            seen.append(pkt)
            if pred(pkt):
                return pkt
        elif msg.type in (aiohttp.WSMsgType.CLOSE, aiohttp.WSMsgType.CLOSED, aiohttp.WSMsgType.ERROR):
            break
    raise AssertionError(f"Timed out waiting for WS packet; seen={seen}")


def test_multi_bot_sync_dm_badges_security_and_admin(tmp_path):
    server_exe = find_server_exe()
    port = find_free_port()
    base_url = f"http://127.0.0.1:{port}"
    ws_url = f"ws://127.0.0.1:{port}/ws"
    db_path = tmp_path / "e2e_test.db"
    admin_key = "e2e-super-secret-admin-key-32bytes!!"

    env = os.environ.copy()
    env["BIND_ADDR"] = f"127.0.0.1:{port}"
    env["DATABASE_URL"] = f"sqlite://{db_path.as_posix()}"
    env["JWT_SECRET"] = "e2e-jwt-secret-must-be-at-least-32bytes!"
    env["IP_HASH_SALT"] = "e2e-ip-salt"
    env["ADMIN_API_KEY"] = admin_key
    env["ADMIN_USERNAMES"] = "admin"
    env["RUST_LOG"] = "chatoverlay_server=info"

    proc = subprocess.Popen([str(server_exe)], env=env, cwd=str(tmp_path))
    try:
        wait_http_ready(f"{base_url}/health")

        async def scenario():
            jar = aiohttp.CookieJar(unsafe=True)
            async with aiohttp.ClientSession(cookie_jar=jar) as session:
                # 1) Authenticate 3 bots
                async def auth_bot(dk: str, hwid: str, gid: str, gname: str):
                    async with session.post(
                        f"{base_url}/api/auth/auto",
                        json={
                            "device_key": dk,
                            "hwid_hash": hwid,
                            "game_user_id": gid,
                            "game_username": gname,
                            "display_name": gname,
                        },
                    ) as resp:
                        assert resp.status == 200, await resp.text()
                        return await resp.json()

                alice = await auth_bot("alice_device_key_000000000000000001", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "111001", "AliceBot")
                bob = await auth_bot("bob_device_key_00000000000000000002", "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", "222002", "BobBot")
                charlie = await auth_bot("charlie_device_key_0000000000000003", "cccccccccccccccccccccccccccccccc", "333003", "CharlieBot")

                alice_id = alice["user"]["id"]
                bob_id = bob["user"]["id"]
                room = "inst:891852901:e2e-room-1"

                # 2) Admin logs in & checks file-only login HTML + SSE live events stream
                async with session.get(f"{base_url}/admin") as resp:
                    assert resp.status == 200
                    admin_html = await resp.text()
                    assert 'id="keyFileInput"' in admin_html
                    assert 'id="adminKey"' not in admin_html

                async with session.post(f"{base_url}/api/admin/session", json={"admin_key": admin_key}) as resp:
                    assert resp.status == 200
                    csrf = (await resp.json())["csrf_token"]
                adm_hdrs = {"X-CSRF-Token": csrf}

                sse_resp = await session.get(f"{base_url}/api/admin/events")
                assert sse_resp.status == 200
                assert "text/event-stream" in sse_resp.headers.get("Content-Type", "")

                for badge in ("verified", "alpha_tester"):
                    async with session.post(
                        f"{base_url}/api/admin/badge/grant",
                        headers=adm_hdrs,
                        json={"user_id": alice_id, "external_user_id": "111001", "badge_id": badge, "note": "e2e"},
                    ) as resp:
                        assert resp.status == 200, await resp.text()

                async with session.post(
                    f"{base_url}/api/admin/color",
                    headers=adm_hdrs,
                    json={"user_id": alice_id, "external_user_id": "111001", "color": "shimmer:#FF8A65,#C084FC"},
                ) as resp:
                    assert resp.status == 200, await resp.text()

                # Switching to a second Roblox account on the SAME device_key must create a separate profile
                # without inheriting Alice's verification or overwriting Alice's identity!
                alice_alt = await auth_bot("alice_device_key_000000000000000001", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "999111", "AliceAlt")
                assert alice_alt["user"]["id"] != alice_id
                assert alice_alt["user"]["username"] == "AliceAlt"
                assert alice_alt["user"]["verified"] is False
                assert alice_alt["user"]["external_user_id"] == "999111"

                # Switching back to Alice's verified Roblox ID on the same device_key restores Alice
                alice_again = await auth_bot("alice_device_key_000000000000000001", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "111001", "AliceBot")
                assert alice_again["user"]["id"] == alice_id
                assert alice_again["user"]["verified"] is True
                assert alice_again["user"]["external_user_id"] == "111001"
                alice = alice_again

                # Verify short/forged version code ("5" or legacy "co-v4-20261129") is rejected
                ws_bad_ver = await session.ws_connect(ws_url)
                await ws_bad_ver.send_bytes(msgspec.msgpack.encode({
                    "op": "HELLO",
                    "d": {
                        "protocol_version": 5,
                        "client_hash": "5",
                        "access_token": alice["access_token"],
                        "hwid_hash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                        "game_user_id": "111001",
                        "game_username": "AliceBot",
                    },
                }))
                err_ver = await ws_recv_until(ws_bad_ver, lambda p: p.get("op") == "ERROR")
                assert err_ver["d"]["code"] == "unsupported_version"
                await ws_bad_ver.close()

                # Verify public register cannot claim ADMIN_USERNAMES
                async with session.post(
                    f"{base_url}/api/auth/register",
                    json={"username": "admin", "password": "Password123!", "display_name": "Admin"},
                ) as resp:
                    assert resp.status == 403

                build_v5 = "e2e_build_code_official_v5_0000000000000000000000000000000000001"
                build_other = "e2e_build_code_isolated_other_0000000000000000000000000000000002"

                # 3) Connect Alice and Bob via MessagePack WebSocket
                ws_a = await session.ws_connect(ws_url)
                ws_b = await session.ws_connect(ws_url)

                await ws_a.send_bytes(msgspec.msgpack.encode({
                    "op": "HELLO",
                    "d": {
                        "protocol_version": 5,
                        "client_hash": build_v5,
                        "access_token": alice["access_token"],
                        "hwid_hash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                        "game_user_id": "111001",
                        "game_username": "AliceBot",
                    },
                }))
                welcome_a = await ws_recv_until(ws_a, lambda p: p.get("op") == "WELCOME")
                assert welcome_a["d"]["user"]["verified"] is True
                assert "verified" not in welcome_a["d"]["user"]["badges"]
                assert "alpha_tester" in welcome_a["d"]["user"]["badges"]

                await ws_b.send_bytes(msgspec.msgpack.encode({
                    "op": "HELLO",
                    "d": {
                        "protocol_version": 5,
                        "client_hash": build_v5,
                        "access_token": bob["access_token"],
                        "hwid_hash": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                        "game_user_id": "222002",
                        "game_username": "BobBot",
                    },
                }))
                await ws_recv_until(ws_b, lambda p: p.get("op") == "WELCOME")

                # Alice switches active badge to alpha_tester and toggles hide_verification globally
                await ws_a.send_bytes(msgspec.msgpack.encode({
                    "op": "SET_ACTIVE_BADGE",
                    "d": {"badge_id": "alpha_tester"},
                }))
                w2 = await ws_recv_until(ws_a, lambda p: p.get("op") == "WELCOME")
                assert w2["d"]["user"]["active_badge"] == "alpha_tester"

                await ws_a.send_bytes(msgspec.msgpack.encode({
                    "op": "SET_HIDE_VERIFICATION",
                    "d": {"hide": True},
                }))
                w3 = await ws_recv_until(ws_a, lambda p: p.get("op") == "WELCOME")
                assert w3["d"]["user"]["verified"] is True
                assert w3["d"]["user"]["hide_verification"] is True

                # Both subscribe to game room -> verify live RoomMembers, RoomMemberJoined, and RoomOnlineCount == 2
                await ws_a.send_bytes(msgspec.msgpack.encode({"op": "SUBSCRIBE_ROOM", "d": {"room_id": room}}))
                members_a = await ws_recv_until(ws_a, lambda p: p.get("op") == "ROOM_MEMBERS")
                assert alice_id in members_a["d"]["user_ids"]

                await ws_b.send_bytes(msgspec.msgpack.encode({"op": "SUBSCRIBE_ROOM", "d": {"room_id": room}}))
                await ws_recv_until(ws_b, lambda p: p.get("op") == "ROOM_HISTORY")
                cnt_pkt = await ws_recv_until(ws_a, lambda p: p.get("op") == "ROOM_ONLINE_COUNT" and p["d"]["count"] == 2)
                assert cnt_pkt["d"]["room_id"] == room
                joined_b_on_a = await ws_recv_until(
                    ws_a,
                    lambda p: p.get("op") == "ROOM_MEMBER_JOINED" and p["d"]["user_id"] == bob_id,
                )
                assert joined_b_on_a["d"]["room_id"] == room

                # Verify live RoomMemberLeft when Bob unsubscribes, and RoomMemberJoined when Bob rejoins
                await ws_b.send_bytes(msgspec.msgpack.encode({"op": "UNSUBSCRIBE_ROOM", "d": {"room_id": room}}))
                await ws_recv_until(ws_b, lambda p: p.get("op") == "UNSUBSCRIBED")
                left_b_on_a = await ws_recv_until(
                    ws_a,
                    lambda p: p.get("op") == "ROOM_MEMBER_LEFT" and p["d"]["user_id"] == bob_id,
                )
                assert left_b_on_a["d"]["room_id"] == room

                await ws_b.send_bytes(msgspec.msgpack.encode({"op": "SUBSCRIBE_ROOM", "d": {"room_id": room}}))
                await ws_recv_until(ws_b, lambda p: p.get("op") == "ROOM_HISTORY")
                rejoined_b_on_a = await ws_recv_until(
                    ws_a,
                    lambda p: p.get("op") == "ROOM_MEMBER_JOINED" and p["d"]["user_id"] == bob_id,
                )
                assert rejoined_b_on_a["d"]["room_id"] == room

                # Verify SSE live stream delivered admin_update events (e.g. presence_changed / user_changed)
                sse_chunk = await asyncio.wait_for(sse_resp.content.read(1024), timeout=3.0)
                assert b"event: admin_update" in sse_chunk
                sse_resp.close()

                # Admin sets custom prefix/nick/suffix and checks paginated user list
                async with session.post(
                    f"{base_url}/api/admin/user-tags",
                    headers=adm_hdrs,
                    json={
                        "user_id": alice_id,
                        "external_user_id": "111001",
                        "custom_prefix": "[DEV]",
                        "custom_prefix_color": "#00FFAA",
                        "custom_nick": "AliceCustom",
                        "custom_suffix": "[STAR]",
                        "custom_suffix_color": None,
                    },
                ) as resp:
                    assert resp.status == 200, await resp.text()
                async with session.get(f"{base_url}/api/admin/users?page=1&limit=100&sort=last_seen") as resp:
                    assert resp.status == 200
                    users_page = await resp.json()
                    assert users_page["total"] >= 3
                    alice_row = next(u for u in users_page["items"] if u["id"] == alice_id)
                    assert alice_row["custom_nick"] == "AliceCustom"
                    assert alice_row["custom_prefix_color"] == "#00FFAA"
                    assert alice_row["is_online"] is True
                    assert alice_row["last_seen_at"] > 0

                # Alice sends message -> Bob receives with active_badge, custom color & hidden verification
                await ws_a.send_bytes(msgspec.msgpack.encode({
                    "op": "SEND_MESSAGE",
                    "d": {"room_id": room, "text": "Привет от Алисы!", "client_nonce": "n1"},
                }))
                msg_b = await ws_recv_until(ws_b, lambda p: p.get("op") == "MESSAGE_CREATE")
                assert msg_b["d"]["message"]["text"] == "Привет от Алисы!"
                assert msg_b["d"]["message"]["author"]["active_badge"] == "alpha_tester"
                assert msg_b["d"]["message"]["author"]["hide_verification"] is True
                assert msg_b["d"]["message"]["author"]["role_color"] == "shimmer:#FF8A65,#C084FC"

                # 4) Alice sends DM to Bob (Bob has NOT subscribed to dm room!) -> Bob receives DM_INCOMING
                dm_id = f"dm:{min(alice_id, bob_id)}:{max(alice_id, bob_id)}"
                await ws_a.send_bytes(msgspec.msgpack.encode({"op": "SUBSCRIBE_ROOM", "d": {"room_id": dm_id}}))
                await ws_recv_until(ws_a, lambda p: p.get("op") == "ROOM_HISTORY")
                await ws_a.send_bytes(msgspec.msgpack.encode({
                    "op": "SEND_MESSAGE",
                    "d": {"room_id": dm_id, "text": "Секретное ЛС", "client_nonce": "dm1"},
                }))
                dm_b = await ws_recv_until(ws_b, lambda p: p.get("op") == "DM_INCOMING")
                assert dm_b["d"]["message"]["text"] == "Секретное ЛС"
                assert dm_b["d"]["peer"]["id"] == alice_id

                # 5) Charlie joins with a DIFFERENT build code in the SAME room -> isolated from build_v5 messages & DMs!
                ws_c_old = await session.ws_connect(ws_url)
                await ws_c_old.send_bytes(msgspec.msgpack.encode({
                    "op": "HELLO",
                    "d": {
                        "protocol_version": 5,
                        "client_hash": build_other,
                        "access_token": charlie["access_token"],
                        "hwid_hash": "cccccccccccccccccccccccccccccccc",
                        "game_user_id": "333003",
                        "game_username": "CharlieBot",
                    },
                }))
                await ws_recv_until(ws_c_old, lambda p: p.get("op") == "WELCOME")
                await ws_c_old.send_bytes(msgspec.msgpack.encode({"op": "SUBSCRIBE_ROOM", "d": {"room_id": room}}))
                hist_old = await ws_recv_until(ws_c_old, lambda p: p.get("op") == "ROOM_HISTORY")
                assert hist_old["d"]["messages"] == []

                await ws_c_old.send_bytes(msgspec.msgpack.encode({
                    "op": "SEND_MESSAGE",
                    "d": {"room_id": room, "text": "Только для v3", "client_nonce": "old1"},
                }))
                msg_old_self = await ws_recv_until(ws_c_old, lambda p: p.get("op") == "MESSAGE_CREATE")
                assert msg_old_self["d"]["message"]["text"] == "Только для v3"
                # Drain Alice's own DM echo (`n1` was already consumed while waiting for DM ROOM_HISTORY)
                await ws_recv_until(ws_a, lambda p: p.get("op") == "MESSAGE_CREATE" and p["d"].get("client_nonce") == "dm1")

                # Ensure v4 Alice did NOT receive v3 Charlie's message
                try:
                    leaked = await ws_recv_until(
                        ws_a,
                        lambda p: p.get("op") == "MESSAGE_CREATE" and p["d"]["message"]["text"] == "Только для v3",
                        timeout=0.35,
                    )
                    raise AssertionError(f"v4 client received v3 message: {leaked}")
                except (AssertionError, TimeoutError, asyncio.TimeoutError) as exc:
                    if isinstance(exc, AssertionError) and "Timed out waiting for WS packet" not in str(exc):
                        raise
                await ws_c_old.close()

                # 6) Charlie switches to build_v5 and gets build_v5 RoomHistory, then attempts to spoof Alice's verified Roblox ID
                ws_c = await session.ws_connect(ws_url)
                await ws_c.send_bytes(msgspec.msgpack.encode({
                    "op": "HELLO",
                    "d": {
                        "protocol_version": 5,
                        "client_hash": build_v5,
                        "access_token": charlie["access_token"],
                        "hwid_hash": "cccccccccccccccccccccccccccccccc",
                        "game_user_id": "111001",  # Spoofing Alice's verified ID!
                        "game_username": "AliceBot",
                    },
                }))
                await ws_recv_until(ws_c, lambda p: p.get("op") == "WELCOME")
                await ws_c.send_bytes(msgspec.msgpack.encode({"op": "SUBSCRIBE_ROOM", "d": {"room_id": room}}))
                hist_c = await ws_recv_until(ws_c, lambda p: p.get("op") == "ROOM_HISTORY")
                assert len(hist_c["d"]["messages"]) >= 1

                # Verify security alert was logged for Charlie's spoof attempt
                async with session.get(f"{base_url}/api/admin/alerts") as resp:
                    assert resp.status == 200
                    alerts = await resp.json()
                    assert any(a["alert_type"] == "verified_claim_attempt" for a in alerts)

                # 5b) Typing indicator broadcast + online sort (in_game 🟢 vs overlay-only 🟠 vs offline)
                await ws_a.send_bytes(msgspec.msgpack.encode({
                    "op": "TYPING",
                    "d": {"room_id": room, "is_typing": True},
                }))
                typing_pkt = await ws_recv_until(ws_b, lambda p: p.get("op") == "TYPING_STATE")
                assert typing_pkt["d"]["user_id"] == alice_id
                assert typing_pkt["d"]["is_typing"] is True

                await ws_b.send_bytes(msgspec.msgpack.encode({"op": "UNSUBSCRIBE_ROOM", "d": {"room_id": room}}))
                await ws_recv_until(ws_b, lambda p: p.get("op") == "UNSUBSCRIBED")

                async with session.get(f"{base_url}/api/admin/users?sort=online") as resp:
                    assert resp.status == 200
                    users_page = await resp.json()
                    by_id = {u["id"]: u for u in users_page["items"]}
                    assert by_id[alice_id]["in_game"] is True
                    assert by_id[alice_id]["is_online"] is True
                    assert by_id[bob_id]["is_online"] is True
                    assert by_id[bob_id]["in_game"] is False
                    ordered_ids = [u["id"] for u in users_page["items"]]
                    assert ordered_ids.index(alice_id) < ordered_ids.index(bob_id)

                await ws_b.send_bytes(msgspec.msgpack.encode({"op": "SUBSCRIBE_ROOM", "d": {"room_id": room}}))
                await ws_recv_until(ws_b, lambda p: p.get("op") == "ROOM_HISTORY")

                # 6) Report & Ban Charlie -> Charlie is immediately kicked over WS
                await ws_c.send_bytes(msgspec.msgpack.encode({
                    "op": "SEND_MESSAGE",
                    "d": {"room_id": room, "text": "Плохое сообщение", "client_nonce": "c1"},
                }))
                c_msg_on_b = await ws_recv_until(
                    ws_b,
                    lambda p: p.get("op") == "MESSAGE_CREATE" and p["d"]["message"]["author"]["id"] == charlie["user"]["id"],
                )
                c_msg_id = c_msg_on_b["d"]["message"]["id"]

                await ws_b.send_bytes(msgspec.msgpack.encode({
                    "op": "REPORT_MESSAGE",
                    "d": {"room_id": room, "message_id": c_msg_id, "reason": "Спам"},
                }))
                await ws_recv_until(ws_b, lambda p: p.get("op") == "REPORT_SUBMITTED")

                async with session.get(f"{base_url}/api/admin/reports") as resp:
                    reports = await resp.json()
                    assert len(reports) == 1
                    rep_id = reports[0]["id"]
                    assert reports[0]["message_id"] == c_msg_id

                # Telegram-style HTML full chat transcript viewer for the open report
                async with session.get(f"{base_url}/admin/reports/{rep_id}/chat") as resp:
                    assert resp.status == 200
                    chat_html = await resp.text()
                    assert "Привет от Алисы!" in chat_html
                    assert "Плохое сообщение" in chat_html
                    assert 'id="reported"' in chat_html

                async with session.post(
                    f"{base_url}/api/admin/ban",
                    headers=adm_hdrs,
                    json={
                        "report_id": rep_id,
                        "target_user_id": charlie["user"]["id"],
                        "external_user_id": "333003",
                        "reason": "Спам",
                        "duration_hours": 24,
                        "ban_ip": True,
                        "ban_hwid": True,
                        "ban_external_id": True,
                        "delete_messages": True,
                    },
                ) as resp:
                    assert resp.status == 200
                    ban_id = (await resp.json())["ban_id"]

                purge_pkt = await ws_recv_until(ws_b, lambda p: p.get("op") == "PURGE_USER_MESSAGES")
                assert charlie["user"]["id"] in purge_pkt["d"]["user_ids"]

                kicked = await ws_recv_until(ws_c, lambda p: p.get("op") == "ERROR")
                assert kicked["d"]["code"] == "banned"

                # User Detail endpoint check
                async with session.get(f"{base_url}/api/admin/user-detail?q=111001") as resp:
                    assert resp.status == 200
                    detail = await resp.json()
                    assert detail["id"] == alice_id
                    assert "alpha_tester" in detail["badges"]

                await ws_a.close()
                await ws_b.close()
                await ws_c.close()

                # Revoke localhost test IP ban so Alice (on same 127.0.0.1) can reconnect
                async with session.post(
                    f"{base_url}/api/admin/bans/{ban_id}/revoke",
                    headers=adm_hdrs,
                ) as resp:
                    assert resp.status == 200

                # Reconnect after everyone left (room emptied from RAM): Alice still gets persisted history,
                # and Charlie's deleted message stays purged from SQLite!
                ws_a2 = await session.ws_connect(ws_url)
                await ws_a2.send_bytes(msgspec.msgpack.encode({
                    "op": "HELLO",
                    "d": {
                        "protocol_version": 5,
                        "client_hash": build_v5,
                        "access_token": alice["access_token"],
                        "hwid_hash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                        "game_user_id": "111001",
                        "game_username": "AliceBot",
                    },
                }))
                await ws_recv_until(ws_a2, lambda p: p.get("op") == "WELCOME")
                await ws_a2.send_bytes(msgspec.msgpack.encode({"op": "SUBSCRIBE_ROOM", "d": {"room_id": room}}))
                hist_after = await ws_recv_until(ws_a2, lambda p: p.get("op") == "ROOM_HISTORY")
                texts_after = [m["text"] for m in hist_after["d"]["messages"]]
                assert "Привет от Алисы!" in texts_after
                assert "Плохое сообщение" not in texts_after
                await ws_a2.close()

        asyncio.run(scenario())
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=5)
