import React from "react";
import {
  AbsoluteFill,
  Easing,
  Sequence,
  interpolate,
  spring,
  useCurrentFrame,
  useVideoConfig,
} from "remotion";
import {
  COMPANY_OS_EXPLAINER_DURATION_FRAMES,
  EXPLAINER_HOLD_FRAMES,
  EXPLAINER_SCENE_CAPTION_WEIGHTS,
  EXPLAINER_SCENE_FRAMES,
  EXPLAINER_SCENE_STARTS,
} from "./companyOsExplainerTimeline";
import { COMPANY_OS_EXPLAINER_SCENES as SCENES, type CompanyOSExplainerSceneId } from "./companyOsExplainerStory";

const C = {
  ink: "#090c0f",
  inkSoft: "#101417",
  surface: "#171d21",
  surfaceHi: "#20272c",
  line: "#323c42",
  paper: "#f4f3ef",
  muted: "#b1b8bb",
  dim: "#858e93",
  mint: "#98ddc1",
  blue: "#aec5cd",
  lavender: "#b7b2c2",
  amber: "#ccb998",
  rose: "#caa6a8",
};

const TRANSITION_FRAMES = 8;
type SceneId = CompanyOSExplainerSceneId;
type CameraPoint = { at: number; x: number; y: number; scale: number };

const CAMERA_TRACKS: Record<SceneId, readonly CameraPoint[]> = {
  hook: [
    { at: 0, x: 960, y: 540, scale: 1 },
    { at: 1, x: 960, y: 540, scale: 1 },
  ],
  value: [
    { at: 0, x: 960, y: 540, scale: 1 },
    { at: 0.58, x: 1360, y: 540, scale: 1.05 },
    { at: 1, x: 1360, y: 540, scale: 1.065 },
  ],
  map: [
    { at: 0, x: 960, y: 540, scale: 1 },
    { at: 0.36, x: 576, y: 592, scale: 1.035 },
    { at: 0.68, x: 1344, y: 592, scale: 1.05 },
    { at: 1, x: 1728, y: 592, scale: 1.065 },
  ],
  abstractions: [
    { at: 0, x: 960, y: 540, scale: 1 },
    { at: 0.13, x: 960, y: 540, scale: 1 },
    { at: 0.62, x: 1470, y: 615, scale: 1.08 },
    { at: 0.76, x: 1470, y: 615, scale: 1.08 },
    { at: 1, x: 960, y: 540, scale: 1 },
  ],
  query: [
    { at: 0, x: 960, y: 540, scale: 1 },
    { at: 0.24, x: 185, y: 618, scale: 1.025 },
    { at: 0.6, x: 960, y: 618, scale: 1.05 },
    { at: 1, x: 1735, y: 618, scale: 1.075 },
  ],
  trace: [
    { at: 0, x: 960, y: 540, scale: 1 },
    { at: 0.44, x: 670, y: 590, scale: 1.045 },
    { at: 0.72, x: 1244, y: 560, scale: 1.055 },
    { at: 1, x: 1510, y: 560, scale: 1.065 },
  ],
  joins: [
    { at: 0, x: 960, y: 540, scale: 1 },
    { at: 0.42, x: 520, y: 590, scale: 1.04 },
    { at: 0.82, x: 1370, y: 570, scale: 1.06 },
    { at: 1, x: 1370, y: 570, scale: 1.07 },
  ],
  durable: [
    { at: 0, x: 960, y: 540, scale: 1 },
    { at: 0.5, x: 735, y: 620, scale: 1.04 },
    { at: 1, x: 1645, y: 620, scale: 1.06 },
  ],
  close: [
    { at: 0, x: 960, y: 540, scale: 1 },
    { at: 0.68, x: 960, y: 540, scale: 1.02 },
    { at: 1, x: 960, y: 540, scale: 1.035 },
  ],
};

function clamp01(value: number): number {
  return Math.max(0, Math.min(1, value));
}

function ease(frame: number, delay = 0, length = 18): number {
  if (frame < delay) return 0;
  return interpolate(frame, [delay, delay + length], [0, 1], {
    extrapolateLeft: "clamp",
    extrapolateRight: "clamp",
    easing: Easing.inOut(Easing.cubic),
  });
}

function cameraAt(sceneId: SceneId, progress: number): CameraPoint {
  const points = CAMERA_TRACKS[sceneId];
  const clampedProgress = clamp01(progress);
  const nextIndex = points.findIndex((point) => point.at >= clampedProgress);
  if (nextIndex <= 0) return points[0];
  const from = points[nextIndex - 1];
  const to = points[nextIndex];
  const segmentProgress = (clampedProgress - from.at) / (to.at - from.at);
  const easedProgress = Easing.inOut(Easing.cubic)(segmentProgress);
  return {
    at: clampedProgress,
    x: from.x + (to.x - from.x) * easedProgress,
    y: from.y + (to.y - from.y) * easedProgress,
    scale: from.scale + (to.scale - from.scale) * easedProgress,
  };
}

function reveal(frame: number, fps: number, delay = 0): React.CSSProperties {
  const value = frame < delay ? 0 : spring({
    frame: frame - delay,
    fps,
    config: { damping: 25, stiffness: 120, mass: 0.82 },
  });
  const amount = clamp01(value);
  return {
    opacity: amount,
    transform: `translate3d(0, ${(1 - amount) * 22}px, 0) scale(${0.982 + amount * 0.018})`,
  };
}

const Kicker: React.FC<{ children: React.ReactNode; color?: string; style?: React.CSSProperties }> = ({
  children,
  color = C.muted,
  style,
}) => (
  <div
    style={{
      color,
      fontSize: 15,
      fontWeight: 650,
      letterSpacing: "0.09em",
      lineHeight: 1.15,
      textTransform: "uppercase",
      ...style,
    }}
  >
    {children}
  </div>
);

const Title: React.FC<{ children: React.ReactNode; style?: React.CSSProperties }> = ({ children, style }) => (
  <div
    style={{
      color: C.paper,
      fontSize: 88,
      fontWeight: 590,
      lineHeight: 1.02,
      letterSpacing: "-0.058em",
      whiteSpace: "pre-line",
      fontOpticalSizing: "auto",
      ...style,
    }}
  >
    {children}
  </div>
);

const Copy: React.FC<{ children: React.ReactNode; style?: React.CSSProperties }> = ({ children, style }) => (
  <div
    style={{
      color: C.muted,
      fontSize: 25,
      fontWeight: 420,
      lineHeight: 1.5,
      letterSpacing: "-0.01em",
      ...style,
    }}
  >
    {children}
  </div>
);

