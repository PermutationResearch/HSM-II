"use client";

import { useEffect, useMemo, useRef, useState, type MouseEvent } from "react";
import type { AgentPixelLaneId, AgentPixelScene } from "@/app/lib/agent-pixels";
import { isNumberValue, isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonValue } from "@/app/lib/json-value";

const ASSET_URL = "/assets/company-os-pixels/company-office-layout.json";
const AGENT_PIXELS_ASSET_ROOT = "/assets/company-os-pixels/vendor/agent-pixels";
const AGENT_PIXELS_CHARACTER_COUNT = 50;
const CHARACTER_FRAME_WIDTH = 16;
const CHARACTER_FRAME_HEIGHT = 32;
const CHARACTER_RENDER_SCALE = 2;
const FALLBACK_SIZE = { width: 1240, height: 700 };

type PixelRoom = {
  id: AgentPixelLaneId;
  name: string;
  x: number;
  y: number;
  w: number;
  h: number;
  floor: string;
  floor_alt: string;
  wall: string;
  accent: string;
};

type PixelFurniture = {
  kind:
    | "arcade"
    | "board_table"
    | "bookshelf"
    | "coffee_table"
    | "desk_cluster"
    | "plant"
    | "pool"
    | "server_rack"
    | "sofa"
    | "water_cooler"
    | "whiteboard";
  lane: AgentPixelLaneId;
  x: number;
  y: number;
  w: number;
  h: number;
};

type PixelOfficeLayout = {
  schema: string;
  tile_size: number;
  canvas: { width: number; height: number };
  rooms: PixelRoom[];
  furniture: PixelFurniture[];
};

type LaneTaskCounts = {
  ready: number;
  running: number;
  waiting_approval: number;
  blocked: number;
  learning: number;
};

type PixelPoint = { x: number; y: number };

type CompanyPixelOfficeCanvasProps = {
  scene: AgentPixelScene;
  selectedLane: AgentPixelLaneId;
  loading: boolean;
  onSelectLane: (lane: AgentPixelLaneId) => void;
};

const FALLBACK_LAYOUT: PixelOfficeLayout = {
  schema: "company_os.pixel_office.layout.fallback.v1",
  tile_size: 16,
  canvas: FALLBACK_SIZE,
  rooms: [
    {
      id: "running",
      name: "Execution desks",
      x: 250,
      y: 118,
      w: 430,
      h: 265,
      floor: "#6d4729",
      floor_alt: "#7b5230",
      wall: "#111923",
      accent: "#7dd3fc",
    },
    {
      id: "ready",
      name: "Ready lounge",
      x: 82,
      y: 398,
      w: 335,
      h: 190,
      floor: "#7c4a73",
      floor_alt: "#89577f",
      wall: "#111923",
      accent: "#d8dee9",
    },
    {
      id: "learning",
      name: "Learning archive",
      x: 640,
      y: 72,
      w: 276,
      h: 166,
      floor: "#34546a",
      floor_alt: "#3d6077",
      wall: "#111923",
      accent: "#86efac",
    },
    {
      id: "waiting_approval",
      name: "Approval table",
      x: 676,
      y: 302,
      w: 360,
      h: 196,
      floor: "#35576d",
      floor_alt: "#3e637b",
      wall: "#111923",
      accent: "#fbbf24",
    },
    {
      id: "blocked",
      name: "Blocked bay",
      x: 910,
      y: 120,
      w: 168,
      h: 180,
      floor: "#7d7369",
      floor_alt: "#8b8178",
      wall: "#111923",
      accent: "#fb7185",
    },
  ],
  furniture: [
    { kind: "desk_cluster", lane: "running", x: 298, y: 194, w: 138, h: 58 },
    { kind: "desk_cluster", lane: "running", x: 478, y: 188, w: 138, h: 58 },
    { kind: "desk_cluster", lane: "running", x: 344, y: 294, w: 138, h: 58 },
    { kind: "bookshelf", lane: "running", x: 284, y: 142, w: 66, h: 70 },
    { kind: "bookshelf", lane: "running", x: 552, y: 138, w: 70, h: 70 },
    { kind: "plant", lane: "running", x: 268, y: 262, w: 34, h: 58 },
    { kind: "pool", lane: "ready", x: 202, y: 458, w: 132, h: 58 },
    { kind: "arcade", lane: "ready", x: 128, y: 430, w: 42, h: 76 },
    { kind: "plant", lane: "ready", x: 96, y: 520, w: 34, h: 58 },
    { kind: "sofa", lane: "learning", x: 706, y: 120, w: 128, h: 46 },
    { kind: "coffee_table", lane: "learning", x: 742, y: 176, w: 70, h: 34 },
    { kind: "plant", lane: "learning", x: 842, y: 110, w: 34, h: 58 },
    { kind: "board_table", lane: "waiting_approval", x: 738, y: 360, w: 188, h: 72 },
    { kind: "whiteboard", lane: "waiting_approval", x: 812, y: 322, w: 112, h: 28 },
    { kind: "plant", lane: "waiting_approval", x: 976, y: 404, w: 34, h: 58 },
    { kind: "server_rack", lane: "blocked", x: 936, y: 150, w: 38, h: 74 },
    { kind: "server_rack", lane: "blocked", x: 990, y: 148, w: 38, h: 74 },
    { kind: "water_cooler", lane: "blocked", x: 1036, y: 170, w: 28, h: 60 },
  ],
};

