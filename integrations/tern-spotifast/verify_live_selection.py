"""Verify a visible Tern row against real Spotifast playback and its remaining queue.

This is an opt-in installed-app check, separate from the isolated fixture suite.
It starts the selected song; --allow-playback-change is required.
"""

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys
import time


def run(args):
    result = subprocess.run(args, text=True, capture_output=True, timeout=7)
    if result.returncode:
        raise RuntimeError((result.stderr or result.stdout).strip()[:500])
    return result.stdout


def verify(args):
    def queue():
        return json.loads(run([args.cli, "queue", "--raw"]))

    def ctl(*command):
        result = json.loads(run([args.tern, "ctl", "--control", args.control, *command]))
        if not result.get("ok"):
            raise RuntimeError(f"Tern control failed: {result}")
        return result

    before = queue()
    if not before.get("available") or not before.get("selectable"):
        raise RuntimeError(before.get("message") or "The native queue is not ready")
    if before.get("source") not in {"local_engine", "remote_api", "saved_resume"}:
        raise RuntimeError("Update the native queue extension before this verification")
    if not 1 <= args.row <= len(before["rows"]):
        raise RuntimeError(f"Row {args.row} is outside the {len(before['rows'])} upcoming songs")
    chosen = before["rows"][args.row - 1]
    following = before["rows"][args.row] if args.row < len(before["rows"]) else None
    selector = f'button[data-role="queue_play={args.row}"]'
    visible = ctl("tree", selector)
    if visible["count"] != 1 or visible["nodes"][0].get("title") != f"Play {chosen['title']} in Spotifast":
        raise RuntimeError("The visible Tern row differs from the native queue; refresh and retry")
    old_token = (before.get("selection") or {}).get("token")
    ctl("click", selector)
    print(f"Clicked row {args.row}: {chosen['artist']} - {chosen['title']}", file=sys.stderr, flush=True)
    deadline = time.monotonic() + 70
    token = None
    while time.monotonic() < deadline:
        after = queue()
        selection = after.get("selection") or {}
        if selection.get("token") not in (None, old_token):
            if token is not None and token != selection["token"]:
                raise RuntimeError("Another selection replaced the verification request")
            token = selection["token"]
            if selection.get("uri") != chosen["uri"]:
                raise RuntimeError("A different song selection arrived during verification")
            if selection.get("status") == "error":
                raise RuntimeError(selection.get("error") or "Native song selection failed")
            if selection.get("status") == "confirmed":
                if after.get("current_uri") != chosen["uri"]:
                    raise RuntimeError("The actual playing URI differs from the clicked song")
                context = before.get("context_uri")
                if context is not None and after.get("context_uri") != context:
                    raise RuntimeError("The playing playlist context changed")
                if following and (not after["rows"] or after["rows"][0]["uri"] != following["uri"]):
                    raise RuntimeError("The following queue did not advance to the expected song")
                # The native result is authoritative; also await Tern's refreshed list.
                if following:
                    ui_deadline = time.monotonic() + 8
                    while time.monotonic() < ui_deadline:
                        first = ctl("tree", 'button[data-role="queue_play=1"]')
                        if first["count"] == 1 and first["nodes"][0].get("title") == f"Play {following['title']} in Spotifast":
                            break
                        time.sleep(0.25)
                    else:
                        raise RuntimeError("Tern did not display the refreshed following song")
                return dict(passed=True, source=after["source"], row=args.row,
                            selected_uri=chosen["uri"], title=chosen["title"], token=token,
                            context_preserved=context is not None,
                            following_verified=following is not None)
        time.sleep(0.5)
    raise RuntimeError("Spotifast did not confirm the clicked song within 70 seconds")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--control", required=True, help="The live Tern control socket")
    parser.add_argument("--row", type=int, default=5, help="One-based visible upcoming row (default: 5)")
    app_cli = Path("/Applications/Spotifast.app/Contents/MacOS/Spotifast")
    parser.add_argument("--cli", default=str(app_cli) if app_cli.exists() else shutil.which("spotifast"))
    parser.add_argument("--tern", default=shutil.which("tern"))
    parser.add_argument("--allow-playback-change", action="store_true", required=True,
                        help="Start the chosen real song for this explicit verification")
    args = parser.parse_args()
    if not args.cli or not args.tern:
        parser.error("Spotifast and Tern executables are required")
    try:
        print(json.dumps(verify(args), ensure_ascii=False))
    except (RuntimeError, subprocess.SubprocessError, ValueError, KeyError) as error:
        parser.exit(1, f"Live verification failed: {error}\n")


if __name__ == "__main__":
    main()
