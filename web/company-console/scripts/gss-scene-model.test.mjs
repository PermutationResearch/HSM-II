import assert from "node:assert/strict";
import test from "node:test";

import { compile } from "gss-lang";

import {
  buildGssSceneSpec,
  formatGssDiagnostic,
  GSS_DEFAULT_SETTINGS,
  GSS_DEFAULT_SOURCE,
  GSS_SOURCE_LIMIT_BYTES,
  gssDurationInFrames,
  gssExportFileName,
  gssRecordingBitrate,
  gssSceneId,
  offsetToLineColumn,
  pickGssRecorderMimeType,
  validateGssSettings,
  validateGssSource,
} from "../app/lib/gss-scene-model.ts";
import { OPENVID_MAX_UPLOAD_BYTES, validateOpenvidVideo } from "../app/lib/openvid-studio-model.ts";

test("the bundled sample scene compiles with the real gss-lang compiler", () => {
  const result = validateGssSource(GSS_DEFAULT_SOURCE, compile);
  assert.equal(result.ok, true, JSON.stringify(result));
  assert.equal(result.objects, 1);
});

test("an unclosed @scene block reports the compiler message with a line and column", () => {
  const source = "@scene {\n  sphere #ball;\n";
  const result = validateGssSource(source, compile);
  assert.equal(result.ok, false);
  assert.equal(result.diagnostics.length, 1);
  assert.match(result.diagnostics[0].message, /never closed/);
  assert.equal(result.diagnostics[0].line, 1);
  assert.match(formatGssDiagnostic(result.diagnostics[0]), /^Line 1, column \d+: /);
});

test("every unknown property is reported individually with its own position", () => {
  const source = "@scene { sphere #ball; }\n#ball { colour: red;\n  bogus-prop: 3; }\n";
  const result = validateGssSource(source, compile);
  assert.equal(result.ok, false);
  assert.deepEqual(
    result.diagnostics.map((entry) => [entry.message, entry.line]),
    [
      ['Unknown property "colour"', 2],
      ['Unknown property "bogus-prop"', 3],
    ],
  );
});

test("an unknown object name is a diagnostic without a position, not a crash", () => {
  const result = validateGssSource("@scene { blob; }", compile);
  assert.equal(result.ok, false);
  assert.match(result.diagnostics[0].message, /Unknown object: "blob"/);
  assert.equal(result.diagnostics[0].line, undefined);
});

test("blank source and a scene with no objects are rejected before they reach a renderer", () => {
  for (const source of ["", "   \n\t"]) {
    const result = validateGssSource(source, compile);
    assert.equal(result.ok, false);
    assert.match(result.diagnostics[0].message, /Write or paste a GSS scene/);
  }
  const noObjects = validateGssSource("#x { color: #fff }", compile);
  assert.equal(noObjects.ok, false);
  assert.match(noObjects.diagnostics[0].message, /declares no objects/);
});

test("oversized source is refused without invoking the compiler", () => {
  let calls = 0;
  const result = validateGssSource(`/* ${"x".repeat(GSS_SOURCE_LIMIT_BYTES)} */`, () => {
    calls += 1;
    return { objects: 1 };
  });
  assert.equal(result.ok, false);
  assert.match(result.diagnostics[0].message, /limit is 256 KiB/);
  assert.equal(calls, 0);
});

test("non-Error throws from an injected compiler still surface a message", () => {
  const result = validateGssSource("@scene { sphere; }", () => {
    throw "boom";
  });
  assert.deepEqual(result, { ok: false, diagnostics: [{ message: "boom" }] });
});

test("offsets map to 1-based lines and columns and clamp out-of-range input", () => {
  const source = "ab\ncd\nef";
  assert.deepEqual(offsetToLineColumn(source, 0), { line: 1, column: 1 });
  assert.deepEqual(offsetToLineColumn(source, 4), { line: 2, column: 2 });
  assert.deepEqual(offsetToLineColumn(source, 6), { line: 3, column: 1 });
  assert.deepEqual(offsetToLineColumn(source, 999), { line: 3, column: 3 });
  assert.deepEqual(offsetToLineColumn(source, -5), { line: 1, column: 1 });
});

