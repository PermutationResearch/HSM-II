use anyhow::{ensure, Result};

pub fn word_count(text: &str) -> Result<usize> {
    ensure!(text.len() <= 64 * 1024, "Text exceeds 64 KiB");
    Ok(run(Tool::Count, text)?.trim().parse()?)
}

pub(super) fn render(document: &str) -> Result<String> {
    run(Tool::Render, document)
}

enum Tool {
    Count,
    Render,
}

#[cfg(not(target_os = "macos"))]
fn run(_: Tool, _: &str) -> Result<String> {
    anyhow::bail!("This tool requires the macOS sandbox")
}

#[cfg(target_os = "macos")]
fn run(tool: Tool, input: &str) -> Result<String> {
    use std::process::Command;
    let (binary, args): (&str, &[&str]) = match tool {
        Tool::Count => ("/usr/bin/wc", &["-w"]),
        Tool::Render => (
            "/usr/bin/textutil",
            &[
                "-convert",
                "txt",
                "-format",
                "html",
                "-stdin",
                "-stdout",
                "-noload",
                "-nostore",
                "-timeout",
                "1",
                "-encoding",
                "UTF-8",
                "-inputencoding",
                "UTF-8",
            ],
        ),
    };
    // Match the HSM executor's strict Seatbelt policy. Only the fixed system
    // tool and its libraries are readable. Document bytes travel over pipes.
    let profile = format!(
        r#"(version 1)
        (deny default)
        (allow process-exec (literal "{binary}"))
        (allow process-info* (target self))
        (allow sysctl-read)
        (allow file-read* (literal "{binary}") (literal "/")
            (literal "/usr") (literal "/usr/bin") (subpath "/usr/lib")
            (subpath "/usr/share") (subpath "/private/var/db/dyld")
            (literal "/System") (subpath "/System/Library")
            (subpath "/System/Cryptexes") (literal "/System/Volumes")
            (literal "/System/Volumes/Preboot")
            (subpath "/System/Volumes/Preboot/Cryptexes")
            (literal "/dev/null") (literal "/dev/random") (literal "/dev/urandom"))"#
    );
    let mut command = Command::new("/usr/bin/sandbox-exec");
    command
        .args(["-p", &profile, binary])
        .args(args)
        .current_dir("/")
        .env_clear()
        .env("LANG", "en_US.UTF-8");
    bounded(&mut command, input, 5)
}

pub(super) fn bounded(
    command: &mut std::process::Command,
    input: &str,
    timeout_secs: u64,
) -> Result<String> {
    use anyhow::{bail, Context};
    use std::{
        io::{Read, Write},
        process::Stdio,
        thread,
        time::{Duration, Instant},
    };

    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("Could not launch the macOS sandbox")?;
    let mut stdin = child.stdin.take().context("Missing input pipe")?;
    let stdout = child.stdout.take().context("Missing output pipe")?;
    const LIMIT: usize = 64 * 1024;
    thread::scope(|scope| {
        let writer = scope.spawn(move || stdin.write_all(input.as_bytes()));
        let reader = scope.spawn(move || {
            let mut text = String::new();
            stdout.take(LIMIT as u64 + 1).read_to_string(&mut text)?;
            Ok::<_, std::io::Error>(text)
        });
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if start.elapsed() < Duration::from_secs(timeout_secs) => {
                    thread::sleep(Duration::from_millis(10));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    bail!("Sandbox did not finish within {timeout_secs} seconds")
                }
            }
        };
        ensure!(
            status.success(),
            "The macOS sandbox could not process this document"
        );
        writer
            .join()
            .map_err(|_| anyhow::anyhow!("Sandbox input failed"))??;
        let text = reader
            .join()
            .map_err(|_| anyhow::anyhow!("Sandbox output failed"))??;
        ensure!(text.len() <= LIMIT, "Document output exceeds 64 KiB");
        Ok(text)
    })
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn treats_arguments_as_data() {
        assert_eq!(word_count("one\n--help café").unwrap(), 3);
    }
}
