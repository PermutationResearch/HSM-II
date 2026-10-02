import React from "react";
import { AbsoluteFill, Audio, Sequence, staticFile, useCurrentFrame, useVideoConfig } from "remotion";
import { V3_SCENES, type V3SceneId } from "./story";
import { V3_DURATION_FRAMES, V3_SCENE_FRAMES, V3_SCENE_STARTS, V3_SENTENCE_ENDS, V3_SENTENCE_STARTS } from "./timeline";
import { Headline, L, PaperStage, SANS, e, lift, type V3SceneProps } from "./kit";
import { V3Agents, V3Control, V3Intro, V3Problem, V3Tasks } from "./scenes1";
import { V3Ask, V3Close, V3Continuity, V3Memory, V3Record } from "./scenes2";

/**
 * Version III: plain-language Company OS film in the console's own light
 * design language. Narration is local Kokoro speech; every beat keys off the
 * measured sentence start frames in ./timeline.
 */

const TRANSITION = 10;

const SCENES: Record<V3SceneId, React.FC<V3SceneProps>> = {
  intro: V3Intro,
  problem: V3Problem,
  tasks: V3Tasks,
  agents: V3Agents,
  control: V3Control,
  record: V3Record,
  memory: V3Memory,
  ask: V3Ask,
  continuity: V3Continuity,
  close: V3Close,
};

const CHAPTERS = V3_SCENES.filter((scene) => scene.id !== "close");

const Chrome: React.FC<{ index: number }> = ({ index }) => {
  const isClose = V3_SCENES[index].id === "close";
  return (
    <>
      <div style={{ position: "absolute", top: 40, left: 64, display: "flex", alignItems: "center", gap: 10, fontFamily: SANS, fontSize: 18, fontWeight: 600, color: L.ink, opacity: isClose ? 0 : 1, zIndex: 9 }}>
        <div style={{ width: 16, height: 16, borderRadius: 5, background: L.ink, transform: "rotate(-8deg)" }} />
        Company OS
      </div>
      <div style={{ position: "absolute", top: 42, right: 64, display: "flex", gap: 22, fontFamily: SANS, fontSize: 14, zIndex: 9, opacity: isClose ? 0 : 1 }}>
        {CHAPTERS.map((chapter, chapterIndex) => {
          const active = chapterIndex === index;
          return (
            <div key={chapter.id} style={{ color: active ? L.ink : chapterIndex < index ? L.secondary : L.tertiary, fontWeight: active ? 600 : 400, paddingBottom: 6, borderBottom: `1.5px solid ${active ? L.ink : "transparent"}` }}>
              {chapter.chapter}
            </div>
          );
        })}
      </div>
    </>
  );
};

const Caption: React.FC<{ index: number; t: number; visible: boolean }> = ({ index, t, visible }) => {
  const starts = V3_SENTENCE_STARTS[index];
  const ends = V3_SENTENCE_ENDS[index];
  const sentences = V3_SCENES[index].sentences;
  let active = -1;
  for (let i = 0; i < starts.length; i += 1) if (t >= starts[i] - 4) active = i;
  if (active < 0) return null;
  const until = active + 1 < starts.length ? starts[active + 1] - 4 : ends[active] + 30;
  const opacity = Math.min(e(t, starts[active] - 4, 6), 1 - e(t, until - 6, 6));
  return (
    <div style={{ position: "absolute", left: 0, right: 0, bottom: 52, display: "flex", justifyContent: "center", zIndex: 8, opacity: visible ? opacity : 0 }}>
      <span style={{ maxWidth: 1300, padding: "10px 20px", borderRadius: 12, background: "rgba(246,246,243,.92)", fontFamily: SANS, fontSize: 25, fontWeight: 500, color: L.ink, textAlign: "center", lineHeight: 1.4 }}>
        {sentences[active]}
      </span>
    </div>
  );
};

const Shell: React.FC<{ index: number }> = ({ index }) => {
  const localFrame = useCurrentFrame();
  const { fps } = useVideoConfig();
  const isFirst = index === 0;
  const isLast = index === V3_SCENES.length - 1;
  const lead = isFirst ? 0 : TRANSITION;
  const dur = V3_SCENE_FRAMES[index];
  const t = localFrame - lead;
  const fadeIn = isFirst ? 1 : e(localFrame, 0, TRANSITION * 2);
  const fadeOut = isLast ? 1 : 1 - e(t, dur - TRANSITION, TRANSITION * 2);
  const visibility = Math.min(fadeIn, fadeOut);
  const scene = V3_SCENES[index];
  const Scene = SCENES[scene.id];
  const drift = (1 - fadeIn) * 40 - (1 - fadeOut) * 40;
  return (
    <AbsoluteFill style={{ opacity: visibility }}>
      {scene.id !== "close" ? (
        <div style={{ position: "absolute", left: 130, top: 290, width: 800 }}>
          <Headline lines={scene.headline} t={t} start={2} />
          <div style={{ marginTop: 26, fontFamily: SANS, fontSize: 26, lineHeight: 1.4, color: L.secondary, maxWidth: 640, ...lift(t, fps, 14, 14) }}>{scene.sub}</div>
        </div>
      ) : null}
      <AbsoluteFill style={{ transform: `translateX(${drift}px)`, filter: visibility < 0.97 ? `blur(${(1 - visibility) * 8}px)` : undefined }}>
        <Scene t={t} fps={fps} dur={dur} beats={V3_SENTENCE_STARTS[index]} ends={V3_SENTENCE_ENDS[index]} />
      </AbsoluteFill>
      <Chrome index={index} />
      <Caption index={index} t={Math.max(0, t)} visible={scene.id !== "close" && (isFirst || localFrame >= TRANSITION)} />
    </AbsoluteFill>
  );
};

const Stage: React.FC = () => {
  const frame = useCurrentFrame();
  return (
    <>
      <PaperStage frame={frame} />
      <div style={{ position: "absolute", left: 64, right: 64, bottom: 26, height: 2, background: L.border, zIndex: 10 }}>
        <div style={{ width: `${(frame / V3_DURATION_FRAMES) * 100}%`, height: "100%", background: L.ink }} />
      </div>
    </>
  );
};

export const CompanyOSV3: React.FC = () => (
  <AbsoluteFill style={{ background: L.paper, fontFamily: SANS }}>
    <Stage />
    <Audio src={staticFile("company-os-v3/voiceover.wav")} />
    {V3_SCENES.map((scene, index) => {
      const isFirst = index === 0;
      const isLast = index === V3_SCENES.length - 1;
      const from = isFirst ? 0 : V3_SCENE_STARTS[index] - TRANSITION;
      const duration = isFirst || isLast ? V3_SCENE_FRAMES[index] + TRANSITION : V3_SCENE_FRAMES[index] + TRANSITION * 2;
      return (
        <Sequence key={scene.id} from={from} durationInFrames={duration}>
          <Shell index={index} />
        </Sequence>
      );
    })}
  </AbsoluteFill>
);
