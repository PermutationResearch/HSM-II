#!/usr/bin/env node

import { main } from "./cli.js";

// A reader that stops early (`| head`, `| jq -e … | head`) closes the pipe.
// That is a normal end of output, not a crash: exit quietly.
for (const stream of [process.stdout, process.stderr]) {
  stream.on("error", (error: NodeJS.ErrnoException) => {
    if (error.code === "EPIPE") process.exit(process.exitCode ?? 0);
    throw error;
  });
}

const exitCode = await main();
if (exitCode !== 0) process.exitCode = exitCode;
