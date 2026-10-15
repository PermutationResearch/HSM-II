//! Attached terminal client for locally managed coding harness sessions.

use crate::{call_daemon, control_daemon, DaemonAction, DevicePaths};
use serde_json::{json, Value};
use std::{
    io::{self, Write},
    time::Duration,
};

const INPUT_POLL: Duration = Duration::from_millis(75);
const DETACH_KEY: u8 = 0x1d; // Ctrl+]

#[cfg(unix)]
pub fn run_harness_terminal(
    paths: &DevicePaths,
    adapter_id: &str,
    workspace: &str,
    args: &[String],
) -> Result<(), String> {
    let _terminal = RawTerminal::enter()?;
    let size = terminal_size();
    let daemon = control_daemon(paths, DaemonAction::Start)?;
    if !daemon.healthy {
        return Err("the local Company OS daemon did not become healthy".into());
    }
    let launch = call_daemon(
        paths,
        "harness.launch",
        json!({
            "adapter_id": adapter_id,
            "workspace": workspace,
            "args": args,
            "rows": size.0,
            "cols": size.1,
        }),
        Duration::from_secs(5),
    )?;
    let session_id = launch
        .get("session_id")
        .and_then(Value::as_str)
        .ok_or("the daemon did not return a harness session id")?;
    if launch.get("transport").and_then(Value::as_str) != Some("pty") {
        let _ = call_daemon(
            paths,
            "harness.stop",
            json!({"session_id": session_id}),
            Duration::from_secs(5),
        );
        return Err("the daemon could not allocate a PTY; the harness session was stopped".into());
    }
    let mut stderr = io::stderr().lock();
    write!(
        stderr,
        "Company OS session {session_id}  ·  Ctrl+] detaches\r\n"
    )
    .map_err(|error| format!("write terminal status: {error}"))?;
    drop(stderr);
    run_attached_session(paths, session_id, 0)
}

#[cfg(not(unix))]
pub fn run_harness_terminal(
    _paths: &DevicePaths,
    _adapter_id: &str,
    _workspace: &str,
    _args: &[String],
) -> Result<(), String> {
    Err("the interactive harness terminal currently requires a Unix PTY".into())
}

#[cfg(unix)]
pub fn attach_harness_terminal(paths: &DevicePaths, session_id: &str) -> Result<(), String> {
    let _terminal = RawTerminal::enter()?;
    let attached = call_daemon(
        paths,
        "harness.attach",
        json!({"session_id": session_id}),
        Duration::from_secs(5),
    )?;
    let session = attached
        .get("session")
        .ok_or("the daemon did not return the harness session")?;
    if session.get("status").and_then(Value::as_str) != Some("running") {
        return Err("only a running harness session can be attached".into());
    }
    if session.get("transport").and_then(Value::as_str) != Some("pty") {
        return Err("the harness session was started without a terminal".into());
    }
    let after_seq = attached
        .get("events")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|event| event.get("seq").and_then(Value::as_u64))
        .max()
        .unwrap_or(0);
    let size = terminal_size();
    let _ = call_daemon(
        paths,
        "harness.resize",
        json!({"session_id": session_id, "rows": size.0, "cols": size.1}),
        Duration::from_secs(5),
    )?;
    run_attached_session(paths, session_id, after_seq)
}

#[cfg(not(unix))]
pub fn attach_harness_terminal(_paths: &DevicePaths, _session_id: &str) -> Result<(), String> {
    Err("the interactive harness terminal currently requires a Unix PTY".into())
}

