#!/usr/bin/env python3
"""Test CLI for the isolated Tern player. Each renderer owns its playback files."""
import os
import hashlib, json, sys, time
from pathlib import Path
root = Path(os.environ["TERN_SPOTIFAST_FIXTURE_DIR"])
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
