"""Opt-in Spotify oEmbed title lookup. Never reads or sends credentials."""

from concurrent.futures import ThreadPoolExecutor, as_completed
import json
import math
import os
from pathlib import Path
import re
import tempfile
import time
import urllib.parse
import urllib.request


URI = re.compile(r"spotify:playlist:[A-Za-z0-9]{22}\Z")
BATCH = 16
MAX_BYTES = 4 * 1024 * 1024


def _json(path):
    with path.open("rb") as source:
        data = source.read(MAX_BYTES + 1)
    if len(data) > MAX_BYTES:
        raise ValueError("Metadata exceeds size limit")
    return json.loads(data)


def enabled(permission_path):
    override = os.environ.get("TERN_SPOTIFAST_PUBLIC_TITLES")
    if override is not None:
        return override == "1"
    try:
        return _json(permission_path).get("enabled") is True
    except (OSError, ValueError, AttributeError):
        return False


def load(path):
    try:
        data = _json(path)
        valid = {}
        if not isinstance(data, dict):
            return valid
        for uri, entry in list(data.items())[:2000]:
            if not URI.fullmatch(uri) or not isinstance(entry, dict):
                continue
            title, expiry = entry.get("title"), entry.get("expires_at")
            if isinstance(expiry, (int, float)) and math.isfinite(expiry) and isinstance(title, str):
                valid[uri] = {"title": title[:512], "expires_at": expiry}
        return valid
    except (OSError, ValueError, TypeError):
        return {}


def fetch_title(uri):
    if not URI.fullmatch(uri):
        return None
    url = "https://open.spotify.com/oembed?" + urllib.parse.urlencode({"url": uri})
    request = urllib.request.Request(url, headers={"Accept": "application/json", "User-Agent": "Tern-Spotifast/0.1"})
    try:
        with urllib.request.urlopen(request, timeout=2.5) as response:
            data = response.read(65537)
        if len(data) > 65536:
            return None
        item = json.loads(data)
        title = item.get("title")
        if item.get("provider_name") == "Spotify" and isinstance(title, str) and title.strip() not in {"", "Spotify"}:
            return title.strip()[:512]
    except (OSError, ValueError, TypeError, AttributeError):
        pass
    return None


def resolve(rows, cached, fetcher=fetch_title, now=None):
    now = time.time() if now is None else now
    result = dict(cached)
    pending = [row["uri"] for row in rows if row.get("source") != "local"
               and URI.fullmatch(row.get("uri", "")) and cached.get(row["uri"], {}).get("expires_at", 0) <= now]
    with ThreadPoolExecutor(max_workers=4) as pool:
        work = {pool.submit(fetcher, uri): uri for uri in pending[:BATCH]}
        for future in as_completed(work):
            uri = work[future]
            try:
                title = future.result()
            except Exception:
                title = None
            if isinstance(title, str) and title.strip():
                result[uri] = {"title": title.strip()[:512], "expires_at": now + 86400}
            else:
                result[uri] = {"title": cached.get(uri, {}).get("title", ""), "expires_at": now + 600}
    return result, max(0, len(pending) - BATCH)


def store(path, titles):
    temporary = None
    try:
        path.parent.mkdir(parents=True, exist_ok=True)
        newest = sorted(titles.items(), key=lambda entry: entry[1].get("expires_at", 0), reverse=True)[:2000]
        with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=path.parent, delete=False) as target:
            temporary = Path(target.name)
            json.dump(dict(newest), target, ensure_ascii=False)
        os.replace(temporary, path)
        return True
    except (OSError, ValueError, TypeError):
        return False
    finally:
        if temporary is not None:
            temporary.unlink(missing_ok=True)
