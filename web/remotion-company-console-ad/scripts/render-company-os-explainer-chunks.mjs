import { spawnSync } from "node:child_process";
import { access, mkdir, mkdtemp, rename, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const projectDir = path.resolve(scriptDir, "..");
const outputDir = path.join(projectDir, "out");
const outputPath = path.resolve(
  projectDir,
  process.argv[2] ?? "out/company-os-explainer-video-only.mp4",
);
const fps = 30;

if (!outputPath.startsWith(`${outputDir}${path.sep}`)) {
  throw new Error("The explainer render output must stay inside the package out directory.");
}

const remotionCli = path.join(projectDir, "node_modules/.bin/remotion");
await access(remotionCli);
const timeline = await import(new URL("../src/companyOsExplainerTimeline.ts", import.meta.url));
const starts = timeline.EXPLAINER_SCENE_STARTS;
const frames = timeline.EXPLAINER_SCENE_FRAMES;
const expectedFrames = timeline.COMPANY_OS_EXPLAINER_DURATION_FRAMES;

if (starts.length === 0 || starts.length !== frames.length) {
  throw new Error("The explainer timeline does not contain matching scene starts and lengths.");
}

let nextFrame = 0;
for (let index = 0; index < starts.length; index += 1) {
  if (starts[index] !== nextFrame || !Number.isInteger(frames[index]) || frames[index] <= 0) {
    throw new Error(`Explainer scene ${index} is not contiguous in the generated timeline.`);
  }
  nextFrame += frames[index];
}
if (nextFrame !== expectedFrames) {
  throw new Error(`Explainer timeline totals ${nextFrame} frames; expected ${expectedFrames}.`);
}

function run(command, args, { capture = false, env = process.env } = {}) {
  const result = spawnSync(command, args, {
    cwd: projectDir,
    env,
    encoding: "utf8",
    stdio: capture ? ["ignore", "pipe", "pipe"] : "inherit",
  });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    const details = capture ? result.stderr.trim() : "";
    throw new Error(`${command} exited with status ${result.status}${details ? `: ${details}` : ""}`);
  }
  return capture ? result.stdout : "";
}

await mkdir(outputDir, { recursive: true });
const tempDir = await mkdtemp(path.join(os.tmpdir(), "company-os-explainer-render-"));
const tempEnvironment = {
  ...process.env,
  TMPDIR: tempDir,
  TMP: tempDir,
  TEMP: tempDir,
};

try {
  const chunkPaths = [];
  for (let index = 0; index < starts.length; index += 1) {
    const start = starts[index];
    const end = start + frames[index] - 1;
    const chunkPath = path.join(tempDir, `scene-${String(index).padStart(2, "0")}.mp4`);
    run(remotionCli, [
      "render",
      "src/index.ts",
      process.env.COMPANY_OS_EXPLAINER_COMPOSITION ?? "CompanyOSExplainer",
      chunkPath,
      `--frames=${start}-${end}`,
      "--image-format=jpeg",
      "--jpeg-quality=88",
      "--concurrency=2",
      "--overwrite",
      "--muted",
    ], { env: tempEnvironment });
    chunkPaths.push(chunkPath);
  }

  const concatList = path.join(tempDir, "chunks.txt");
  const stagedOutput = path.join(tempDir, "company-os-explainer.mp4");
  await writeFile(concatList, `${chunkPaths.map((chunk) => `file '${chunk}'`).join("\n")}\n`);
  run("ffmpeg", [
    "-hide_banner", "-loglevel", "error", "-y",
    "-f", "concat", "-safe", "0", "-i", concatList,
    "-c", "copy", "-movflags", "+faststart",
    stagedOutput,
  ], { env: tempEnvironment });

  const probe = JSON.parse(run("ffprobe", [
    "-v", "error", "-count_frames",
    "-show_entries", "stream=codec_name,codec_type,width,height,r_frame_rate,nb_read_frames,duration",
    "-show_entries", "format=duration",
    "-of", "json", stagedOutput,
  ], { capture: true, env: tempEnvironment }));
  const video = probe.streams.find((stream) => stream.codec_type === "video");
  const audio = probe.streams.find((stream) => stream.codec_type === "audio");
  const durationSeconds = Number(probe.format.duration);
  if (
    !video ||
    audio ||
    video.codec_name !== "h264" ||
    Number(video.nb_read_frames) !== expectedFrames ||
    Math.abs(durationSeconds - expectedFrames / fps) > 1 / fps
  ) {
    throw new Error(
      `Joined video validation failed: found ${video?.nb_read_frames ?? "no video"} frames, ${durationSeconds.toFixed(3)}s, and ${audio ? "an unexpected audio stream" : "no audio"}; expected ${expectedFrames} frames and ${(expectedFrames / fps).toFixed(3)}s.`,
    );
  }

  await rename(stagedOutput, outputPath);
  process.stdout.write(
    `video-only render: ${outputPath}\n${expectedFrames} frames · ${durationSeconds.toFixed(2)}s · ${video.width}×${video.height}\n`,
  );
} finally {
  await rm(tempDir, { recursive: true, force: true });
}
