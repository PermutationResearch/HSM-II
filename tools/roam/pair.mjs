import { execFileSync } from "node:child_process";
import { pair } from "./profiles.mjs";

if (import.meta.main) {
  const [, , id, session, conversation] = process.argv;
  const clipboard = process.argv.length === 6 && process.argv[5] === "--clipboard";
  if (!conversation || (!clipboard && (process.stdin.isTTY || process.argv.length !== 5))) {
    console.error("Pipe a Pi device link to look roam-pair PROFILE SESSION CONVERSATION");
    process.exitCode = 1;
  } else {
    try {
      let link = "";
      if (clipboard)
        link = execFileSync("/usr/bin/pbpaste", { encoding: "utf8", maxBuffer: 16384 });
      else for await (const chunk of process.stdin) link += chunk;
      await pair(id, session, conversation, link.trim());
      console.log("bterm://chat/roam/" + id);
    } catch (error) {
      console.error(
        error.code === "EEXIST"
          ? "Choose a new profile name."
          : "Could not pair. Check the profile, session, conversation and fresh Pi device link.",
      );
      process.exitCode = 1;
    }
  }
}
