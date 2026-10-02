import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { access, copyFile, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import {
  EXPLAINER_VOICE_LABEL,
  EXPLAINER_VOICE_NAME,
  EXPLAINER_VOICE_RATE,
  toSpeechText,
} from "./company-os-explainer-voice-settings.mjs";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const projectDir = path.resolve(scriptDir, "..");
const storyPath = path.join(projectDir, "src/companyOsExplainerStory.ts");
const outputDir = path.join(projectDir, "out");
const fps = 30;
const holdFrames = 45;
const voiceSegmentDir = path.join(outputDir, "company-os-explainer-voice-segments");
const suppliedVoiceSegmentDir = process.env.COMPANY_OS_VOICE_SEGMENT_DIR?.trim()
  ? path.resolve(process.env.COMPANY_OS_VOICE_SEGMENT_DIR)
  : null;
const narrationMode = process.env.COMPANY_OS_EXPLAINER_NARRATION_MODE ?? (suppliedVoiceSegmentDir ? "recorded" : "estimate");
const runwayVoiceName = process.env.COMPANY_OS_RUNWAY_VOICE_NAME?.trim() || "Maya";
const runwaySpeechModel = process.env.COMPANY_OS_RUNWAY_SPEECH_MODEL?.trim() || "eleven_v3";
const narrationModes = new Set(["estimate", "recorded", "apple", "runway"]);

if (!narrationModes.has(narrationMode)) {
  throw new Error("COMPANY_OS_EXPLAINER_NARRATION_MODE must be estimate, recorded, apple, or runway.");
}
if (["recorded", "runway"].includes(narrationMode) && !suppliedVoiceSegmentDir) {
  throw new Error("Set COMPANY_OS_VOICE_SEGMENT_DIR to a folder containing one audio take per scene.");
}
if (narrationMode === "apple" && process.platform !== "darwin") {
  throw new Error("The Apple Speech narration option requires macOS.");
}
if (narrationMode === "apple" && (!Number.isInteger(EXPLAINER_VOICE_RATE) || EXPLAINER_VOICE_RATE < 120 || EXPLAINER_VOICE_RATE > 220)) {
  throw new Error("COMPANY_OS_VOICE_RATE must be a whole-number speaking rate between 120 and 220 words per minute.");
}

const { COMPANY_OS_EXPLAINER_SCENES: scenes } = await import(pathToFileURL(storyPath));

function run(command, args, capture = false) {
  const result = spawnSync(command, args, {
    cwd: projectDir,
    encoding: "utf8",
    stdio: capture ? ["ignore", "pipe", "pipe"] : "inherit",
  });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    const details = capture ? result.stderr.trim() : "";
    throw new Error(`${command} exited with status ${result.status}${details ? `: ${details}` : ""}`);
  }
  return capture ? result.stdout.trim() : "";
}

function probeDuration(filePath) {
  const raw = run("ffprobe", [
    "-v", "error",
    "-show_entries", "format=duration",
    "-of", "default=noprint_wrappers=1:nokey=1",
    filePath,
  ], true);
  const duration = Number(raw);
  if (!Number.isFinite(duration) || duration <= 0) {
    throw new Error(`Could not read the generated voice duration for ${path.basename(filePath)}.`);
  }
  return duration;
}

function splitSentences(text) {
  return text.match(/.+?(?:[.!?](?=\s|$)|$)/g)?.map((sentence) => sentence.trim()).filter(Boolean) ?? [text];
}

function estimateSyllables(word) {
  const normalized = word.toLowerCase().replace(/[^a-z]/g, "");
  if (!normalized) return 1;
  const groups = normalized.match(/[aeiouy]+/g)?.length ?? 1;
  const silentFinalE = normalized.length > 3 && normalized.endsWith("e") && !normalized.endsWith("le");
  return Math.max(1, groups - Number(silentFinalE));
}