const AGENT_PALETTES = [
  { body: "#79b8ff", hair: "#1f2937", accent: "#dbeafe" },
  { body: "#8ce99a", hair: "#3b2f2f", accent: "#dcfce7" },
  { body: "#ffd166", hair: "#5c3b1e", accent: "#fff7cc" },
  { body: "#ff8fab", hair: "#35111d", accent: "#ffe4ec" },
  { body: "#c5a3ff", hair: "#29134d", accent: "#efe7ff" },
  { body: "#64d2ff", hair: "#14213d", accent: "#e0f7ff" },
  { body: "#f4a261", hair: "#2d1b12", accent: "#ffe8d0" },
  { body: "#d0f4de", hair: "#23352a", accent: "#f0fff5" },
];

const PIXEL_LANE_IDS: ReadonlySet<string> = new Set([
  "ready",
  "running",
  "waiting_approval",
  "blocked",
  "learning",
]);

const PIXEL_FURNITURE_KINDS: ReadonlySet<string> = new Set([
  "arcade",
  "board_table",
  "bookshelf",
  "coffee_table",
  "desk_cluster",
  "plant",
  "pool",
  "server_rack",
  "sofa",
  "water_cooler",
  "whiteboard",
]);

function isPixelLaneId(value: JsonValue | undefined): value is AgentPixelLaneId {
  return isStringValue(value) && PIXEL_LANE_IDS.has(value);
}

function isPixelFurnitureKind(value: JsonValue | undefined): value is PixelFurniture["kind"] {
  return isStringValue(value) && PIXEL_FURNITURE_KINDS.has(value);
}

function finiteNumberOr(value: JsonValue | undefined, fallback: number): number {
  return isNumberValue(value) && Number.isFinite(value) ? value : fallback;
}

function parsePixelRoom(value: JsonValue): PixelRoom | null {
  if (
    !isRecordValue(value) ||
    !isPixelLaneId(value.id) ||
    !isStringValue(value.name) ||
    !isNumberValue(value.x) ||
    !isNumberValue(value.y) ||
    !isNumberValue(value.w) ||
    !isNumberValue(value.h) ||
    !isStringValue(value.floor) ||
    !isStringValue(value.floor_alt) ||
    !isStringValue(value.wall) ||
    !isStringValue(value.accent)
  ) {
    return null;
  }
  return {
    id: value.id,
    name: value.name,
    x: value.x,
    y: value.y,
    w: value.w,
    h: value.h,
    floor: value.floor,
    floor_alt: value.floor_alt,
    wall: value.wall,
    accent: value.accent,
  };
}

function parsePixelFurniture(value: JsonValue): PixelFurniture | null {
  if (
    !isRecordValue(value) ||
    !isPixelFurnitureKind(value.kind) ||
    !isPixelLaneId(value.lane) ||
    !isNumberValue(value.x) ||
    !isNumberValue(value.y) ||
    !isNumberValue(value.w) ||
    !isNumberValue(value.h)
  ) {
    return null;
  }
  return {
    kind: value.kind,
    lane: value.lane,
    x: value.x,
    y: value.y,
    w: value.w,
    h: value.h,
  };
}

function normalizeLayout(value: JsonValue | null): PixelOfficeLayout {
  if (!isRecordValue(value) || !Array.isArray(value.rooms) || !Array.isArray(value.furniture)) {
    return FALLBACK_LAYOUT;
  }
  const rooms = value.rooms.map(parsePixelRoom).filter((room): room is PixelRoom => room !== null);
  const furniture = value.furniture.map(parsePixelFurniture).filter((item): item is PixelFurniture => item !== null);
  const canvas = isRecordValue(value.canvas) ? value.canvas : undefined;
  return {
    schema: isStringValue(value.schema) ? value.schema : FALLBACK_LAYOUT.schema,
    tile_size: finiteNumberOr(value.tile_size, FALLBACK_LAYOUT.tile_size),
    canvas: {
      width: finiteNumberOr(canvas?.width, FALLBACK_SIZE.width),
      height: finiteNumberOr(canvas?.height, FALLBACK_SIZE.height),
    },
    rooms,
    furniture,
  };
}

