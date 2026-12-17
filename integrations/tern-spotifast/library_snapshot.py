"""Read local playlist metadata, with opt-in public titles and no credential access."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import sys


MAX_BYTES = 4 * 1024 * 1024
PLAYLIST = re.compile(r"spotify:playlist:[A-Za-z0-9]{22}\Z")


def read_json(path):
    with path.open("rb") as source:
        raw = source.read(MAX_BYTES + 1)
    if len(raw) > MAX_BYTES:
        raise ValueError("Metadata file is too large")
    return json.loads(raw)


def snapshot(session_path, cache_root=None, titles=None):
    try:
        session = read_json(session_path)
        if not isinstance(session, dict):
            raise ValueError("Unsupported session")
        rootlist = session.get("rootlist")
        rootlist = rootlist if isinstance(rootlist, dict) else {}
        account = rootlist.get("account_id")
        named = {}
        if cache_root and isinstance(account, str) and 0 < len(account) <= 256:
            try:
                cached = read_json(cache_root / "library" / (account.encode().hex() + ".json"))
                if cached.get("version") == 1 and cached.get("account_id") == account and isinstance(cached.get("data"), list):
                    for item in cached["data"][:2000]:
                        if isinstance(item, dict) and PLAYLIST.fullmatch(str(item.get("uri", ""))):
                            named[item["uri"]] = str(item.get("name") or "")[:512]
            except (OSError, ValueError, TypeError, AttributeError):
                pass
        recent = session.get("recent_contexts", [])
        recent = recent[:100] if isinstance(recent, list) else []
        entries = rootlist.get("entries", [])
        entries = entries[:5000] if isinstance(entries, list) else []
        links = [(session.get("last_context"), True)]
        links += [(uri, True) for uri in recent]
        links += [(item.get("Playlist"), False) for item in entries if isinstance(item, dict)]
        links += [(uri, False) for uri in named]
        rows, seen = [], set()
        for uri, is_recent in links:
            if not isinstance(uri, str) or not PLAYLIST.fullmatch(uri) or uri in seen:
                continue
            seen.add(uri)
            local_name = named.get(uri)
            public_name = (titles or {}).get(uri, {}).get("title")
            title = local_name or public_name
            rows.append({"uri": uri, "title": title or "Playlist " + uri.rsplit(":", 1)[-1][-8:],
                         "named": bool(title), "recent": is_recent,
                         "source": "local" if local_name else "public" if public_name else "link"})
            if len(rows) >= 1000:
                break
        version = hashlib.sha256(json.dumps([row["uri"] for row in rows]).encode()).hexdigest()
        return {"available": True, "rows": rows, "version": version,
                "message": "Saved playlists. Enter a playlist name or paste its link above to play another."}
    except (OSError, ValueError, TypeError):
        return {"available": False, "rows": [],
                "message": "No saved playlists yet. Enter a playlist name or Spotify playlist link above."}


def main():
    from playlist_titles import enabled, load, resolve, store

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--resolve", action="store_true")
    parser.add_argument("--titles-cache", type=Path)
    args = parser.parse_args()
    legacy_titles = Path(__file__).with_name(".playlist-titles.json")
    titles_path = args.titles_cache or legacy_titles
    allow_lookup = enabled(Path(__file__).with_name(".playlist-name-lookup.json"))
    titles = load(titles_path) if allow_lookup else {}
    if allow_lookup and not titles_path.exists() and titles_path != legacy_titles:
        titles = load(legacy_titles)
    session = os.environ.get("TERN_SPOTIFAST_SESSION")
    cache = os.environ.get("TERN_SPOTIFAST_CACHE")
    if sys.platform == "darwin":
        session = session or str(Path.home() / "Library/Application Support/me.paolino.spotifast/session.json")
        cache = cache or str(Path.home() / "Library/Caches/me.paolino.spotifast")
    if not session:
        print(json.dumps({"available": False, "rows": [], "message": "Set TERN_SPOTIFAST_SESSION to load saved playlists."}))
        return
    result = snapshot(Path(session), Path(cache) if cache else None, titles)
    if allow_lookup and args.resolve:
        titles, remaining = resolve(result["rows"], titles)
        saved = store(titles_path, titles)
        result = snapshot(Path(session), Path(cache) if cache else None, titles)
        result["lookup_remaining"] = remaining if saved else 0
        result["message"] = "Choose a saved playlist, or enter a name or link above."
        if remaining:
            result["message"] += " Loading playlist names…"
    print(json.dumps(result, ensure_ascii=False))


if __name__ == "__main__":
    main()
