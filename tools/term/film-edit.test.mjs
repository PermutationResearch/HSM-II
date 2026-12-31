import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, readFileSync, writeFileSync, existsSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";

const app = process.env.BTERM;
const skip = !app || !existsSync(app) ? "BTERM must name a built terminal" : false;

test(
  "film replays only Keep output, moves the camera and mixes delayed audio across cuts",
  { skip },
  (t) => {
    const cwd = mkdtempSync(join(tmpdir(), "bterm-edit-"));
    t.after(() => rmSync(cwd, { force: true, recursive: true }));
    const run = (cmd, ...args) =>
      execFileSync(cmd, args, { cwd, timeout: 60000, encoding: "utf8" });
    const film = (...args) => run(app, "film", ...args);
    const probe = (file) =>
      JSON.parse(
        run(
          "ffprobe",
          "-v",
          "error",
          "-show_entries",
          "stream=nb_frames,width,height,codec_type",
          "-of",
          "json",
          file,
        ),
      ).streams;
    writeFileSync(
      join(cwd, "demo.cast"),
      [
        JSON.stringify({ version: 2, width: 80, height: 24 }),
        JSON.stringify([0, "o", "one"]),
        JSON.stringify([0.15, "i", "never replay this"]),
        JSON.stringify([0.25, "o", "\r\ntwo"]),
      ].join("\n"),
    );
    film("demo.cast", "--plan", "cut.json");
    const plan = JSON.parse(readFileSync(join(cwd, "cut.json"), "utf8"));
    assert.doesNotMatch(JSON.stringify(plan), /never replay/);
    assert.equal(plan.takes.recording.events.length, 2);
    plan.takes.recording.events.push({ at: 0.5, cmd: 'expect "two"' });
    run(
      "ffmpeg",
      "-loglevel",
      "error",
      "-f",
      "lavfi",
      "-i",
      "sine=frequency=330:duration=1",
      "note.wav",
    );
    const shot = { take: "recording", from: 0, to: 1 };
    Object.assign(plan, {
      fps: 4,
      bpm: 60,
      width: 480,
      height: 300,
      to: 3,
      audio: [
        { file: "note.wav", at: 0 },
        { file: "note.wav", at: 1.5, gain: 0.4 },
      ],
      shots: [
        { ...shot, camera: { from: [1, 0, 0], to: [2, 1, 1] } },
        { ...shot, transition: "dissolve" },
        { ...shot, title: "Demo: 100% %{n}", transition: "wipe" },
      ],
    });
    writeFileSync(join(cwd, "edit.json"), JSON.stringify(plan));
    film("edit.json", "--out", "edited.mp4");
    const [v, a] = probe("edited.mp4");
    assert.deepEqual(
      [v.width, v.height, Number(v.nb_frames), a.codec_type],
      [480, 300, 12, "audio"],
    );
    film("edit.json", "--mute", "--from", "0.5", "--out", "muted.mp4");
    const muted = probe("muted.mp4");
    assert.equal(muted.length, 1);
    assert.equal(Number(muted[0].nb_frames), 10);
    film("edit.json", "--still", "2.75", "--out", "title.png");
    const [card] = probe("title.png");
    assert.deepEqual([card.width, card.height], [480, 300]);
    film("edit.json", "--sheet", "2.75,0.5,2.75", "--out", "sheet.png");
    const [sheet] = probe("sheet.png");
    assert.deepEqual([sheet.width, sheet.height], [1440, 300]);
    const pixels = (name, x) =>
      execFileSync("ffmpeg", [
        "-v",
        "error",
        "-i",
        join(cwd, name),
        "-vf",
        `crop=480:300:${x}:0`,
        "-pix_fmt",
        "gray",
        "-f",
        "rawvideo",
        "-",
      ]);
    const title = pixels("title.png", 0);
    assert.ok(title.some((value) => value > 200));
    assert.deepEqual(pixels("sheet.png", 0), title);
    assert.deepEqual(pixels("sheet.png", 960), title);
    assert.ok(!pixels("sheet.png", 480).equals(title));
    plan.shots[1].transition = "unknown";
    writeFileSync(join(cwd, "bad.json"), JSON.stringify(plan));
    assert.throws(() => film("bad.json"), /unknown transition/);
  },
);

test(
  "film recuts cached raw frames without a shell and rejects a changed scenario",
  { skip },
  (t) => {
    const cwd = mkdtempSync(join(tmpdir(), "bterm-cache-"));
    t.after(() => rmSync(cwd, { force: true, recursive: true }));
    const path = join(cwd, "demo.json");
    const plan = {
      fps: 4,
      bpm: 60,
      width: 480,
      height: 300,
      takes: { main: { duration: 1, events: [{ at: 0, cmd: "ready" }] } },
      shots: [{ take: "main" }],
    };
    const save = () => writeFileSync(path, JSON.stringify(plan));
    const film = (...args) =>
      execFileSync(
        app,
        ["film", path, "--cache", "frames", "--still", "0.5", "--out", "card.png", ...args],
        { cwd, timeout: 30000 },
      );
    save();
    assert.throws(() => film("--recut"), /no film cache directory/);
    film("--fresh");
    const before = readFileSync(join(cwd, "card.png"));
    plan.shots[0].title = "Now with a title";
    save();
    film("--recut");
    assert.ok(!before.equals(readFileSync(join(cwd, "card.png"))));
    plan.takes.main.events.push({ at: 0.5, cmd: "unknown-on-purpose" });
    save();
    assert.throws(() => film("--recut"), /no matching film capture/);
    assert.throws(() => film("--fresh", "--recut"), /choose --fresh or --recut/);
  },
);

test("film imports a repeated Tern tile and rejects a truncated capture", { skip }, async (t) => {
  const { zstdCompressSync } = await import("node:zlib");
  if (!zstdCompressSync) return t.skip("fixture requires Node zstd");
  const cwd = mkdtempSync(join(tmpdir(), "bterm-take-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const key = Buffer.alloc(16, 1);
  const frame = (at) => {
    const f = Buffer.alloc(35);
    f.writeDoubleLE(at);
    f.writeFloatLE(32, 8);
    f.writeFloatLE(32, 12);
    key.copy(f, 16);
    return f;
  };
  const block = zstdCompressSync(Buffer.alloc(32 * 32 * 4, 255));
  assert.ok(block.length < 128);
  const index = Buffer.concat([
    Buffer.of(2),
    frame(0),
    frame(0.5),
    Buffer.of(1),
    key,
    Buffer.of(32, 32, 1, 0, 1),
    Buffer.alloc(16),
    Buffer.of(block.length),
  ]);
  const footer = Buffer.alloc(24);
  footer.write("STNTAKE2");
  footer.writeBigUInt64LE(BigInt(index.length), 8);
  const file = join(cwd, "take.bin");
  const data = Buffer.concat([block, index, footer]);
  const film = (out) =>
    execFileSync(app, ["film", file, "--out", join(cwd, out)], {
      cwd,
      timeout: 30000,
      stdio: "pipe",
    });
  writeFileSync(file, data);
  film("ok.mp4");
  const probe = execFileSync(
    "ffprobe",
    ["-v", "error", "-show_entries", "stream=nb_frames", "-of", "json", "ok.mp4"],
    { cwd },
  );
  assert.equal(JSON.parse(probe).streams[0].nb_frames, "2");
  writeFileSync(file, data.subarray(1));
  assert.throws(() => film("bad.mp4"));
  assert.equal(existsSync(join(cwd, "bad.mp4")), false);
});
