#[cfg(unix)]
fn main() {
    use companyos_ida_broker::{request, run, BrokerConfig, IdaLauncher};
    use serde_json::json;
    use std::{env, path::PathBuf, process::ExitCode, sync::Arc, time::Duration};

    fn flag(args: &[String], name: &str) -> Result<String, String> {
        args.windows(2)
            .find(|pair| pair[0] == name)
            .map(|pair| pair[1].clone())
            .ok_or_else(|| format!("missing {name}"))
    }
    fn execute(args: &[String]) -> Result<serde_json::Value, String> {
        let command = args.first().map(String::as_str).ok_or("missing command")?;
        let socket = PathBuf::from(flag(args, "--socket")?);
        match command {
            "serve" => {
                let root = PathBuf::from(flag(args, "--root")?);
                let ida = IdaLauncher::new(&PathBuf::from(flag(args, "--ida")?))?;
                run(
                    BrokerConfig {
                        socket_path: socket,
                        allowed_root: root,
                        lease_ttl: Duration::from_secs(120),
                        open_timeout: Duration::from_secs(90),
                    },
                    Arc::new(ida),
                )?;
                Ok(json!({"stopped":true}))
            }
            "open" => request(&socket, "host.open", json!({"path":flag(args, "--path")?})),
            "info" | "renew" | "release" => request(
                &socket,
                &format!("host.{command}"),
                json!({
                    "host_id":flag(args, "--host")?,
                    "lease_id":flag(args, "--lease")?
                }),
            ),
            "list" => request(&socket, "host.list", json!({})),
            "ping" => request(&socket, "broker.ping", json!({})),
            "shutdown" => request(&socket, "broker.shutdown", json!({})),
            _ => Err("unknown command (serve|open|info|renew|release|list|ping|shutdown)".into()),
        }
    }

    let args: Vec<String> = env::args().skip(1).collect();
    let status = match execute(&args) {
        Ok(value) => {
            println!("{value}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("companyos-ida-broker: {error}");
            ExitCode::from(1)
        }
    };
    std::process::exit(if status == ExitCode::SUCCESS { 0 } else { 1 });
}

#[cfg(not(unix))]
fn main() {
    eprintln!("companyos-ida-broker currently requires Unix domain sockets");
    std::process::exit(1);
}
