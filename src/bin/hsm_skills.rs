//! CLI: list, show, or generate SKILL.md entries.
//!
//! Uses `HSMII_HOME` (or `.`) and `HSM_SKILL_EXTERNAL_DIRS`.
//!
//! ```text
//! cargo run --bin hsm_skills -- list
//! cargo run --bin hsm_skills -- show plan
//! cargo run --bin hsm_skills -- generate \
//!     --name summarise-emails \
//!     --desc "Summarise unread emails into a digest." \
//!     --tools "bash,read_file,web_search" \
//!     --input "mailbox_path:Path to the Maildir folder" \
//!     --output "digest_md:Markdown-formatted email digest" \
//!     --constraint "Only read; never delete or send." \
//!     --example "Summarise /home/user/Maildir|## Email Digest\n- …" \
//!     --out skills/
//! ```

use std::env;
use std::path::PathBuf;

use hyper_stigmergy::skill_forge::{parse_meta_pair, SkillForge, SkillSpec};
use hyper_stigmergy::skill_markdown::{collect_skill_roots, SkillMdCatalog};

fn main() {
    let home = env::var("HSMII_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    let args: Vec<String> = env::args().collect();
    let bin = args.first().map(|s| s.as_str()).unwrap_or("hsm_skills");

    match args.get(1).map(|s| s.as_str()) {
        // ── list ─────────────────────────────────────────────────────────────
        None | Some("list") => {
            let roots = collect_skill_roots(&home);
            let cat = SkillMdCatalog::from_roots(&roots);
            print!("{}", cat.format_list_markdown(None));
        }

        // ── show ─────────────────────────────────────────────────────────────
        Some("show") => {
            let Some(slug) = args.get(2).map(|s| s.as_str()).filter(|s| !s.is_empty()) else {
                eprintln!("usage: {bin} show <slug>");
                std::process::exit(2);
            };
            let roots = collect_skill_roots(&home);
            let cat = SkillMdCatalog::from_roots(&roots);
            match cat.read_body(slug, 256 * 1024) {
                Ok(b) => print!("{b}"),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            }
        }

        // ── generate ─────────────────────────────────────────────────────────
        Some("generate") => {
            match run_generate(&args[2..], &home) {
                Ok(path) => println!("✓ wrote {}", path.display()),
                Err(e) => {
                    eprintln!("error: {e}");
                    std::process::exit(1);
                }
            }
        }

        // ── help ─────────────────────────────────────────────────────────────
        Some(flag) if flag == "-h" || flag == "--help" => {
            print_help(bin);
        }

        Some(other) => {
            eprintln!("unknown subcommand: {other}");
            print_help(bin);
            std::process::exit(2);
        }
    }
}

// ─── generate subcommand ─────────────────────────────────────────────────────

fn run_generate(args: &[String], default_out: &PathBuf) -> anyhow::Result<PathBuf> {
    // Simple flag parser — no external crate needed for these few flags.
    let mut name: Option<String> = None;
    let mut desc: Option<String> = None;
    let mut overview: Option<String> = None;
    let mut tools: Vec<String> = Vec::new();
    let mut inputs: Vec<(String, String)> = Vec::new();
    let mut outputs: Vec<(String, String)> = Vec::new();
    let mut constraints: Vec<String> = Vec::new();
    let mut examples: Vec<(String, String)> = Vec::new();
    let mut version = "1.0.0".to_string();
    let mut license: Option<String> = None;
    let mut compatibility: Option<String> = None;
    let mut meta: Vec<(String, String)> = Vec::new();
    let mut out_dir: PathBuf = default_out.join("skills");

    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let next = || -> anyhow::Result<&str> {
            args.get(i + 1)
                .map(|s| s.as_str())
                .ok_or_else(|| anyhow::anyhow!("flag {flag} requires a value"))
        };

        match flag {
            "--name" | "-n" => { name = Some(next()?.to_string()); i += 2; }
            "--desc" | "--description" => { desc = Some(next()?.to_string()); i += 2; }
            "--overview" => { overview = Some(next()?.to_string()); i += 2; }
            "--tools" | "-t" => {
                // comma- or space-separated list
                let raw = next()?;
                tools.extend(raw.split([',', ' ']).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
                i += 2;
            }
            "--input" | "-i" => {
                // "name:description"
                let raw = next()?;
                let (n, d) = parse_colon_pair(raw, "--input")?;
                inputs.push((n, d));
                i += 2;
            }
            "--output" | "-o" if !flag.starts_with("--out ") => {
                let raw = next()?;
                let (n, d) = parse_colon_pair(raw, "--output")?;
                outputs.push((n, d));
                i += 2;
            }
            "--constraint" | "-c" => { constraints.push(next()?.to_string()); i += 2; }
            "--example" | "-e" => {
                // "prompt|expected" (pipe delimiter to allow spaces)
                let raw = next()?;
                let (p, ex) = parse_pipe_pair(raw, "--example")?;
                examples.push((p, ex));
                i += 2;
            }
            "--version" => { version = next()?.to_string(); i += 2; }
            "--license" => { license = Some(next()?.to_string()); i += 2; }
            "--compatibility" => { compatibility = Some(next()?.to_string()); i += 2; }
            "--meta" | "-m" => {
                let pair = parse_meta_pair(next()?)?;
                meta.push(pair);
                i += 2;
            }
            "--out" => { out_dir = PathBuf::from(next()?); i += 2; }
            other => {
                anyhow::bail!("unknown flag: {other}");
            }
        }
    }

    let name = name.ok_or_else(|| anyhow::anyhow!("--name is required"))?;
    let desc = desc.ok_or_else(|| anyhow::anyhow!("--desc is required"))?;

    let mut builder = SkillSpec::builder(&name)
        .description(&desc)
        .version(&version);

    if let Some(ov) = overview { builder = builder.overview(ov); }
    if !tools.is_empty() { builder = builder.tools(tools); }
    for (n, d) in inputs { builder = builder.input(n, d); }
    for (n, d) in outputs { builder = builder.output(n, d); }
    for c in constraints { builder = builder.constraint(c); }
    for (p, e) in examples { builder = builder.example(p, e); }
    if let Some(l) = license { builder = builder.license(l); }
    if let Some(c) = compatibility { builder = builder.compatibility(c); }
    for (k, v) in meta { builder = builder.meta(k, v); }

    let spec = builder.build();
    let path = SkillForge::write_to_dir(&spec, &out_dir)?;
    Ok(path)
}

// ─── Parsing helpers ─────────────────────────────────────────────────────────

fn parse_colon_pair(s: &str, flag: &str) -> anyhow::Result<(String, String)> {
    if let Some((k, v)) = s.split_once(':') {
        Ok((k.trim().to_string(), v.trim().to_string()))
    } else {
        anyhow::bail!("{flag} expects 'name:description', got: {s}");
    }
}

fn parse_pipe_pair(s: &str, flag: &str) -> anyhow::Result<(String, String)> {
    if let Some((k, v)) = s.split_once('|') {
        // Replace literal \n with actual newline in the expected output sketch.
        let v = v.replace("\\n", "\n");
        Ok((k.trim().to_string(), v.trim().to_string()))
    } else {
        anyhow::bail!("{flag} expects 'prompt|expected', got: {s}");
    }
}

// ─── Help ─────────────────────────────────────────────────────────────────────

fn print_help(bin: &str) {
    println!(
        "\
{bin} — list, show, or generate SKILL.md under HSMII_HOME/skills (+ HSM_SKILL_EXTERNAL_DIRS)

USAGE:
  {bin} [list]
  {bin} show <slug>
  {bin} generate --name <slug> --desc <description> [OPTIONS]
  {bin} --help

GENERATE OPTIONS:
  --name  / -n        Skill slug (kebab-case, required)
  --desc              One-line description (required)
  --overview          Longer overview paragraph
  --tools / -t        Comma-separated tool list (e.g. 'bash,read_file')
  --input / -i        Input param as 'name:description' (repeatable)
  --output / -o       Output value as 'name:description' (repeatable)
  --constraint / -c   Hard constraint string (repeatable)
  --example / -e      Example as 'prompt|expected' (repeatable)
  --version           Semver string [default: 1.0.0]
  --license           SPDX license identifier (e.g. MIT)
  --compatibility     Space-separated model list (e.g. 'claude-3')
  --meta / -m         Extra front-matter as KEY=VALUE (repeatable)
  --out               Output skills root directory [default: ./skills]
"
    );
}
