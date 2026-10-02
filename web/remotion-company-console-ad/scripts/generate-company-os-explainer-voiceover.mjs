import { spawnSync } from "node:child_process";
import { mkdir, mkdtemp, readFile, rename, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { EXPLAINER_VOICE_LABEL } from "./company-os-explainer-voice-settings.mjs";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const projectDir = path.resolve(scriptDir, "..");
const outputDir = path.join(projectDir, "out");
const videoPath = path.join(outputDir, "company-os-explainer.mp4");
const inputVideoPath = process.argv[2]
  ? path.resolve(projectDir, process.argv[2])
  : videoPath;
const audioPath = path.join(outputDir, "company-os-explainer-voiceover.wav");
const metadata = JSON.parse(await readFile(path.join(outputDir, "company-os-explainer-metadata.json"), "utf8"));
const { COMPANY_OS_EXPLAINER_SCENES: scenes } = await import(
  new URL("../src/companyOsExplainerStory.ts", import.meta.url)
);
const timeline = await import(new URL("../src/companyOsExplainerTimeline.ts", import.meta.url));
const fps = metadata.fps;
const segmentDir = path.join(outputDir, "company-os-explainer-voice-segments");

if (!["recorded", "apple", "runway"].includes(metadata.narrationMode)) {
  throw new Error("No measured narration is attached to this timeline. Supply scene audio or choose a speech mode before muxing audio.");
}

if (scenes.length !== metadata.sceneCount || scenes.length !== timeline.EXPLAINER_SCENE_FRAMES.length || scenes.length !== metadata.scenes.length) {
  throw new Error("Voiceover story, timeline, and generated metadata do not describe the same scenes.");
}
if (inputVideoPath !== videoPath && !inputVideoPath.startsWith(`${outputDir}${path.sep}`)) {
  throw new Error("A staged render must live under the explainer output directory.");
}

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
    throw new Error(`Could not read audio duration for ${path.basename(filePath)}.`);
  }
  return duration;
}

