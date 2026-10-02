import React from "react";
import { AbsoluteFill, Audio, Sequence, staticFile, useCurrentFrame } from "remotion";
import { V7_SCENES, type V7SceneId } from "../v7/story";
import { V7_DURATION_FRAMES, V7_SCENE_FRAMES, V7_SCENE_STARTS } from "../v7/timeline";
import { w } from "../v7/kit";
import { Approve, Changes, Channels, Connectors, End, Fragments, Hundreds, Monitor, Platform, Sense, Sifting, Signals, Steps, type P } from "./scenes";

/**
 * Version IX: V7's script, voice, music, and timing, re-shot with more craft.
 * Cold open hard cuts; a light flash into the warm world; soft dissolves after.
 */

const SCENES: Record<V7SceneId, React.FC<P>> = {
  signals: Signals,
  channels: Channels,
  sense: Sense,
  sifting: Sifting,
  hundreds: Hundreds,
  fragments: Fragments,
  changes: Changes,
  platform: Platform,
  monitor: Monitor,
  approve: Approve,
  connectors: Connectors,
  steps: Steps,
  end: End,
};

const overlap = (index: number) => (V7_SCENES[index].dark || index === 0 ? 0 : index === 3 ? 0 : 10);

const Shell: React.FC<{ index: number }> = ({ index }) => {
  const local = useCurrentFrame();
  const lead = overlap(index);
  const next = index + 1 < V7_SCENES.length ? overlap(index + 1) : 0;
  const dur = V7_SCENE_FRAMES[index];
  const t = local - lead;
  const fadeIn = lead ? w(local, 0, lead * 2) : 1;
  const fadeOut = next ? 1 - w(t, dur - next, next * 2) : 1;
  const vis = Math.min(fadeIn, fadeOut);
  const Scene = SCENES[V7_SCENES[index].id];
  return (
    <AbsoluteFill style={{ opacity: vis, filter: vis < 0.97 ? `blur(${(1 - vis) * 12}px)` : undefined }}>
      <Scene t={t} dur={dur} index={index} />
    </AbsoluteFill>
  );
};

/** A warm light flash on the cut from the dark cold open into the light world. */
const Flash: React.FC = () => {
  const frame = useCurrentFrame();
  const at = V7_SCENE_STARTS[3];
  const k = frame < at - 4 || frame > at + 14 ? 0 : frame < at ? (frame - (at - 4)) / 4 : 1 - (frame - at) / 14;
  return <AbsoluteFill style={{ background: "#fffaf2", opacity: Math.max(0, k), pointerEvents: "none" }} />;
};

const Fade: React.FC = () => {
  const frame = useCurrentFrame();
  return <AbsoluteFill style={{ background: "#f4f2ee", opacity: Math.max(0, Math.min(1, (frame - (V7_DURATION_FRAMES - 16)) / 16)), pointerEvents: "none" }} />;
};

export const CompanyOSV9: React.FC = () => (
  <AbsoluteFill style={{ background: "#07080a" }}>
    <Audio src={staticFile("company-os-v7/voiceover.wav")} />
    <Audio src={staticFile("company-os-v7/music.wav")} volume={0.6} />
    {V7_SCENES.map((scene, index) => {
      const lead = overlap(index);
      const next = index + 1 < V7_SCENES.length ? overlap(index + 1) : 0;
      return (
        <Sequence key={scene.id} from={V7_SCENE_STARTS[index] - lead} durationInFrames={V7_SCENE_FRAMES[index] + lead + next}>
          <Shell index={index} />
        </Sequence>
      );
    })}
    <Flash />
    <Fade />
  </AbsoluteFill>
);
