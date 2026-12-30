"""Exercise real Tern panes against an isolated Spotifast CLI fixture.

Run: python3 integrations/tern-spotifast/test_player.py
Needs the Tern desktop CLI. TERN_TEST_HEADLESS=1 runs its offscreen renderer.
Never reads credentials or changes the user's actual playback or Tern config.
"""

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import unittest


PLUGIN = Path(__file__).resolve().parent
TERN = shutil.which("tern")
HEADLESS = os.environ.get("TERN_TEST_HEADLESS") == "1"
FIXTURE = r'''
import hashlib, json, sys, time
from pathlib import Path
root = Path(__file__).parent
data = json.loads((root / "state.json").read_text())
args = sys.argv[1:]
def native_session():
    live_path = root / "live_session.json"
    return json.loads((live_path if live_path.exists() else root / "session.json").read_text())
def native_snapshot():
    session = native_session()
    rows = [{"uri": r["uri"], "title": r.get("name", "Untitled"),
             "artist": ", ".join(a["name"] for a in r.get("artists", [])),
             "duration": r.get("duration_ms", 0) // 1000} for r in session["last_queue_rows"]]
    stopped = data.get("raw", "").strip() == "stopped"
    current = None if stopped else session.get("last_track")
    context = None if stopped else session.get("last_context")
    version = hashlib.sha256(json.dumps([current, context, rows]).encode()).hexdigest()
    return dict(available=True, source=data.get("queue_source", "saved_resume" if stopped else "local_engine"),
                selectable=not data.get("pending_select") and not data.get("queue_unanchored"), version=version,
                current_uri=current, context_uri=context, rows=rows,
                selection=data.get("selection"), message=data.get("queue_message"))
if data.get("pending_select") and time.time() >= data["pending_select"]["ready_at"] and not data.get("ignore_selection"):
    pending = data.pop("pending_select")
    session = native_session()
    chosen = session["last_queue_rows"][pending["index"] - 1]
    session["last_queue_rows"] = session["last_queue_rows"][pending["index"]:]
    session["last_track"] = chosen["uri"]
    data.update(title=chosen["name"], artist=chosen["artists"][0]["name"], duration=chosen["duration_ms"],
                position=0, state="playing", playback_at=time.time())
    data.pop("raw", None)
    data["selection"] = dict(token=pending["token"], uri=chosen["uri"], status="confirmed")
    (root / "live_session.json").write_text(json.dumps(session))
    if not data.get("delay_queue_save"):
        (root / "session.json").write_text(json.dumps(session))
    (root / "state.json").write_text(json.dumps(data))
if args == ["queue", "--raw"]:
    if data.get("error") or data.get("native_queue_error"):
        print(data.get("error") or data["native_queue_error"], file=sys.stderr)
        sys.exit(1)
    snapshot = native_snapshot()
    (root / "queue-observed.json").write_text(json.dumps(snapshot.get("selection")))
    print(json.dumps(snapshot))
    sys.exit(0)
if args and args[0] == "queue-play":
    with (root / "commands.jsonl").open("a") as log:
        log.write(json.dumps(args) + "\n")
    if data.get("command_error"):
        print(data["command_error"], file=sys.stderr)
        sys.exit(1)
    version, index, uri, token = args[1], int(args[2]), args[3], args[4]
    snapshot = native_snapshot()
    if snapshot["version"] != version or snapshot["rows"][index-1]["uri"] != uri:
        data["selection"] = dict(token=token, uri=uri, status="error", error="The queue changed. Choose the song again.")
    elif data.get("selection_error"):
        data["selection"] = dict(token=token, uri=uri, status="error", error=data["selection_error"])
    else:
        data["selection"] = dict(token=token, uri=uri, status="pending")
        data["pending_select"] = dict(index=index, token=token, ready_at=time.time()+data.get("selection_delay", 0))
    (root / "state.json").write_text(json.dumps(data))
    sys.exit(0)
if args == ["now-playing", "--raw"]:
    if data.get("preview_selection") and data.get("pending_select"):
        pending = data["pending_select"]
        row = native_session()["last_queue_rows"][pending["index"] - 1]
        data = dict(data, title=row["name"], artist=row["artists"][0]["name"],
                    duration=row["duration_ms"], position=0)
    if data.get("playback_at") and data["state"] == "playing":
        data["position"] = int((time.time() - data["playback_at"]) * 1000)
    if data.get("error"):
        print(data["error"], file=sys.stderr)
        sys.exit(1)
    if "raw" in data:
        print(data["raw"])
    else:
        print("\t".join(str(data[k]) for k in
            ["state", "title", "artist", "album", "position", "duration",
             "volume", "shuffle", "repeat", "art", "saved", "device"]))
else:
    time.sleep(data.get("command_delay", 0))
    with (root / "commands.jsonl").open("a") as log:
        log.write(json.dumps(args) + "\n")
    if data.get("command_error"):
        print(data["command_error"], file=sys.stderr)
        sys.exit(1)
    if args[0] == "play": data["state"] = "playing"
    if args[0] == "pause": data["state"] = "paused"
    if args[0] == "play-pause":
        data["state"] = "paused" if data["state"] == "playing" else "playing"
    if args[0] == "next": data["title"] = "Next song"
    if args[0] == "previous": data["title"] = "Previous song"
    if args[0] == "volume": data["volume"] = int(args[1])
    if args[0] == "seek-to": data["position"] = int(args[1]) * 1000
    if args[0] == "shuffle": data["shuffle"] = "off" if data["shuffle"] == "on" else "on"
    if args[0] == "repeat": data["repeat"] = "track"
    if args[0] in {"play-uri", "play-search"}:
        data.pop("raw", None)
        session = json.loads((root / "session.json").read_text())
        session["last_context"] = args[1] if args[0] == "play-uri" else "spotify:playlist:" + "Q" * 22
        session["last_track"] = "spotify:track:" + "Z" * 22
        session["last_queue_rows"] = [{"name": "Playlist next track", "uri": "spotify:track:" + "Y" * 22,
                                        "duration_ms": 180000, "artists": [{"name": "Playlist Artist"}]}]
        (root / "session.json").write_text(json.dumps(session))
        data["title"], data["state"] = "Playlist opening track", "playing"
    (root / "state.json").write_text(json.dumps(data))
'''