function rect(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  color: string | CanvasGradient,
) {
  ctx.fillStyle = color;
  ctx.fillRect(Math.round(x), Math.round(y), Math.round(w), Math.round(h));
}

function strokeRect(ctx: CanvasRenderingContext2D, x: number, y: number, w: number, h: number, color: string, lineWidth = 2) {
  ctx.strokeStyle = color;
  ctx.lineWidth = lineWidth;
  ctx.strokeRect(Math.round(x) + 0.5, Math.round(y) + 0.5, Math.round(w), Math.round(h));
}

function drawTileFloor(ctx: CanvasRenderingContext2D, room: PixelRoom, tile: number) {
  rect(ctx, room.x, room.y, room.w, room.h, room.floor);
  for (let y = room.y; y < room.y + room.h; y += tile) {
    for (let x = room.x; x < room.x + room.w; x += tile) {
      if (((x + y) / tile) % 2 === 0) {
        rect(ctx, x, y, tile, tile, room.floor_alt);
      }
    }
  }
  ctx.strokeStyle = "rgba(255,255,255,.08)";
  ctx.lineWidth = 1;
  for (let x = room.x; x <= room.x + room.w; x += tile) {
    ctx.beginPath();
    ctx.moveTo(Math.round(x) + 0.5, room.y);
    ctx.lineTo(Math.round(x) + 0.5, room.y + room.h);
    ctx.stroke();
  }
  for (let y = room.y; y <= room.y + room.h; y += tile) {
    ctx.beginPath();
    ctx.moveTo(room.x, Math.round(y) + 0.5);
    ctx.lineTo(room.x + room.w, Math.round(y) + 0.5);
    ctx.stroke();
  }
}

function drawRoom(ctx: CanvasRenderingContext2D, room: PixelRoom, tile: number, selected: boolean, taskCount: number) {
  ctx.save();
  ctx.shadowColor = selected ? "rgba(125,211,252,.36)" : "rgba(0,0,0,.48)";
  ctx.shadowBlur = 0;
  ctx.shadowOffsetX = selected ? 16 : 12;
  ctx.shadowOffsetY = selected ? 16 : 12;
  rect(ctx, room.x - 14, room.y - 22, room.w + 28, room.h + 36, "#06090f");
  ctx.restore();

  rect(ctx, room.x - 14, room.y - 22, room.w + 28, 22, room.wall);
  rect(ctx, room.x - 14, room.y - 22, 14, room.h + 36, room.wall);
  rect(ctx, room.x + room.w, room.y - 22, 14, room.h + 36, "#081019");
  rect(ctx, room.x - 14, room.y + room.h, room.w + 28, 14, "#081019");
  drawTileFloor(ctx, room, tile);
  strokeRect(ctx, room.x - 14, room.y - 22, room.w + 28, room.h + 36, selected ? "#f8fafc" : "#020617", selected ? 3 : 2);
  rect(ctx, room.x, room.y, room.w, 5, room.accent);

  const plateWidth = Math.min(room.w - 20, Math.max(150, room.name.length * 8 + 42));
  rect(ctx, room.x + 12, room.y + 12, plateWidth, 44, "rgba(3,7,18,.62)");
  rect(ctx, room.x + 12, room.y + 12, 4, 44, room.accent);
  ctx.font = "10px ui-monospace, SFMono-Regular, Menlo, monospace";
  ctx.fillStyle = "rgba(255,255,255,.58)";
  ctx.fillText(room.id.replace(/_/g, " ").toUpperCase(), room.x + 24, room.y + 28);
  ctx.font = "600 15px system-ui, sans-serif";
  ctx.fillStyle = "#f8fafc";
  ctx.fillText(room.name, room.x + 24, room.y + 49);
  rect(ctx, room.x + room.w - 44, room.y + 14, 30, 22, "rgba(0,0,0,.56)");
  ctx.font = "12px ui-monospace, SFMono-Regular, Menlo, monospace";
  ctx.fillStyle = room.accent;
  ctx.fillText(String(taskCount), room.x + room.w - 34, room.y + 29);
}