const Mono: React.FC<{ children: React.ReactNode; style?: React.CSSProperties }> = ({ children, style }) => (
  <div
    style={{
      color: C.dim,
      fontFamily: "SFMono-Regular, Menlo, Consolas, monospace",
      fontSize: 16,
      lineHeight: 1.5,
      letterSpacing: "-0.01em",
      overflowWrap: "anywhere",
      ...style,
    }}
  >
    {children}
  </div>
);

const Brand: React.FC = () => (
  <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
    <div
      style={{
        width: 18,
        height: 18,
        borderRadius: 6,
        background: C.mint,
        transform: "rotate(-8deg)",
      }}
    />
    <Kicker color={C.paper}>Company OS</Kicker>
  </div>
);

function splitSentences(text: string): string[] {
  return text.match(/.+?(?:[.!?](?=\s|$)|$)/g)?.map((sentence) => sentence.trim()).filter(Boolean) ?? [text];
}

const NarrationCaption: React.FC<{
  text: string;
  frame: number;
  durationFrames: number;
  sentenceWeights: readonly number[];
  visible: boolean;
}> = ({ text, frame, durationFrames, sentenceWeights, visible }) => {
  const sentences = splitSentences(text);
  const weights = sentenceWeights.length === sentences.length
    ? sentenceWeights
    : sentences.map((sentence) => sentence.split(/\s+/).length);
  const totalWeight = weights.reduce((total, weight) => total + weight, 0);
  const narrationFrames = Math.max(1, durationFrames - EXPLAINER_HOLD_FRAMES);
  let consumedWeight = 0;
  const segments = sentences.map((sentence, index) => {
    const start = Math.floor((narrationFrames * consumedWeight) / totalWeight);
    consumedWeight += weights[index];
    const end = Math.max(start + 1, Math.floor((narrationFrames * consumedWeight) / totalWeight));
    return { sentence, start, end };
  });
  const active = segments.find((segment) => frame >= segment.start && frame < segment.end) ?? segments[segments.length - 1];
  const segmentFrame = frame - active.start;
  const segmentLength = active.end - active.start;
  const fadeIn = ease(segmentFrame, 0, 7);
  const fadeOut = 1 - ease(segmentFrame, Math.max(0, segmentLength - 8), 8);

  return (
    <div
      style={{
        position: "absolute",
        left: 155,
        right: 155,
        bottom: 53,
        minHeight: 74,
        display: "flex",
        justifyContent: "center",
        alignItems: "center",
        padding: "0 24px",
        color: C.paper,
        fontSize: 24,
        fontWeight: 500,
        lineHeight: 1.4,
        letterSpacing: "-0.008em",
        textAlign: "center",
        textShadow: "0 2px 18px rgba(0,0,0,.72), 0 1px 3px rgba(0,0,0,.9)",
        opacity: visible ? Math.min(fadeIn, fadeOut) : 0,
        zIndex: 8,
      }}
    >
      <span style={{ maxWidth: 1400 }}>{active?.sentence ?? text}</span>
    </div>
  );
};

const WindowFrame: React.FC<{
  children: React.ReactNode;
  label: string;
  style?: React.CSSProperties;
}> = ({ children, label, style }) => (
  <div
    style={{
      position: "relative",
      border: "1px solid rgba(221,235,246,.16)",
      borderRadius: 27,
      background: "linear-gradient(142deg, rgba(20,33,46,.97), rgba(9,19,29,.97))",
      boxShadow: "0 36px 90px rgba(0,0,0,.42), inset 0 1px 0 rgba(255,255,255,.08)",
      overflow: "hidden",
      ...style,
    }}
  >
    <div
      style={{
        height: 57,
        display: "flex",
        alignItems: "center",
        gap: 9,
        padding: "0 23px",
        borderBottom: `1px solid ${C.line}`,
        background: "rgba(255,255,255,.025)",
      }}
    >
      {[C.rose, C.amber, C.mint].map((color) => (
        <div key={color} style={{ width: 10, height: 10, borderRadius: "50%", background: `${color}b5` }} />
      ))}
      <div style={{ marginLeft: 12, color: C.muted, fontSize: 17, fontWeight: 520 }}>{label}</div>
      <div style={{ marginLeft: "auto", width: 90, height: 7, borderRadius: 9, background: `${C.paper}18` }} />
    </div>
    {children}
  </div>
);

const Base: React.FC<{
  sceneIndex: number;
  frame: number;
  globalFrame: number;
  captionVisible: boolean;
  children: React.ReactNode;
}> = ({ sceneIndex, frame, globalFrame, captionVisible, children }) => {
  const scene = SCENES[sceneIndex];
  const globalProgress = clamp01(globalFrame / COMPANY_OS_EXPLAINER_DURATION_FRAMES);
  return (
    <AbsoluteFill
      style={{
        color: C.paper,
        fontFamily: "-apple-system, BlinkMacSystemFont, 'SF Pro Text', 'Helvetica Neue', Arial, sans-serif",
        fontOpticalSizing: "auto",
      }}
    >
      <div
        style={{
          position: "absolute",
          top: 43,
          left: 95,
          right: 95,
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          zIndex: 9,
        }}
      >
        <Brand />
        <div style={{ color: C.muted, fontSize: 13, fontWeight: 620, letterSpacing: ".1em", textTransform: "uppercase" }}>
          {scene.label}
        </div>
      </div>
      {children}
      <NarrationCaption
        text={scene.narration}
        frame={frame}
        durationFrames={EXPLAINER_SCENE_FRAMES[sceneIndex]}
        sentenceWeights={EXPLAINER_SCENE_CAPTION_WEIGHTS[sceneIndex]}
        visible={captionVisible}
      />
      <div
        style={{
          position: "absolute",
          left: 95,
          right: 95,
          bottom: 18,
          height: 2,
          borderRadius: 10,
          background: "rgba(220,232,242,.16)",
          zIndex: 10,
          overflow: "hidden",
        }}
      >
        <div
          style={{
            height: "100%",
            width: `${globalProgress * 100}%`,
            borderRadius: 10,
            background: `linear-gradient(90deg, ${C.mint}, ${C.blue})`,
            boxShadow: `0 0 12px ${C.mint}70`,
          }}
        />
      </div>
    </AbsoluteFill>
  );
};

