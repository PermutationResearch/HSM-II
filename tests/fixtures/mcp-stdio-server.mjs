// Deterministic MCP stdio fixture for src/company_os/mcp_transport.rs tests
// (bead hsm-nanocodex-mcp-tool-search-ls8). Speaks newline-delimited
// JSON-RPC: initialize (echoes the offered protocolVersion), tools/list
// (one page, or two cursor-linked pages when MCP_FIXTURE_PAGED=1), and
// tools/call for:
//   - echo      -> "fixture:<message>"; "__fail__" sets isError;
//                  "__huge__" emits an over-bound line on purpose
//   - env_probe -> JSON of the requested environment variable names, so the
//                  cleared-environment posture is testable from outside
import readline from "node:readline";

const lines = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });

function send(message) {
  process.stdout.write(`${JSON.stringify(message)}\n`);
}

const echoTool = {
  name: "echo",
  description: "Echo a message from the deterministic MCP fixture.",
  inputSchema: {
    type: "object",
    properties: { message: { type: "string" } },
    required: ["message"],
    additionalProperties: false,
  },
};

const envProbeTool = {
  name: "env_probe",
  description: "Report selected environment variables visible to the fixture.",
  inputSchema: {
    type: "object",
    properties: { names: { type: "array", items: { type: "string" } } },
    required: ["names"],
    additionalProperties: false,
  },
};

const paged = process.env.MCP_FIXTURE_PAGED === "1";

lines.on("line", (line) => {
  const request = JSON.parse(line);
  if (request.method === "initialize") {
    send({
      jsonrpc: "2.0",
      id: request.id,
      result: {
        protocolVersion: request.params.protocolVersion,
        capabilities: { tools: {} },
        serverInfo: { name: "hsm-test-mcp-fixture", version: "0.1.0" },
      },
    });
  } else if (request.method === "tools/list") {
    if (!paged) {
      send({
        jsonrpc: "2.0",
        id: request.id,
        result: { tools: [echoTool, envProbeTool] },
      });
    } else if (request.params?.cursor === "page-2") {
      send({ jsonrpc: "2.0", id: request.id, result: { tools: [envProbeTool] } });
    } else {
      send({
        jsonrpc: "2.0",
        id: request.id,
        result: { tools: [echoTool], nextCursor: "page-2" },
      });
    }
  } else if (request.method === "tools/call") {
    const { name } = request.params;
    if (name === "env_probe") {
      const probe = {};
      for (const key of request.params.arguments?.names ?? []) {
        probe[key] = process.env[key] ?? null;
      }
      send({
        jsonrpc: "2.0",
        id: request.id,
        result: {
          content: [{ type: "text", text: JSON.stringify(probe) }],
          isError: false,
        },
      });
      return;
    }
    const message = request.params.arguments?.message;
    if (message === "__huge__") {
      send({
        jsonrpc: "2.0",
        id: request.id,
        result: {
          content: [{ type: "text", text: "x".repeat(9 * 1024 * 1024) }],
          isError: false,
        },
      });
      return;
    }
    const failed = message === "__fail__";
    send({
      jsonrpc: "2.0",
      id: request.id,
      result: {
        content: [{
          type: "text",
          text: failed ? "fixture:synthetic failure" : `fixture:${message}`,
        }],
        isError: failed,
      },
    });
  }
});
