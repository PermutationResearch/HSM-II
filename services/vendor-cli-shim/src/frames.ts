/**
 * Frame I/O against the host over the shim's own stdio.
 *
 * The shim's stdout is the host's inbound frame stream and its stdin carries
 * the host's manifest and adapter-authored frames back. Nothing else may write
 * to stdout — a stray `console.log` corrupts the stream, so this module is the
 * only writer and diagnostics go to stderr.
 */

import type { FrameIdentity, SequencedFrame, WorkerFrame } from './types.js';

/** Matches `MAX_LINE_BYTES` in `src/company_os/coding_worker_runtime.rs`. */
export const MAX_LINE_BYTES = 4 * 1024 * 1024;

/**
 * Writes sequenced frames to the host.
 *
 * Owns the outbound sequence counter. The host's `StreamValidator` rejects gaps
 * and conflicting duplicates, so sequence assignment must happen in exactly one
 * place — here.
 */
export class FrameWriter {
  #identity: FrameIdentity;
  #sequence = 0;
  #stream: NodeJS.WritableStream;
  #terminated = false;

  constructor(identity: FrameIdentity, stream: NodeJS.WritableStream = process.stdout) {
    this.#identity = identity;
    this.#stream = stream;
  }

  /**
   * Emits one frame. Frames after a terminal are dropped rather than sent: the
   * host treats an after-terminal frame as a stream error, and a shim bug
   * should not turn a completed run into a protocol failure.
   */
  emit(frame: WorkerFrame): void {
    if (this.#terminated) return;
    if (frame.type === 'terminal') this.#terminated = true;
    const sequenced: SequencedFrame = {
      identity: this.#identity,
      sequence: this.#sequence++,
      frame,
    };
    this.#stream.write(`${JSON.stringify(sequenced)}\n`);
  }

  get terminated(): boolean {
    return this.#terminated;
  }
}

/**
 * Reads newline-delimited JSON from a stream without letting a peer force an
 * unbounded allocation. Mirrors the host's `read_bounded_line`.
 *
 * A line over `maxBytes` throws — silently truncating would hand the caller a
 * malformed frame that parses as something else.
 */
export async function* readBoundedLines(
  stream: NodeJS.ReadableStream,
  maxBytes: number = MAX_LINE_BYTES,
): AsyncGenerator<string> {
  let buffer = '';
  for await (const chunk of stream) {
    buffer += typeof chunk === 'string' ? chunk : chunk.toString('utf8');
    let newline = buffer.indexOf('\n');
    while (newline >= 0) {
      const line = buffer.slice(0, newline);
      buffer = buffer.slice(newline + 1);
      if (Buffer.byteLength(line, 'utf8') > maxBytes) {
        throw new Error(`line exceeded ${maxBytes} bytes`);
      }
      if (line.trim().length > 0) yield line;
      newline = buffer.indexOf('\n');
    }
    if (Buffer.byteLength(buffer, 'utf8') > maxBytes) {
      throw new Error(`unterminated line exceeded ${maxBytes} bytes`);
    }
  }
  if (buffer.trim().length > 0) yield buffer;
}

/** Diagnostics never touch stdout — that stream belongs to the frame protocol. */
export function diagnostic(message: string): void {
  process.stderr.write(`${message}\n`);
}