#[cfg(unix)]
fn run_attached_session(
    paths: &DevicePaths,
    session_id: &str,
    mut after_seq: u64,
) -> Result<(), String> {
    let mut last_size = terminal_size();
    let mut stdout = io::stdout().lock();

    loop {
        match read_terminal_input(INPUT_POLL)? {
            Some(bytes) if !bytes.is_empty() => {
                if let Some(detach_at) = bytes.iter().position(|byte| *byte == DETACH_KEY) {
                    forward_input(paths, session_id, &bytes[..detach_at])?;
                    stdout
                        .write_all(b"\r\n[Detached. The local session is still running.]\r\n")
                        .map_err(|error| format!("write detach message: {error}"))?;
                    stdout
                        .flush()
                        .map_err(|error| format!("flush terminal: {error}"))?;
                    return Ok(());
                }
                forward_input(paths, session_id, &bytes)?;
            }
            Some(_) => {
                stdout
                    .write_all(b"\r\n[Input closed. The local session is still running.]\r\n")
                    .map_err(|error| format!("write detach message: {error}"))?;
                stdout
                    .flush()
                    .map_err(|error| format!("flush terminal: {error}"))?;
                return Ok(());
            }
            None => {}
        }

        let size = terminal_size();
        if size != last_size {
            let _ = call_daemon(
                paths,
                "harness.resize",
                json!({"session_id": session_id, "rows": size.0, "cols": size.1}),
                Duration::from_secs(5),
            );
            last_size = size;
        }

        let batch = call_daemon(
            paths,
            "harness.events",
            json!({"session_id": session_id, "after_seq": after_seq}),
            Duration::from_secs(5),
        )?;
        let mut exit_code = None;
        if let Some(events) = batch.get("events").and_then(Value::as_array) {
            for event in events {
                let seq = event.get("seq").and_then(Value::as_u64).unwrap_or(0);
                if seq <= after_seq {
                    continue;
                }
                after_seq = seq;
                let kind = event.get("kind").and_then(Value::as_str).unwrap_or("");
                let message = event.get("message").and_then(Value::as_str).unwrap_or("");
                match kind {
                    "output" => {
                        if let Some(encoded) = event.get("output_base64").and_then(Value::as_str) {
                            let bytes = decode_base64(encoded)
                                .ok_or("daemon returned malformed terminal output")?;
                            stdout
                                .write_all(&bytes)
                                .map_err(|error| format!("write harness output: {error}"))?;
                        } else {
                            stdout
                                .write_all(message.as_bytes())
                                .map_err(|error| format!("write harness output: {error}"))?;
                            if event.get("newline").and_then(Value::as_bool) == Some(true) {
                                stdout
                                    .write_all(b"\r\n")
                                    .map_err(|error| format!("write harness output: {error}"))?;
                            }
                        }
                    }
                    "error" => {
                        stdout
                            .write_all(message.as_bytes())
                            .and_then(|_| stdout.write_all(b"\r\n"))
                            .map_err(|error| format!("write harness error: {error}"))?;
                    }
                    "status" => {
                        if let Some(code) = message.strip_prefix("exited:") {
                            exit_code = Some(code.parse::<i32>().unwrap_or(1));
                        } else if message == "stopped" {
                            exit_code = Some(0);
                        }
                    }
                    _ => {}
                }
            }
        }
        stdout
            .flush()
            .map_err(|error| format!("flush terminal: {error}"))?;
        if let Some(code) = exit_code {
            if code != 0 {
                return Err(format!("harness exited with status {code}"));
            }
            return Ok(());
        }
        if batch.get("status").and_then(Value::as_str) == Some("exited") {
            return Ok(());
        }
    }
}

#[cfg(unix)]
fn read_terminal_input(timeout: Duration) -> Result<Option<Vec<u8>>, String> {
    let mut descriptor = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    let millis = timeout.as_millis().min(i32::MAX as u128) as i32;
    // SAFETY: `descriptor` is a valid single pollfd and remains alive for the
    // duration of the call.
    let ready = unsafe { libc::poll(&mut descriptor, 1, millis) };
    if ready == 0 {
        return Ok(None);
    }
    if ready < 0 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::Interrupted {
            return Ok(None);
        }
        return Err(format!("poll terminal input: {error}"));
    }
    if descriptor.revents & libc::POLLIN == 0 {
        if descriptor.revents & libc::POLLHUP != 0 {
            return Ok(Some(Vec::new()));
        }
        if descriptor.revents & (libc::POLLERR | libc::POLLNVAL) != 0 {
            return Err("terminal input reported a poll error".into());
        }
        return Ok(None);
    }

    let mut buffer = [0u8; 256];
    // SAFETY: `buffer` is writable for `buffer.len()` bytes.
    let length =
        unsafe { libc::read(libc::STDIN_FILENO, buffer.as_mut_ptr().cast(), buffer.len()) };
    if length > 0 {
        return Ok(Some(buffer[..length as usize].to_vec()));
    }
    if length == 0 {
        return Ok(Some(Vec::new()));
    }
    let error = io::Error::last_os_error();
    if error.kind() == io::ErrorKind::Interrupted || error.kind() == io::ErrorKind::WouldBlock {
        Ok(None)
    } else {
        Err(format!("read terminal input: {error}"))
    }
}

#[cfg(unix)]
fn forward_input(paths: &DevicePaths, session_id: &str, bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() {
        return Ok(());
    }
    let mut start = 0;
    for (index, byte) in bytes.iter().enumerate() {
        if *byte != 0x03 {
            continue;
        }
        send_terminal_bytes(paths, session_id, &bytes[start..index])?;
        call_daemon(
            paths,
            "harness.interrupt",
            json!({"session_id": session_id}),
            Duration::from_secs(5),
        )?;
        start = index + 1;
    }
    send_terminal_bytes(paths, session_id, &bytes[start..])?;
    Ok(())
}