test("settings accept the defaults and refuse out-of-range size, fps, and duration", () => {
  assert.equal(validateGssSettings(GSS_DEFAULT_SETTINGS).ok, true);
  const cases = [
    [{ width: 15 }, /Width and height/],
    [{ height: 2161 }, /Width and height/],
    [{ width: 1280.5 }, /Width and height/],
    [{ fps: 0 }, /Frame rate/],
    [{ fps: 61 }, /Frame rate/],
    [{ durationSeconds: 0.5 }, /Duration/],
    [{ durationSeconds: 61 }, /Duration/],
    [{ durationSeconds: Number.NaN }, /Duration/],
  ];
  for (const [patch, pattern] of cases) {
    const result = validateGssSettings({ ...GSS_DEFAULT_SETTINGS, ...patch });
    assert.equal(result.ok, false, JSON.stringify(patch));
    assert.match(result.message, pattern);
  }
});

test("the timeline spec carries the requested size, fps, and whole-frame duration", () => {
  const spec = buildGssSceneSpec(GSS_DEFAULT_SOURCE, { width: 1080, height: 1920, fps: 24, durationSeconds: 7.5 }, "Launch Teaser!");
  assert.deepEqual(spec.composition, {
    id: "Launch-Teaser",
    fps: 24,
    width: 1080,
    height: 1920,
    durationInFrames: 180,
  });
  assert.equal(spec.clips.length, 1);
  const [clip] = spec.clips;
  assert.equal(clip.component, "GssScene");
  assert.equal(clip.props.source, GSS_DEFAULT_SOURCE);
  assert.equal(clip.from, 0);
  assert.equal(clip.durationInFrames, spec.composition.durationInFrames);
  assert.equal(clip.trackId, spec.tracks[0].id);
  assert.deepEqual(spec.audio, { tracks: [] });
  assert.doesNotThrow(() => JSON.parse(JSON.stringify(spec)));
});

test("the default spec matches the 10 second 1280x720 30 fps scene the sibling renderer produces", () => {
  const spec = buildGssSceneSpec(GSS_DEFAULT_SOURCE, GSS_DEFAULT_SETTINGS);
  assert.equal(spec.composition.durationInFrames, 300);
  assert.equal(spec.composition.id, "gss-scene");
  assert.equal(gssDurationInFrames({ fps: 30, durationSeconds: 10 }), 300);
  assert.equal(gssDurationInFrames({ fps: 1, durationSeconds: 1 }), 1);
});

test("scene ids are filesystem- and json-render-safe", () => {
  assert.equal(gssSceneId("  ../../etc/passwd  "), "etc-passwd");
  assert.equal(gssSceneId("***"), "gss-scene");
  assert.equal(gssSceneId("a".repeat(200)).length, 64);
});

test("recorder container selection prefers VP9 WebM and falls back to MP4", () => {
  assert.equal(pickGssRecorderMimeType(() => true), "video/webm;codecs=vp9");
  assert.equal(pickGssRecorderMimeType((mime) => mime === "video/mp4"), "video/mp4");
  assert.equal(pickGssRecorderMimeType(() => false), null);
});

test("exported recordings are named so the existing Openvid import validation accepts them", () => {
  const now = new Date("2026-10-06T14:05:09.123Z");
  const webm = gssExportFileName("Hero Ball", "video/webm;codecs=vp9", now);
  const mp4 = gssExportFileName("Hero Ball", "video/mp4", now);
  assert.equal(webm, "Hero-Ball-20261006T140509Z.webm");
  assert.equal(mp4, "Hero-Ball-20261006T140509Z.mp4");
  assert.deepEqual(validateOpenvidVideo({ name: webm, type: "video/webm", size: 1024 }), { ok: true });
  assert.deepEqual(validateOpenvidVideo({ name: mp4, type: "video/mp4", size: 1024 }), { ok: true });
});

test("recording bitrate keeps the longest take under the 12 MiB workspace upload cap", () => {
  for (const seconds of [1, 10, 30, 60]) {
    const bytes = (gssRecordingBitrate(seconds) * seconds) / 8;
    assert.ok(bytes <= OPENVID_MAX_UPLOAD_BYTES, `${seconds}s take could reach ${bytes} bytes`);
  }
  assert.equal(gssRecordingBitrate(1), 8_000_000);
  assert.ok(gssRecordingBitrate(60) >= 250_000);
});
