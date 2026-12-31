// On a Mac the tests get a stand-in keychain: they must never reach the real one.
import { resolve } from "node:path";

if (process.platform === "darwin")
  process.env.AGENT_KEYCHAIN ??= resolve(import.meta.dirname, "keychain-bench.pl");