function drawRoomLabel(ctx: CanvasRenderingContext2D, room: PixelRoom, taskCount: number) {
  const plateWidth = Math.min(room.w - 20, Math.max(150, room.name.length * 8 + 42));
  rect(ctx, room.x + 12, room.y + 12, plateWidth, 44, "rgba(3,7,18,.72)");
  rect(ctx, room.x + 12, room.y + 12, 4, 44, room.accent);
  ctx.font = "10px ui-monospace, SFMono-Regular, Menlo, monospace";
  ctx.fillStyle = "rgba(255,255,255,.62)";
  ctx.fillText(room.id.replace(/_/g, " ").toUpperCase(), room.x + 24, room.y + 28);
  ctx.font = "600 15px system-ui, sans-serif";
  ctx.fillStyle = "#f8fafc";
  ctx.fillText(room.name, room.x + 24, room.y + 49);
  rect(ctx, room.x + room.w - 44, room.y + 14, 30, 22, "rgba(0,0,0,.62)");
  ctx.font = "12px ui-monospace, SFMono-Regular, Menlo, monospace";
  ctx.fillStyle = room.accent;
  ctx.fillText(String(taskCount), room.x + room.w - 34, room.y + 29);
}

function drawMonitor(ctx: CanvasRenderingContext2D, x: number, y: number, color = "#bfdbfe") {
  rect(ctx, x, y, 24, 17, "#d8dee9");
  rect(ctx, x + 3, y + 3, 18, 10, color);
  rect(ctx, x + 10, y + 17, 4, 7, "#9ca3af");
  rect(ctx, x + 5, y + 24, 14, 3, "#6b7280");
}

function drawPlant(ctx: CanvasRenderingContext2D, f: PixelFurniture) {
  rect(ctx, f.x + 10, f.y + f.h - 14, 18, 14, "#8b5a2b");
  rect(ctx, f.x + 6, f.y + 18, 8, 25, "#2f9e44");
  rect(ctx, f.x + 18, f.y + 5, 8, 38, "#40c057");
  rect(ctx, f.x + 28, f.y + 20, 8, 24, "#2b8a3e");
  rect(ctx, f.x + 12, f.y + 10, 16, 8, "#37b24d");
}

function drawFurniture(ctx: CanvasRenderingContext2D, f: PixelFurniture) {
  if (f.kind === "desk_cluster") {
    rect(ctx, f.x, f.y + 12, f.w, f.h - 12, "#9a6a36");
    rect(ctx, f.x + 8, f.y + 18, f.w - 16, f.h - 26, "#c18a45");
    strokeRect(ctx, f.x, f.y + 12, f.w, f.h - 12, "#3b2412", 2);
    drawMonitor(ctx, f.x + 30, f.y + 2);
    drawMonitor(ctx, f.x + 84, f.y);
    rect(ctx, f.x + 18, f.y + f.h + 2, 20, 12, "#5b4636");
    rect(ctx, f.x + 98, f.y + f.h + 2, 20, 12, "#5b4636");
    rect(ctx, f.x + 56, f.y + 28, 14, 10, "#2f9e44");
    return;
  }
  if (f.kind === "bookshelf") {
    rect(ctx, f.x, f.y, f.w, f.h, "#7c4a24");
    for (let yy = 8; yy < f.h - 6; yy += 18) {
      rect(ctx, f.x + 6, f.y + yy, f.w - 12, 4, "#3b2412");
      for (let xx = 10; xx < f.w - 8; xx += 11) {
        rect(ctx, f.x + xx, f.y + yy - 7, 6, 10, ["#ef4444", "#22c55e", "#3b82f6", "#f59e0b"][xx % 4]);
      }
    }
    strokeRect(ctx, f.x, f.y, f.w, f.h, "#3b2412", 2);
    return;
  }
  if (f.kind === "plant") {
    drawPlant(ctx, f);
    return;
  }
  if (f.kind === "pool") {
    rect(ctx, f.x, f.y, f.w, f.h, "#3b2412");
    rect(ctx, f.x + 8, f.y + 8, f.w - 16, f.h - 16, "#0f7b4f");
    strokeRect(ctx, f.x, f.y, f.w, f.h, "#1c1209", 3);
    [["#ef4444", 32, 25], ["#fbbf24", 54, 18], ["#e5e7eb", 74, 31], ["#8b5cf6", 98, 22]].forEach(
      ([color, ox, oy]) => rect(ctx, f.x + Number(ox), f.y + Number(oy), 7, 7, String(color)),
    );
    rect(ctx, f.x + 32, f.y + 39, 78, 4, "#d6a354");
    return;
  }
  if (f.kind === "arcade") {
    rect(ctx, f.x, f.y, f.w, f.h, "#2e1065");
    rect(ctx, f.x + 7, f.y + 12, f.w - 14, 28, "#67e8f9");
    rect(ctx, f.x + 10, f.y + 48, 9, 5, "#ef4444");
    rect(ctx, f.x + 23, f.y + 48, 9, 5, "#fbbf24");
    strokeRect(ctx, f.x, f.y, f.w, f.h, "#16062f", 3);
    return;
  }
  if (f.kind === "sofa") {
    rect(ctx, f.x, f.y + 12, f.w, f.h - 12, "#be3455");
    rect(ctx, f.x + 12, f.y, f.w - 24, 24, "#d14b68");
    rect(ctx, f.x + 8, f.y + 30, f.w - 16, 10, "#7f1d35");
    strokeRect(ctx, f.x, f.y + 8, f.w, f.h - 8, "#4c1020", 2);
    return;
  }
  if (f.kind === "coffee_table") {
    rect(ctx, f.x, f.y, f.w, f.h, "#94602d");
    rect(ctx, f.x + 10, f.y + 8, f.w - 20, f.h - 16, "#b7793d");
    rect(ctx, f.x + 30, f.y + 12, 12, 8, "#f8fafc");
    return;
  }
  if (f.kind === "board_table") {
    rect(ctx, f.x, f.y, f.w, f.h, "#8a5a2b");
    rect(ctx, f.x + 10, f.y + 10, f.w - 20, f.h - 20, "#b7793d");
    strokeRect(ctx, f.x, f.y, f.w, f.h, "#3b2412", 3);
    for (let x = f.x + 20; x < f.x + f.w - 20; x += 34) {
      rect(ctx, x, f.y - 20, 22, 16, "#3f6212");
      rect(ctx, x, f.y + f.h + 4, 22, 16, "#3f6212");
    }
    return;
  }
  if (f.kind === "whiteboard") {
    rect(ctx, f.x, f.y, f.w, f.h, "#e5e7eb");
    rect(ctx, f.x + 10, f.y + 9, f.w - 24, 2, "#64748b");
    rect(ctx, f.x + 36, f.y + 17, f.w - 54, 2, "#64748b");
    strokeRect(ctx, f.x, f.y, f.w, f.h, "#334155", 2);
    return;
  }
  if (f.kind === "server_rack") {
    rect(ctx, f.x, f.y, f.w, f.h, "#22252d");
    for (let y = f.y + 8; y < f.y + f.h - 8; y += 15) {
      rect(ctx, f.x + 7, y, f.w - 14, 7, "#0f172a");
      rect(ctx, f.x + 12, y + 2, 4, 3, y % 2 === 0 ? "#22c55e" : "#ef4444");
    }
    strokeRect(ctx, f.x, f.y, f.w, f.h, "#020617", 2);
    return;
  }
  if (f.kind === "water_cooler") {
    rect(ctx, f.x + 6, f.y + 23, 18, 34, "#e5e7eb");
    rect(ctx, f.x + 5, f.y, 20, 23, "#93c5fd");
    strokeRect(ctx, f.x + 5, f.y, 20, 57, "#334155", 2);
  }
}

