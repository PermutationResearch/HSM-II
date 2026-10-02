import React from "react";
import { AbsoluteFill, Audio, Sequence, staticFile, useCurrentFrame } from "remotion";
import { V11_SCENES, type V11SceneId } from "./story";
import { V11_DURATION_FRAMES, V11_SCENE_FRAMES, V11_SCENE_STARTS } from "./timeline";
import { w } from "./kit";
import { Agents, Changes, Channels, Connectors, Conversations, End, Monitor, Proof, Signals, Tools, Understand, type P } from "./scenes";

/**
 * Version XI: the synthesis cut (45 s). Dark cold open with hard cuts; a warm
 * world where every word lands as spoken; phrases held long enough to read;
 * then all six things Company OS does, each shown in product on its words.
 */

const SCENES: Record<V11SceneId, React.FC<P>> = {
  signals: Signals,
  channels: Channels,
  tools: Tools,
  conversations: Conversations,
  changes: Changes,
  understand: Understand,
  task: Monitor,
  agents: Agents,
  proof: Proof,
  connectors: Connectors,
  end: End,
};

// Soft 10-frame dissolves between warm scenes; hard cuts in the dark open and where a scene asks for one.
const overlap = (index: number) => {
  const scene = V11_SCENES[index];
  return scene.dark || index === 0 || ("cut" in scene && scene.cut) ? 0 : 10;
};

const Shell: React.FC<{ index: number }> = ({ index }) => {
  const local = useCurrentFrame();
  const lead = overlap(index);
  const next = index + 1 < V11_SCENES.length ? overlap(index + 1) : 0;
  const dur = V11_SCENE_FRAMES[index];
  const t = local - lead;
  const fadeIn = lead ? w(local, 0, lead * 2) : 1;
  const fadeOut = next ? 1 - w(t, dur - next, next * 2) : 1;
  const vis = Math.min(fadeIn, fadeOut);
  const Scene = SCENES[V11_SCENES[index].id];
  return (
    <AbsoluteFill style={{ opacity: vis, filter: vis < 0.97 ? `blur(${(1 - vis) * 10}px)` : undefined }}>
      <Scene t={t} dur={dur} index={index} />
    </AbsoluteFill>
  );
};

const Fade: React.FC = () => {
  const frame = useCurrentFrame();
  return <AbsoluteFill style={{ background: "#f4f2ee", opacity: Math.max(0, Math.min(1, (frame - (V11_DURATION_FRAMES - 14)) / 14)), pointerEvents: "none" }} />;
};

export const CompanyOSV11: React.FC = () => (
  // Warm base under the light world, so a dissolve never dips toward black.
  <AbsoluteFill style={{ background: "#f4f2ee" }}>
    <AbsoluteFill style={{ background: "#07080a", opacity: useCurrentFrame() < V11_SCENE_STARTS[2] ? 1 : 0 }} />
    <Audio src={staticFile("company-os-v11/voiceover.wav")} />
    <Audio src={staticFile("company-os-v11/music.wav")} volume={0.6} />
    {V11_SCENES.map((scene, index) => {
      const lead = overlap(index);
      const next = index + 1 < V11_SCENES.length ? overlap(index + 1) : 0;
      return (
        <Sequence key={scene.id} from={V11_SCENE_STARTS[index] - lead} durationInFrames={V11_SCENE_FRAMES[index] + lead + next}>
          <Shell index={index} />
        </Sequence>
      );
    })}
    <Fade />
  </AbsoluteFill>
);
