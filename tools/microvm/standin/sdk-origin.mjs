// Origin for the SDK's proxy, DNS, secret injection and direct egress checks.
// The real policy engine, DNS forwarding, TLS clients and SOCKS relays stay in
// the path. No public web service or API credential is involved.
import { once } from "node:events";
import { createServer as plain } from "node:http";
import { createServer as secure } from "node:https";

export async function origin(address, tls, port = 443) {
  const reply = (req, res) => {
    if (req.url === "/headers") {
      res.setHeader("Content-Type", "application/json");
      res.end(JSON.stringify({ headers: { "x-token": req.headers["x-token"] } }));
    } else if (req.url === "/host") res.end(req.headers.host);
    else res.end("ok");
  };
  const http = plain(reply);
  const https = secure(tls, reply);
  const close = async () => {
    await Promise.all(
      [http, https].map(async (server) => {
        if (!server.listening) return;
        const closed = once(server, "close");
        server.close();
        server.closeAllConnections();
        await closed;
      }),
    );
  };
  try {
    await once(http.listen(0, address), "listening");
    await once(https.listen(port, address), "listening");
    return { http: http.address().port, https: https.address().port, close };
  } catch (error) {
    await close();
    throw error;
  }
}
