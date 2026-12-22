//! Framing for the single byte stream between the host and a microVM guest.
//!
//! The guest has no network card. Its exec server is reached over one
//! virtio-console port, so requests take turns: the host sends a frame, the
//! guest answers it with a frame.
//!
//! ```text
//! request   u64 LE host clock (unix ms) | u32 LE length | HTTP request
//! response                                u32 LE length | HTTP response
//! ```
//!
//! An empty request is a readiness probe and gets an empty response. The host
//! clock rides on every request because the guest has no real-time clock and
//! grants are only valid between two instants.

use anyhow::{bail, Context, Result};
use std::io::{Read, Write};

/// The virtio-console port vibemon connects to its `--agent-sock`.
pub const PORT_NAME: &str = "vmon.gc4";

/// vibemon forwards host bytes only after the guest has written this marker
/// (`proto::SYNC` in vibemon v0.4.1).
pub const READY_MARKER: [u8; 9] = [0xff, 0xff, 0xff, 0xff, 0xff, b'v', b'm', b'o', b'n'];

pub fn write_request<W: Write>(mut port: W, unix_millis: u64, request: &[u8]) -> Result<()> {
    port.write_all(&unix_millis.to_le_bytes())?;
    write_frame(port, request)
}

pub fn read_request<R: Read>(mut port: R, max: usize) -> Result<(u64, Vec<u8>)> {
    let mut clock = [0u8; 8];
    port.read_exact(&mut clock).context("read request clock")?;
    Ok((u64::from_le_bytes(clock), read_frame(port, max)?))
}

pub fn write_frame<W: Write>(mut port: W, payload: &[u8]) -> Result<()> {
    let length = u32::try_from(payload.len()).context("frame is too large")?;
    port.write_all(&length.to_le_bytes())?;
    port.write_all(payload)?;
    port.flush()?;
    Ok(())
}

pub fn read_frame<R: Read>(mut port: R, max: usize) -> Result<Vec<u8>> {
    let mut length = [0u8; 4];
    port.read_exact(&mut length).context("read frame length")?;
    let length = u32::from_le_bytes(length) as usize;
    if length > max {
        bail!("frame of {length} bytes exceeds the {max}-byte limit");
    }
    let mut payload = vec![0u8; length];
    port.read_exact(&mut payload).context("read frame")?;
    Ok(payload)
}
