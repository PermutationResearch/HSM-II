// What fake-gcs-server lacks of Google's XML API: putting an object, copying one
// and putting one in parts, as Google's reference has them. Everything else goes
// on to it. A request has to carry the token as `Authorization: Bearer`, an
// upload its Content-Length, and headers of Amazon's names are refused, which
// Google does not take beside a token.
import { createHash, randomUUID } from "node:crypto";
import { createServer, request } from "node:http";

const PART_LEAST = 5 << 20;
const tagOf = (bytes) => `"${createHash("md5").update(bytes).digest("hex")}"`;

export function googleXml({ token, behind }) {
  const uploads = new Map();
  // One request to the server behind, which answers the XML API for this host.
  const pass = (method, path, headers, body) =>
    new Promise((go, no) => {
      const to = request(
        { port: behind, method, path, headers: { ...headers, host: `127.0.0.1:${behind}` } },
        (got) => {
          const pieces = [];
          got.on("data", (d) => pieces.push(d));
          got.on("end", () =>
            go({ status: got.statusCode, headers: got.headers, body: Buffer.concat(pieces) }),
          );
        },
      );
      to.on("error", no);
      to.end(body);
    });
  // The object, and its `x-goog-meta-` headers as the metadata that they are.
  const store = async (bucket, key, body, headers = {}) => {
    const name = encodeURIComponent(key);
    const at = `/upload/storage/v1/b/${bucket}/o?uploadType=media&name=${name}`;
    const put = await pass("POST", at, { "content-length": body.length }, body);
    if (put.status !== 200) throw new Error(`${put.status} ${put.body}`);
    const metadata = Object.fromEntries(
      Object.entries(headers)
        .filter(([h]) => h.startsWith("x-goog-meta-"))
        .map(([h, value]) => [h.slice("x-goog-meta-".length), value]),
    );
    if (!Object.keys(metadata).length) return;
    const said = JSON.stringify({ metadata });
    const json = { "content-type": "application/json", "content-length": said.length };
    const set = await pass("PATCH", `/storage/v1/b/${bucket}/o/${name}`, json, said);
    if (set.status !== 200) throw new Error(`${set.status} ${set.body}`);
  };

  const server = createServer(async (q, a) => {
    const pieces = [];
    for await (const piece of q) pieces.push(piece);
    const body = Buffer.concat(pieces);
    const answer = (status, text = "", headers = {}) => a.writeHead(status, headers).end(text);
    const refuse = (status, code) => answer(status, `<Error><Code>${code}</Code></Error>`);
    try {
      if (q.headers.authorization !== `Bearer ${token}`)
        return refuse(401, "AuthenticationRequired");
      if (Object.keys(q.headers).some((h) => h.startsWith("x-amz-")))
        return refuse(400, "ExcessHeaderValues");
      const { pathname, searchParams: query } = new URL(q.url, "http://x");
      const [, bucket, ...rest] = pathname.split("/");
      const key = decodeURIComponent(rest.join("/"));
      const upload = uploads.get(query.get("uploadId"));
      const writes = q.method === "PUT" || q.method === "POST";
      if (writes && q.headers["content-length"] === undefined)
        return refuse(411, "MissingContentLength");
      if (q.method === "POST" && query.has("uploads")) {
        const id = randomUUID();
        uploads.set(id, { bucket, key, headers: q.headers, parts: new Map() });
        server.seen.push("POST uploads");
        return answer(
          200,
          `<InitiateMultipartUploadResult><Bucket>${bucket}</Bucket><Key>${key}</Key><UploadId>${id}</UploadId></InitiateMultipartUploadResult>`,
        );
      }
      if (query.has("uploadId") && (!upload || upload.bucket !== bucket || upload.key !== key))
        return refuse(404, "NoSuchUpload");
      if (q.method === "PUT" && upload) {
        const n = Number(query.get("partNumber"));
        if (!(n >= 1 && n <= 10_000)) return refuse(400, "InvalidArgument");
        upload.parts.set(n, body);
        server.seen.push(`PUT part ${n}`);
        return answer(200, "", { etag: tagOf(body) });
      }
      if (q.method === "POST" && upload) {
        const named = [
          ...body
            .toString()
            .matchAll(/<Part><PartNumber>(\d+)<\/PartNumber><ETag>(.*?)<\/ETag><\/Part>/g),
        ];
        const parts = named.map(([, n, tag]) => {
          const part = upload.parts.get(Number(n));
          return part && tagOf(part) === tag.replaceAll("&quot;", '"') ? part : undefined;
        });
        if (!parts.length || parts.includes(undefined)) return refuse(400, "InvalidPart");
        if (parts.slice(0, -1).some((p) => p.length < PART_LEAST))
          return refuse(400, "EntityTooSmall");
        await store(bucket, key, Buffer.concat(parts), upload.headers);
        uploads.delete(query.get("uploadId"));
        server.seen.push("POST complete");
        return answer(200, "<CompleteMultipartUploadResult></CompleteMultipartUploadResult>");
      }
      if (q.method === "DELETE" && upload) {
        uploads.delete(query.get("uploadId"));
        return answer(204);
      }
      if (q.method === "PUT") {
        const from = q.headers["x-goog-copy-source"];
        let bytes = body;
        let had = {};
        if (from !== undefined) {
          const got = await pass("GET", from, {});
          if (got.status !== 200) return refuse(got.status, "NoSuchKey");
          bytes = got.body;
          had = got.headers;
        }
        // A copy keeps what the object had, unless told to put other in its place.
        const own = from === undefined || q.headers["x-goog-metadata-directive"] === "REPLACE";
        await store(bucket, key, bytes, own ? q.headers : had);
        server.seen.push(from === undefined ? "PUT object" : "PUT copy");
        const copied = `<CopyObjectResult><ETag>${tagOf(bytes)}</ETag></CopyObjectResult>`;
        return answer(200, from === undefined ? "" : copied, { etag: tagOf(bytes) });
      }
      const got = await pass(q.method, q.url, q.headers, body);
      a.writeHead(got.status, got.headers).end(got.body);
    } catch (e) {
      answer(500, `<Error><Code>InternalError</Code><Message>${e.message}</Message></Error>`);
    }
  });
  server.seen = [];
  return server;
}