function sentenceTimingWeights(sentences) {
  return sentences.map((sentence) => {
    const words = sentence.match(/[\p{L}\p{N}]+(?:['’][\p{L}]+)?/gu) ?? [];
    const syllables = words.reduce((sum, word) => sum + estimateSyllables(word), 0);
    const endingPause = /[!?]$/.test(sentence) ? 0.42 : /\.$/.test(sentence) ? 0.34 : /[,;:]$/.test(sentence) ? 0.18 : 0.08;
    return Math.max(0.55, syllables / 4.15 + words.length * 0.025 + endingPause);
  });
}

function estimateNarrationSeconds(text) {
  const words = text.match(/[\p{L}\p{N}]+(?:['’][\p{L}]+)?/gu)?.length ?? 0;
  const sentenceCount = splitSentences(text).length;
  const conversationalPauseSeconds = Math.max(0, sentenceCount - 1) * 0.24;
  return words / (145 / 60) + conversationalPauseSeconds;
}

function vttTime(seconds) {
  const milliseconds = Math.max(0, Math.round(seconds * 1000));
  const hours = Math.floor(milliseconds / 3_600_000);
  const minutes = Math.floor((milliseconds % 3_600_000) / 60_000);
  const wholeSeconds = Math.floor((milliseconds % 60_000) / 1000);
  const remainder = milliseconds % 1000;
  return `${String(hours).padStart(2, "0")}:${String(minutes).padStart(2, "0")}:${String(wholeSeconds).padStart(2, "0")}.${String(remainder).padStart(3, "0")}`;
}

function wrap(text, width = 88) {
  const lines = [];
  let line = "";
  for (const word of text.split(/\s+/)) {
    const next = line ? `${line} ${word}` : word;
    if (next.length > width && line) {
      lines.push(line);
      line = word;
    } else {
      line = next;
    }
  }
  if (line) lines.push(line);
  return lines.join("\n");
}

function escapeVtt(text) {
  return text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
}

const tempDir = await mkdtemp(path.join(os.tmpdir(), "company-os-explainer-speech-"));
try {
  const measurements = [];
  const generatedAudio = [];

  for (let index = 0; index < scenes.length; index += 1) {
    const scene = scenes[index];
    const spokenText = toSpeechText(scene.narration);
    const sceneName = `scene-${String(index).padStart(2, "0")}.wav`;
    const wavPath = path.join(tempDir, sceneName);
    let narrationSeconds;

    if (narrationMode === "recorded" || narrationMode === "runway") {
      const inputName = narrationMode === "runway" ? sceneName.replace(/\.wav$/, ".mp3") : sceneName;
      const inputPath = path.join(suppliedVoiceSegmentDir, inputName);
      try {
        await access(inputPath);
      } catch {
        throw new Error(`Missing ${narrationMode === "runway" ? "Runway-generated" : "recorded"} scene audio: ${inputPath}`);
      }
      run("ffmpeg", [
        "-hide_banner", "-loglevel", "error", "-y",
        "-i", inputPath,
        "-vn", "-ar", "48000", "-ac", "1", "-c:a", "pcm_s16le",
        wavPath,
      ]);
      try {
        narrationSeconds = probeDuration(wavPath);
      } catch {
        throw new Error(`Could not measure the supplied recording for scene ${scene.id}. Use a non-empty audio file.`);
      }
      generatedAudio.push({ wavPath, sceneName });
    } else if (narrationMode === "apple") {
      const textPath = path.join(tempDir, `scene-${String(index).padStart(2, "0")}.txt`);
      const aiffPath = path.join(tempDir, `scene-${String(index).padStart(2, "0")}.aiff`);
      await writeFile(textPath, `${spokenText}\n`, "utf8");
      // One take per scene keeps sentence and clause prosody connected. Scene length
      // follows the rendered speech, rather than squeezing the take into a fixed slot.
      run("say", ["-v", EXPLAINER_VOICE_NAME, "-r", String(EXPLAINER_VOICE_RATE), "-f", textPath, "-o", aiffPath]);
      run("ffmpeg", [
        "-hide_banner", "-loglevel", "error", "-y",
        "-i", aiffPath,
        "-vn", "-ar", "48000", "-ac", "1", "-c:a", "pcm_s16le",
        wavPath,
      ]);
      try {
        narrationSeconds = probeDuration(wavPath);
      } catch {
        throw new Error(`Apple Speech returned zero audio samples for scene ${scene.id}. Use a recorded take or build the silent estimate preview.`);
      }
      generatedAudio.push({ wavPath, sceneName });
    } else {
      narrationSeconds = estimateNarrationSeconds(spokenText);
    }

    const sentences = splitSentences(scene.narration);
    const weights = sentenceTimingWeights(splitSentences(spokenText));
    const totalWeight = weights.reduce((sum, weight) => sum + weight, 0);
    let consumed = 0;
    const sentenceTimings = sentences.map((sentence, sentenceIndex) => {
      const start = (narrationSeconds * consumed) / totalWeight;
      consumed += weights[sentenceIndex];
      const end = (narrationSeconds * consumed) / totalWeight;
      return { sentence, start, end };
    });
    const durationFrames = Math.ceil(narrationSeconds * fps) + holdFrames;
    measurements.push({ scene, sentences, sentenceTimings, weights, narrationSeconds, durationFrames });
    const sourceLabel = narrationMode === "estimate"
      ? "estimated at 145 words per minute"
      : narrationMode === "recorded"
        ? "recorded take"
        : narrationMode === "runway"
          ? "Runway-generated take"
          : EXPLAINER_VOICE_LABEL;
    process.stdout.write(`${scene.id}: ${narrationSeconds.toFixed(2)}s · ${sourceLabel}\n`);
  }

  const sceneFrames = measurements.map(({ durationFrames }) => durationFrames);
  const sceneStarts = [];
  let totalFrames = 0;
  for (const frames of sceneFrames) {
    sceneStarts.push(totalFrames);
    totalFrames += frames;
  }

  const captionWeights = measurements.map(({ weights }) => {
    const total = weights.reduce((sum, weight) => sum + weight, 0);
    return weights.map((weight) => Number((weight / total).toFixed(6)));
  });
  const narrationWordCounts = measurements.map(({ scene }) =>
    scene.narration.match(/[\p{L}\p{N}]+(?:['’][\p{L}]+)?/gu)?.length ?? 0,
  );
  const timelineDescription = narrationMode === "estimate"
    ? "Estimated at 145 words per minute for the silent visual edit; replace with measured takes before final export."
    : narrationMode === "recorded"
      ? "Measured from supplied scene recordings; caption positions are syllable-weighted estimates."
      : narrationMode === "runway"
        ? "Measured from Runway-generated scene speech; caption positions are syllable-weighted estimates."
        : "Measured from scene-level Apple Speech audio; caption positions are syllable-weighted estimates.";
  const timeline = `/** ${timelineDescription} */
export const EXPLAINER_FPS = ${fps};
export const EXPLAINER_HOLD_FRAMES = ${holdFrames};
export const EXPLAINER_SCENE_WORDS = [${narrationWordCounts.join(", ")}] as const;
export const EXPLAINER_SCENE_NARRATION_SECONDS = [${measurements.map(({ narrationSeconds }) => narrationSeconds.toFixed(6)).join(", ")}] as const;
export const EXPLAINER_SCENE_CAPTION_WEIGHTS = ${JSON.stringify(captionWeights)} as const;
export const EXPLAINER_SCENE_FRAMES = [${sceneFrames.join(", ")}] as const;
export const EXPLAINER_SCENE_STARTS = [${sceneStarts.join(", ")}] as const;
export const COMPANY_OS_EXPLAINER_DURATION_FRAMES = ${totalFrames};
`;

  const cues = ["WEBVTT", ""];
  let captionNumber = 1;
  for (let sceneIndex = 0; sceneIndex < measurements.length; sceneIndex += 1) {
    const measurement = measurements[sceneIndex];
    const sceneStartSeconds = sceneStarts[sceneIndex] / fps;
    measurement.sentenceTimings.forEach((timing) => {
      const cueStart = sceneStartSeconds + timing.start;
      const cueEnd = sceneStartSeconds + timing.end;
      cues.push(
        String(captionNumber++),
        `${vttTime(cueStart)} --> ${vttTime(Math.max(cueStart + 0.55, cueEnd))}`,
        escapeVtt(wrap(timing.sentence)),
        "",
      );
    });
  }

  const storyText = await readFile(storyPath);
  const compositionText = await readFile(path.join(projectDir, "src/CompanyOSExplainer.tsx"));
  const revision = createHash("sha256")
    .update(storyText)
    .update(compositionText)
    .update(timeline)
    .update(narrationMode)
    .update(narrationMode === "recorded"
      ? "operator-supplied recordings"
      : narrationMode === "runway"
        ? `Runway speech · ${runwayVoiceName} · ${runwaySpeechModel}`
        : EXPLAINER_VOICE_LABEL)
    .update(String(EXPLAINER_VOICE_RATE))
    .digest("hex");
  const narrationSourceLabel = narrationMode === "recorded"
    ? "Operator-supplied scene recordings"
    : narrationMode === "runway"
      ? `Runway-generated speech · ${runwayVoiceName}`
      : narrationMode === "apple"
        ? EXPLAINER_VOICE_LABEL
        : null;
  const metadata = {
    title: "Company OS — an explainer",
    fps,
    width: 1920,
    height: 1080,
    durationSeconds: totalFrames / fps,
    sceneCount: scenes.length,
    narrationMode,
    narrationSourceLabel,
    audioTrack: narrationMode === "estimate"
      ? null
      : `${narrationSourceLabel} · scene-length audio is measured before render; dialogue is normalized to -14 LUFS and muxed as AAC`,
    voice: narrationMode === "apple"
      ? {
          engine: "macOS Speech (say)",
          name: EXPLAINER_VOICE_NAME,
          rateWordsPerMinute: EXPLAINER_VOICE_RATE,
          synthesis: "one pass per scene to preserve sentence-level prosody",
        }
      : narrationMode === "recorded"
        ? { engine: "operator-supplied audio recording" }
        : narrationMode === "runway"
          ? { engine: "Runway speech synthesis", name: runwayVoiceName, model: runwaySpeechModel }
          : null,
    captions: `burned into the video; ${narrationMode === "estimate" ? "visual timing is estimated until a voice track is supplied" : "VTT cue positions are estimated from syllables and punctuation"}`,
    revisionSha256: revision,
    traceProvenance: "source-traced code path; no live Company OS run capture was available",
    joinPlanProvenance: "real SQL source plus conceptual PostgreSQL alternatives; no live EXPLAIN plan",
    scenes: measurements.map(({ scene, narrationSeconds, durationFrames, weights, sentenceTimings }, index) => {
      const totalWeight = weights.reduce((sum, weight) => sum + weight, 0);
      return {
        id: scene.id,
        startSeconds: sceneStarts[index] / fps,
        durationSeconds: durationFrames / fps,
        narrationSeconds,
        narrationWords: scene.narration.trim().split(/\s+/).length,
        captionWeights: weights.map((weight) => Number((weight / totalWeight).toFixed(6))),
        sentenceTimings: sentenceTimings.map(({ sentence, start, end }) => ({ sentence, start, end })),
      };
    }),
  };

  await mkdir(outputDir, { recursive: true });
  if (generatedAudio.length > 0) await mkdir(voiceSegmentDir, { recursive: true });
  for (const { wavPath, sceneName } of generatedAudio) {
    await copyFile(wavPath, path.join(voiceSegmentDir, sceneName));
  }
  await writeFile(path.join(projectDir, "src/companyOsExplainerTimeline.ts"), timeline);
  await writeFile(path.join(outputDir, "company-os-explainer-captions.vtt"), cues.join("\n"));
  await writeFile(path.join(outputDir, "company-os-explainer-metadata.json"), `${JSON.stringify(metadata, null, 2)}\n`);
  process.stdout.write(
    `captions: ${scenes.length} scene takes · ${measurements.reduce((sum, { scene }) => sum + scene.narration.trim().split(/\s+/).length, 0)} words · ${(totalFrames / fps).toFixed(1)}s · ${totalFrames} frames\n`,
  );
} finally {
  await rm(tempDir, { recursive: true, force: true });
}
