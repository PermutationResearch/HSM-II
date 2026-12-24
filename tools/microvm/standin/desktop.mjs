// The desktop template's recipe, run as it stands on this throwaway machine,
// and its screen reached as a browser reaches it: noVNC's page and a VNC
// greeting over a websocket.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { done, pause, step } from "./steps.mjs";

await step(
  "the desktop template's screen answers",
  async () => {
    const recipe = execFileSync(process.env.MICROVM_BIN, ["template", "desktop", "--print"], {
      encoding: "utf8",
    });
    for (const line of recipe.split("\n")) {
      // The box has a user of that name already.
      if (!line.startsWith("RUN ") || line.startsWith("RUN useradd")) continue;
      execFileSync("sudo", ["sh", "-c", line.slice(4)], { stdio: "ignore" });
    }
    const desktop = spawn("sh", ["/opt/microvm/desktop.sh"], { stdio: "inherit", detached: true });
    try {
      let page = null;
      for (let i = 0; i < 100 && !page; i++) {
        await pause(200);
        page = await fetch("http://127.0.0.1:6080/vnc.html").catch(() => null);
      }
      assert.match(await page.text(), /noVNC/);
      const line = new WebSocket("ws://127.0.0.1:6080/websockify", ["binary"]);
      line.binaryType = "arraybuffer";
      const greeting = await new Promise((said, broke) => {
        line.onmessage = (m) => said(Buffer.from(m.data).toString());
        line.onerror = () => broke(new Error("the websocket broke"));
      });
      assert.match(greeting, /^RFB 003\.00\d\n$/);
      line.close();
    } finally {
      process.kill(-desktop.pid);
    }
  },
  180_000,
);
done();
