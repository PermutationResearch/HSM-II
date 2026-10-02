import React from "react";
import { AbsoluteFill, Sequence, useCurrentFrame, useVideoConfig } from "remotion";
import {
  COMPANY_OS_EXPLAINER_DURATION_FRAMES,
  EXPLAINER_SCENE_FRAMES,
  EXPLAINER_SCENE_STARTS,
} from "../companyOsExplainerTimeline";
import { COMPANY_OS_EXPLAINER_SCENES as SCENES, type CompanyOSExplainerSceneId } from "../companyOsExplainerStory";
import { sentenceStarts } from "../explainer/CompanyOSExplainerProduct";
import type { SceneProps } from "../explainer/primitives";
import { GridStage, K, MONO_K, SANS, eq } from "./kit";
import { KHook, KMap, KValue } from "./scenesA";
import { KAbstractions, KQuery, KTrace } from "./scenesB";
import { KClose, KDurable, KJoins } from "./scenesC";

/**
 * Version II: keynote-style cut. Same narration and measured timings as the
 * explainer (so the recorded voice stays in sync); new picture language.
 */

const TRANSITION = 10;

const SCENE_COMPONENTS: Record<CompanyOSExplainerSceneId, React.FC<SceneProps>> = {
  hook: KHook,
  value: KValue,
  map: KMap,
  abstractions: KAbstractions,
  query: KQuery,
  trace: KTrace,
  joins: KJoins,
  durable: KDurable,
  close: KClose,
};

const CHAPTERS: Record<CompanyOSExplainerSceneId, string> = {
  hook: "The idea",
  value: "What it does",
  map: "Architecture",
  abstractions: "Core objects",
  query: "One question",
  trace: "Source trace",
  joins: "Join order",
  durable: "After the turn",
  close: "Company OS",
};

const Caption: React.FC<{ sceneIndex: number; t: number; visible: boolean }> = ({ sceneIndex, t, visible }) => {
  const segments = sentenceStarts(sceneIndex);
  const active = segments.find((segment) => t >= segment.start && t < segment.end) ?? segments[segments.length - 1];
  const local = t - active.start;
  const opacity = Math.min(eq(local, 0, 8), 1 - eq(local, Math.max(0, active.end - active.start - 8), 8));
  return (
    <div
      style={{
        position: "absolute",
        left: 200,
        right: 200,
        bottom: 54,
        display: "flex",
        justifyContent: "center",
        fontFamily: SANS,
        fontSize: 26,
        fontWeight: 500,
        lineHeight: 1.4,
        letterSpacing: "-0.012em",
        color: K.fg,
        textAlign: "center",
        textShadow: "0 2px 16px rgba(0,0,0,.9)",
        opacity: visible ? opacity : 0,
        zIndex: 8,
      }}
    >
      <span style={{ maxWidth: 1400 }}>{active.text}</span>
    </div>
  );
};

const Chrome: React.FC<{ sceneIndex: number; globalFrame: number }> = ({ sceneIndex, globalFrame }) => {
  const id = SCENES[sceneIndex].id;
  return (
    <>
      <div style={{ position: "absolute", top: 40, left: 64, display: "flex", alignItems: "center", gap: 10, fontFamily: SANS, fontSize: 18, fontWeight: 600, letterSpacing: "-0.02em", color: K.fg, zIndex: 9, opacity: id === "close" ? 0 : 0.9 }}>
        <div style={{ width: 16, height: 16, borderRadius: 5, background: K.mint, transform: "rotate(-8deg)" }} />
        Company OS
      </div>
      <div style={{ position: "absolute", top: 42, right: 64, fontFamily: MONO_K, fontSize: 14, letterSpacing: "0.12em", textTransform: "uppercase", color: K.dim, zIndex: 9 }}>
        {`${String(sceneIndex + 1).padStart(2, "0")} — ${CHAPTERS[id]}`}
      </div>
      <div style={{ position: "absolute", left: 64, right: 64, bottom: 24, height: 2, background: "rgba(255,255,255,.1)", zIndex: 10 }}>
        <div style={{ width: `${(globalFrame / COMPANY_OS_EXPLAINER_DURATION_FRAMES) * 100}%`, height: "100%", background: K.fg, opacity: 0.7 }} />
      </div>
    </>
  );
};

const SceneShell: React.FC<{ sceneIndex: number }> = ({ sceneIndex }) => {
  const localFrame = useCurrentFrame();
  const { fps } = useVideoConfig();
  const isFirst = sceneIndex === 0;
  const isLast = sceneIndex === SCENES.length - 1;
  const lead = isFirst ? 0 : TRANSITION;
  const dur = EXPLAINER_SCENE_FRAMES[sceneIndex];
  const t = localFrame - lead;
  const fadeIn = isFirst ? 1 : eq(localFrame, 0, TRANSITION * 2);
  const fadeOut = isLast ? 1 : 1 - eq(t, dur - TRANSITION, TRANSITION * 2);
  const visibility = Math.min(fadeIn, fadeOut);
  const blur = (1 - visibility) * 14;
  const scale = (1 - fadeIn) * 0.06 - (1 - fadeOut) * 0.035;
  const beats = sentenceStarts(sceneIndex).map((segment) => segment.start);
  const Scene = SCENE_COMPONENTS[SCENES[sceneIndex].id];
  const globalFrame = EXPLAINER_SCENE_STARTS[sceneIndex] + Math.max(0, t);
  return (
    <AbsoluteFill style={{ opacity: visibility }}>
      <AbsoluteFill style={{ filter: blur > 0.3 ? `blur(${blur}px)` : undefined, transform: `scale(${1 + scale})` }}>
        <Scene t={t} fps={fps} dur={dur} beats={beats} />
      </AbsoluteFill>
      <div style={{ position: "absolute", left: 0, right: 0, top: 0, height: 120, background: "linear-gradient(0deg, transparent, rgba(0,0,0,.85) 70%)", zIndex: 7 }} />
      <div style={{ position: "absolute", left: 0, right: 0, bottom: 0, height: 210, background: "linear-gradient(180deg, transparent, rgba(0,0,0,.9) 60%)", zIndex: 7 }} />
      <Chrome sceneIndex={sceneIndex} globalFrame={globalFrame} />
      <Caption sceneIndex={sceneIndex} t={Math.max(0, t)} visible={isFirst || localFrame >= TRANSITION} />
    </AbsoluteFill>
  );
};

const Stage: React.FC = () => {
  const frame = useCurrentFrame();
  return <GridStage frame={frame} glowX={50 + Math.sin(frame / 400) * 12} glowY={0} />;
};

export const CompanyOSKeynote: React.FC = () => (
  <AbsoluteFill style={{ background: K.black, fontFamily: SANS }}>
    <Stage />
    {SCENES.map((scene, index) => {
      const isFirst = index === 0;
      const isLast = index === SCENES.length - 1;
      const from = isFirst ? 0 : EXPLAINER_SCENE_STARTS[index] - TRANSITION;
      const duration = isFirst || isLast ? EXPLAINER_SCENE_FRAMES[index] + TRANSITION : EXPLAINER_SCENE_FRAMES[index] + TRANSITION * 2;
      return (
        <Sequence key={scene.id} from={from} durationInFrames={duration}>
          <SceneShell sceneIndex={index} />
        </Sequence>
      );
    })}
  </AbsoluteFill>
);
