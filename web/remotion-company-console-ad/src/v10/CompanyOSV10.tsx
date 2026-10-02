import React from "react";
import { AbsoluteFill, Audio, Sequence, staticFile, useCurrentFrame } from "remotion";
import { V10_SCENES, type V10SceneId } from "./story";
import { V10_DURATION_FRAMES, V10_SCENE_FRAMES, V10_SCENE_STARTS } from "./timeline";
import { w } from "./kit";
import { Approve, Changes, Channels, Connectors, End, Fragments, Hundreds, Monitor, Platform, Sense, Sifting, Signals, Steps, type P } from "./scenes";

/**
 * Version X: V7 remade. V7's voice-driven film (dark cold open with hard cuts,
 * then a warm light world where every word lands as spoken), with the
 * "dozens of tools / hundreds of conversations" beat held long enough to read.
 */

const SCENES: Record<V10SceneId, React.FC<P>> = {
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

const overlap = (index: number) => (V10_SCENES[index].dark || index === 0 ? 0 : 10);

const Shell: React.FC<{ index: number }> = ({ index }) => {
  const local = useCurrentFrame();
  const lead = overlap(index);
  const next = index + 1 < V10_SCENES.length ? overlap(index + 1) : 0;
  const dur = V10_SCENE_FRAMES[index];
  const t = local - lead;
  const fadeIn = lead ? w(local, 0, lead * 2) : 1;
  const fadeOut = next ? 1 - w(t, dur - next, next * 2) : 1;
  const vis = Math.min(fadeIn, fadeOut);
  const Scene = SCENES[V10_SCENES[index].id];
  return (
    <AbsoluteFill style={{ opacity: vis, filter: vis < 0.97 ? `blur(${(1 - vis) * 10}px)` : undefined }}>
      <Scene t={t} dur={dur} index={index} />
    </AbsoluteFill>
  );
};

const Fade: React.FC = () => {
  const frame = useCurrentFrame();
  return <AbsoluteFill style={{ background: "#f4f2ee", opacity: Math.max(0, Math.min(1, (frame - (V10_DURATION_FRAMES - 16)) / 16)), pointerEvents: "none" }} />;
};

export const CompanyOSV10: React.FC = () => (
  <AbsoluteFill style={{ background: "#07080a" }}>
    <Audio src={staticFile("company-os-v10/voiceover.wav")} />
    <Audio src={staticFile("company-os-v10/music.wav")} volume={0.6} />
    {V10_SCENES.map((scene, index) => {
      const lead = overlap(index);
      const next = index + 1 < V10_SCENES.length ? overlap(index + 1) : 0;
      return (
        <Sequence key={scene.id} from={V10_SCENE_STARTS[index] - lead} durationInFrames={V10_SCENE_FRAMES[index] + lead + next}>
          <Shell index={index} />
        </Sequence>
      );
    })}
    <Fade />
  </AbsoluteFill>
);
