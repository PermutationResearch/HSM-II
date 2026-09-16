#!/usr/bin/env python3
"""Export a stable, read-only Company OS Decision Story evidence bundle.

The bundle is deliberately not a replay score or a claim of economic value.
It captures the replay-verified Decision Episode source, its Decision Story
projection, and the currently qualified learning feed.  A later reviewer must
still declare the utility/counterfactual contract before the paired replay
adapter will score an episode.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import pathlib
import tempfile
from datetime import datetime, timezone
from typing import Any, Callable, Dict, Iterable, List, Optional, Sequence, Tuple
from urllib.error import HTTPError, URLError
from urllib.parse import quote, urlsplit, urlunsplit
from urllib.request import Request, urlopen


EXPORT_SCHEMA = "hsm.company_os.decision_story_export.v1"
BUNDLE_SCHEMA = "hsm.company_os.decision_story_export_bundle.v1"
PRINCIPAL_TOKEN_HEADER = "x-hsm-principal-token"
MAX_RESPONSE_BYTES = 16 * 1024 * 1024
DEFAULT_TIMEOUT_SECONDS = 30.0


class DecisionStoryExportError(ValueError):
    """The source API cannot produce a stable, auditable export."""


JsonFetcher = Callable[[str], Dict[str, Any]]


def _canonical_json(value: Any) -> str:
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), sort_keys=True)


def canonical_digest(value: Any) -> str:
    """Return a digest for an exact canonical JSON value, not a file path."""
    return "sha256:" + hashlib.sha256(_canonical_json(value).encode("utf-8")).hexdigest()


def _require_text(value: Any, field: str) -> str:
    if not isinstance(value, str) or not value.strip():
        raise DecisionStoryExportError(f"{field} must be a non-empty string")
    return value.strip()


def _api_base_url(value: str) -> str:
    parsed = urlsplit(_require_text(value, "api URL"))
    if parsed.scheme not in {"http", "https"} or not parsed.netloc:
        raise DecisionStoryExportError("api URL must be an absolute http(s) URL")
    if parsed.username or parsed.password or parsed.query or parsed.fragment:
        raise DecisionStoryExportError("api URL must not contain credentials, query, or fragment")
    return urlunsplit((parsed.scheme, parsed.netloc, parsed.path.rstrip("/"), "", ""))


def _episode_ids(inventory: Dict[str, Any]) -> List[str]:
    rows = inventory.get("episodes")
    if not isinstance(rows, list):
        raise DecisionStoryExportError("decision-episode inventory must contain an episodes list")
    result = []
    seen = set()
    for index, row in enumerate(rows):
        if not isinstance(row, dict):
            raise DecisionStoryExportError(f"inventory episode {index} must be an object")
        episode_id = _require_text(row.get("episode_id"), f"inventory episode {index}.episode_id")
        if episode_id in seen:
            raise DecisionStoryExportError(f"inventory contains duplicate episode ID {episode_id}")
        seen.add(episode_id)
        result.append(episode_id)
    return result


def _selected_ids(inventory: Dict[str, Any], requested_ids: Sequence[str]) -> Tuple[List[str], str]:
    available = _episode_ids(inventory)
    if not requested_ids:
        return available, "all_inventory_episodes"
    requested = [_require_text(value, "requested episode ID") for value in requested_ids]
    if len(set(requested)) != len(requested):
        raise DecisionStoryExportError("requested episode IDs must be unique")
    available_set = set(available)
    missing = [episode_id for episode_id in requested if episode_id not in available_set]
    if missing:
        raise DecisionStoryExportError(
            "requested episode IDs are absent from the authenticated inventory: " + ", ".join(missing)
        )
    # Keep the server's deterministic inventory order, rather than allowing an
    # arbitrary caller order to alter the canonical export digest.
    requested_set = set(requested)
    return [episode_id for episode_id in available if episode_id in requested_set], "explicit_episode_ids"


def _require_episode_response(value: Dict[str, Any], episode_id: str) -> Dict[str, Any]:
    episode = value.get("episode")
    if not isinstance(episode, dict):
        raise DecisionStoryExportError(f"episode {episode_id} response must contain an episode object")
    document = episode.get("document")
    open_document = document.get("open") if isinstance(document, dict) else None
    if not isinstance(open_document, dict):
        raise DecisionStoryExportError(f"episode {episode_id} response is missing document.open")
    if open_document.get("episode_id") != episode_id:
        raise DecisionStoryExportError(f"episode {episode_id} response has a mismatched document.open.episode_id")
    if not isinstance(episode.get("head"), dict):
        raise DecisionStoryExportError(f"episode {episode_id} response is missing a verified stream head")
    return episode


def _require_story_response(value: Dict[str, Any], episode_id: str, episode: Dict[str, Any]) -> Dict[str, Any]:
    story = value.get("story")
    if not isinstance(story, dict):
        raise DecisionStoryExportError(f"Decision Story {episode_id} response must contain a story object")
    story_open = story.get("open")
    document = episode["document"]
    if not isinstance(story_open, dict) or story_open.get("episode_id") != episode_id:
        raise DecisionStoryExportError(f"Decision Story {episode_id} has a mismatched open.episode_id")
    if _canonical_json(story_open) != _canonical_json(document["open"]):
        raise DecisionStoryExportError(f"Decision Story {episode_id} does not match its replay-verified open document")
    if story.get("has_execution_authority") is not False:
        raise DecisionStoryExportError(f"Decision Story {episode_id} unexpectedly claims execution authority")
    return story


def _require_qualified_learnings(value: Dict[str, Any]) -> List[Dict[str, Any]]:
    learnings = value.get("learnings")
    if not isinstance(learnings, list) or any(not isinstance(row, dict) for row in learnings):
        raise DecisionStoryExportError("qualified-learning response must contain a learnings object list")
    if value.get("has_policy_authority") is not False:
        raise DecisionStoryExportError("qualified-learning response unexpectedly claims policy authority")
    return learnings


def build_export(
    api_base_url: str,
    company_id: str,
    fetch_json: JsonFetcher,
    requested_episode_ids: Sequence[str] = (),
    exported_at: Optional[datetime] = None,
) -> Dict[str, Any]:
    """Fetch a stable read window and return a digest-bound export bundle.

    Every API access is delegated to ``fetch_json`` and is expected to be a GET.
    The inventory, qualified-learning feed, and every selected Episode/Story
    pair are read before and after the relevant evidence. Any append or
    qualification during that interval invalidates the export instead of
    yielding a misleading pseudo-snapshot.
    """
    base = _api_base_url(api_base_url)
    company = _require_text(company_id, "company ID")
    if "/" in company:
        raise DecisionStoryExportError("company ID must not contain a slash")
    company_path = quote(company, safe="")
    inventory_url = f"{base}/api/company/companies/{company_path}/decision-episodes"
    qualified_url = f"{base}/api/company/companies/{company_path}/decision-learnings/qualified"

    inventory_before = fetch_json(inventory_url)
    if not isinstance(inventory_before, dict):
        raise DecisionStoryExportError("decision-episode inventory must be a JSON object")
    selected_ids, selection_mode = _selected_ids(inventory_before, requested_episode_ids)
    learnings_before = fetch_json(qualified_url)
    if not isinstance(learnings_before, dict):
        raise DecisionStoryExportError("qualified-learning response must be a JSON object")
    _require_qualified_learnings(learnings_before)

    records: List[Dict[str, Any]] = []
    for episode_id in selected_ids:
        episode_path = quote(episode_id, safe="")
        episode_url = f"{inventory_url}/{episode_path}"
        story_url = f"{episode_url}/story"
        episode_before_response = fetch_json(episode_url)
        if not isinstance(episode_before_response, dict):
            raise DecisionStoryExportError(f"episode {episode_id} response must be a JSON object")
        episode_before = _require_episode_response(episode_before_response, episode_id)
        story_response = fetch_json(story_url)
        if not isinstance(story_response, dict):
            raise DecisionStoryExportError(f"Decision Story {episode_id} response must be a JSON object")
        story = _require_story_response(story_response, episode_id, episode_before)
        episode_after_response = fetch_json(episode_url)
        if not isinstance(episode_after_response, dict):
            raise DecisionStoryExportError(f"episode {episode_id} confirmation must be a JSON object")
        _require_episode_response(episode_after_response, episode_id)
        if _canonical_json(episode_before_response) != _canonical_json(episode_after_response):
            raise DecisionStoryExportError(
                f"episode {episode_id} changed while its Decision Story was being exported"
            )
        story_after_response = fetch_json(story_url)
        if not isinstance(story_after_response, dict):
            raise DecisionStoryExportError(f"Decision Story {episode_id} confirmation must be a JSON object")
        _require_story_response(story_after_response, episode_id, episode_before)
        if _canonical_json(story_response) != _canonical_json(story_after_response):
            raise DecisionStoryExportError(
                f"Decision Story {episode_id} changed while it was being exported"
            )
        records.append(
            {
                "episode_id": episode_id,
                "episode": episode_before,
                "learning_influences": episode_before_response.get("learning_influences", []),
                "story": story,
                "story_learning_influences": story_response.get("learning_influences", []),
                "episode_response_digest": canonical_digest(episode_before_response),
                "story_response_digest": canonical_digest(story_response),
            }
        )

    learnings_after = fetch_json(qualified_url)
    inventory_after = fetch_json(inventory_url)
    if not isinstance(learnings_after, dict) or not isinstance(inventory_after, dict):
        raise DecisionStoryExportError("confirmation responses must be JSON objects")
    _require_qualified_learnings(learnings_after)
    _episode_ids(inventory_after)
    if _canonical_json(learnings_before) != _canonical_json(learnings_after):
        raise DecisionStoryExportError("qualified-learning feed changed during export")
    if _canonical_json(inventory_before) != _canonical_json(inventory_after):
        raise DecisionStoryExportError("decision-episode inventory changed during export")

    timestamp = (exported_at or datetime.now(timezone.utc)).astimezone(timezone.utc)
    payload = {
        "schema": EXPORT_SCHEMA,
        "source": {
            "company_id": company,
            "api_base_url": base,
            "exported_at": timestamp.isoformat().replace("+00:00", "Z"),
            "inventory_digest": canonical_digest(inventory_before),
            "qualified_learning_feed_digest": canonical_digest(learnings_before),
            "stable_read_window": True,
        },
        "selection": {
            "mode": selection_mode,
            "included_episode_ids": selected_ids,
            "inventory_episode_count": len(_episode_ids(inventory_before)),
        },
        "qualified_learnings": _require_qualified_learnings(learnings_before),
        "episodes": records,
    }
    return {
        "schema": BUNDLE_SCHEMA,
        "export_digest": canonical_digest(payload),
        "export": payload,
    }


def _http_fetcher(
    principal_token: str,
    transport_bearer: Optional[str],
    timeout_seconds: float,
) -> JsonFetcher:
    token = _require_text(principal_token, "HSM_PRINCIPAL_TOKEN")
    if timeout_seconds <= 0:
        raise DecisionStoryExportError("timeout seconds must be positive")

    def fetch_json(url: str) -> Dict[str, Any]:
        headers = {PRINCIPAL_TOKEN_HEADER: token, "Accept": "application/json"}
        if transport_bearer:
            headers["Authorization"] = f"Bearer {transport_bearer}"
        request = Request(url, headers=headers, method="GET")
        try:
            with urlopen(request, timeout=timeout_seconds) as response:
                raw = response.read(MAX_RESPONSE_BYTES + 1)
        except HTTPError as error:
            raise DecisionStoryExportError(f"GET {urlsplit(url).path} returned HTTP {error.code}") from error
        except URLError as error:
            raise DecisionStoryExportError(f"GET {urlsplit(url).path} failed: {error.reason}") from error
        if len(raw) > MAX_RESPONSE_BYTES:
            raise DecisionStoryExportError(f"GET {urlsplit(url).path} exceeded {MAX_RESPONSE_BYTES} bytes")
        try:
            parsed = json.loads(raw.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as error:
            raise DecisionStoryExportError(f"GET {urlsplit(url).path} did not return JSON") from error
        if not isinstance(parsed, dict):
            raise DecisionStoryExportError(f"GET {urlsplit(url).path} did not return a JSON object")
        return parsed

    return fetch_json


def _write_output(path: pathlib.Path, payload: Dict[str, Any]) -> None:
    if path.exists() and path.is_symlink():
        raise DecisionStoryExportError(f"refusing to write through symlink {path}")
    path.parent.mkdir(parents=True, exist_ok=True)
    content = json.dumps(payload, ensure_ascii=False, indent=2, sort_keys=True) + "\n"
    descriptor, temporary_name = tempfile.mkstemp(prefix=f".{path.name}.", dir=path.parent, text=True)
    try:
        with os.fdopen(descriptor, "w", encoding="utf-8") as handle:
            handle.write(content)
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(temporary_name, path)
    except Exception:
        try:
            os.unlink(temporary_name)
        except FileNotFoundError:
            pass
        raise


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(
        description="Export a stable, read-only Company OS Decision Story evidence bundle"
    )
    parser.add_argument("--api-url", default=os.environ.get("HSM_CONSOLE_URL", "http://127.0.0.1:3847"))
    parser.add_argument("--company-id", default=os.environ.get("HSM_COMPANY_ID"))
    parser.add_argument("--episode-id", action="append", default=[], help="Repeat to export an explicit subset")
    parser.add_argument("--output", type=pathlib.Path, required=True)
    parser.add_argument("--timeout-seconds", type=float, default=DEFAULT_TIMEOUT_SECONDS)
    args = parser.parse_args(argv)
    try:
        bundle = build_export(
            api_base_url=args.api_url,
            company_id=_require_text(args.company_id, "--company-id or HSM_COMPANY_ID"),
            fetch_json=_http_fetcher(
                principal_token=_require_text(os.environ.get("HSM_PRINCIPAL_TOKEN"), "HSM_PRINCIPAL_TOKEN"),
                transport_bearer=(os.environ.get("HSM_COMPANY_API_BEARER_TOKEN") or "").strip() or None,
                timeout_seconds=args.timeout_seconds,
            ),
            requested_episode_ids=args.episode_id,
        )
        _write_output(args.output, bundle)
    except DecisionStoryExportError as error:
        parser.error(str(error))
    print(f"export: {args.output}")
    print(f"export_digest: {bundle['export_digest']}")
    print(f"episodes: {len(bundle['export']['episodes'])}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
