import React from "react";
import { AbsoluteFill, Audio, Sequence, staticFile, useCurrentFrame } from "remotion";
import { ACT1_WORDS, ACT2, Bend, EndCard, Flash, Flatten, Hero, LineCut, MACROS, MacroCut, MaterialCut, Stream } from "./acts";
import { BEAT } from "./kit";

/**
 * Version V: fast, designed launch cut at 150 BPM (12 frames per beat).
 * Act I   — tactile materials, one serif sentence handed across cuts.
 * Act II  — the edge flattens into the work's line; nodes snap on, black/white.
 * Act III — product macros with shallow depth of field, one word each, a hero.
 * Finale  — the line bends into a horizon; wordmark.
 */

type Cut = { dur: number; render: (t: number, g: number) => React.ReactNode };

const RAW: Cut[] = [
  ...ACT1_WORDS.map((_, index) => ({ dur: BEAT, render: (t: number, g: number) => <MaterialCut t={t} g={g} index={index} /> })),
  { dur: BEAT * 2, render: (t, g) => <Flatten t={t} g={g} /> },
  ...ACT2.map((frame) => ({ dur: BEAT, render: (t: number, g: number) => <LineCut t={t} g={g} frame={frame} /> })),
  { dur: BEAT, render: (t, g) => <Stream t={t} g={g} dark speed={40} index={0} /> },
  { dur: BEAT, render: (t, g) => <Stream t={t} g={g} dark={false} speed={70} index={1} /> },
  { dur: BEAT, render: (t, g) => <Stream t={t} g={g} dark speed={110} index={2} /> },
  { dur: BEAT, render: (t) => <Flash t={t} /> },
  ...MACROS.map((kind) => ({ dur: BEAT * 2, render: (t: number) => <MacroCut t={t} kind={kind} /> })),
  { dur: BEAT * 6, render: (t) => <Hero t={t} /> },
  { dur: BEAT * 4, render: (t) => <Bend t={t} /> },
  { dur: BEAT * 10, render: (t) => <EndCard t={t} /> },
];

const CUTS = RAW.reduce<(Cut & { from: number })[]>((list, cut) => {
  const from = list.length ? list[list.length - 1].from + list[list.length - 1].dur : 0;
  return [...list, { ...cut, from }];
}, []);

export const V5_TOTAL_FRAMES = CUTS[CUTS.length - 1].from + CUTS[CUTS.length - 1].dur;
export const V5_CUT_STARTS = CUTS.map((cut) => cut.from);

const CutFrame: React.FC<{ cut: Cut & { from: number } }> = ({ cut }) => {
  const t = useCurrentFrame();
  return <AbsoluteFill style={{ overflow: "hidden" }}>{cut.render(t, cut.from + t)}</AbsoluteFill>;
};

const FadeOut: React.FC = () => {
  const frame = useCurrentFrame();
  const out = Math.max(0, Math.min(1, (frame - (V5_TOTAL_FRAMES - 16)) / 16));
  return <AbsoluteFill style={{ background: "#000", opacity: out }} />;
};

export const CompanyOSV5: React.FC = () => (
  <AbsoluteFill style={{ background: "#000" }}>
    <Audio src={staticFile("company-os-v5/music.wav")} />
    {CUTS.map((cut) => (
      <Sequence key={cut.from} from={cut.from} durationInFrames={cut.dur}>
        <CutFrame cut={cut} />
      </Sequence>
    ))}
    <FadeOut />
  </AbsoluteFill>
);