#[cfg(unix)]
fn send_terminal_bytes(paths: &DevicePaths, session_id: &str, bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() {
        return Ok(());
    }
    call_daemon(
        paths,
        "harness.input",
        json!({"session_id": session_id, "bytes": bytes.to_vec()}),
        Duration::from_secs(5),
    )?;
    Ok(())
}

#[cfg(unix)]
fn decode_base64(encoded: &str) -> Option<Vec<u8>> {
    fn value(byte: u8) -> Option<u8> {
        match byte {
            b'A'..=b'Z' => Some(byte - b'A'),
            b'a'..=b'z' => Some(byte - b'a' + 26),
            b'0'..=b'9' => Some(byte - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }

    let input = encoded.as_bytes();
    if input.len() % 4 != 0 {
        return None;
    }
    let mut decoded = Vec::with_capacity(input.len() / 4 * 3);
    for (index, chunk) in input.chunks_exact(4).enumerate() {
        let final_chunk = index + 1 == input.len() / 4;
        let first = value(chunk[0])?;
        let second = value(chunk[1])?;
        decoded.push((first << 2) | (second >> 4));
        match (chunk[2], chunk[3]) {
            (b'=', b'=') if final_chunk && second & 0x0f == 0 => {}
            (third, b'=') if final_chunk => {
                let third = value(third)?;
                if third & 0x03 != 0 {
                    return None;
                }
                decoded.push((second << 4) | (third >> 2));
            }
            (third, fourth) => {
                let third = value(third)?;
                let fourth = value(fourth)?;
                decoded.push((second << 4) | (third >> 2));
                decoded.push((third << 6) | fourth);
            }
        }
    }
    Some(decoded)
}

#[cfg(unix)]
fn terminal_size() -> (u16, u16) {
    // SAFETY: `winsize` is a plain C struct and ioctl writes to the supplied pointer.
    let mut size: libc::winsize = unsafe { std::mem::zeroed() };
    // SAFETY: TIOCGWINSZ writes one winsize through the pointer, a writable local.
    let result = unsafe { libc::ioctl(libc::STDIN_FILENO, libc::TIOCGWINSZ, &mut size) };
    if result == 0 && size.ws_row > 0 && size.ws_col > 0 {
        (size.ws_row, size.ws_col)
    } else {
        (40, 120)
    }
}

#[cfg(unix)]
struct RawTerminal {
    original: libc::termios,
}

#[cfg(unix)]
impl RawTerminal {
    fn enter() -> Result<Self, String> {
        // SAFETY: isatty only inspects the descriptor number.
        if unsafe { libc::isatty(libc::STDIN_FILENO) } != 1
            // SAFETY: as above.
            || unsafe { libc::isatty(libc::STDOUT_FILENO) } != 1
        {
            return Err("interactive harness mode requires a terminal on stdin and stdout".into());
        }
        let mut original = std::mem::MaybeUninit::<libc::termios>::uninit();
        // SAFETY: original.as_mut_ptr() is valid for writes of one termios for the call.
        if unsafe { libc::tcgetattr(libc::STDIN_FILENO, original.as_mut_ptr()) } == -1 {
            return Err(format!(
                "read terminal mode: {}",
                io::Error::last_os_error()
            ));
        }
        // SAFETY: tcgetattr returned success above, so it fully initialized original.
        let original = unsafe { original.assume_init() };
        let mut raw = original;
        raw.c_lflag &= !(libc::ECHO | libc::ICANON | libc::IEXTEN | libc::ISIG);
        raw.c_iflag &= !(libc::BRKINT | libc::ICRNL | libc::INPCK | libc::ISTRIP | libc::IXON);
        raw.c_oflag &= !libc::OPOST;
        raw.c_cflag |= libc::CS8;
        raw.c_cc[libc::VMIN] = 1;
        raw.c_cc[libc::VTIME] = 0;
        // SAFETY: raw is an initialized termios copied from the terminal's own settings.
        if unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &raw) } == -1 {
            return Err(format!("set terminal mode: {}", io::Error::last_os_error()));
        }
        Ok(Self { original })
    }
}

#[cfg(unix)]
impl Drop for RawTerminal {
    fn drop(&mut self) {
        // SAFETY: self.original is the initialized termios read in enter().
        let _ = unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &self.original) };
    }
}
