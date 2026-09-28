"""Count prompt tokens per section with the provider's own usage numbers.

Sends each section on its own (plus one full first-call replica) to
nvidia/nemotron-3-super-120b-a12b:free with max_tokens=1 and records only
`usage`. The completion text is discarded. The API key is read from the
main checkout's .env and never printed or written.
"""
import json, os, sys, time, urllib.request, urllib.error

REPO = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
HERE = os.environ.get("HSM_TOKEN_CALIBRATION_OUT", os.path.join(REPO, "target", "token-calibration"))
MODEL = os.environ.get("HSM_TOKEN_CALIBRATION_MODEL", "nvidia/nemotron-3-super-120b-a12b:free")
ENV_FILE = os.environ.get("HSM_TOKEN_CALIBRATION_ENV", os.path.join(REPO, ".env"))


def api_key() -> str:
    for line in open(ENV_FILE):
        line = line.strip()
        if line.startswith("OPENROUTER_API_KEY="):
            return line.split("=", 1)[1].strip().strip('"').strip("'")
    sys.exit("OPENROUTER_API_KEY not found in .env")


def count(messages, key):
    body = json.dumps({"model": MODEL, "messages": messages, "max_tokens": 1, "temperature": 0}).encode()
    for attempt in range(3):
        req = urllib.request.Request(
            "https://openrouter.ai/api/v1/chat/completions", data=body,
            headers={"Authorization": f"Bearer {key}", "Content-Type": "application/json",
                     "X-Title": "hsm token calibration"})
        try:
            with urllib.request.urlopen(req, timeout=120) as resp:
                data = json.load(resp)
            return {"prompt_tokens": data.get("usage", {}).get("prompt_tokens"),
                    "usage": data.get("usage"), "provider": data.get("provider"), "id": data.get("id")}
        except urllib.error.HTTPError as error:
            detail = error.read()[:300].decode("utf-8", "replace")
            if error.code == 429 and attempt < 2:
                time.sleep(20 * (attempt + 1))
                continue
            return {"error": f"HTTP {error.code}", "detail": detail}
        except Exception as error:  # network
            return {"error": type(error).__name__, "detail": str(error)[:300]}


def main():
    sections = json.load(open(os.path.join(HERE, "sections.json")))
    key = api_key()
    plan = [("baseline_ok", [{"role": "user", "content": "ok"}])]
    for name in ["worker_system_rules", "worker_tool_list", "worker_first_user_message",
                 "tool_result_list_directory", "tool_result_grep", "tool_result_bash",
                 "tool_result_read", "tool_result_company_memory_search",
                 "console_policy_full", "console_policy_lean"]:
        plan.append((name, [{"role": "user", "content": sections[name]}]))
    plan.append(("worker_first_call_replica", [
        {"role": "system", "content": sections["worker_system_full"]},
        {"role": "user", "content": sections["worker_first_user_message"]}]))
    results = {}
    for name, messages in plan:
        results[name] = {"chars": sum(len(m["content"]) for m in messages), **count(messages, key)}
        print(f"{name:34s} chars={results[name]['chars']:6d} prompt_tokens={results[name].get('prompt_tokens')} {results[name].get('error', '')}")
        time.sleep(4)
    json.dump(results, open(os.path.join(HERE, "results.json"), "w"), indent=1)


if __name__ == "__main__":
    main()
