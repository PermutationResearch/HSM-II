// Bound each peer's queued bytes; a disconnected peer recovers from a snapshot.
export function sendBounded(socket, frame, { maxBufferedBytes = 1024 * 1024 } = {}) {
  if (!Number.isSafeInteger(maxBufferedBytes) || maxBufferedBytes < 1) throw new RangeError('WebSocket byte budget must be a positive integer');
  if (socket.destroyed || !socket.writable) return false;
  const bytes = typeof frame === 'string' ? Buffer.byteLength(frame) : frame.byteLength;
  if (socket.writableLength + bytes > maxBufferedBytes) {
    socket.destroy();
    return false;
  }
  try {
    // write(false) still accepts the frame; subsequent sends check queued bytes.
    socket.write(frame);
    return true;
  } catch {
    socket.destroy();
    return false;
  }
}
