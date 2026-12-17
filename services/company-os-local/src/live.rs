//! Approve a bounded browser plan and pin its destination before opening Chrome.
//! Neither the page nor the caller selects any executable or helper path.
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    env,
    net::{IpAddr, ToSocketAddrs},
    process::Command,
};
use url::Url;

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Action {
    Click,
    Fill,
    Select,
    Read,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Step {
    action: Action,
    selector: String,
    #[serde(default)]
    value: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    op: String,
    url: String,
    #[serde(default)]
    steps: Vec<Step>,
}

// Only ordinary public Internet routes. Exclude link-local, transition,
// multicast, documentation, benchmarking and private ranges.
fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_documentation()
                && a != 0
                && a < 224
                && !(a == 100 && (64..128).contains(&b))
                && !(a == 198 && (b == 18 || b == 19))
                && !(a == 192 && ((b == 0 && c == 0) || (b == 88 && c == 99)))
        }
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            (0x2000..0x4000).contains(&a)
                && a != 0x2002
                && a != 0x3fff
                && !(a == 0x2001 && (b <= 0x1ff || b == 0xdb8))
        }
    }
}

fn destination(url: &Url, test_origin: Option<&str>) -> Result<IpAddr> {
    ensure!(
        url.username().is_empty() && url.password().is_none(),
        "Credentials in addresses are blocked"
    );
    if url.scheme() == "http"
        && url.host_str() == Some("127.0.0.1")
        && url.port().is_some()
        && test_origin == Some(url.origin().ascii_serialization().as_str())
    {
        return Ok(IpAddr::from([127, 0, 0, 1]));
    }
    ensure!(
        url.scheme() == "https" && url.port().is_none(),
        "Enter a public HTTPS address on port 443"
    );
    let host = url.host_str().context("A website is required")?;
    ensure!(
        !host.ends_with(".local") && !host.ends_with(".localhost") && host != "localhost",
        "Local addresses are blocked"
    );
    let mut ips: Vec<_> = match url.host() {
        Some(url::Host::Ipv4(ip)) => vec![IpAddr::V4(ip)],
        Some(url::Host::Ipv6(ip)) => vec![IpAddr::V6(ip)],
        _ => (host, 443)
            .to_socket_addrs()
            .context("Cannot resolve website")?
            .map(|address| address.ip())
            .collect(),
    };
    ensure!(
        !ips.is_empty() && ips.iter().copied().all(public),
        "Private and reserved addresses are blocked"
    );
    ips.sort_by_key(|ip| ip.is_ipv6());
    Ok(ips[0])
}

pub fn run(input: &Value) -> Result<Value> {
    let plan: Request = serde_json::from_value(input.clone()).context("Invalid browser plan")?;
    ensure!(
        plan.op == "browse" && plan.url.len() <= 2048 && plan.steps.len() <= 12,
        "Use up to 12 browser steps"
    );
    for step in &plan.steps {
        ensure!(
            !step.selector.trim().is_empty()
                && step.selector.len() <= 256
                && !step.selector.contains(">>")
                && !step.selector.chars().any(char::is_control),
            "Use a short CSS selector"
        );
        let expects = matches!(step.action, Action::Fill | Action::Select);
        ensure!(
            expects == !step.value.is_empty()
                && step.value.chars().count() <= 256
                && !step.value.chars().any(char::is_control),
            "Only fill and select need a short value"
        );
    }
    let url = Url::parse(&plan.url).context("Invalid website address")?;
    let ip = destination(
        &url,
        env::var("COMPANY_BROWSER_TEST_ORIGIN").ok().as_deref(),
    )?;
    let origin = url.origin().ascii_serialization();
    let payload =
        json!({"url":url.as_str(),"origin":origin,"ip":ip.to_string(),"steps":plan.steps});
    let temp = tempfile::tempdir()?;
    let mut node =
        Command::new(env::var_os("COMPANY_BROWSER_NODE").context("Node is unavailable")?);
    node.arg(env::var_os("COMPANY_BROWSER_HELPER").context("Browser helper is unavailable")?)
        .current_dir(temp.path())
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("HOME", temp.path())
        .env("TMPDIR", temp.path())
        .env(
            "COMPANY_BROWSER_CHROME",
            env::var_os("COMPANY_BROWSER_CHROME").context("Chrome is unavailable")?,
        )
        .env(
            "COMPANY_PLAYWRIGHT_MODULE",
            env::var_os("COMPANY_PLAYWRIGHT_MODULE").context("Install browser dependencies")?,
        );
    let raw = crate::sandbox::bounded(&mut node, &payload.to_string(), 42)
        .context("Browser worker failed or timed out")?;
    let result: Value = serde_json::from_str(&raw).context("Browser returned no result")?;
    if let Some(message) = result["error"].as_str() {
        anyhow::bail!("{message}");
    }
    let final_url = Url::parse(result["url"].as_str().context("Missing final address")?)?;
    ensure!(
        final_url.origin().ascii_serialization() == origin,
        "Browser left the approved site"
    );
    ensure!(
        result["text"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty()),
        "No visible text found"
    );
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuses_private_networks_before_opening_browser() {
        for address in [
            "http://127.0.0.1:8080",
            "https://127.1",
            "https://169.254.169.254",
            "https://192.168.1.2",
            "https://[::ffff:127.0.0.1]",
            "https://[fc00::1]",
            "file:///tmp/example",
            "https://user:password@8.8.8.8/",
        ] {
            assert!(run(&json!({"op":"browse","url":address})).is_err());
        }
    }
}
