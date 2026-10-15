import { nodeHost } from "./node-host.mjs";
import { openRuntime } from "./runtime.mjs";

// Compatibility seam for callers that explicitly control when recovery starts.
export function openChatSession(config, options, ctx) {
  return openRuntime(nodeHost(config, options), { ...options, resume: false, projectInitial: false }, ctx);
}
