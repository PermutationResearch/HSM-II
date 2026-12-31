// The actual /live page with synthetic WebRTC and media APIs. No browser,
// sound hardware, permission request, socket or real profile is needed.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("./live_browser.blood", import.meta.url), "utf8");
const page = source.match(/<script>([\s\S]*?)<\/script>/)[1];
const devices = [
  { kind: "audioinput", label: "USB Pro", deviceId: "extra" },
  { kind: "audioinput", label: "USB", deviceId: "mic" },
  { kind: "audiooutput", label: "USB", deviceId: "speaker" },
];

async function simulate({
  input = "USB",
  output = "USB",
  reject = false,
  noSink = false,
  noList = false,
  failReplace = false,
  duringReplace,
} = {}) {
  const state = { attempts: [], active: [], stopped: [], sink: "default" };
  const mediaDevices = {
    async enumerateDevices() {
      if (noList) throw Error("fixture inventory unavailable");
      return devices;
    },
    async getUserMedia({ audio }) {
      const id = audio.deviceId?.exact ?? "default";
      state.attempts.push({ ...audio });
      if (reject && id !== "default") throw Error("fixture input detached");
      const track = {
        id,
        kind: "audio",
        enabled: true,
        getSettings: () => ({ deviceId: id }),
        stop() {
          state.stopped.push(id);
        },
      };
      return { getTracks: () => [track], getAudioTracks: () => [track] };
    },
  };
  const audio = noSink
    ? {}
    : {
        async setSinkId(id) {
          if (reject) throw Error("fixture output detached");
          this.sinkId = id;
          state.sink = id || "default";
        },
      };
  class FakePeer {
    iceGatheringState = "complete";
    addTrack(track) {
      state.active.push(track.id);
      this.sender = {
        track,
        async replaceTrack(next) {
          if (duringReplace) duringReplace(window, next);
          if (failReplace) throw Error("fixture replacement failed");
          state.active[0] = next.id;
          this.track = next;
        },
      };
    }
    getSenders() {
      return [this.sender];
    }
    createDataChannel() {}
    async createOffer() {
      return { sdp: "fixture" };
    }
    async setLocalDescription(desc) {
      this.localDescription = desc;
    }
  }
  const window = {};
  const offer = runInNewContext(page + "\noffer", {
    window,
    navigator: { mediaDevices },
    document: { querySelector: () => audio },
    RTCPeerConnection: FakePeer,
  });
  assert.equal(await offer({ input, output, echo: false, noise: true, gain: false }), "fixture");
  return { ...state, fallback: window.liveFallback, window, state };
}

test("live peer uses exact label or device ID, with all processing flags on both streams", async () => {
  for (const options of [{}, { input: "mic", output: "speaker" }]) {
    const result = await simulate(options);
    assert.deepEqual(result.stopped, ["default"]);
    assert.deepEqual(result.active, ["mic"]);
    assert.equal(result.sink, "speaker");
    assert.equal(result.fallback, "");
    assert.equal(result.attempts.length, 2);
    for (const attempt of result.attempts) {
      assert.equal(attempt.echoCancellation, false);
      assert.equal(attempt.noiseSuppression, true);
      assert.equal(attempt.autoGainControl, false);
    }
  }
});

test("live peer retains the existing track on missing inventory, removal, or ambiguous substring", async () => {
  for (const options of [{ noList: true }, { reject: true }, { input: "US", output: "US" }]) {
    const result = await simulate(options);
    assert.deepEqual(result.stopped, []);
    assert.deepEqual(result.active, ["default"]);
    assert.equal(result.sink, "default");
    assert.equal(result.fallback, "microphone and speaker");
  }
});

test("live peer reports unavailable speaker routing and uses default without false alerts", async () => {
  const unsupported = await simulate({ noSink: true });
  assert.deepEqual(unsupported.active, ["mic"]);
  assert.equal(unsupported.fallback, "speaker");
  const defaults = await simulate({ input: "", output: "" });
  assert.deepEqual(defaults.active, ["default"]);
  assert.equal(defaults.fallback, "");
  assert.equal(defaults.attempts.length, 1);
});

test("live peer changes input and speaker on the existing call without unmuting", async () => {
  const { window, state } = await simulate();
  const peer = window.pc;
  peer.sender.track.enabled = false;
  assert.deepEqual(JSON.parse(await window.liveDevices(true)), [
    "System default",
    "USB Pro",
    "✓  USB",
  ]);
  assert.equal(await window.livePick(false, 1), "missing");
  assert.equal(await window.livePick(true, 99), "missing");
  assert.equal(await window.livePick(true, 1), "ok");
  assert.equal(await window.livePick(true, 1), "missing");
  assert.equal(peer.sender.track.enabled, false);
  assert.deepEqual(state.active, ["extra"]);
  assert.deepEqual(state.stopped, ["default", "mic"]);
  assert.deepEqual(JSON.parse(await window.liveDevices(false)), ["System default", "✓  USB"]);
  assert.equal(await window.livePick(false, 0), "ok");
  assert.equal(state.sink, "default");
  assert.equal(window.pc, peer);
});

test("live peer releases a rejected replacement and keeps the working stream", async () => {
  const { window, state } = await simulate({ failReplace: true });
  await window.liveDevices(true);
  await assert.rejects(window.livePick(true, 1), /fixture replacement failed/);
  assert.deepEqual(state.active, ["mic"]);
  assert.deepEqual(state.stopped, ["default", "extra"]);
  const withoutSink = await simulate({ noSink: true });
  assert.deepEqual(JSON.parse(await withoutSink.window.liveDevices(false)), []);
});

test("an explicit default skips device selection and false disconnection warnings", async () => {
  const result = await simulate({ input: "default", output: "default" });
  assert.equal(result.attempts.length, 1);
  assert.equal(result.fallback, "");
  assert.equal(result.sink, "default");
});

test("mute and unmute reach both tracks while a microphone switch is pending", async () => {
  for (const muted of [true, false]) {
    const { window } = await simulate({
      duringReplace(w, next) {
        w.liveMute(muted);
        assert.equal(w.pc.sender.track.enabled, !muted);
        assert.equal(next.enabled, !muted);
      },
    });
    window.liveMute(!muted);
    await window.liveDevices(true);
    assert.equal(await window.livePick(true, 1), "ok");
    assert.equal(window.pc.sender.track.enabled, !muted);
  }
});

test("a failed in-call inventory closes the snapshot without changing audio", async () => {
  const { window, state } = await simulate({ noList: true });
  assert.equal(await window.liveDevices(true), "[]");
  assert.equal(await window.livePick(true, 0), "missing");
  assert.deepEqual(state.active, ["default"]);
});

test("peer mute cannot acknowledge a missing audio sender", async () => {
  const { window } = await simulate();
  assert.equal(window.liveMute(true), "set");
  assert.equal(window.pc.sender.track.enabled, false);
  window.pc.sender.track = null;
  assert.equal(window.liveMute(false), "missing");
});
