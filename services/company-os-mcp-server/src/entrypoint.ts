#!/usr/bin/env node

export {};

// `npx @hsm/company-os-mcp-server connect …` resolves this package-matching
// binary. Arguments select the operator CLI; no arguments preserve the stdio
// MCP process expected by generated Claude/Codex configuration.
if (process.argv.length > 2) {
  const { main } = await import("./cli.js");
  const exitCode = await main();
  if (exitCode !== 0) process.exitCode = exitCode;
} else {
  const { startCompanyOsMcpStdio } = await import("./mcp-server.js");
  await startCompanyOsMcpStdio();
}
