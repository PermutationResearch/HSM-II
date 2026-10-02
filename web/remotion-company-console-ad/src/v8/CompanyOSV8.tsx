import React from "react";
import { AbsoluteFill, Audio, Sequence, staticFile, useCurrentFrame } from "remotion";
import { V8_SCENES, type V8SceneId } from "./story";
import { V8_DURATION_FRAMES, V8_SCENE_FRAMES, V8_SCENE_STARTS } from "./timeline";
import { w } from "../v7/kit";
import { CloseShot, Diorama, End, Features, Middleman, Montage, More, Reveal, Turn, type P } from "./scenes";

/**
 * Version VIII: the Claude-film spine (one sentence handed across textured
 * horizon cuts, the name on a horizon glow) carrying the story learned from
 * every earlier reference: the middleman problem, the turn, the company as a
 * diorama, product close-ups, and a closing montage.
 */

export const INTRO_GROUPS = [3, 2, 2] as const;

const SCENES: Record<V8SceneId, React.FC<P>> = {
  intro: (p) => <Montage {...p} offset={2} groups={INTRO_GROUPS} />,
  middleman: Middleman,
  more: More,
  turn: Turn,
  reveal: Reveal,
  diorama: Diorama,
  features: Features,
  close: CloseShot,
  end: End,
};

const HARD = new Set<V8SceneId>(["intro", "close", "turn", "reveal"]);
const overlap = (index: number) => (index === 0 || HARD.has(V8_SCENES[index].id) ? 0 : 10);

const Shell: React.FC<{ index: number }> = ({ index }) => {
  const local = useCurrentFrame();
  const lead = overlap(index);
  const next = index + 1 < V8_SCENES.length ? overlap(index + 1) : 0;
  const dur = V8_SCENE_FRAMES[index];
  const t = local - lead;
  const fadeIn = lead ? w(local, 0, lead * 2) : 1;
  const fadeOut = next ? 1 - w(t, dur - next, next * 2) : 1;
  const vis = Math.min(fadeIn, fadeOut);
  const Scene = SCENES[V8_SCENES[index].id];
  return (
    <AbsoluteFill style={{ opacity: vis, filter: vis < 0.97 ? `blur(${(1 - vis) * 10}px)` : undefined }}>
      <Scene t={t} dur={dur} index={index} g={V8_SCENE_STARTS[index] + t} />
    </AbsoluteFill>
  );
};

const Fade: React.FC = () => {
  const frame = useCurrentFrame();
  return <AbsoluteFill style={{ background: "#000", opacity: Math.max(0, Math.min(1, (frame - (V8_DURATION_FRAMES - 16)) / 16)), pointerEvents: "none" }} />;
};

export const CompanyOSV8: React.FC = () => (
  <AbsoluteFill style={{ background: "#000" }}>
    <Audio src={staticFile("company-os-v8/voiceover.wav")} />
    <Audio src={staticFile("company-os-v8/music.wav")} volume={0.6} />
    {V8_SCENES.map((scene, index) => {
      const lead = overlap(index);
      const next = index + 1 < V8_SCENES.length ? overlap(index + 1) : 0;
      return (
        <Sequence key={scene.id} from={V8_SCENE_STARTS[index] - lead} durationInFrames={V8_SCENE_FRAMES[index] + lead + next}>
          <Shell index={index} />
        </Sequence>
      );
    })}
    <Fade />
  </AbsoluteFill>
);