function roomForLane(layout: PixelOfficeLayout, lane: AgentPixelLaneId): PixelRoom {
  return layout.rooms.find((room) => room.id === lane) ?? layout.rooms[0] ?? FALLBACK_LAYOUT.rooms[0];
}

function pointInRoom(room: PixelRoom, x: number, y: number): boolean {
  return x >= room.x - 12 && x <= room.x + room.w + 12 && y >= room.y - 18 && y <= room.y + room.h + 12;
}

function laneTaskCounts(scene: AgentPixelScene): LaneTaskCounts {
  return {
    ready: scene.tasks.filter((task) => task.lane === "ready").length,
    running: scene.tasks.filter((task) => task.lane === "running").length,
    waiting_approval: scene.tasks.filter((task) => task.lane === "waiting_approval").length,
    blocked: scene.tasks.filter((task) => task.lane === "blocked").length,
    learning: scene.tasks.filter((task) => task.lane === "learning").length,
  };
}

function slotPoint(room: PixelRoom, slot: number): PixelPoint {
  const cols = Math.max(2, Math.floor(room.w / 78));
  const x = room.x + 54 + (slot % cols) * 72;
  const y = room.y + 72 + Math.floor(slot / cols) * 56;
  return {
    x: Math.min(room.x + room.w - 42, x),
    y: Math.min(room.y + room.h - 34, y),
  };
}

function drawTaskMarker(ctx: CanvasRenderingContext2D, x: number, y: number, proof: string) {
  const color = proof === "attached" ? "#86efac" : proof === "partial" ? "#7dd3fc" : "#fbbf24";
  rect(ctx, x, y, 12, 12, color);
  rect(ctx, x + 3, y + 3, 6, 2, "#020617");
  rect(ctx, x + 3, y + 7, 5, 2, "#020617");
  strokeRect(ctx, x, y, 12, 12, "#020617", 1);
}

