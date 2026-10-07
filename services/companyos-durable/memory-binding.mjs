// A memory file is a projection of one conversation. Its cursor says "entries up
// to N are already in the log", which is only true for the conversation it was
// built from. Importing or restoring a conversation next to a leftover memory file
// would otherwise skip the new entries up to N and mix two histories.
//
// Before the memory is opened, check that the entries its cursor stands for are
// still in the conversation. If not, the memory is moved aside (never deleted)
// and rebuilt from the conversation. The conversation is only read.

import { existsSync } from "node:fs";
import { rename } from "node:fs/promises";
import { entryMessages, entryRef } from "./memory-extension.mjs";
import { DEFAULT_LIMITS, Memory } from "./memory.mjs";

const SIDECARS = ["", "-wal", "-shm"];

async function entryAt(conversation, id, context) {
  const page = await conversation.entries({ minEntryId: id, maxEntryId: id }, 1, undefined, context);
  return page.items.find(entry => entry.id === id);
}

const sameRef = (stored, entry) => entry !== undefined && stored.digest === entryRef(entry).digest;

/** Why `peeked` cannot belong to `conversation`, or `undefined` when it can (adopting a legacy file's binding on the way). */
async function mismatch(conversation, peeked, context) {
  if (peeked.unreadable) return "it is not a readable memory database";
  if (peeked.projected === 0 && peeked.count === 0) return undefined; // nothing projected from the conversation yet: nothing to mix (count excludes world messages)
  const tail = await entryAt(conversation, peeked.projected, context);
  if (!tail) return `its cursor (entry ${peeked.projected}) is not an entry of this conversation`;
  if (peeked.anchor) {
    if (!sameRef(peeked.anchor, tail)) return `entry ${peeked.projected} differs from the one it was projected from`;
  } else if (peeked.last?.entry != null) {
    // Written before bindings existed: compare its newest logged message with its source entry.
    const source = peeked.last.entry === tail.id ? tail : await entryAt(conversation, peeked.last.entry, context);
    const same = source && entryMessages(source, DEFAULT_LIMITS.cap)
      .some(item => item.kind === peeked.last.kind && item.text === peeked.last.text);
    if (!same) return `its newest message does not come from entry ${peeked.last.entry} of this conversation`;
  }
  if (peeked.origin) {
    const first = await entryAt(conversation, peeked.origin.entry, context);
    if (!sameRef(peeked.origin, first)) return `the conversation's first entry (${peeked.origin.entry}) differs from the one it started from`;
  }
  return undefined;
}

async function moveAside(path) {
  const stamp = new Date().toISOString().replace(/[-:]/g, "").replace(/\.\d+Z$/, "Z");
  let target = `${path}.stale-${stamp}`;
  for (let n = 1; SIDECARS.some(suffix => existsSync(target + suffix)); n++) target = `${path}.stale-${stamp}-${n}`;
  for (const suffix of SIDECARS) if (existsSync(path + suffix)) await rename(path + suffix, target + suffix);
  return target;
}

/**
 * Make `path` safe to open as the memory of `conversation`. Returns the path the
 * stale memory was moved to, or `undefined` when the file was fine or absent.
 * Call while holding the storage ownership lock, before opening the memory.
 */
export async function reconcileMemory(conversation, path, context, warn = console.error) {
  const peeked = Memory.peek(path);
  if (!peeked) return undefined;
  const reason = await mismatch(conversation, peeked, context);
  if (reason === undefined) return undefined;
  const target = await moveAside(path);
  warn(`companyos: memory ${path} does not belong to this conversation (${reason}). Moved aside to ${target}; rebuilding it from the conversation. The conversation was not changed.`);
  return target;
}

/** Record the conversation entries a verified memory stands for, if a legacy file did not already. */
export async function bindMemory(conversation, memory, context) {
  const { anchor, origin } = memory.binding;
  if (memory.projected === 0 || (anchor && origin)) return;
  const tail = await entryAt(conversation, memory.projected, context);
  const first = origin ?? memory.log.find(message => message.entry != null)?.entry;
  const head = first === undefined ? undefined : await entryAt(conversation, first, context);
  memory.bind({ ...(anchor || !tail ? {} : { anchor: entryRef(tail) }), ...(origin || !head ? {} : { origin: entryRef(head) }) });
}
