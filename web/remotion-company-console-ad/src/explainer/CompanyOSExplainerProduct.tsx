import React from "react";
import { AbsoluteFill, Sequence, useCurrentFrame, useVideoConfig } from "remotion";
import {
  COMPANY_OS_EXPLAINER_DURATION_FRAMES,
  EXPLAINER_HOLD_FRAMES,
  EXPLAINER_SCENE_CAPTION_WEIGHTS,
  EXPLAINER_SCENE_FRAMES,
  EXPLAINER_SCENE_STARTS,
} from "../companyOsExplainerTimeline";
import { COMPANY_OS_EXPLAINER_SCENES as SCENES, type CompanyOSExplainerSceneId } from "../companyOsExplainerStory";
import { C, FONT } from "./theme";
import { DotGrid, Kicker, Row, clamp01, ease, type SceneProps } from "./primitives";
import { HookScene, MapScene, ValueScene } from "./scenesIntro";
import { AbstractionsScene, QueryScene, TraceScene } from "./scenesCore";
import { CloseScene, DurableScene, JoinScene } from "./scenesOutro";

/**
 * Product-UI cut of the Company OS explainer. It reuses the narration script
 * and the measured scene timings, so the recorded voice stays in sync; only
 * the picture changes.
 */

const TRANSITION_FRAMES = 8;

const SCENE_COMPONENTS: Record<CompanyOSExplainerSceneId, React.FC<SceneProps>> = {
  hook: HookScene,
  value: ValueScene,
  map: MapScene,
  abstractions: AbstractionsScene,
  query: QueryScene,
  trace: TraceScene,
  joins: JoinScene,
  durable: DurableScene,
  close: CloseScene,
};

function splitSentences(text: string): string[] {
  return text.match(/.+?(?:[.!?](?=\s|$)|$)/g)?.map((sentence) => sentence.trim()).filter(Boolean) ?? [text];
}

/** Sentence start frames, derived exactly as the caption track derives them. */
export function sentenceStarts(sceneIndex: number): { text: string; start: number; end: number }[] {
  const sentences = splitSentences(SCENES[sceneIndex].narration);
  const given = EXPLAINER_SCENE_CAPTION_WEIGHTS[sceneIndex];
  const weights = given.length === sentences.length ? given : sentences.map((sentence) => sentence.split(/\s+/).length);
  const total = weights.reduce((sum, weight) => sum + weight, 0);
  const narrationFrames = Math.max(1, EXPLAINER_SCENE_FRAMES[sceneIndex] - EXPLAINER_HOLD_FRAMES);
  let consumed = 0;
  return sentences.map((text, index) => {
    const start = Math.floor((narrationFrames * consumed) / total);
    consumed += weights[index];
    const end = Math.max(start + 1, Math.floor((narrationFrames * consumed) / total));
    return { text, start, end };
  });
}

const Caption: React.FC<{ sceneIndex: number; t: number; visible: boolean }> = ({ sceneIndex, t, visible }) => {
  const segments = sentenceStarts(sceneIndex);
  const active = segments.find((segment) => t >= segment.start && t < segment.end) ?? segments[segments.length - 1];
  const local = t - active.start;
  const opacity = Math.min(ease(local, 0, 7), 1 - ease(local, Math.max(0, active.end - active.start - 8), 8));
  return (
    <div
      style={{
        position: "absolute",
        left: 180,
        right: 180,
        bottom: 50,
        minHeight: 74,
        display: "flex",
        justifyContent: "center",
        alignItems: "center",
        color: C.paper,
        fontSize: 25,
        fontWeight: 520,
        lineHeight: 1.4,
        letterSpacing: "-0.008em",
        textAlign: "center",
        textShadow: "0 2px 18px rgba(0,0,0,.8), 0 1px 3px rgba(0,0,0,.9)",
        opacity: visible ? opacity : 0,
        zIndex: 8,
      }}
    >
      <span style={{ maxWidth: 1380 }}>{active.text}</span>
    </div>
  );
};

