"""Run a fixed, single-shot comparison against a locally installed Ollama model."""
import argparse
import json
import time
import urllib.request
from pathlib import Path

from benchmark import write_json

MODEL = "qwen2.5:1.5b"
SCHEMA = {
    "type": "object",
    "properties": {"prediction": {"type": "integer"}, "rule": {"type": "string"},
                   "offset": {"type": "integer"}, "hex": {"type": "string"}},
    "required": ["prediction", "rule", "offset", "hex"],
    "additionalProperties": False,
}


def request(endpoint, payload=None):
    url = "http://127.0.0.1:11434/api/" + endpoint
    body = None if payload is None else json.dumps(payload).encode()
    req = urllib.request.Request(url, data=body, headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=180) as stream:
        return json.load(stream)


def prompt(root, mode, index):
    text = (root / f"{mode}-{index//4+1}.txt").read_text()
    preamble, *cases = text.split("\nprobe-")
    task = preamble.split("Any pseudocode")[0].replace("Use null to abstain. ", "")
    return (task + "Any pseudocode is an inference. Return ONLY a JSON object for this single "
            "probe with prediction (integer), rule (string with the Python body including return), "
            "offset (integer), hex (string).\n" + preamble.splitlines()[-1] + "\nprobe-"
            + cases[index % 4])


def run(root):
    dest = root / "local"
    dest.mkdir(exist_ok=True)
    installed = next(m for m in request("tags")["models"] if m["name"] == MODEL)
    options = dict(temperature=0, num_ctx=16384, num_predict=1400, seed=42)
    manifest = dict(model=MODEL, digest=installed["digest"], options=options,
                    version=request("version")["version"], schema=SCHEMA)
    if (dest / "manifest.json").exists():
        if json.loads((dest / "manifest.json").read_text()) != manifest:
            raise ValueError("model or options changed, start a new run")
    else:
        write_json(dest / "manifest.json", manifest)
    names = list(json.loads((root / "grader.json").read_text())["cases"])
    for i, name in enumerate(names):
        order = ["plain", "assisted"] if i % 2 == 0 else ["assisted", "plain"]
        for mode in order:
            path = dest / f"{mode}-{name}.json"
            if path.exists():
                continue
            message = prompt(root, mode, i)
            start = time.monotonic()
            result = request("generate", dict(model=MODEL, prompt=message, stream=False,
                                              format=SCHEMA, options=options))
            elapsed = round(time.monotonic() - start, 3)
            result.pop("context", None)
            write_json(path, dict(prompt=message, wall_seconds=elapsed, result=result))
            print(name, mode, elapsed, result.get("eval_count"), result.get("done_reason"), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    run(parser.parse_args().directory)