@unittest.skipUnless(TERN, "Tern CLI is required")
class PlayerTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        # Keep the Unix control socket below the system's path length limit.
        cls.tmp = tempfile.TemporaryDirectory(prefix="tern-spoti-", dir="/tmp")
        cls.root = Path(cls.tmp.name)
        config = cls.root / "config"
        (config / "plugins").mkdir(parents=True)
        (config / "plugins/spotifast.path").write_text(str(PLUGIN))
        cli = cls.root / "spotifast"
        cli.write_text(f"#!{sys.executable}\n" + FIXTURE)
        cli.chmod(0o755)
        cls.socket = str(cls.root / "ctl.sock")
        cls.env = dict(os.environ, TERN_CONFIG_DIR=str(config), TERN_SPOTIFAST_CLI=str(cli),
                       TERN_SPOTIFAST_SESSION=str(cls.root / "session.json"), TERN_SPOTIFAST_PYTHON=sys.executable,
                       TERN_SPOTIFAST_CACHE=str(cls.root / "cache"), TERN_SPOTIFAST_PUBLIC_TITLES="0")
        cls.log = (cls.root / "tern.log").open("w+")
        command = [TERN, "serve"] if HEADLESS else [TERN]
        cls.process = subprocess.Popen(
            [*command, "--control", cls.socket],
            env=cls.env, stdout=cls.log, stderr=cls.log,
        )
        cls.addClassCleanup(cls.cleanup)
        deadline = time.monotonic() + 15
        while not Path(cls.socket).exists():
            if cls.process.poll() is not None or time.monotonic() > deadline:
                cls.log.seek(0)
                raise RuntimeError("Tern renderer did not start: " + cls.log.read())
            time.sleep(0.1)
        if HEADLESS:
            # serve uses session-local plugins instead of the desktop daemon.
            cls.ctl("plugins", "load", str(PLUGIN))

    @classmethod
    def cleanup(cls):
        cls.process.terminate()
        try:
            cls.process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            cls.process.kill()
            cls.process.wait()
        cls.log.close()
        cls.tmp.cleanup()

    @classmethod
    def ctl(cls, *args):
        result = subprocess.run(
            [TERN, "ctl", "--control", cls.socket, *args], env=cls.env,
            text=True, capture_output=True, timeout=25,
        )
        if result.returncode != 0:
            raise AssertionError(result.stdout + result.stderr)
        answer = json.loads(result.stdout)
        if not answer.get("ok"):
            raise AssertionError(answer)
        return answer

    def poll(self, seconds=0.1):
        # The offscreen renderer advances timers only on explicit clock ticks.
        if HEADLESS:
            self.ctl("wait", str(round(seconds * 1000)))
        else:
            time.sleep(seconds)

    def setUp(self):
        self.data = dict(state="paused", title="Midnight & Montréal", artist="Test Artist",
                         album="Night Shift", position=30000, duration=200000, volume=60,
                         shuffle="off", repeat="off", art="", saved="no", device="Desk")
        self.write_state()
        (self.root / "live_session.json").unlink(missing_ok=True)
        self.session = {"last_track": "spotify:track:" + "A" * 22, "last_queue_rows": [
            {"name": "Next Beta", "uri": "spotify:track:" + "B" * 22, "duration_ms": 180000, "artists": [{"name": "Beta Artist"}]},
            {"name": "Last Gamma", "uri": "spotify:track:" + "C" * 22, "duration_ms": 240000, "artists": [{"name": "Gamma Artist"}]},
        ]}
        self.session["recent_contexts"] = ["spotify:playlist:" + "P" * 22]
        self.session["rootlist"] = {"account_id": "listener", "entries": [
            {"Playlist": "spotify:playlist:" + "P" * 22}, {"Playlist": "spotify:playlist:" + "Q" * 22}]}
        folder = self.root / "cache/library"
        folder.mkdir(parents=True, exist_ok=True)
        (folder / ("listener".encode().hex() + ".json")).write_text(json.dumps({
            "version": 1, "account_id": "listener", "data": [
                {"uri": "spotify:playlist:" + "P" * 22, "name": "Night Drives"},
                {"uri": "spotify:playlist:" + "Q" * 22, "name": "Montréal Focus"}]}))
        (self.root / "session.json").write_text(json.dumps(self.session))
        (self.root / "commands.jsonl").write_text("")
        self.ctl("ready")
        self.ctl("plugins", "run", "plugin.spotifast.open")
        deadline = time.monotonic() + 10
        while "Midnight & Montréal" not in (self.ctl("state").get("focused", {}).get("label") or ""):
            if time.monotonic() > deadline:
                self.fail("The player did not receive the initial track")
            self.poll()
        if self._testMethodName not in {"test_player_fills_pane", "test_side_player_launch"}:
            self.ctl("zoom")
            self.ctl("key", "d")
            self.wait_text("Midnight & Montréal")
            if HEADLESS:
                self.wait_for_queue_layout()

    def wait_for_queue_layout(self):
        # The title is ready before the queue arrives and zoom finishes. Tern
        # clicks the center of a selector, so wait for both controls to stay
        # in place across a renderer tick before sending any pointer input.
        selector = 'button[data-role="choose_playlist"], button[data-role="queue_play=2"]'
        previous = None
        deadline = time.monotonic() + 10
        while True:
            nodes = self.ctl("tree", selector)["nodes"]
            rects = [node["rect"] for node in nodes]
            if len(rects) == 2 and all(w > 0 and h > 0 for _, _, w, h in rects) and rects == previous:
                return
            if time.monotonic() > deadline:
                self.fail(f"Player controls did not settle after zoom: {rects!r}")
            previous = rects
            self.poll()

    def tearDown(self):
        self.ctl("close")

    def write_state(self):
        target = self.root / "state.json"
        staging = self.root / "state.tmp"
        staging.write_text(json.dumps(self.data))
        staging.replace(target)

    def wait_text(self, text, absent=None):
        deadline = time.monotonic() + 10
        while True:
            nodes = self.ctl("tree", ".wa-info, .wa-error, .wa-footer-status, .wa-song-label, .wa-queue-empty, .wa-queue-stamp, .wa-library-label, .wa-library-message").get("nodes", [])
            actual = " ".join(node.get("text", "") for node in nodes)
            if text in actual and (absent is None or absent not in actual):
                return actual
            if time.monotonic() > deadline:
                self.log.flush()
                log = (self.root / "tern.log").read_text()[-2500:]
                self.fail(f"Expected {text!r}, absent {absent!r}, got {actual!r}\n"
                          f"Window state: {self.ctl('state')}\nTern log: {log}")
            self.poll()

    def click(self, label):
        self.wait_text("CONNECTED / SPOTIFAST")
        roles = {"Play": "play", "Pause": "pause", "Next track (Right)": "next",
                 "Previous track (Left)": "previous", "Seek forward 10 seconds": "seek=10",
                 "Seek back 10 seconds": "seek=-10", "Seek to 01:40": "position=50",
                 "Set volume to 30%": "volume=30", "Toggle shuffle (S)": "shuffle",
                 "Cycle repeat (R)": "repeat_mode"}
        self.ctl("click", f'button[data-role="{roles[label]}"]')

    def commands(self):
        return [json.loads(line) for line in (self.root / "commands.jsonl").read_text().splitlines()]

    def test_saved_file_age_cannot_disable_live_song_selection(self):
        session_path = self.root / "session.json"
        old = time.time() - 3600
        os.utime(session_path, (old, old))
        self.ctl("click", 'button[data-role="queue_refresh"]')
        self.wait_text("Last Gamma")
        self.ctl("click", 'button[data-role="queue_play=2"]')
        self.wait_text("▶ Gamma Artist - Last Gamma")
        self.assertEqual(json.loads((self.root / "live_session.json").read_text())["last_track"],
                         "spotify:track:" + "C" * 22)

    def test_native_queue_replaces_different_saved_song_rows(self):
        live = dict(self.session, last_queue_rows=[
            {"name": "Live Delta", "uri": "spotify:track:" + "D" * 22, "duration_ms": 200000,
             "artists": [{"name": "Delta Artist"}]}])
        (self.root / "live_session.json").write_text(json.dumps(live))
        self.ctl("click", 'button[data-role="queue_refresh"]')
        self.wait_text("Live Delta", absent="Last Gamma")
        self.ctl("click", 'button[data-role="queue_play=1"]')
        self.wait_text("▶ Delta Artist - Live Delta")
        self.assertEqual([c[0] for c in self.commands()], ["queue-play"],
                         "A row must select its identity in one native operation, never simulate skips")

    def test_legacy_queue_bridge_is_not_selectable(self):
        self.data["queue_source"] = None
        self.write_state()
        self.ctl("click", 'button[data-role="queue_refresh"]')
        self.wait_text("Spotifast needs the native queue-control update", absent="Last Gamma")
        self.assertEqual(self.ctl("tree", ".wa-song")["count"], 0)
        self.assertEqual(self.commands(), [], "An older bridge cannot guarantee local queue order")

    def test_readout_and_no_playback_on_open(self):
        text = self.wait_text("00:30")
        for expected in ["Test Artist", "Night Shift", "03:20", "60%", "PAUSED"]:
            self.assertIn(expected, text)
        self.assertEqual(self.commands(), [], "Opening the player must never start music")

    def test_stopped_app_can_choose_song(self):
        self.data["raw"] = "stopped\n"
        self.write_state()
        self.ctl("click", 'button[data-role="refresh"]')
        self.wait_text("NO TRACK LOADED", absent="incomplete track data")
        self.wait_text("Saved queue")
        self.wait_text("Last Gamma")
        self.ctl("click", 'button[data-role="queue_play=2"]')
        self.wait_text("▶ Gamma Artist - Last Gamma")
        self.assert_native_selection(2, "spotify:track:" + "C" * 22)

    def test_stopped_app_can_choose_playlist(self):
        self.data["raw"] = "stopped\n"
        self.write_state()
        self.ctl("click", 'button[data-role="refresh"]')
        self.wait_text("NO TRACK LOADED", absent="incomplete track data")
        self.wait_text("Saved queue")
        self.ctl("click", 'button[data-role="choose_playlist"]')
        self.wait_text("Montréal Focus")
        self.ctl("click", 'button[data-role="library_pick=2"]')
        self.wait_text("Playlist next track")
        self.assertEqual(self.commands(), [["play-uri", "spotify:playlist:" + "Q" * 22]])

    def test_player_fills_pane(self):
        for size in ("sidebar", "zoomed"):
            with self.subTest(size=size):
                layout = self.ctl("tree", ".wa-layout")["nodes"][0]["rect"]
                pane = self.ctl("tree", ".sf-main[data-surface='plugin.spotifast.mini']")["nodes"][0]["rect"]
                frame = self.ctl("tree", ".tn-pane.on .tn-body")["nodes"][0]["rect"]
                self.assertGreater(layout[2], frame[2] * 0.95)
                self.assertGreater(layout[3], frame[3] * 0.95)
                self.assertEqual(self.ctl("tree", ".wa-info, .wa-tools")["count"], 0)
                self.assertAlmostEqual(layout[0], pane[0], delta=2)
                self.assertAlmostEqual(layout[1], pane[1], delta=2)
                self.assertAlmostEqual(layout[2], pane[2], delta=2,
                                       msg="The complete player must fill the pane width")
                self.assertAlmostEqual(layout[3], pane[3], delta=2,
                                       msg="The playlist must consume remaining pane height")
            self.ctl("zoom")

    def test_side_player_launch(self):
        bodies = self.ctl("tree", ".tn-pane .tn-body")["nodes"]
        workspace, player = bodies[0]["rect"], bodies[1]["rect"]
        with self.subTest("right sidebar"):
            self.assertGreaterEqual(player[0], workspace[0] + workspace[2] - 3,
                                    "The player must open to the right of the workspace")
        with self.subTest("one joined stack"):
            skin = self.ctl("tree", ".wa-skin-shell")["nodes"][0]["rect"]
            artwork = self.ctl("tree", ".wa-artwork")["nodes"][0]["rect"]
            playlist = self.ctl("tree", ".wa-playlist")["nodes"][0]["rect"]
            self.assertAlmostEqual(playlist[0], skin[0], delta=1)
            self.assertAlmostEqual(playlist[2], skin[2], delta=1)
            self.assertAlmostEqual(playlist[1], skin[1] + skin[3], delta=1,
                                   msg="The playlist must join directly below the artwork")
            self.assertAlmostEqual(artwork[1] + artwork[3], playlist[1], delta=1)
            self.assertGreaterEqual(skin[1], player[1])
            self.assertLessEqual(playlist[1] + playlist[3], player[1] + player[3])
        self.ctl("plugins", "run", "plugin.spotifast.open")
        self.assertEqual(len(self.ctl("state")["panes"]), 2,
                         "Opening the player again should reuse its pane")

    def test_transport_and_keyboard(self):
        self.click("Play")
        self.wait_text("PLAYING")
        self.click("Pause")
        self.wait_text("PAUSED")
        self.ctl("key", "space")
        self.wait_text("PLAYING")
        self.click("Next track (Right)")
        self.wait_text("Next song")
        self.click("Previous track (Left)")
        self.wait_text("Previous song")
        self.assertEqual(self.commands(), [["play"], ["pause"], ["play-pause"], ["next"], ["previous"]])

    def test_rapid_controls_are_not_dropped(self):
        self.data["command_delay"] = 0.25
        self.write_state()
        self.ctl("click", 'button[data-role="shuffle"]')
        self.ctl("click", 'button[data-role="repeat_mode"]')
        deadline = time.monotonic() + 3
        while len(self.commands()) < 2 and time.monotonic() < deadline:
            self.poll()
        self.assertEqual(self.commands(), [["shuffle"], ["repeat"]],
                         "Both rapid control clicks should reach Spotifast in order")

    def assert_native_selection(self, index, uri, offset=0):
        command = self.commands()[offset]
        self.assertEqual(command[0], "queue-play")
        self.assertEqual(command[2:4], [str(index), uri])
        self.assertEqual(len(command), 5)
        self.assertNotIn(["next"], self.commands(), "Queue selection must never simulate row-counted skips")

    def test_upcoming_songs_and_selection(self):
        self.session["last_context"] = "spotify:playlist:" + "P" * 22
        self.session["last_queue_rows"].extend([
            {"name": "After Delta", "uri": "spotify:track:" + "D" * 22, "duration_ms": 200000, "artists": [{"name": "Delta"}]},
            {"name": "After Epsilon", "uri": "spotify:track:" + "E" * 22, "duration_ms": 220000, "artists": [{"name": "Epsilon"}]},
        ])
        (self.root / "session.json").write_text(json.dumps(self.session))
        self.ctl("click", 'button[data-role="queue_refresh"]')
        self.wait_text("After Epsilon")
        self.ctl("click", 'button[data-role="queue_play=2"]')
        self.wait_text("▶ Gamma Artist - Last Gamma")
        self.assert_native_selection(2, "spotify:track:" + "C" * 22)
        self.wait_text("After Delta")
        self.wait_text("After Epsilon")
        self.wait_text("Live queue")
        saved = json.loads((self.root / "live_session.json").read_text())
        self.assertEqual(saved["last_context"], self.session["last_context"])
        self.assertEqual([row["name"] for row in saved["last_queue_rows"]], ["After Delta", "After Epsilon"])
        self.ctl("click", 'button[data-role="queue_play=1"]')
        self.wait_text("▶ Delta - After Delta")
        self.wait_text("After Epsilon")
        self.assert_native_selection(1, "spotify:track:" + "D" * 22, offset=1)
        self.assertEqual(len(self.commands()), 2)

    def test_selection_waits_for_native_confirmation(self):
        self.data.update(selection_delay=0.6)
        self.write_state()
        self.wait_text("Last Gamma")
        self.ctl("click", 'button[data-role="queue_play=2"]')
        self.wait_text("Selecting Last Gamma")
        self.wait_text("▶ Gamma Artist - Last Gamma")
        self.wait_text("Live queue")
        self.assert_native_selection(2, "spotify:track:" + "C" * 22)

    def test_selection_uses_live_queue_ahead_of_saved_file(self):
        self.data.update(title="Next Beta", artist="Beta Artist", duration=180000, state="playing")
        self.write_state()
        live = dict(self.session, last_track=self.session["last_queue_rows"][0]["uri"],
                    last_queue_rows=self.session["last_queue_rows"][1:])
        (self.root / "live_session.json").write_text(json.dumps(live))
        self.ctl("click", 'button[data-role="queue_refresh"]')
        self.wait_text("1. Gamma Artist", absent="2. Gamma Artist")
        self.ctl("click", 'button[data-role="queue_play=1"]')
        self.wait_text("▶ Gamma Artist - Last Gamma")
        self.assert_native_selection(1, "spotify:track:" + "C" * 22)

    def test_optimistic_track_label_is_not_playback_confirmation(self):
        self.data.update(selection_delay=0.6, preview_selection=True)
        self.write_state()
        self.wait_text("Last Gamma")
        self.ctl("click", 'button[data-role="queue_play=2"]')
        self.wait_text("Selecting Last Gamma")
        self.assertEqual(json.loads((self.root / "session.json").read_text())["last_track"],
                         "spotify:track:" + "A" * 22, "An acknowledged selection has not played yet")
        self.wait_text("▶ Gamma Artist - Last Gamma")
        self.wait_text("Live queue")
        self.assertEqual(json.loads((self.root / "live_session.json").read_text())["last_track"],
                         "spotify:track:" + "C" * 22)
        self.assert_native_selection(2, "spotify:track:" + "C" * 22)

    def test_native_selection_error_is_visible_and_does_not_skip(self):
        self.data.update(selection_error="The playback device did not reach the selected song")
        self.write_state()
        self.wait_text("Last Gamma")
        self.ctl("click", 'button[data-role="queue_play=2"]')
        self.wait_text("The playback device did not reach the selected song")
        self.assert_native_selection(2, "spotify:track:" + "C" * 22)
        self.assertEqual(json.loads((self.root / "session.json").read_text())["last_track"], "spotify:track:" + "A" * 22)

    def test_transport_waits_until_selection_finishes(self):
        self.data.update(selection_delay=0.6)
        self.write_state()
        self.wait_text("Last Gamma")
        self.ctl("click", 'button[data-role="queue_play=2"]')
        self.ctl("click", 'button[data-role="pause"]')
        self.wait_text("▶ Gamma Artist - Last Gamma")
        self.wait_text("PAUSED")
        self.assert_native_selection(2, "spotify:track:" + "C" * 22)
        self.assertEqual(self.commands()[1:], [["pause"]], "Transport must not race native selection")

    def test_another_native_selection_releases_busy_state(self):
        self.data.update(selection_delay=60, ignore_selection=True)
        self.write_state()
        self.wait_text("Last Gamma")
        self.ctl("click", 'button[data-role="queue_play=2"]')
        self.wait_text("Selecting Last Gamma")
        # Wait until the app has accepted and published our request.
        deadline = time.monotonic() + 3
        while not json.loads((self.root / "state.json").read_text()).get("pending_select"):
            self.assertLess(time.monotonic(), deadline, "The native request was never accepted")
            self.poll(0.05)
        accepted = json.loads((self.root / "state.json").read_text())["pending_select"]["token"]
        while True:
            observed = json.loads((self.root / "queue-observed.json").read_text())
            if observed and observed["token"] == accepted and observed["status"] == "pending":
                break
            self.assertLess(time.monotonic(), deadline, "Tern never read the accepted native request")
            self.poll(0.05)
        current = json.loads((self.root / "state.json").read_text())
        current.pop("pending_select")
        current["selection"] = dict(token="another-client", uri="spotify:track:" + "B" * 22,
                                    status="error", error="The other choice failed")
        self.data = current
        self.write_state()
        self.wait_text("Another song selection replaced this request")
        self.ctl("click", 'button[data-role="pause"]')
        self.wait_text("CONNECTED / SPOTIFAST", absent="Another song selection replaced this request")
        self.assertEqual(self.commands()[-1], ["pause"], "Another client must not lock this pane until timeout")

    def test_delayed_duplicate_occurrence_is_preserved(self):
        self.data.update(selection_delay=0.6)
        self.write_state()
        duplicate = self.session["last_queue_rows"][0]
        self.session["last_queue_rows"] = [duplicate, duplicate, duplicate, self.session["last_queue_rows"][1]]
        (self.root / "session.json").write_text(json.dumps(self.session))
        self.ctl("click", 'button[data-role="queue_refresh"]')
        self.wait_text("3. Beta Artist")
        self.ctl("click", 'button[data-role="queue_play=3"]')
        self.wait_text("Selecting Next Beta")
        self.wait_text("1. Gamma Artist", absent="3. Beta Artist")
        self.wait_text("Live queue")
        self.assert_native_selection(3, duplicate["uri"])
        saved = json.loads((self.root / "live_session.json").read_text())
        self.assertEqual([row["name"] for row in saved["last_queue_rows"]], ["Last Gamma"])

    def test_delayed_saved_file_does_not_disable_following_songs(self):
        self.data.update(delay_queue_save=True)
        self.write_state()
        self.session["last_queue_rows"].append(
            {"name": "After Delta", "uri": "spotify:track:" + "D" * 22, "duration_ms": 200000, "artists": [{"name": "Delta"}]})
        (self.root / "session.json").write_text(json.dumps(self.session))
        self.ctl("click", 'button[data-role="queue_refresh"]')
        self.wait_text("After Delta")
        self.ctl("click", 'button[data-role="queue_play=2"]')
        self.wait_text("▶ Gamma Artist - Last Gamma")
        self.wait_text("Live queue")
        self.ctl("click", 'button[data-role="queue_play=1"]')
        self.wait_text("▶ Delta - After Delta")
        self.assert_native_selection(1, "spotify:track:" + "D" * 22, offset=1)
        self.assertEqual(json.loads((self.root / "session.json").read_text())["last_track"],
                         "spotify:track:" + "A" * 22, "The session file may remain behind without disabling live rows")

    def test_invalid_native_queue_is_not_used_for_selection(self):
        self.session["last_queue_rows"].insert(0, {"uri": "file:///unsupported-song"})
        (self.root / "session.json").write_text(json.dumps(self.session))
        self.ctl("click", 'button[data-role="queue_refresh"]')
        self.wait_text("unsupported live queue item")
        self.assertEqual(self.ctl("tree", ".wa-song")["count"], 0)
        self.assertEqual(self.commands(), [])

    def test_selection_rechecks_queue_on_native_side(self):
        self.wait_text("Last Gamma")
        self.session["last_queue_rows"].reverse()
        (self.root / "session.json").write_text(json.dumps(self.session))
        self.ctl("click", 'button[data-role="queue_play=2"]')
        self.wait_text("The queue changed")
        self.assertEqual(json.loads((self.root / "session.json").read_text())["last_track"], "spotify:track:" + "A" * 22)
        self.assertNotIn(["next"], self.commands(), "An outdated occurrence cannot skip unrelated songs")

    def test_selection_command_failure_stops(self):
        self.data.update(command_error="Queue selection failed")
        self.write_state()
        self.wait_text("Last Gamma")
        self.ctl("click", 'button[data-role="queue_play=2"]')
        self.wait_text("Queue selection failed")
        self.assert_native_selection(2, "spotify:track:" + "C" * 22)
        self.assertEqual(len(self.commands()), 1)

    def test_duplicate_queue_occurrence_is_preserved(self):
        duplicate = self.session["last_queue_rows"][0]
        self.session["last_queue_rows"] = [duplicate, duplicate, self.session["last_queue_rows"][1]]
        (self.root / "session.json").write_text(json.dumps(self.session))
        self.ctl("click", 'button[data-role="queue_refresh"]')
        self.wait_text("2. Beta Artist")
        self.ctl("click", 'button[data-role="queue_play=2"]')
        self.wait_text("1. Gamma Artist", absent="2. Beta Artist")
        self.wait_text("Live queue")
        self.assert_native_selection(2, duplicate["uri"])
        self.assertEqual([node["text"] for node in self.ctl("tree", ".wa-song-label")["nodes"]],
                         ["▶ Beta Artist - Next Beta", "1. Gamma Artist - Last Gamma"])

    def test_empty_queue_can_open_playlist_chooser(self):
        original = list(self.session["last_queue_rows"])
        self.session["last_queue_rows"] = []
        (self.root / "session.json").write_text(json.dumps(self.session))
        self.ctl("click", 'button[data-role="queue_refresh"]')
        self.wait_text("No upcoming songs")
        self.ctl("click", 'button[data-role="choose_playlist"]')
        self.wait_text("Night Drives")
        self.wait_text("Montréal Focus")
        self.assertEqual(self.commands(), [], "Browsing playlists must not start playback or open Spotifast")
        self.assertEqual(json.loads((self.root / "state.json").read_text())["state"], "paused")
        self.ctl("click", 'button[data-role="library_back"]')
        self.wait_text("No upcoming songs")
        self.session["last_queue_rows"] = original
        (self.root / "session.json").write_text(json.dumps(self.session))
        self.ctl("click", 'button[data-role="queue_refresh"]')
        self.wait_text("Next Beta")
        self.wait_text("Last Gamma")

    def test_playlist_can_be_chosen_inside_tern(self):
        self.ctl("click", 'button[data-role="choose_playlist"]')
        self.wait_text("Montréal Focus")
        self.assertEqual(self.commands(), [])
        self.ctl("click", 'button[data-role="library_pick=2"]')
        self.wait_text("Playlist opening track")
        self.wait_text("Playlist next track")
        self.assertEqual(self.commands(), [["play-uri", "spotify:playlist:" + "Q" * 22]])
        self.assertEqual(self.ctl("tree", ".wa-library-list")["count"], 0)

    def test_large_playlist_library_scrolls_inside_player(self):
        self.session["rootlist"]["entries"].extend(
            {"Playlist": "spotify:playlist:" + f"{i:022d}"} for i in range(100))
        (self.root / "session.json").write_text(json.dumps(self.session))
        self.ctl("click", 'button[data-role="choose_playlist"]')
        self.wait_text("Night Drives")
        pane = self.ctl("tree", ".tn-pane.on .tn-body")["nodes"][0]["rect"]
        listing = self.ctl("tree", ".wa-library-list")["nodes"][0]["rect"]
        footer = self.ctl("tree", 'button[data-role="library_back"]')["nodes"][0]["rect"]
        self.assertEqual(self.ctl("tree", ".wa-skin-shell")["count"], 1)
        self.assertGreater(listing[3], 50)
        self.assertLessEqual(listing[1] + listing[3], pane[1] + pane[3])
        self.assertLessEqual(footer[1] + footer[3], pane[1] + pane[3])
        self.assertEqual(self.commands(), [], "Browsing a large library must not start playback")

    def test_playlist_name_search_keeps_typing_out_of_transport(self):
        self.ctl("click", 'button[data-role="choose_playlist"]')
        self.wait_text("Night Drives")
        self.ctl("click", '[data-role="playlist_query"]')
        self.ctl("type", json.dumps("Montréal radio mix😀", ensure_ascii=False))
        self.ctl("key", "backspace")
        self.assertEqual(self.commands(), [], "Typing must not trigger shuffle, play or other shortcuts")
        self.ctl("key", "enter")
        self.wait_text("Playlist opening track")
        self.wait_text("Playlist next track")
        self.assertEqual(self.commands(), [["play-search", "--kind", "playlist", "--", "Montréal radio mix"]])

    def test_saved_playlist_name_resolves_to_its_own_link(self):
        self.ctl("click", 'button[data-role="choose_playlist"]')
        self.wait_text("Night Drives")
        self.ctl("click", '[data-role="playlist_query"]')
        self.ctl("type", json.dumps("Night Drives"))
        self.ctl("key", "enter")
        self.wait_text("Playlist opening track")
        self.assertEqual(self.commands(), [["play-uri", "spotify:playlist:" + "P" * 22]],
                         "An exact saved playlist name must play that playlist instead of a public search match")

    def test_playlist_link_is_played_without_search(self):
        self.ctl("click", 'button[data-role="choose_playlist"]')
        self.wait_text("Night Drives")
        self.ctl("click", '[data-role="playlist_query"]')
        self.ctl("type", json.dumps("https://open.spotify.com/playlist/" + "Q" * 22 + "?si=fixture"))
        self.ctl("key", "enter")
        self.wait_text("Playlist opening track")
        self.assertEqual(self.commands(), [["play-uri", "spotify:playlist:" + "Q" * 22]])

    def test_playlist_start_failure_keeps_picker_open(self):
        self.data["command_error"] = "No active playlist device"
        self.write_state()
        self.ctl("click", 'button[data-role="choose_playlist"]')
        self.wait_text("Night Drives")
        self.ctl("click", 'button[data-role="library_pick=2"]')
        self.wait_text("No active playlist device")
        self.assertEqual(self.ctl("tree", ".wa-library-list")["count"], 1)
        self.assertEqual(self.commands(), [["play-uri", "spotify:playlist:" + "Q" * 22]])
        self.assertEqual(json.loads((self.root / "state.json").read_text())["state"], "paused")

    def test_unavailable_live_queue_is_visible_and_recovers(self):
        self.data["native_queue_error"] = "Native queue is not ready"
        self.write_state()
        self.ctl("click", 'button[data-role="queue_refresh"]')
        self.wait_text("live queue is unavailable")
        self.assertEqual(self.ctl("tree", ".wa-song")["count"], 0)
        self.data.pop("native_queue_error")
        self.write_state()
        self.ctl("click", 'button[data-role="queue_refresh"]')
        self.wait_text("Next Beta")
        self.assertEqual(self.commands(), [])

    def test_partial_metadata_message_keeps_resolved_songs_selectable(self):
        message = "Some song details could not load. Refresh the queue or choose another playlist."
        self.data["queue_message"] = message
        self.write_state()
        self.ctl("click", 'button[data-role="queue_refresh"]')
        self.wait_text(message)
        self.ctl("click", 'button[data-role="queue_play=1"]')
        self.wait_text("▶ Beta Artist - Next Beta")
        self.assertEqual([command[0] for command in self.commands()], ["queue-play"])

    def test_unanchored_native_queue_cannot_start_a_song(self):
        self.data["queue_unanchored"] = True
        self.write_state()
        self.ctl("click", 'button[data-role="queue_refresh"]')
        self.wait_text("Refreshing queue")
        self.ctl("click", 'button[data-role="queue_play=1"]')
        self.assertEqual(self.commands(), [], "Only a native queue anchored to playback may select a song")

    def test_seek_volume_shuffle_repeat(self):
        self.click("Seek forward 10 seconds")
        self.wait_text("00:40")
        self.click("Seek back 10 seconds")
        self.wait_text("00:30")
        self.click("Seek to 01:40")
        self.wait_text("01:40")
        self.click("Set volume to 30%")
        self.wait_text("30%")
        self.click("Toggle shuffle (S)")
        self.click("Cycle repeat (R)")
        self.wait_text("CONNECTED / SPOTIFAST")
        deadline = time.monotonic() + 5
        while len(self.commands()) < 6 and time.monotonic() < deadline:
            self.poll()
        self.assertEqual(self.commands(), [["seek-to", "40"], ["seek-to", "30"], ["seek-to", "100"],
                                          ["volume", "30"], ["shuffle"], ["repeat"]])

    def test_offline_clears_track_and_recovers(self):
        self.data["error"] = "Spotifast is not running"
        self.write_state()
        self.wait_text("Spotifast is not running", absent="Midnight & Montréal")
        self.data.pop("error")
        self.write_state()
        self.wait_text("Midnight & Montréal", absent="Spotifast is not running")

    def test_empty_fields_and_malformed_data(self):
        self.data.update(artist="", album="", device="")
        self.write_state()
        self.wait_text("Unknown artist")
        self.data["raw"] = "paused\tIncomplete"
        self.write_state()
        self.wait_text("incomplete track data", absent="Midnight & Montréal")
        self.data["raw"] = "paused\tSong\tArtist\tAlbum\tnan\t200000\t60\toff\toff\t\tno\tDesk"
        self.write_state()
        self.wait_text("invalid playback values")

    def test_command_failure_visible_and_retry(self):
        self.data["command_error"] = "No active Spotify device"
        self.write_state()
        self.click("Play")
        self.wait_text("No active Spotify device")
        self.data.pop("command_error")
        self.write_state()
        self.click("Play")
        self.wait_text("PLAYING", absent="No active Spotify device")


if __name__ == "__main__":
    unittest.main(verbosity=2)