const Chrome: React.FC<{ sceneIndex: number; globalFrame: number }> = ({ sceneIndex, globalFrame }) => (
  <>
    <Row gap={12} style={{ position: "absolute", top: 42, left: 96, zIndex: 9, opacity: sceneIndex === SCENES.length - 1 ? 0 : 1 }}>
      <div style={{ width: 18, height: 18, borderRadius: 6, background: C.mint, transform: "rotate(-8deg)" }} />
      <Kicker color={C.paper} size={15}>Company OS</Kicker>
    </Row>
    <Row gap={14} style={{ position: "absolute", top: 42, right: 96, zIndex: 9 }}>
      <Kicker color={C.dim} size={13}>{`${String(sceneIndex + 1).padStart(2, "0")} / ${String(SCENES.length).padStart(2, "0")}`}</Kicker>
      <Kicker color={C.muted} size={13}>{SCENES[sceneIndex].label}</Kicker>
    </Row>
    <div style={{ position: "absolute", left: 96, right: 96, bottom: 20, height: 3, display: "flex", gap: 6, zIndex: 10 }}>
      {SCENES.map((scene, index) => {
        const start = EXPLAINER_SCENE_STARTS[index];
        const fill = clamp01((globalFrame - start) / EXPLAINER_SCENE_FRAMES[index]);
        return (
          <div key={scene.id} style={{ flex: EXPLAINER_SCENE_FRAMES[index], height: "100%", borderRadius: 4, background: "rgba(220,232,242,.14)", overflow: "hidden" }}>
            <div style={{ width: `${fill * 100}%`, height: "100%", background: index === sceneIndex ? C.mint : `${C.mint}90` }} />
          </div>
        );
      })}
    </div>
  </>
);

const SceneShell: React.FC<{ sceneIndex: number }> = ({ sceneIndex }) => {
  const localFrame = useCurrentFrame();
  const { fps } = useVideoConfig();
  const isFirst = sceneIndex === 0;
  const isLast = sceneIndex === SCENES.length - 1;
  const lead = isFirst ? 0 : TRANSITION_FRAMES;
  const dur = EXPLAINER_SCENE_FRAMES[sceneIndex];
  const t = localFrame - lead;
  const fadeIn = isFirst ? 1 : ease(localFrame, 0, TRANSITION_FRAMES * 2);
  const fadeOut = isLast ? 1 : 1 - ease(t, dur - TRANSITION_FRAMES, TRANSITION_FRAMES * 2);
  const visibility = Math.min(fadeIn, fadeOut);
  const blur = (1 - visibility) * 8;
  const beats = sentenceStarts(sceneIndex).map((segment) => segment.start);
  const Scene = SCENE_COMPONENTS[SCENES[sceneIndex].id];
  const globalFrame = EXPLAINER_SCENE_STARTS[sceneIndex] + Math.max(0, t);
  return (
    <AbsoluteFill style={{ opacity: visibility }}>
      <AbsoluteFill style={{ filter: blur > 0.2 ? `blur(${blur}px)` : undefined, transform: `scale(${1 + (1 - fadeIn) * 0.015})` }}>
        <Scene t={t} fps={fps} dur={dur} beats={beats} />
      </AbsoluteFill>
      <div style={{ position: "absolute", left: 0, right: 0, bottom: 0, height: 230, background: "linear-gradient(180deg, transparent, rgba(5,7,9,.86) 62%)", zIndex: 7 }} />
      <Chrome sceneIndex={sceneIndex} globalFrame={globalFrame} />
      <Caption sceneIndex={sceneIndex} t={Math.max(0, t)} visible={isFirst || localFrame >= TRANSITION_FRAMES} />
    </AbsoluteFill>
  );
};

const Backdrop: React.FC = () => {
  const frame = useCurrentFrame();
  const sweep = (frame / COMPANY_OS_EXPLAINER_DURATION_FRAMES) * 100;
  return (
    <AbsoluteFill
      style={{
        backgroundColor: C.ink,
        backgroundImage: `radial-gradient(ellipse at ${60 + sweep * 0.3}% 30%, ${C.mint}10 0%, transparent 40%), radial-gradient(ellipse at 10% 90%, ${C.blue}0a 0%, transparent 40%), linear-gradient(130deg, #0f1417 0%, ${C.ink} 58%, #06080a 100%)`,
      }}
    >
      <DotGrid frame={frame} />
      <AbsoluteFill style={{ boxShadow: "inset 0 0 200px rgba(0,0,0,.55)" }} />
    </AbsoluteFill>
  );
};

export const CompanyOSExplainerProduct: React.FC = () => (
  <AbsoluteFill style={{ fontFamily: FONT, color: C.paper }}>
    <Backdrop />
    {SCENES.map((scene, index) => {
      const isFirst = index === 0;
      const isLast = index === SCENES.length - 1;
      const from = isFirst ? 0 : EXPLAINER_SCENE_STARTS[index] - TRANSITION_FRAMES;
      const duration = isFirst || isLast
        ? EXPLAINER_SCENE_FRAMES[index] + TRANSITION_FRAMES
        : EXPLAINER_SCENE_FRAMES[index] + TRANSITION_FRAMES * 2;
      return (
        <Sequence key={scene.id} from={from} durationInFrames={duration}>
          <SceneShell sceneIndex={index} />
        </Sequence>
      );
    })}
  </AbsoluteFill>
);
