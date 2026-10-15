# Document-to-Markdown via MarkItDown MCP

[MarkItDown](https://github.com/microsoft/markitdown) converts PDF, Word,
PowerPoint, Excel, HTML, CSV, JSON, XML, EPUB, ZIP, images (EXIF/OCR metadata)
and audio into Markdown that agents can read. Its MCP server,
`markitdown-mcp`, exposes one tool:

| Tool | Argument | Returns |
| --- | --- | --- |
| `convert_to_markdown` | `uri` — `file:`, `http:`, `https:` or `data:` | Markdown text |

## Install on the host

Install both executables as isolated `uv` tools. Python 3.12 is pinned because
some optional converters lag the newest CPython.

```bash
uv tool install --python 3.12 markitdown-mcp
uv tool install --python 3.12 'markitdown[all]'
```

This puts `markitdown` (CLI) and `markitdown-mcp` (stdio server) in
`~/.local/bin`. Upgrade with `uv tool upgrade markitdown markitdown-mcp`, then
review the release notes before the next Company OS trust review, since the
descriptor digest covers the command path, not the installed bytes.

## Coding agents

Both are registered at user scope, so every project sees the server:

```bash
claude mcp add -s user markitdown -- ~/.local/bin/markitdown-mcp
codex mcp add markitdown -- ~/.local/bin/markitdown-mcp
```

Use an absolute path in place of `~` if your shell does not expand it.

## Register in Company OS

A company cannot launch a stdio server the host operator has not listed. Add
the exact command line to `HSM_MCP_STDIO_ALLOWED` in `.env` (see
`config/env-files.txt`), as a JSON array of argv arrays, then restart the
runtime with `bash scripts/company-os-up.sh`:

```bash
HSM_MCP_STDIO_ALLOWED='[["/Users/<you>/.local/bin/markitdown-mcp"]]'
```

The variable holds one array for every allowed server. To add another server
later, append its argv array to the same list instead of a second assignment.

Then add the server in the company's MCP registry:

| Field | Value |
| --- | --- |
| Key | `markitdown` |
| Label | `MarkItDown document converter` |
| Category | `documents` |
| Transport | `stdio` |
| Command | Absolute path to `markitdown-mcp` (exactly as allowlisted) |
| Args | none |
| Auth mode | `none` |
| Protocol version | `2025-06-18` |

The same fields go in a `POST` to
`/api/company/companies/<company id>/connectors/registry` as `connector_key`,
`label`, `category`, `transport`, `command`, `args`, `auth_mode` and
`protocol_version`.

The connector starts untrusted. A person other than the registrant reviews
the descriptor digest and trusts it. The Console has no trust button for
registry connectors yet, so run this in your own terminal with your own
principal token (it prompts for the token without echoing it):

```bash
bash scripts/company-os-trust-mcp-connector.sh markitdown
```

Then connect, discover tools, and promote `convert_to_markdown`. Calls then go through the registry's normal
admission and receipt path.

## Effect boundary

`convert_to_markdown` writes nothing, but it is not sandboxed:

- A `file:` URI reads any file the runtime user can read, including `.env`
  files and credential stores. Promote it only for agents trusted with that
  reach, or run the server as a user confined to the documents it should see.
- An `http:`/`https:` URI makes the host fetch that URL, including
  `127.0.0.1` and private-network addresses. Treat it as an outbound network
  tool.
- Converted Markdown is untrusted input. A document can carry instructions
  aimed at the agent reading it; the agent treats them as data.

Do not run `markitdown-mcp --http` on a non-loopback interface: it has no
authentication.
