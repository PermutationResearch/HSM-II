import React from "react";
import { AbsoluteFill, Audio, Sequence, staticFile, useCurrentFrame } from "remotion";
import { BAR, TOTAL, D } from "./kit";
import {
  ACT_ONE_WORDS,
  Anytime,
  Approve,
  BecomesTask,
  EndCard,
  Everywhere,
  FEATURES,
  FeatureHit,
  JustAsk,
  Legwork,
  Meet,
  Problem,
  Remembers,
  Scale,
  TextureCut,
  TitleCard,
  WhoOwns,
  WordRoll,
} from "./shots";

/**
 * Version IV: music-led launch film on a 120 BPM grid (60 frames per bar).
 * Act one is a texture montage, act two shows the product, act three hits
 * the features, then the end card. Swap the track at
 * public/company-os-v4/music.wav; cuts stay on the beat.
 */

type Cut = { from: number; dur: number; render: (t: number) => React.ReactNode };

const CUTS: Cut[] = [
  ...ACT_ONE_WORDS.map((_, index) => ({ from: index * 30, dur: 30, render: (t: number) => <TextureCut t={t} index={index} /> })),
  { from: 4 * BAR, dur: 2 * BAR, render: (t) => <TitleCard t={t} /> },
  { from: 6 * BAR, dur: BAR, render: (t) => <Everywhere t={t} /> },
  { from: 7 * BAR, dur: BAR, render: (t) => <Problem t={t} /> },
  { from: 8 * BAR, dur: BAR, render: (t) => <WhoOwns t={t} /> },
  { from: 9 * BAR, dur: BAR, render: (t) => <Meet t={t} /> },
  { from: 10 * BAR, dur: 2 * BAR, render: (t) => <BecomesTask t={t} /> },
  { from: 12 * BAR, dur: BAR, render: (t) => <Legwork t={t} /> },
  { from: 13 * BAR, dur: BAR, render: (t) => <Approve t={t} /> },
  { from: 14 * BAR, dur: BAR, render: (t) => <WordRoll t={t} /> },
  { from: 15 * BAR, dur: 2 * BAR, render: (t) => <Scale t={t} /> },
  { from: 17 * BAR, dur: BAR, render: (t) => <Remembers t={t} /> },
  { from: 18 * BAR, dur: BAR, render: (t) => <JustAsk t={t} /> },
  { from: 19 * BAR, dur: BAR, render: (t) => <Anytime t={t} /> },
  ...FEATURES.map((_, index) => ({ from: 20 * BAR + index * 30, dur: 30, render: (t: number) => <FeatureHit t={t} index={index} /> })),
  { from: 23 * BAR, dur: 2 * BAR, render: (t) => <EndCard t={t} /> },
];

const CutFrame: React.FC<{ cut: Cut }> = ({ cut }) => {
  const t = useCurrentFrame();
  return <AbsoluteFill style={{ overflow: "hidden" }}>{cut.render(t)}</AbsoluteFill>;
};

const Fade: React.FC = () => {
  const frame = useCurrentFrame();
  const out = Math.max(0, Math.min(1, (frame - (TOTAL - 18)) / 18));
  return <AbsoluteFill style={{ background: "#000", opacity: out, pointerEvents: "none" }} />;
};

export const V4_TOTAL_FRAMES = TOTAL;

export const CompanyOSV4: React.FC = () => (
  <AbsoluteFill style={{ background: D.dark }}>
    <Audio src={staticFile("company-os-v4/music.wav")} />
    {CUTS.map((cut) => (
      <Sequence key={cut.from} from={cut.from} durationInFrames={cut.dur}>
        <CutFrame cut={cut} />
      </Sequence>
    ))}
    <Fade />
  </AbsoluteFill>
);