const tempDir = await mkdtemp(path.join(os.tmpdir(), "company-os-explainer-voice-"));
let buildInstalled = false;
try {
  const sceneAudio = [];
  for (let index = 0; index < scenes.length; index += 1) {
    const scene = scenes[index];
    const sceneMetadata = metadata.scenes[index];
    if (sceneMetadata.id !== scene.id) {
      throw new Error(`Voiceover timing metadata for scene ${index} belongs to ${sceneMetadata.id}, not ${scene.id}.`);
    }
    const sourcePath = path.join(segmentDir, `scene-${String(index).padStart(2, "0")}.wav`);
    const segmentPath = path.join(tempDir, `segment-${String(index).padStart(2, "0")}.wav`);
    const sceneDuration = timeline.EXPLAINER_SCENE_FRAMES[index] / fps;
    const sourceDuration = probeDuration(sourcePath);
    if (Math.abs(sourceDuration - sceneMetadata.narrationSeconds) > 0.03) {
      throw new Error(`Voice segment duration for ${scene.id} does not match its generated caption timing.`);
    }
    const holdSeconds = Math.max(0, sceneDuration - sourceDuration);

    run("ffmpeg", [
      "-hide_banner", "-loglevel", "error", "-y",
      "-i", sourcePath,
      "-af", `apad=pad_dur=${holdSeconds.toFixed(6)}`,
      "-t", sceneDuration.toFixed(9),
      "-ac", "2", "-ar", "48000", "-c:a", "pcm_s16le",
      segmentPath,
    ]);
    sceneAudio.push(segmentPath);
    process.stdout.write(`${scene.id}: ${sourceDuration.toFixed(2)}s narration → ${sceneDuration.toFixed(2)}s scene\n`);
  }

  const manifestPath = path.join(tempDir, "segments.txt");
  await writeFile(manifestPath, `${sceneAudio.map((file) => `file '${file}'`).join("\n")}\n`);
  const assembledWavPath = path.join(tempDir, "company-os-explainer-voiceover-assembled.wav");
  const wavPath = path.join(tempDir, "company-os-explainer-voiceover.wav");
  const renderedVideoPath = path.join(tempDir, "company-os-explainer-with-voiceover.mp4");
  run("ffmpeg", [
    "-hide_banner", "-loglevel", "error", "-y",
    "-f", "concat", "-safe", "0", "-i", manifestPath,
    "-t", metadata.durationSeconds.toFixed(9),
    "-ar", "48000", "-ac", "2", "-c:a", "pcm_s16le",
    assembledWavPath,
  ]);
  run("ffmpeg", [
    "-hide_banner", "-loglevel", "error", "-y",
    "-i", assembledWavPath,
    "-af", "loudnorm=I=-14:TP=-1.5:LRA=11",
    "-t", metadata.durationSeconds.toFixed(9),
    "-ar", "48000", "-ac", "2", "-c:a", "pcm_s16le",
    wavPath,
  ]);

  const voiceDuration = probeDuration(wavPath);
  if (Math.abs(voiceDuration - metadata.durationSeconds) > 2 / fps) {
    throw new Error(`Voiceover is ${voiceDuration.toFixed(3)}s; expected ${metadata.durationSeconds.toFixed(3)}s.`);
  }

  await mkdir(outputDir, { recursive: true });
  run("ffmpeg", [
    "-hide_banner", "-loglevel", "error", "-y",
    "-i", inputVideoPath,
    "-i", wavPath,
    "-map", "0:v:0", "-map", "1:a:0",
    "-c:v", "copy", "-c:a", "aac", "-b:a", "192k", "-ar", "48000", "-ac", "2",
    "-metadata:s:a:0", `title=Company OS narration — ${metadata.narrationSourceLabel ?? EXPLAINER_VOICE_LABEL}`,
    "-disposition:a:0", "default",
    "-t", metadata.durationSeconds.toFixed(9),
    "-movflags", "+faststart",
    renderedVideoPath,
  ]);

  const probe = JSON.parse(run("ffprobe", [
    "-v", "error", "-count_frames",
    "-show_entries", "stream=codec_name,codec_type,width,height,r_frame_rate,nb_read_frames,duration",
    "-show_entries", "format=duration",
    "-of", "json", renderedVideoPath,
  ], true));
  const video = probe.streams.find((stream) => stream.codec_type === "video");
  const audio = probe.streams.find((stream) => stream.codec_type === "audio");
  const expectedFrames = Math.round(metadata.durationSeconds * fps);
  const aacDurationTolerance = 3 / fps;
  if (!video || !audio || video.codec_name !== "h264" || audio.codec_name !== "aac") {
    throw new Error("The completed export must contain H.264 video and AAC narration.");
  }
  if (
    Number(video.nb_read_frames) !== expectedFrames ||
    Math.abs(Number(probe.format.duration) - metadata.durationSeconds) > 1 / fps ||
    Math.abs(Number(audio.duration) - metadata.durationSeconds) > aacDurationTolerance
  ) {
    throw new Error(
      `The completed export does not match the timeline: video ${video.nb_read_frames ?? "unknown"}/${expectedFrames} frames, ` +
      `container ${Number(probe.format.duration).toFixed(3)}/${metadata.durationSeconds.toFixed(3)}s, ` +
      `audio ${Number(audio.duration).toFixed(3)}/${metadata.durationSeconds.toFixed(3)}s.`,
    );
  }

  await rename(wavPath, audioPath);
  await rename(renderedVideoPath, videoPath);
  buildInstalled = true;
  process.stdout.write(`voiceover: ${audioPath}\nvideo: ${videoPath}\n`);
} finally {
  await rm(tempDir, { recursive: true, force: true });
  if (buildInstalled && inputVideoPath !== videoPath) await rm(inputVideoPath, { force: true });
}