function HookScene({ frame, fps }: { frame: number; fps: number }) {
  const cursor = ease(frame, 28, 78);
  const pointerFadeIn = ease(frame, 20, 12);
  const pointerFadeOut = 1 - ease(frame, 102, 12);
  const pointerOpacity = Math.min(pointerFadeIn, pointerFadeOut);
  const introOpacity = Number(reveal(frame, fps, 3).opacity);
  const windowOpacity = Number(reveal(frame, fps, 10).opacity);
  return (
    <>
      <div style={{ position: "absolute", left: 148, top: 239, width: 850, opacity: introOpacity }}>
        <Title style={{ fontSize: 96, maxWidth: 870 }}>{SCENES[0].title}</Title>
        <Copy style={{ marginTop: 34, maxWidth: 690, fontSize: 29 }}>
          The chat is the doorway. The task, its owner, and its evidence are what carry the work forward.
        </Copy>
      </div>
      <div
        style={{
          position: "absolute",
          right: 118,
          top: 233,
          width: 711,
          height: 474,
          opacity: windowOpacity,
        }}
      >
        <WindowFrame label="AgentChat · operator workspace" style={{ width: "100%", height: "100%" }}>
          <div style={{ padding: "31px 36px 22px" }}>
            <Kicker color={C.blue}>A REQUEST BECOMES WORK</Kicker>
            <div style={{ marginTop: 19, color: C.paper, fontSize: 31, lineHeight: 1.3, letterSpacing: "-.035em", maxWidth: 590 }}>
              “Why is task #482 blocked, and what should happen next?”
            </div>
            <div style={{ marginTop: 27, display: "flex", alignItems: "center", gap: 18, color: C.dim, fontSize: 15 }}>
              <span style={{ color: C.mint, fontWeight: 700 }}>COMPANY BOUND</span>
              <span style={{ width: 4, height: 4, borderRadius: "50%", background: C.dim }} />
              <span>WORKER ROUTE</span>
              <span style={{ width: 4, height: 4, borderRadius: "50%", background: C.dim }} />
              <span>RUN RECORDED</span>
            </div>
          </div>
          <div style={{ position: "absolute", left: 36, right: 36, bottom: 29, borderTop: `1px solid ${C.line}`, paddingTop: 19 }}>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", color: C.muted, fontSize: 16 }}>
              <span>task</span><span style={{ color: C.dim }}>→</span><span>run</span><span style={{ color: C.dim }}>→</span><span>events</span><span style={{ color: C.dim }}>→</span><span style={{ color: C.mint }}>next action</span>
            </div>
            <div style={{ position: "relative", marginTop: 17, height: 3, borderRadius: 10, background: C.line }}>
              <div style={{ width: `${cursor * 100}%`, height: "100%", borderRadius: 10, background: `linear-gradient(90deg, ${C.blue}, ${C.mint})` }} />
              <div
                style={{
                  position: "absolute",
                  top: -5,
                  left: `calc(${cursor * 100}% - 5px)`,
                  width: 13,
                  height: 13,
                  border: `2px solid ${C.paper}`,
                  borderRadius: "50%",
                  background: C.mint,
                }}
              />
            </div>
          </div>
        </WindowFrame>
      </div>
      <div
        style={{
          position: "absolute",
          left: 150 + cursor * 1020,
          top: 680 - Math.sin(cursor * Math.PI) * 125,
          width: 27,
          height: 34,
          zIndex: 5,
          filter: "drop-shadow(0 3px 5px rgba(0,0,0,.7))",
          opacity: pointerOpacity,
        }}
      >
        <svg width="27" height="34" viewBox="0 0 27 34">
          <path d="M2 1v25l6.8-6.6 4.4 10.3 4.5-2-4.5-10.1 9.1-.8L2 1Z" fill={C.paper} stroke={C.ink} strokeWidth="1.7" />
        </svg>
      </div>
    </>
  );
}