function drawAgent(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  name: string,
  sprite: number,
  status: string,
  bob: number,
  spriteImage?: HTMLImageElement,
) {
  const palette = AGENT_PALETTES[sprite % AGENT_PALETTES.length];
  const px = Math.round(x);
  const py = Math.round(y + bob);
  rect(ctx, px - 16, py + 28, 32, 7, "rgba(0,0,0,.35)");
  if (spriteImage?.complete && spriteImage.naturalWidth > 0) {
    const frame = Math.abs(sprite) % 7;
    ctx.drawImage(
      spriteImage,
      frame * CHARACTER_FRAME_WIDTH,
      0,
      CHARACTER_FRAME_WIDTH,
      CHARACTER_FRAME_HEIGHT,
      px - (CHARACTER_FRAME_WIDTH * CHARACTER_RENDER_SCALE) / 2,
      py - CHARACTER_FRAME_HEIGHT * CHARACTER_RENDER_SCALE + 31,
      CHARACTER_FRAME_WIDTH * CHARACTER_RENDER_SCALE,
      CHARACTER_FRAME_HEIGHT * CHARACTER_RENDER_SCALE,
    );
  } else {
    rect(ctx, px - 7, py + 20, 6, 13, "#1f2937");
    rect(ctx, px + 2, py + 20, 6, 13, "#1f2937");
    rect(ctx, px - 11, py + 2, 22, 25, palette.body);
    rect(ctx, px - 14, py + 5, 5, 15, palette.accent);
    rect(ctx, px + 9, py + 5, 5, 15, palette.accent);
    rect(ctx, px - 10, py - 17, 20, 20, "#f3c7a6");
    rect(ctx, px - 12, py - 21, 24, 9, palette.hair);
    rect(ctx, px - 10, py - 13, 4, 4, "#111827");
    rect(ctx, px + 6, py - 13, 4, 4, "#111827");
    rect(ctx, px - 3, py - 6, 7, 2, "#8b3a2d");
    strokeRect(ctx, px - 12, py - 21, 24, 48, "#020617", 2);
  }

  const statusColor = status === "halt" ? "#fb7185" : status === "review" ? "#fbbf24" : "#86efac";
  rect(ctx, px + 11, py - 22, 8, 8, statusColor);
  strokeRect(ctx, px + 11, py - 22, 8, 8, "#020617", 1);

  ctx.font = "10px ui-monospace, SFMono-Regular, Menlo, monospace";
  const label = name.length > 12 ? `${name.slice(0, 9)}...` : name;
  const width = Math.max(42, ctx.measureText(label).width + 10);
  rect(ctx, px - width / 2, py + 39, width, 16, "rgba(0,0,0,.74)");
  ctx.fillStyle = "#f8fafc";
  ctx.fillText(label, px - width / 2 + 5, py + 51);
}

function roomCenter(room: PixelRoom): PixelPoint {
  return { x: room.x + room.w / 2, y: room.y + room.h / 2 };
}

function drawHall(ctx: CanvasRenderingContext2D, x: number, y: number, w: number, h: number) {
  rect(ctx, x, y, w, h, "#0d1420");
  for (let yy = y; yy < y + h; yy += 24) {
    for (let xx = x; xx < x + w; xx += 24) {
      rect(ctx, xx, yy, 24, 24, ((xx + yy) / 24) % 2 === 0 ? "#101a28" : "#0a111c");
    }
  }
  strokeRect(ctx, x, y, w, h, "rgba(148,163,184,.18)", 2);
}

function drawCorridors(ctx: CanvasRenderingContext2D, layout: PixelOfficeLayout) {
  const running = layout.rooms.find((room) => room.id === "running");
  const ready = layout.rooms.find((room) => room.id === "ready");
  const learning = layout.rooms.find((room) => room.id === "learning");
  const approval = layout.rooms.find((room) => room.id === "waiting_approval");
  const blocked = layout.rooms.find((room) => room.id === "blocked");
  if (!running || !ready || !learning || !approval || !blocked) return;

  const hub = { x: running.x + running.w + 44, y: running.y + running.h + 62 };
  const r = roomCenter(running);
  const yMid = Math.round(hub.y - 18);
  drawHall(ctx, Math.min(r.x, hub.x), yMid, Math.abs(hub.x - r.x) + 44, 42);

  const readyCenter = roomCenter(ready);
  drawHall(ctx, Math.min(readyCenter.x, hub.x), yMid, Math.abs(hub.x - readyCenter.x) + 36, 42);
  drawHall(ctx, readyCenter.x - 18, Math.min(readyCenter.y, yMid), 36, Math.abs(yMid - readyCenter.y) + 42);

  const approvalCenter = roomCenter(approval);
  drawHall(ctx, hub.x - 18, Math.min(hub.y, approvalCenter.y), 36, Math.abs(approvalCenter.y - hub.y) + 36);
  drawHall(ctx, Math.min(hub.x, approvalCenter.x), approvalCenter.y - 18, Math.abs(approvalCenter.x - hub.x) + 36, 36);

  const learningCenter = roomCenter(learning);
  drawHall(ctx, hub.x - 18, Math.min(learningCenter.y, hub.y), 36, Math.abs(hub.y - learningCenter.y) + 40);
  drawHall(ctx, Math.min(hub.x, learningCenter.x), learningCenter.y - 18, Math.abs(learningCenter.x - hub.x) + 36, 36);

  const blockedCenter = roomCenter(blocked);
  drawHall(ctx, Math.min(learningCenter.x, blockedCenter.x), blockedCenter.y - 16, Math.abs(blockedCenter.x - learningCenter.x) + 32, 32);
}

