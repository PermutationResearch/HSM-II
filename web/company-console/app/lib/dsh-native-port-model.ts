export type DshDeclarativeCard =
  | { kind: "metric"; label: string; value: string }
  | { kind: "bars"; label: string; values: number[] }
  | { kind: "prompt"; label: string; choices: string[] }
  | { kind: "scene"; label: string; description: string };

import { isNumberValue, isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonValue } from "@/app/lib/json-value";

function isFiniteNumber(value: JsonValue): value is number {
  return isNumberValue(value) && Number.isFinite(value);
}

function isNumberArray(value: JsonValue | undefined): value is number[] {
  return Array.isArray(value) && value.every(isFiniteNumber);
}

function isShortStringArray(value: JsonValue | undefined, maxLength: number): value is string[] {
  return Array.isArray(value) && value.every((item) => isStringValue(item) && item.length <= maxLength);
}

function jsonField(object: { [key: string]: JsonValue }, key: string): JsonValue | undefined {
  return object[key];
}

export const DSH_NATIVE_SURFACES = [
  "operator_tui",
  "status_label",
  "design_canvas",
  "sandboxed_visualization",
  "declarative_genui",
  "safe_file_drop",
  "capability_settings",
  "safe_web_components",
  "parody_ads",
  "gomoku",
  "paper_market",
  "emoji_style",
  "minigames",
  "sticker_reactions",
  "desktop_pet",
  "manners",
  "generation_games",
  "auto_chess",
  "short_video_sidebar",
] as const;

export type DshNativeSurface = (typeof DSH_NATIVE_SURFACES)[number];

export function isDshNativeSurface(value: string): value is DshNativeSurface {
  return DSH_NATIVE_SURFACES.some((surface): surface is DshNativeSurface => surface === value);
}

export function validateDeclarativeCards(value: JsonValue): DshDeclarativeCard[] {
  if (!Array.isArray(value) || value.length > 12) return [];
  const cards: DshDeclarativeCard[] = [];
  for (const item of value) {
    if (!isRecordValue(item)) return [];
    const kind = jsonField(item, "kind");
    const label = rowString(jsonField(item, "label"));
    if (!label || label.length > 80) return [];
    const value = jsonField(item, "value");
    const values = jsonField(item, "values");
    const choices = jsonField(item, "choices");
    const description = jsonField(item, "description");
    if (kind === "metric" && isStringValue(value) && value.length <= 120) {
      cards.push({ kind: "metric", label, value });
    } else if (
      kind === "bars" && isNumberArray(values) && values.length <= 20
    ) {
      cards.push({ kind: "bars", label, values });
    } else if (
      kind === "prompt" && isShortStringArray(choices, 80) && choices.length <= 8
    ) {
      cards.push({ kind: "prompt", label, choices });
    } else if (
      kind === "scene" && isStringValue(description) && description.length <= 500
    ) {
      cards.push({ kind: "scene", label, description });
    } else {
      return [];
    }
  }
  return cards;
}

function rowString(value: JsonValue | undefined): string | null {
  return isStringValue(value) ? value : null;
}

export type GomokuCell = "" | "black" | "white";

export function emptyGomokuBoard(size = 9): GomokuCell[] {
  return Array.from({ length: size * size }, () => "" as const);
}

export function placeGomokuStone(board: GomokuCell[], index: number, color: Exclude<GomokuCell, "">): GomokuCell[] {
  if (!Number.isInteger(index) || index < 0 || index >= board.length || board[index] !== "") return board;
  const next = [...board];
  next[index] = color;
  return next;
}

export function gomokuWinner(board: GomokuCell[]): Exclude<GomokuCell, ""> | null {
  const size = Math.sqrt(board.length);
  if (!Number.isInteger(size)) return null;
  const directions = [[1, 0], [0, 1], [1, 1], [1, -1]] as const;
  for (let row = 0; row < size; row += 1) {
    for (let column = 0; column < size; column += 1) {
      const color = board[row * size + column];
      if (!color) continue;
      for (const [rowStep, columnStep] of directions) {
        let connected = 1;
        for (let step = 1; step < 5; step += 1) {
          const nextRow = row + rowStep * step;
          const nextColumn = column + columnStep * step;
          if (nextRow < 0 || nextRow >= size || nextColumn < 0 || nextColumn >= size) break;
          if (board[nextRow * size + nextColumn] !== color) break;
          connected += 1;
        }
        if (connected === 5) return color;
      }
    }
  }
  return null;
}

export function deterministicMarket(seed: number, step: number): number {
  const boundedSeed = Number.isFinite(seed) ? Math.trunc(seed) : 1;
  const boundedStep = Number.isFinite(step) ? Math.max(0, Math.trunc(step)) : 0;
  const wave = Math.sin((boundedSeed * 17 + boundedStep * 13) * 0.37);
  return Math.round((100 + wave * 8 + boundedStep * 0.35) * 100) / 100;
}

export function presentationTransform(text: string, mode: "plain" | "emoji" | "manners"): string {
  if (mode === "emoji") return `✨ ${text} 🚀`;
  if (mode === "manners") return `${text}\n\nThank you for working with Company OS.`;
  return text;
}