function ValueScene({ frame, fps }: { frame: number; fps: number }) {
  const nodes = [
    { x: 1100, y: 392, label: "PEOPLE", sub: "owners + reviewers", color: C.blue },
    { x: 1602, y: 392, label: "AGENTS", sub: "tools + execution", color: C.lavender },
    { x: 1100, y: 690, label: "TASKS", sub: "goal + ownership", color: C.mint },
    { x: 1602, y: 690, label: "EVIDENCE", sub: "events + receipts", color: C.amber },
  ];
  const introReveal = reveal(frame, fps, 3);
  const introOpacity = 1 - ease(frame, 105, 46);
  return (
    <>
      <div style={{ position: "absolute", left: 150, top: 265, width: 740, ...introReveal, opacity: Number(introReveal.opacity) * introOpacity }}>
        <Title style={{ fontSize: 90 }}>{SCENES[1].title}</Title>
        <Copy style={{ marginTop: 33, maxWidth: 660 }}>
          One shared record keeps ownership, execution, and decisions connected across turns.
        </Copy>
      </div>
      <svg width="1920" height="1080" viewBox="0 0 1920 1080" style={{ position: "absolute", inset: 0, pointerEvents: "none" }}>
        <circle cx="1360" cy="540" r="236" fill="none" stroke={`${C.blue}32`} strokeWidth="1.5" strokeDasharray="2 11" />
        <circle cx="1360" cy="540" r="178" fill="none" stroke={`${C.mint}48`} strokeWidth="1.5" />
        {nodes.map((node, index) => {
          const point = ease(frame, 10 + index * 6, 28);
          const sx = node.x < 1360 ? node.x + 52 : node.x - 52;
          const sy = node.y < 540 ? node.y + 26 : node.y - 26;
          const ex = node.x < 1360 ? 1198 : 1522;
          const ey = node.y < 540 ? 458 : 622;
          return <line key={node.label} x1={sx} y1={sy} x2={sx + (ex - sx) * point} y2={sy + (ey - sy) * point} stroke={`${node.color}90`} strokeWidth="2" />;
        })}
      </svg>
      <div
        style={{
          position: "absolute",
          left: 1222,
          top: 402,
          width: 276,
          height: 276,
          borderRadius: "50%",
          border: `1px solid ${C.mint}78`,
          background: `radial-gradient(circle at 35% 29%, ${C.mint}2b, ${C.blue}12 38%, rgba(7,17,28,.9) 74%)`,
          display: "grid",
          placeItems: "center",
          boxShadow: `0 0 88px ${C.mint}13, inset 0 0 75px ${C.blue}12`,
          ...reveal(frame, fps, 4),
        }}
      >
        <div style={{ textAlign: "center" }}>
          <Kicker color={C.mint}>COMPANY</Kicker>
          <div style={{ marginTop: 6, color: C.paper, fontSize: 56, fontWeight: 630, letterSpacing: "-.06em" }}>OS</div>
          <div style={{ marginTop: 6, color: C.muted, fontSize: 17 }}>durable work record</div>
        </div>
      </div>
      {nodes.map((node, index) => (
        <div
          key={node.label}
          style={{
            position: "absolute",
            left: node.x - 152,
            top: node.y - 23,
            width: 304,
            ...reveal(frame, fps, 13 + index * 6),
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
            <div style={{ width: 9, height: 9, borderRadius: "50%", background: node.color, boxShadow: `0 0 18px ${node.color}90` }} />
            <Kicker color={node.color}>{node.label}</Kicker>
          </div>
          <div style={{ marginTop: 10, marginLeft: 21, color: C.paper, fontSize: 22, letterSpacing: "-.025em" }}>{node.sub}</div>
        </div>
      ))}
    </>
  );
}

function MapScene({ frame, fps }: { frame: number; fps: number }) {
  const modules = [
    { x: 192, label: "OPERATOR", name: "Company Console", file: "web/company-console/", color: C.blue },
    { x: 576, label: "TURN ROUTE", name: "AgentChat stream", file: "app/api/agent-chat-reply/stream/route.ts", color: C.lavender },
    { x: 960, label: "COMPANY API", name: "Rust worker", file: "src/company_os/http_worker.rs", color: C.mint },
    { x: 1344, label: "AGENT RUNTIME", name: "ExternalWorker", file: "src/company_os/coding_worker_runtime.rs", color: C.amber },
    { x: 1728, label: "SYSTEM OF RECORD", name: "PostgreSQL", file: "companies · tasks · runs · events", color: C.rose },
  ];
  const travel = ease(frame, 14, 75);
  const introReveal = reveal(frame, fps);
  const introOpacity = 1 - ease(frame, 96, 40);
  return (
    <>
      <div style={{ position: "absolute", left: 148, top: 168, ...introReveal, opacity: Number(introReveal.opacity) * introOpacity }}>
        <Title style={{ fontSize: 86 }}>{SCENES[2].title}</Title>
        <Copy style={{ marginTop: 23, fontSize: 25 }}>From the operator surface to the durable ledger.</Copy>
      </div>
      <svg width="1920" height="1080" viewBox="0 0 1920 1080" style={{ position: "absolute", inset: 0, pointerEvents: "none" }}>
        <line x1="192" y1="592" x2="1728" y2="592" stroke={C.line} strokeWidth="2" />
        <line x1="192" y1="592" x2={192 + 1536 * travel} y2="592" stroke={`url(#mapTrail)`} strokeWidth="4" />
        <defs>
          <linearGradient id="mapTrail" x1="0" x2="1" y1="0" y2="0">
            <stop offset="0" stopColor={C.blue} />
            <stop offset="1" stopColor={C.mint} />
          </linearGradient>
        </defs>
        {modules.map((item, index) => {
          const reached = clamp01(travel * 5 - index + 0.5);
          return (
            <g key={item.label}>
              <circle cx={item.x} cy="592" r="23" fill={C.ink} stroke={`${item.color}${reached ? "bb" : "48"}`} strokeWidth="2" />
              <circle cx={item.x} cy="592" r="6.5" fill={item.color} opacity={Math.max(0.35, reached)} />
              <circle cx={item.x} cy="592" r="31" fill="none" stroke={item.color} strokeWidth="1" opacity={reached * 0.18} />
            </g>
          );
        })}
        <circle cx={192 + 1536 * travel} cy="592" r="8" fill={C.paper} opacity={travel > 0.01 && travel < 0.99 ? 0.95 : 0} />
      </svg>
      {modules.map((item, index) => (
        <div
          key={item.label}
          style={{
            position: "absolute",
            left: item.x - 156,
            top: 421,
            width: 312,
            textAlign: "center",
            ...reveal(frame, fps, 11 + index * 7),
          }}
        >
          <Kicker color={item.color}>{item.label}</Kicker>
          <div style={{ marginTop: 15, color: C.paper, fontSize: 27, fontWeight: 610, letterSpacing: "-.04em", whiteSpace: "nowrap" }}>{item.name}</div>
          <Mono style={{ position: "absolute", top: 222, left: -24, width: 360, textAlign: "center", fontSize: 15.5 }}>{item.file}</Mono>
        </div>
      ))}
      <div style={{ position: "absolute", left: 194, right: 194, top: 751, display: "flex", alignItems: "center", justifyContent: "space-between", ...reveal(frame, fps, 44) }}>
        {["IDENTITY + COMPANY SCOPE", "TASK ADMISSION", "GOVERNED TOOLS", "RUN EVENTS + RECEIPTS"].map((label, index) => (
          <React.Fragment key={label}>
            <Kicker color={[C.blue, C.amber, C.lavender, C.mint][index]} style={{ fontSize: 14 }}>{label}</Kicker>
            {index < 3 ? <div style={{ width: 42, height: 1, background: C.line }} /> : null}
          </React.Fragment>
        ))}
      </div>
    </>
  );
}

function AbstractionsScene({ frame, fps }: { frame: number; fps: number }) {
  const chain = [
    { x: 270, title: "COMPANY", desc: "tenant boundary", symbol: "C", color: C.lavender },
    { x: 700, title: "GOAL", desc: "desired outcome", symbol: "G", color: C.blue },
    { x: 1130, title: "TASK", desc: "owned work", symbol: "T", color: C.mint },
    { x: 1560, title: "RUN", desc: "one attempt", symbol: "R", color: C.amber },
  ];
  const outputs = [
    { x: 1155, label: "EVENTS", sub: "ordered trail", color: C.blue },
    { x: 1455, label: "ARTIFACTS", sub: "results + evidence", color: C.amber },
    { x: 1755, label: "RECEIPTS", sub: "authority + action", color: C.rose },
  ];
  const chainProgress = clamp01(interpolate(frame, [14, 92], [0, chain.length - 1], {
    extrapolateLeft: "clamp",
    extrapolateRight: "clamp",
  }));
  const trunkProgress = ease(frame, 57, 30);
  const spineProgress = ease(frame, 68, 34);
  const introReveal = reveal(frame, fps);
  const introOpacity = Math.max(1 - ease(frame, 55, 36), ease(frame, 545, 34));
  return (
    <>
      <div style={{ position: "absolute", left: 148, top: 160, ...introReveal, opacity: Number(introReveal.opacity) * introOpacity }}>
        <Title style={{ fontSize: 86 }}>{SCENES[3].title}</Title>
        <Copy style={{ marginTop: 19, fontSize: 25 }}>A task owns the work. A run leaves the evidence.</Copy>
      </div>
      <svg width="1920" height="1080" viewBox="0 0 1920 1080" style={{ position: "absolute", inset: 0, pointerEvents: "none" }}>
        {chain.slice(0, -1).map((item, index) => {
          const start = item.x + 50;
          const end = chain[index + 1].x - 50;
          const progress = clamp01(chainProgress - index);
          return <g key={`${item.title}-connector`}>
            <line x1={start} y1="488" x2={end} y2="488" stroke={C.line} strokeWidth="2" />
            <line
              x1={start}
              y1="488"
              x2={start + (end - start) * progress}
              y2="488"
              stroke={C.mint}
              strokeWidth="3"
              strokeLinecap="round"
            />
          </g>;
        })}
        <path
          d="M1610 488 C1642 488 1652 512 1652 542 V674"
          fill="none"
          stroke={`${C.amber}a8`}
          strokeWidth="2"
          strokeLinecap="round"
          pathLength="1"
          strokeDasharray="1"
          strokeDashoffset={1 - trunkProgress}
        />
        <path
          d="M1155 674 H1755"
          fill="none"
          stroke={`${C.blue}85`}
          strokeWidth="2"
          strokeLinecap="round"
          pathLength="1"
          strokeDasharray="1"
          strokeDashoffset={1 - spineProgress}
        />
        {outputs.map((item, index) => {
          const progress = ease(frame, 81 + index * 7, 22);
          return <g key={item.label}>
            <path
              d={`M${item.x} 674 V710`}
              fill="none"
              stroke={`${item.color}95`}
              strokeWidth="2"
              strokeLinecap="round"
              pathLength="1"
              strokeDasharray="1"
              strokeDashoffset={1 - progress}
            />
            <circle cx={item.x} cy="710" r="5" fill={item.color} opacity={progress} />
          </g>;
        })}
      </svg>
      {chain.map((item, index) => (
        <div key={item.title} style={{ position: "absolute", left: item.x - 135, top: 438, width: 270, textAlign: "center", ...reveal(frame, fps, 8 + index * 9) }}>
          <div style={{ margin: "0 auto", width: 100, height: 100, borderRadius: 30, border: `1px solid ${item.color}90`, background: `linear-gradient(145deg, ${item.color}1b, rgba(8,17,28,.72))`, display: "grid", placeItems: "center", color: item.color, fontSize: 43, fontWeight: 650, boxShadow: `0 0 42px ${item.color}10` }}>
            {item.symbol}
          </div>
          <Kicker color={item.color} style={{ marginTop: 20 }}>{item.title}</Kicker>
          <div style={{ marginTop: 9, color: C.paper, fontSize: 23, letterSpacing: "-0.015em" }}>{item.desc}</div>
        </div>
      ))}
      {outputs.map((item, index) => (
        <div key={item.label} style={{ position: "absolute", left: item.x - 113, top: 728, width: 226, textAlign: "center", ...reveal(frame, fps, 81 + index * 7) }}>
          <Kicker color={item.color}>{item.label}</Kicker>
          <div style={{ marginTop: 9, color: C.paper, fontSize: 20 }}>{item.sub}</div>
        </div>
      ))}
      <div style={{ position: "absolute", left: 205, right: 205, top: 844, display: "flex", justifyContent: "center", gap: 55, ...reveal(frame, fps, 75) }}>
        <span style={{ color: C.lavender, fontSize: 17, letterSpacing: ".07em" }}>MEMORY · scoped context</span>
        <span style={{ color: C.rose, fontSize: 17, letterSpacing: ".07em" }}>GOVERNANCE · permission + review</span>
      </div>
    </>
  );
}

function QueryScene({ frame, fps }: { frame: number; fps: number }) {
  const steps = [
    { x: 220, label: "BIND", desc: "principal + company", file: "stream/route.ts", color: C.blue },
    { x: 590, label: "PLAN", desc: "choose the turn", file: "agent-chat-server.ts", color: C.lavender },
    { x: 960, label: "PREPARE", desc: "task context + run", file: "agent-chat-stream-server.ts", color: C.amber },
    { x: 1330, label: "EXECUTE", desc: "admitted worker", file: "src/company_os/http_worker.rs", color: C.mint },
    { x: 1700, label: "STREAM", desc: "events + answer", file: "operator stream", color: C.rose },
  ];
  const duration = Math.max(1, EXPLAINER_SCENE_FRAMES[4] - EXPLAINER_HOLD_FRAMES);
  const active = Math.min(steps.length - 1, Math.floor((frame / duration) * steps.length));
  const travel = ease(frame, 16, duration * 0.92);
  const introReveal = reveal(frame, fps);
  const introOpacity = 1 - ease(frame, 130, 42);
  const questionReveal = reveal(frame, fps, 8);
  return (
    <>
      <div style={{ position: "absolute", left: 148, top: 157, ...introReveal, opacity: Number(introReveal.opacity) * introOpacity }}>
        <Title style={{ fontSize: 86 }}>{SCENES[4].title}</Title>
      </div>
      <div style={{ position: "absolute", left: 160, top: 348, ...questionReveal, opacity: Number(questionReveal.opacity) * introOpacity }}>
        <Kicker color={C.blue}>WORK QUESTION · EXAMPLE</Kicker>
        <div style={{ marginTop: 16, color: C.paper, fontSize: 50, fontWeight: 570, letterSpacing: "-.055em" }}>
          “Why is task <span style={{ color: C.mint }}>#482</span> blocked?”
        </div>
      </div>
      <svg width="1920" height="1080" viewBox="0 0 1920 1080" style={{ position: "absolute", inset: 0, pointerEvents: "none" }}>
        <path d="M220 610 H1700" fill="none" stroke={C.line} strokeWidth="2" />
        <path d="M220 610 H1700" fill="none" stroke={C.mint} strokeWidth="3" strokeDasharray="1480" strokeDashoffset={1480 * (1 - travel)} />
        {steps.map((step, index) => (
          <g key={step.label}>
            <circle cx={step.x} cy="610" r="24" fill={C.ink} stroke={index <= active ? step.color : C.line} strokeWidth={index === active ? "2.5" : "1.5"} opacity={index <= active ? 1 : 0.72} />
            <circle cx={step.x} cy="610" r={index === active ? "7" : "5"} fill={index <= active ? step.color : C.dim} />
          </g>
        ))}
        <circle cx={220 + 1480 * travel} cy="610" r="7" fill={C.paper} opacity={travel > 0.015 && travel < 0.99 ? 1 : 0} />
      </svg>
      {steps.map((step, index) => (
        <div key={step.label} style={{ position: "absolute", left: step.x - 150, top: 662, width: 300, textAlign: "center", opacity: index <= active ? 1 : 0.68, ...reveal(frame, fps, 12 + index * 7) }}>
          <Kicker color={step.color} style={{ fontSize: 15 }}>{`0${index + 1} · ${step.label}`}</Kicker>
          <div style={{ marginTop: 11, color: C.paper, fontSize: 23, fontWeight: 520, letterSpacing: "-0.02em" }}>{step.desc}</div>
          <Mono style={{ marginTop: 9, fontSize: 16, whiteSpace: "nowrap" }}>{step.file}</Mono>
        </div>
      ))}
      <div style={{ position: "absolute", left: 160, right: 160, top: 827, display: "flex", justifyContent: "space-between", color: C.dim, fontSize: 16, ...reveal(frame, fps, 49) }}>
        <span>Company scope is bound before work enters the runtime.</span>
        <span style={{ color: C.mint, letterSpacing: ".08em" }}>THE STREAM CARRIES PROGRESS BACK</span>
      </div>
    </>
  );
}

function TraceScene({ frame, fps }: { frame: number; fps: number }) {
  const rows = [
    { no: "01", file: "http_worker.rs · 1721", code: "lock_task_admission_scope_tx(&mut tx, company_id, task_id)", color: C.blue },
    { no: "02", file: "http_worker.rs · 2253", code: "record_native_worker_tx(...)", color: C.amber },
    { no: "03", file: "coding_worker_runtime.rs · 2168", code: "impl TurnExecutor for CodingWorkerTurnExecutor", color: C.mint },
    { no: "04", file: "coding_worker_runtime.rs · 2365", code: "RuntimeSession::new(RuntimeSurface::ExternalWorker, …)", color: C.rose },
  ];
  const duration = Math.max(1, EXPLAINER_SCENE_FRAMES[5] - EXPLAINER_HOLD_FRAMES);
  const active = Math.min(rows.length - 1, Math.floor((frame / duration) * rows.length));
  const timeline = [
    ["ADMIT", "task scope + authority", C.blue],
    ["SESSION", "external worker", C.mint],
    ["TOOL CYCLE", "governed bridge", C.amber],
    ["SETTLE", "outcome + evidence", C.rose],
  ] as const;
  const introReveal = reveal(frame, fps);
  const introOpacity = 1 - ease(frame, 260, 44);
  return (
    <>
      <div style={{ position: "absolute", left: 148, top: 154, ...introReveal, opacity: Number(introReveal.opacity) * introOpacity }}>
        <Title style={{ fontSize: 86 }}>{SCENES[5].title}</Title>
      </div>
      <div style={{ position: "absolute", left: 154, top: 378, width: 1030, ...reveal(frame, fps, 7) }}>
        <WindowFrame label="Company OS · source inspection" style={{ height: 437 }}>
          <div style={{ padding: "14px 26px 19px" }}>
            {rows.map((row, index) => (
              <div
                key={row.no}
                style={{
                  minHeight: 91,
                  display: "grid",
                  gridTemplateColumns: "49px 1fr",
                  gap: 15,
                  alignItems: "center",
                  borderBottom: index < rows.length - 1 ? `1px solid ${C.line}` : "none",
                  opacity: index <= active ? 1 : 0.46,
                  ...reveal(frame, fps, 12 + index * 7),
                }}
              >
                <div style={{ width: 37, height: 37, borderRadius: "50%", border: `1px solid ${row.color}99`, color: row.color, display: "grid", placeItems: "center", fontSize: 12, fontWeight: 760 }}>{row.no}</div>
                <div>
                  <Mono style={{ fontSize: 14.5, color: row.color }}>{row.file}</Mono>
                  <div style={{ marginTop: 6, color: C.paper, fontFamily: "SFMono-Regular, Menlo, Consolas, monospace", fontSize: 16.5, lineHeight: 1.35, letterSpacing: "-.03em" }}>{row.code}</div>
                </div>
              </div>
            ))}
          </div>
        </WindowFrame>
      </div>
      <div style={{ position: "absolute", left: 1244, top: 391, width: 535 }}>
        <Kicker color={C.mint}>EXECUTION SEQUENCE</Kicker>
        {timeline.map(([label, description, color], index) => (
          <div key={label} style={{ position: "relative", display: "flex", alignItems: "center", gap: 19, minHeight: 94, borderBottom: index < timeline.length - 1 ? `1px solid ${C.line}` : "none", opacity: index <= active ? 1 : 0.55, ...reveal(frame, fps, 17 + index * 9) }}>
            <div style={{ width: 13, height: 13, borderRadius: "50%", background: index <= active ? color : C.dim, boxShadow: index === active ? `0 0 22px ${color}70` : "none" }} />
            <div>
              <Kicker color={color}>{label}</Kicker>
              <div style={{ marginTop: 7, color: C.paper, fontSize: 19 }}>{description}</div>
            </div>
          </div>
        ))}
      </div>
      <div style={{ position: "absolute", left: 160, right: 160, top: 844, display: "flex", justifyContent: "space-between", color: C.dim, fontSize: 15, ...reveal(frame, fps, 50) }}>
        <span>Source path verified against the current repository.</span>
        <span style={{ color: C.amber, fontWeight: 700, letterSpacing: ".08em" }}>NO FRESH LIVE RUN CAPTURE</span>
      </div>
    </>
  );
}

function JoinScene({ frame, fps }: { frame: number; fps: number }) {
  const sql = [
    ["FROM", "agent_runs ar", C.blue],
    ["JOIN", "tasks t", C.mint],
    ["ON", "t.id = ar.task_id", C.paper],
    ["AND", "t.company_id = ar.company_id", C.amber],
  ] as const;
  const plans = [
    { y: 507, label: "A · TASKS FIRST", left: "filter tasks", right: "join runs", color: C.blue },
    { y: 640, label: "B · RUNS FIRST", left: "filter runs", right: "join tasks", color: C.amber },
  ];
  const active = Math.min(plans.length - 1, Math.floor(ease(frame, 32, 88) * plans.length));
  const introReveal = reveal(frame, fps);
  const introOpacity = 1 - ease(frame, 325, 45);
  return (
    <>
      <div style={{ position: "absolute", left: 142, top: 162, width: 885, ...introReveal, opacity: Number(introReveal.opacity) * introOpacity }}>
        <Title style={{ fontSize: 86 }}>{SCENES[6].title}</Title>
      </div>
      <div style={{ position: "absolute", left: 152, top: 430, width: 741, height: 332, overflow: "hidden", borderRadius: 22, border: "1px solid rgba(221,235,246,.14)", background: "rgba(13,25,37,.84)", boxShadow: "0 28px 64px rgba(0,0,0,.24)", ...reveal(frame, fps, 7) }}>
        <div style={{ height: 49, display: "flex", alignItems: "center", padding: "0 21px", borderBottom: `1px solid ${C.line}`, background: "rgba(255,255,255,.025)" }}>
          <Mono style={{ color: C.blue, fontSize: 15 }}>src/company_os/http_ops.rs · 3325</Mono>
        </div>
        <div style={{ padding: "29px 27px", fontFamily: "SFMono-Regular, Menlo, Consolas, monospace", fontSize: 21, lineHeight: 1.75 }}>
          {sql.map(([keyword, code], index) => (
            <div key={keyword} style={{ display: "grid", gridTemplateColumns: "75px 1fr", gap: 12, opacity: ease(frame, 13 + index * 8) }}>
              <span style={{ color: [C.blue, C.mint, C.paper, C.amber][index] }}>{keyword}</span>
              <span style={{ color: index < 2 ? C.paper : C.muted }}>{code}</span>
            </div>
          ))}
        </div>
        <div style={{ position: "absolute", bottom: 16, left: 26, color: C.dim, fontSize: 14 }}>Both task ID and company ID preserve scope.</div>
      </div>
      <div style={{ position: "absolute", left: 1007, right: 147, top: 393 }}>
        <Kicker color={C.amber}>INNER JOIN · TWO CONCEPTUAL TREES</Kicker>
        {plans.map((plan, index) => {
          const revealPlan = ease(frame, 17 + index * 18, 26);
          return (
            <div key={plan.label} style={{ position: "absolute", left: 0, right: 0, top: plan.y - 393, height: 153, opacity: 0.55 + 0.45 * Number(active === index), ...reveal(frame, fps, 18 + index * 15) }}>
              <div style={{ color: plan.color, fontSize: 14, fontWeight: 760, letterSpacing: ".12em" }}>{plan.label}</div>
              <div style={{ position: "absolute", left: 0, right: 0, top: 50, display: "flex", alignItems: "center", gap: 24 }}>
                <div style={{ width: 218, height: 58, borderRadius: 15, border: `1px solid ${plan.color}70`, background: `${plan.color}0d`, display: "grid", placeItems: "center", color: C.paper, fontSize: 18 }}>{plan.left}</div>
                <div style={{ position: "relative", width: 152, height: 2, background: C.line }}>
                  <div style={{ position: "absolute", inset: 0, width: `${revealPlan * 100}%`, background: plan.color }} />
                  <div style={{ position: "absolute", left: "calc(100% - 4px)", top: -4, width: 10, height: 10, borderRadius: "50%", background: plan.color, opacity: revealPlan }} />
                </div>
                <div style={{ width: 218, height: 58, borderRadius: 15, border: `1px solid ${C.line}`, background: "rgba(11,23,35,.58)", display: "grid", placeItems: "center", color: C.paper, fontSize: 18 }}>{plan.right}</div>
              </div>
            </div>
          );
        })}
        <div style={{ position: "absolute", left: 0, right: 0, top: 378, color: C.muted, fontSize: 18, lineHeight: 1.42, ...reveal(frame, fps, 52) }}>
          PostgreSQL costs candidate plans from row estimates, statistics, and available indexes. Company OS leaves this choice to the database.
        </div>
      </div>
      <div style={{ position: "absolute", left: 153, top: 797, color: C.amber, fontSize: 14, fontWeight: 720, letterSpacing: ".12em", ...reveal(frame, fps, 59) }}>
        ILLUSTRATIVE PLANS · NOT A CAPTURED EXPLAIN OUTPUT
      </div>
      <div style={{ position: "absolute", left: 153, top: 828, color: C.dim, fontSize: 15, ...reveal(frame, fps, 67) }}>
        Actual join order depends on the target database and query shape; outer joins can constrain reordering.
      </div>
    </>
  );
}

function DurableScene({ frame, fps }: { frame: number; fps: number }) {
  const stages = [
    { x: 280, label: "TASK", detail: "state + ownership", color: C.blue },
    { x: 735, label: "RUN", detail: "terminal outcome", color: C.mint },
    { x: 1190, label: "EVENTS", detail: "ordered evidence", color: C.amber },
    { x: 1645, label: "RECEIPTS", detail: "authority + action", color: C.rose },
  ];
  const travel = ease(frame, 13, 72);
  const introReveal = reveal(frame, fps);
  const introOpacity = 1 - ease(frame, 105, 42);
  return (
    <>
      <div style={{ position: "absolute", left: 150, top: 200, width: 780, ...introReveal, opacity: Number(introReveal.opacity) * introOpacity }}>
        <Title style={{ fontSize: 88 }}>{SCENES[7].title}</Title>
        <Copy style={{ marginTop: 27 }}>The next person can see what happened and choose what to do.</Copy>
      </div>
      <svg width="1920" height="1080" viewBox="0 0 1920 1080" style={{ position: "absolute", inset: 0, pointerEvents: "none" }}>
        <line x1="280" y1="620" x2="1645" y2="620" stroke={C.line} strokeWidth="2" />
        <line x1="280" y1="620" x2={280 + 1365 * travel} y2="620" stroke={C.mint} strokeWidth="4" />
        <circle cx={280 + 1365 * travel} cy="620" r="8" fill={C.paper} opacity={travel < 0.99 ? 1 : 0} />
        {stages.map((stage) => <circle key={stage.label} cx={stage.x} cy="620" r="28" fill={C.ink} stroke={stage.color} strokeWidth="2" />)}
      </svg>
      {stages.map((stage, index) => (
        <div key={stage.label} style={{ position: "absolute", left: stage.x - 160, top: 675, width: 320, textAlign: "center", ...reveal(frame, fps, 13 + index * 9) }}>
          <Kicker color={stage.color}>{stage.label}</Kicker>
          <div style={{ marginTop: 10, color: C.paper, fontSize: 21 }}>{stage.detail}</div>
        </div>
      ))}
      <div style={{ position: "absolute", left: 335, right: 335, top: 801, height: 1, background: C.line }} />
      <div style={{ position: "absolute", left: 335, right: 335, top: 824, display: "flex", justifyContent: "space-between", color: C.muted, fontSize: 16, ...reveal(frame, fps, 54) }}>
        <span>Inspect the trail</span><span>Recover context</span><span>Choose the next move</span>
      </div>
    </>
  );
}

function CloseScene({ frame, fps }: { frame: number; fps: number }) {
  const ring = ease(frame, 2, 44);
  return (
    <>
      <div style={{ position: "absolute", left: 150, top: 257, width: 1020, ...reveal(frame, fps) }}>
        <Kicker color={C.mint}>COMPANY OS</Kicker>
        <Title style={{ marginTop: 23, fontSize: 98 }}>{SCENES[8].title}</Title>
        <Copy style={{ marginTop: 32, fontSize: 27 }}>Intent, execution, and evidence stay connected.</Copy>
      </div>
      <svg width="1920" height="1080" viewBox="0 0 1920 1080" style={{ position: "absolute", inset: 0, pointerEvents: "none" }}>
        <circle cx="1500" cy="548" r={142 * ring} fill="none" stroke={`${C.mint}85`} strokeWidth="1.5" />
        <circle cx="1500" cy="548" r={196 * ring} fill="none" stroke={`${C.blue}35`} strokeWidth="1.5" strokeDasharray="2 13" />
        <path d="M1250 548 H1750" stroke={C.line} strokeWidth="2" />
        <path d={`M1250 548 H${1250 + 500 * ease(frame, 15, 62)}`} stroke={C.mint} strokeWidth="4" />
        {[1250, 1415, 1580, 1750].map((x, index) => <circle key={x} cx={x} cy="548" r={index === 2 ? 10 : 6} fill={index < 3 ? C.paper : C.mint} />)}
      </svg>
      <div style={{ position: "absolute", left: 149, right: 149, top: 771, display: "flex", gap: 27, alignItems: "center", color: C.dim, fontSize: 15, fontWeight: 700, letterSpacing: ".12em", ...reveal(frame, fps, 26) }}>
        <span style={{ color: C.blue }}>INTENT</span><span>→</span><span style={{ color: C.mint }}>EXECUTION</span><span>→</span><span style={{ color: C.amber }}>EVIDENCE</span><span>→</span><span style={{ color: C.rose }}>NEXT ACTION</span>
      </div>
    </>
  );
}

function SceneContent({ id, frame, fps }: { id: SceneId; frame: number; fps: number }) {
  switch (id) {
    case "hook": return <HookScene frame={frame} fps={fps} />;
    case "value": return <ValueScene frame={frame} fps={fps} />;
    case "map": return <MapScene frame={frame} fps={fps} />;
    case "abstractions": return <AbstractionsScene frame={frame} fps={fps} />;
    case "query": return <QueryScene frame={frame} fps={fps} />;
    case "trace": return <TraceScene frame={frame} fps={fps} />;
    case "joins": return <JoinScene frame={frame} fps={fps} />;
    case "durable": return <DurableScene frame={frame} fps={fps} />;
    case "close": return <CloseScene frame={frame} fps={fps} />;
  }
}

const ExplainerScene: React.FC<{ sceneIndex: number }> = ({ sceneIndex }) => {
  const localFrame = useCurrentFrame();
  const { fps } = useVideoConfig();
  const sceneDuration = EXPLAINER_SCENE_FRAMES[sceneIndex];
  const isFirst = sceneIndex === 0;
  const isLast = sceneIndex === SCENES.length - 1;
  const sceneFrame = Math.max(0, localFrame - (isFirst ? 0 : TRANSITION_FRAMES));
  const fadeIn = ease(localFrame, 0, isFirst ? TRANSITION_FRAMES : TRANSITION_FRAMES * 2);
  const fadeOut = isLast
    ? 1
    : 1 - ease(localFrame, isFirst ? sceneDuration - TRANSITION_FRAMES : sceneDuration, TRANSITION_FRAMES * 2);
  const visibility = Math.min(fadeIn, fadeOut);
  const visualFrame = localFrame;
  const cameraProgress = clamp01(interpolate(
    visualFrame,
    [0, Math.max(1, sceneDuration - EXPLAINER_HOLD_FRAMES)],
    [0, 1],
    { extrapolateLeft: "clamp", extrapolateRight: "clamp" },
  ));
  const camera = cameraAt(SCENES[sceneIndex].id, cameraProgress);
  const hasCameraMove = SCENES[sceneIndex].id !== "hook";
  const captionVisible = isFirst || localFrame >= TRANSITION_FRAMES;
  const globalFrame = EXPLAINER_SCENE_STARTS[sceneIndex] + sceneFrame;
  return (
    <AbsoluteFill style={{ opacity: visibility }}>
      <Base sceneIndex={sceneIndex} frame={sceneFrame} globalFrame={globalFrame} captionVisible={captionVisible}>
        <div
          style={{
            position: "absolute",
            inset: 0,
            transformOrigin: hasCameraMove ? "0 0" : undefined,
            transform: hasCameraMove
              ? `translate3d(${960 - camera.x * camera.scale}px, ${540 - camera.y * camera.scale}px, 0) scale(${camera.scale})`
              : undefined,
            backfaceVisibility: hasCameraMove ? "hidden" : undefined,
            willChange: hasCameraMove ? "transform" : undefined,
          }}
        >
          <SceneContent id={SCENES[sceneIndex].id} frame={visualFrame} fps={fps} />
        </div>
      </Base>
    </AbsoluteFill>
  );
};

export const CompanyOSExplainer: React.FC = () => (
  <AbsoluteFill
    style={{
      backgroundColor: C.ink,
      backgroundImage: `linear-gradient(180deg, rgba(4,9,14,.18), transparent 25%, transparent 72%, rgba(3,7,11,.78)), radial-gradient(ellipse at 80% 33%, ${C.mint}0c 0%, transparent 36%), radial-gradient(ellipse at 8% 88%, ${C.blue}06 0%, transparent 37%), linear-gradient(130deg, #111619 0%, ${C.ink} 57%, #080a0c 100%)`,
      boxShadow: "inset 0 0 180px rgba(0,0,0,.28)",
    }}
  >
    {SCENES.map((scene, index) => {
      const isFirst = index === 0;
      const isLast = index === SCENES.length - 1;
      const from = isFirst ? 0 : EXPLAINER_SCENE_STARTS[index] - TRANSITION_FRAMES;
      const duration = isFirst || isLast
        ? EXPLAINER_SCENE_FRAMES[index] + TRANSITION_FRAMES
        : EXPLAINER_SCENE_FRAMES[index] + TRANSITION_FRAMES * 2;
      return (
        <Sequence key={scene.id} from={from} durationInFrames={duration}>
          <ExplainerScene sceneIndex={index} />
        </Sequence>
      );
    })}
  </AbsoluteFill>
);
