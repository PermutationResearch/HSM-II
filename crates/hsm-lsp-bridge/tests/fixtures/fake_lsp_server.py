#!/usr/bin/env python3
"""Deterministic fake language server for hsm-lsp-bridge tests.

Speaks Content-Length framed JSON-RPC 2.0 over stdio. The first argument picks
a behavior:

  normal          answers initialize/references/definition/rename
  late            holds the first references reply and sends it, stale, just
                  before the next reply
  garbage         answers initialize with a body that is not JSON
  oversized       answers initialize with a Content-Length above any limit
  error           answers references with a JSON-RPC error
  content_modified  answers the first references with ContentModified (-32801)
  crash           exits when asked for references
  nocaps          advertises no providers
  legacy_changes  answers rename with the `changes` map instead of documentChanges

Every reply that points at the requested document echoes the requested
position, so a test can prove the client sent the right one.
"""
import json
import sys

MODE = sys.argv[1] if len(sys.argv) > 1 else "normal"
STDIN = sys.stdin.buffer
STDOUT = sys.stdout.buffer
OPENED = {}
STATE = {"held": None, "references_calls": 0}


def read_message():
    headers = {}
    while True:
        line = STDIN.readline()
        if not line:
            return None
        line = line.rstrip(b"\r\n")
        if not line:
            break
        name, _, value = line.decode("ascii").partition(":")
        headers[name.strip().lower()] = value.strip()
    return json.loads(STDIN.read(int(headers["content-length"])))


def write_frame(body, declared_length=None):
    length = len(body) if declared_length is None else declared_length
    STDOUT.write(b"Content-Length: %d\r\n\r\n" % length)
    STDOUT.write(body)
    STDOUT.flush()


def send(message):
    message["jsonrpc"] = "2.0"
    write_frame(json.dumps(message).encode("utf-8"))


def reply(request_id, result):
    send({"id": request_id, "result": result})


def reply_error(request_id, code, message):
    send({"id": request_id, "error": {"code": code, "message": message}})


def ask_client(request_id, method, params):
    """Send a server->client request and wait for the client's answer."""
    send({"id": request_id, "method": method, "params": params})
    while True:
        message = read_message()
        if message is None:
            sys.exit(0)
        if message.get("id") == request_id and "method" not in message:
            return message


def span(line, start, length):
    return {
        "start": {"line": line, "character": start},
        "end": {"line": line, "character": start + length},
    }


def flush_held():
    if STATE["held"] is not None:
        send(STATE["held"])
        STATE["held"] = None


def handle_references(request_id, params):
    STATE["references_calls"] += 1
    uri = params["textDocument"]["uri"]
    pos = params["position"]
    if MODE == "crash":
        sys.exit(3)
    if MODE == "error":
        reply_error(request_id, -32603, "index exploded")
        return
    if MODE == "content_modified" and STATE["references_calls"] == 1:
        reply_error(request_id, -32801, "content modified")
        return
    if uri not in OPENED:
        reply_error(request_id, -32602, "document was never opened")
        return
    # Exercise the client's handling of unsolicited traffic mid-request.
    send({"method": "window/logMessage", "params": {"type": 3, "message": "indexing"}})
    configuration = ask_client("srv-config", "workspace/configuration", {"items": [{"section": "fake"}, {}]})
    if configuration.get("result") != [None, None]:
        reply_error(request_id, -32000, "unexpected configuration answer")
        return
    send({"id": 9999, "result": [{"uri": uri, "range": span(0, 0, 1)}]})
    result = [
        {"uri": uri, "range": span(pos["line"], pos["character"], 12)},
        {"uri": uri, "range": span(3, 0, 6)},
        {"uri": "file:///etc/hosts", "range": span(0, 0, 3)},
        {"uri": "untitled:Untitled-1", "range": span(0, 0, 3)},
    ]
    if MODE == "late" and STATE["references_calls"] == 1:
        STATE["held"] = {"id": request_id, "result": result}
        return
    flush_held()
    reply(request_id, result)


def handle_definition(request_id, params):
    flush_held()
    uri = params["textDocument"]["uri"]
    pos = params["position"]
    reply(request_id, [{
        "originSelectionRange": span(pos["line"], pos["character"], 12),
        "targetUri": uri,
        "targetRange": span(1, 0, 33),
        "targetSelectionRange": span(1, 7, 12),
    }])


def handle_rename(request_id, params):
    uri = params["textDocument"]["uri"]
    pos = params["position"]
    new_name = params["newName"]
    applied = ask_client("srv-apply", "workspace/applyEdit", {
        "label": "rename",
        "edit": {"changes": {uri: [{"range": span(1, 7, 12), "newText": new_name}]}},
    })
    if applied.get("result", {}).get("applied") is not False:
        reply_error(request_id, -32000, "client applied an edit it should only preview")
        return
    own_edits = [
        {"range": span(pos["line"], pos["character"], 12), "newText": new_name},
        {"range": span(3, 0, 12), "newText": new_name},
    ]
    outside_edits = [{"range": span(0, 0, 3), "newText": new_name}]
    if MODE == "legacy_changes":
        reply(request_id, {"changes": {uri: own_edits, "file:///etc/hosts": outside_edits}})
        return
    directory = uri.rsplit("/", 1)[0]
    reply(request_id, {"documentChanges": [
        {"textDocument": {"uri": uri, "version": 1}, "edits": own_edits},
        {"textDocument": {"uri": "file:///etc/hosts", "version": None}, "edits": outside_edits},
        {"kind": "rename", "oldUri": uri, "newUri": directory + "/renamed.rs"},
    ]})


def main():
    while True:
        message = read_message()
        if message is None:
            return
        method = message.get("method")
        request_id = message.get("id")
        params = message.get("params") or {}
        if method == "initialize":
            if MODE == "garbage":
                write_frame(b"{this is not json")
                continue
            if MODE == "oversized":
                write_frame(b"{}", declared_length=2 ** 31)
                continue
            providers = {} if MODE == "nocaps" else {
                "referencesProvider": True,
                "definitionProvider": True,
                "renameProvider": True,
            }
            reply(request_id, {"capabilities": providers, "serverInfo": {"name": "fake-lsp"}})
        elif method == "textDocument/didOpen":
            document = params["textDocument"]
            OPENED[document["uri"]] = document["text"]
        elif method == "textDocument/didChange":
            OPENED[params["textDocument"]["uri"]] = params["contentChanges"][-1]["text"]
        elif method == "textDocument/references":
            handle_references(request_id, params)
        elif method == "textDocument/definition":
            handle_definition(request_id, params)
        elif method == "textDocument/rename":
            handle_rename(request_id, params)
        elif method == "shutdown":
            reply(request_id, None)
        elif method == "exit":
            return
        elif request_id is not None:
            reply_error(request_id, -32601, "method not found")


if __name__ == "__main__":
    main()
