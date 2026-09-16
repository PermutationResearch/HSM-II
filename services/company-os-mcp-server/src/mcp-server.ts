#!/usr/bin/env node

import { realpathSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

export {
  createCompanyOsMcpServer,
  startCompanyOsMcpStdio,
  type CompanyOsMcpProtocol,
  type CompanyOsMcpServer,
  type CompanyOsMcpServerOptions,
} from "./tool-definitions.js";

import { startCompanyOsMcpStdio } from "./tool-definitions.js";

let isDirectExecution = false;
if (process.argv[1] !== undefined) {
  try {
    isDirectExecution = realpathSync(fileURLToPath(import.meta.url)) === realpathSync(resolve(process.argv[1]));
  } catch {
    isDirectExecution = fileURLToPath(import.meta.url) === resolve(process.argv[1]);
  }
}

if (isDirectExecution) await startCompanyOsMcpStdio();