function drawCameraOverlay(ctx: CanvasRenderingContext2D, width: number, height: number, loading: boolean, summary: AgentPixelScene["summary"]) {
  const vignette = ctx.createRadialGradient(width / 2, height / 2, height * 0.12, width / 2, height / 2, height * 0.78);
  vignette.addColorStop(0, "rgba(0,0,0,0)");
  vignette.addColorStop(1, "rgba(0,0,0,.58)");
  rect(ctx, 0, 0, width, height, vignette);

  ctx.fillStyle = "rgba(255,255,255,.026)";
  for (let y = 0; y < height; y += 5) ctx.fillRect(0, y, width, 1);

  ctx.strokeStyle = "rgba(255,255,255,.78)";
  ctx.lineWidth = 2;
  const l = 56;
  const m = 22;
  ctx.beginPath();
  ctx.moveTo(m, m + l);
  ctx.lineTo(m, m);
  ctx.lineTo(m + l, m);
  ctx.moveTo(width - m - l, m);
  ctx.lineTo(width - m, m);
  ctx.lineTo(width - m, m + l);
  ctx.moveTo(m, height - m - l);
  ctx.lineTo(m, height - m);
  ctx.lineTo(m + l, height - m);
  ctx.moveTo(width - m - l, height - m);
  ctx.lineTo(width - m, height - m);
  ctx.lineTo(width - m, height - m - l);
  ctx.stroke();

  rect(ctx, 34, 30, 238, 34, "rgba(0,0,0,.66)");
  rect(ctx, 50, 43, 8, 8, loading ? "#fbbf24" : "#fb7185");
  ctx.font = "11px ui-monospace, SFMono-Regular, Menlo, monospace";
  ctx.fillStyle = "#f8fafc";
  ctx.fillText(loading ? "LOADING COMPANY CAMERA" : "COMPANY CAMERA 01", 68, 51);
  rect(ctx, width - 292, 30, 258, 34, "rgba(0,0,0,.54)");
  ctx.fillStyle = "rgba(248,250,252,.75)";
  ctx.fillText(`AGENTS ${summary.agents}  RUN ${summary.running}  REVIEW ${summary.waitingApproval}`, width - 276, 51);
}

function renderOffice(
  ctx: CanvasRenderingContext2D,
  layout: PixelOfficeLayout,
  scene: AgentPixelScene,
  selectedLane: AgentPixelLaneId,
  loading: boolean,
  time: number,
  characterSprites: HTMLImageElement[],
) {
  const width = layout.canvas.width;
  const height = layout.canvas.height;
  rect(ctx, 0, 0, width, height, "#05070c");

  for (let y = 0; y < height; y += layout.tile_size) {
    for (let x = 0; x < width; x += layout.tile_size) {
      rect(ctx, x, y, layout.tile_size, layout.tile_size, ((x + y) / layout.tile_size) % 2 === 0 ? "#080e17" : "#0c1420");
    }
  }

  drawCorridors(ctx, layout);

  const counts = laneTaskCounts(scene);
  for (const room of layout.rooms) {
    drawRoom(ctx, room, layout.tile_size, room.id === selectedLane, counts[room.id]);
  }
  for (const item of layout.furniture) drawFurniture(ctx, item);
  for (const room of layout.rooms) drawRoomLabel(ctx, room, counts[room.id]);

  const taskLaneSlots = new Map<AgentPixelLaneId, number>();
  for (const task of scene.tasks.slice(0, 48)) {
    const room = roomForLane(layout, task.lane);
    const slot = taskLaneSlots.get(task.lane) ?? 0;
    taskLaneSlots.set(task.lane, slot + 1);
    const cols = Math.max(2, Math.floor(room.w / 42));
    const x = room.x + 20 + (slot % cols) * 30;
    const y = room.y + room.h - 28 - Math.floor(slot / cols) * 18;
    drawTaskMarker(ctx, x, y, task.proof);
  }

  const agentLaneSlots = new Map<AgentPixelLaneId, number>();
  for (const agent of scene.agents) {
    const room = roomForLane(layout, agent.lane);
    const slot = agentLaneSlots.get(agent.lane) ?? 0;
    agentLaneSlots.set(agent.lane, slot + 1);
    const point = slotPoint(room, slot);
    const bob = Math.sin(time / 460 + agent.sprite) * 1.8;
    const spriteImage = characterSprites[agent.sprite % characterSprites.length];
    drawAgent(ctx, point.x, point.y, agent.name, agent.sprite, agent.security, bob, spriteImage);
  }

  drawCameraOverlay(ctx, width, height, loading, scene.summary);
}

export function CompanyPixelOfficeCanvas({
  scene,
  selectedLane,
  loading,
  onSelectLane,
}: CompanyPixelOfficeCanvasProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const [layout, setLayout] = useState<PixelOfficeLayout>(FALLBACK_LAYOUT);
  const [characterSprites, setCharacterSprites] = useState<HTMLImageElement[]>([]);

  useEffect(() => {
    let cancelled = false;
    void fetch(ASSET_URL, { cache: "no-store" })
      .then((res) => (res.ok ? res.json() : null))
      .then((json) => {
        if (!cancelled) setLayout(normalizeLayout(json));
      })
      .catch(() => {
        if (!cancelled) setLayout(FALLBACK_LAYOUT);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    let cancelled = false;
    const images = Array.from({ length: AGENT_PIXELS_CHARACTER_COUNT }, (_, index) => {
      const image = new Image();
      image.src = `${AGENT_PIXELS_ASSET_ROOT}/characters/char_${index}.png`;
      return image;
    });

    Promise.allSettled(
      images.map(
        (image) =>
          new Promise<void>((resolve) => {
            if (image.complete && image.naturalWidth > 0) {
              resolve();
              return;
            }
            image.onload = () => resolve();
            image.onerror = () => resolve();
          }),
      ),
    ).then(() => {
      if (!cancelled) {
        setCharacterSprites(images.filter((image) => image.complete && image.naturalWidth > 0));
      }
    });

    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    canvas.width = layout.canvas.width * dpr;
    canvas.height = layout.canvas.height * dpr;
    canvas.style.width = "100%";
    canvas.style.height = "auto";
    ctx.imageSmoothingEnabled = false;
    let frame = 0;
    let stopped = false;
    const reduceMotion = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;

    function draw(time = 0) {
      if (!ctx) return;
      ctx.save();
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.imageSmoothingEnabled = false;
      renderOffice(ctx, layout, scene, selectedLane, loading, time, characterSprites);
      ctx.restore();
      if (!stopped && !reduceMotion) frame = window.requestAnimationFrame(draw);
    }

    draw(0);
    return () => {
      stopped = true;
      if (frame) window.cancelAnimationFrame(frame);
    };
  }, [characterSprites, layout, loading, scene, selectedLane]);

  const roomButtons = useMemo(() => layout.rooms, [layout.rooms]);

  function handleCanvasClick(event: MouseEvent<HTMLCanvasElement>) {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const rectBounds = canvas.getBoundingClientRect();
    const x = ((event.clientX - rectBounds.left) / rectBounds.width) * layout.canvas.width;
    const y = ((event.clientY - rectBounds.top) / rectBounds.height) * layout.canvas.height;
    const room = layout.rooms.find((candidate) => pointInRoom(candidate, x, y));
    if (room) onSelectLane(room.id);
  }

  return (
    <div className="space-y-3">
      <div className="rounded-md border border-admin-border bg-[#05070a] p-2 shadow-[0_18px_70px_rgba(0,0,0,.34)]" data-testid="agent-pixels-map">
        <canvas
          ref={canvasRef}
          className="block h-auto w-full cursor-crosshair rounded-[3px]"
          role="img"
          aria-label="Company OS pixel office camera showing agents, tasks, approval lanes, blocked work, and proof markers."
          onClick={handleCanvasClick}
          style={{ imageRendering: "pixelated" }}
        />
      </div>
      <div className="flex flex-wrap gap-2">
        {roomButtons.map((room) => (
          <button
            key={room.id}
            type="button"
            className={`rounded-[3px] border px-2 py-1 font-mono text-[10px] uppercase ${
              selectedLane === room.id ? "border-white/60 bg-white/10 text-white" : "border-white/15 bg-white/[0.04] text-white/60"
            }`}
            onClick={() => onSelectLane(room.id)}
          >
            {room.name}
          </button>
        ))}
      </div>
    </div>
  );
}
