//! Thin CLI entry points for optional history and provider adapters.

#[cfg(feature = "integrations")]
use belief_audit::ingest::RawDocument;
use belief_audit::ingest::{
    load_documents, Archive, Extractor, FileOptions, Hypotheses, RuleExtractor,
};
use belief_audit::{Error, Ledger, Result, Scope};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::PathBuf;

use super::{default_database, expand_home, parse_options, read_json, required, write_json};

const SCOPE: &[&str] = &[
    "--company-id",
    "--workflow-id",
    "--workflow-version",
    "--customer-id",
];
#[cfg(feature = "integrations")]
const EXTRACT: &[&str] = &[
    "--extract-endpoint",
    "--extract-model",
    "--extract-token-env",
    "--extract-token-file",
];
type Options = BTreeMap<String, String>;

pub(super) fn print_help() {
    println!("\nRaw history commands:\n  ingest --file PATH [--source-type TYPE] [--occurred-at RFC3339] [--customer-email ADDRESS] SCOPE\n  sources SCOPE\n  archive [--file NEW_PATH|-]\n  restore-archive --file PATH|-\n  SCOPE: --company-id ID --workflow-id ID --workflow-version VERSION --customer-id ID");
    #[cfg(feature = "integrations")]
    println!("\nAccount/model/speech adapters:\n  account-add --file PROFILE_JSON [--accounts PATH]\n  account-list [--accounts PATH]\n  account-sync --name NAME [--accounts PATH]\n  account-disconnect --name NAME [--accounts PATH]\n  oauth-start --client-file CLIENT_JSON --pending NEW_PATH\n  oauth-finish --pending PATH --callback-url URL --token-file NEW_PATH\n  transcribe --file AUDIO --whisper-bin PATH --whisper-model PATH [--ffmpeg PATH]\n  transcribe --file AUDIO --endpoint TRANSCRIPTION_URL --model MODEL\n  Add SCOPE and --occurred-at to transcribe and ingest a call in one command.\n  API tokens use --token-env or --token-file.\n  Model extraction uses --extract-endpoint, --extract-model, and optional --extract-token-env/--extract-token-file.");
}

pub(super) fn handles(command: &str) -> bool {
    matches!(
        command,
        "ingest" | "sources" | "archive" | "restore-archive"
    ) || cfg!(feature = "integrations")
        && matches!(
            command,
            "transcribe"
                | "account-add"
                | "account-list"
                | "account-disconnect"
                | "account-sync"
                | "oauth-start"
                | "oauth-finish"
        )
}

pub(super) fn run(command: &str, args: &[String], database: Option<PathBuf>) -> Result<()> {
    let options = parse_options(args, &allowed(command)?)?;
    let database = database.map(Ok).unwrap_or_else(default_database)?;
    match command {
        "ingest" => ingest(&options, database),
        "sources" => write_json(
            &Ledger::open(database)?.source_receipts(&scope(&options)?)?,
            "-",
        ),
        "archive" => write_json(
            &Ledger::open(database)?.archive()?,
            options.get("--file").map(String::as_str).unwrap_or("-"),
        ),
        "restore-archive" => {
            let archive: Archive =
                serde_json::from_value(read_json(required(&options, "--file")?)?)?;
            write_json(
                &json!({"restored": Ledger::open(database)?.restore_archive(&archive)?}),
                "-",
            )
        }
        #[cfg(feature = "integrations")]
        "transcribe" => transcribe(&options, database),
        #[cfg(feature = "integrations")]
        _ => account(command, &options, database),
        #[cfg(not(feature = "integrations"))]
        _ => Err(Error::invalid(
            "this command requires the integrations feature",
        )),
    }
}

fn allowed(command: &str) -> Result<Vec<&'static str>> {
    let mut flags = Vec::new();
    match command {
        "ingest" => {
            flags.extend_from_slice(SCOPE);
            flags.extend([
                "--file",
                "--source-type",
                "--occurred-at",
                "--evidence-ref",
                "--customer-email",
                "--hypotheses-file",
            ]);
            extraction_flags(&mut flags);
        }
        "sources" => flags.extend_from_slice(SCOPE),
        "archive" | "restore-archive" => flags.push("--file"),
        #[cfg(feature = "integrations")]
        "transcribe" => {
            flags.extend_from_slice(SCOPE);
            flags.extend([
                "--file",
                "--whisper-bin",
                "--whisper-model",
                "--ffmpeg",
                "--endpoint",
                "--model",
                "--token-env",
                "--token-file",
                "--response-format",
                "--occurred-at",
                "--evidence-ref",
                "--hypotheses-file",
            ]);
            extraction_flags(&mut flags);
        }
        #[cfg(feature = "integrations")]
        "account-add" => flags.extend(["--file", "--accounts"]),
        #[cfg(feature = "integrations")]
        "account-list" => flags.push("--accounts"),
        #[cfg(feature = "integrations")]
        "account-disconnect" => flags.extend(["--accounts", "--name"]),
        #[cfg(feature = "integrations")]
        "account-sync" => {
            flags.extend(["--accounts", "--name", "--hypotheses-file"]);
            extraction_flags(&mut flags);
        }
        #[cfg(feature = "integrations")]
        "oauth-start" => flags.extend(["--client-file", "--pending"]),
        #[cfg(feature = "integrations")]
        "oauth-finish" => flags.extend(["--pending", "--callback-url", "--token-file"]),
        _ => return Err(Error::invalid("unknown history command")),
    }
    Ok(flags)
}

fn extraction_flags(flags: &mut Vec<&'static str>) {
    #[cfg(feature = "integrations")]
    flags.extend_from_slice(EXTRACT);
    #[cfg(not(feature = "integrations"))]
    let _ = flags;
}

fn scope(options: &Options) -> Result<Scope> {
    let scope = Scope {
        company_id: required(options, "--company-id")?.into(),
        workflow_id: required(options, "--workflow-id")?.into(),
        workflow_version: required(options, "--workflow-version")?.into(),
        customer_id: required(options, "--customer-id")?.into(),
    };
    scope.validate()?;
    Ok(scope)
}

fn hypotheses(options: &Options) -> Result<Hypotheses> {
    let hypotheses = match options.get("--hypotheses-file") {
        Some(path) => serde_json::from_value(read_json(path)?)?,
        None => Hypotheses::default(),
    };
    hypotheses.validate()?;
    Ok(hypotheses)
}

fn extractor(options: &Options) -> Result<Box<dyn Extractor>> {
    #[cfg(feature = "integrations")]
    {
        use belief_audit::integrations::ApiExtractor;
        if let Some(endpoint) = options.get("--extract-endpoint") {
            let token = credential(options, "--extract-token-env", "--extract-token-file")?;
            return Ok(Box::new(ApiExtractor::new(
                endpoint,
                required(options, "--extract-model")?,
                token,
            )?));
        }
        if EXTRACT[1..].iter().any(|key| options.contains_key(*key)) {
            return Err(Error::invalid(
                "model extraction options require --extract-endpoint",
            ));
        }
    }
    #[cfg(not(feature = "integrations"))]
    let _ = options;
    Ok(Box::new(RuleExtractor))
}

fn ingest(options: &Options, database: PathBuf) -> Result<()> {
    let scope = scope(options)?;
    let hypotheses = hypotheses(options)?;
    let extractor = extractor(options)?;
    let defaults = FileOptions {
        source_type: options
            .get("--source-type")
            .cloned()
            .unwrap_or_else(|| "crm_note".into()),
        occurred_at: options.get("--occurred-at").cloned(),
        evidence_ref: options.get("--evidence-ref").cloned(),
        customer_email: options.get("--customer-email").cloned(),
    };
    let documents = load_documents(expand_home(required(options, "--file")?)?, &defaults)?;
    let result = Ledger::open(database)?.ingest_documents(
        &scope,
        &documents,
        &hypotheses,
        extractor.as_ref(),
    )?;
    write_json(&result, "-")
}

#[cfg(feature = "integrations")]
fn credential(options: &Options, environment: &str, file: &str) -> Result<Option<String>> {
    let value = match (options.get(environment), options.get(file)) {
        (Some(_), Some(_)) => {
            return Err(Error::invalid(
                "choose one credential environment variable or file",
            ))
        }
        (Some(name), None) => {
            if name.is_empty() || name.contains('=') || name.as_bytes().contains(&0) {
                return Err(Error::invalid(
                    "invalid credential environment variable name",
                ));
            }
            std::env::var(name)
                .map_err(|_| Error::invalid("credential environment variable is unavailable"))?
        }
        (None, Some(path)) => std::fs::read_to_string(expand_home(path)?)
            .map_err(|_| Error::invalid("credential file cannot be read"))?,
        (None, None) => return Ok(None),
    };
    let value = value.trim();
    if value.is_empty()
        || !value.is_ascii()
        || value
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return Err(Error::invalid(
            "credential must be one nonempty ASCII bearer token",
        ));
    }
    Ok(Some(value.to_owned()))
}

#[cfg(feature = "integrations")]
fn optional_scope(options: &Options) -> Result<Option<Scope>> {
    let fields = SCOPE
        .iter()
        .filter(|key| options.contains_key(**key))
        .count();
    match fields {
        0 => Ok(None),
        4 => Ok(Some(scope(options)?)),
        _ => Err(Error::invalid(
            "provide all four scope fields or omit all of them",
        )),
    }
}

#[cfg(feature = "integrations")]
fn transcribe(options: &Options, database: PathBuf) -> Result<()> {
    use belief_audit::integrations::{ApiTranscriber, LocalWhisper, Transcriber};
    let file = expand_home(required(options, "--file")?)?;
    let scope = optional_scope(options)?;
    if scope.is_none()
        && (options.contains_key("--hypotheses-file")
            || EXTRACT.iter().any(|key| options.contains_key(*key)))
    {
        return Err(Error::invalid(
            "belief extraction options require all four call scope fields",
        ));
    }
    let occurred = if scope.is_some() {
        Some(required(options, "--occurred-at")?.to_owned())
    } else {
        None
    };
    let hypotheses = hypotheses(options)?;
    let extractor = extractor(options)?;
    let local = options.contains_key("--whisper-bin") || options.contains_key("--whisper-model");
    let transcript = if local {
        if [
            "--endpoint",
            "--model",
            "--token-env",
            "--token-file",
            "--response-format",
        ]
        .iter()
        .any(|key| options.contains_key(*key))
        {
            return Err(Error::invalid(
                "choose local Whisper or an API transcription endpoint",
            ));
        }
        let mut transcriber = LocalWhisper::new(
            expand_home(required(options, "--whisper-bin")?)?,
            expand_home(required(options, "--whisper-model")?)?,
        );
        transcriber.ffmpeg = options
            .get("--ffmpeg")
            .map(|p| expand_home(p))
            .transpose()?;
        transcriber.transcribe(&file)?
    } else {
        if options.contains_key("--ffmpeg") {
            return Err(Error::invalid("--ffmpeg applies only to local Whisper"));
        }
        let token = credential(options, "--token-env", "--token-file")?;
        let mut transcriber = ApiTranscriber::new(
            required(options, "--endpoint")?,
            required(options, "--model")?,
            token,
        );
        if let Some(format) = options.get("--response-format") {
            transcriber.response_format = format.clone();
        }
        transcriber.transcribe(&file)?
    };
    let Some(scope) = scope else {
        return write_json(&transcript, "-");
    };
    let document = RawDocument {
        source_type: "sales_call".into(),
        source_id: transcript.audio_digest.clone(),
        evidence_ref: options
            .get("--evidence-ref")
            .cloned()
            .unwrap_or_else(|| format!("file://{}", file.display())),
        occurred_at: occurred
            .ok_or_else(|| Error::invalid("--occurred-at is required for call ingestion"))?,
        text: transcript.text.clone(),
        metadata: json!({"transcription":{"engine":transcript.engine,"model":transcript.model,"audio_digest":transcript.audio_digest,"segments":transcript.segments}}),
    };
    let result = Ledger::open(database)?.ingest_documents(
        &scope,
        &[document],
        &hypotheses,
        extractor.as_ref(),
    )?;
    write_json(&json!({"transcript":transcript,"ingest":result}), "-")
}

#[cfg(feature = "integrations")]
fn accounts_path(options: &Options, database: &std::path::Path) -> Result<PathBuf> {
    match options.get("--accounts") {
        Some(path) => expand_home(path),
        None => Ok(database
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .join("accounts.json")),
    }
}

#[cfg(feature = "integrations")]
fn account(command: &str, options: &Options, database: PathBuf) -> Result<()> {
    use belief_audit::integrations::accounts::{Account, AccountStore};
    use belief_audit::integrations::oauth::{GoogleOAuthClient, OAuthPending};
    use belief_audit::integrations::transport::CurlTransport;
    let transport = CurlTransport::default();
    match command {
        "oauth-start" => {
            let client: GoogleOAuthClient =
                serde_json::from_value(read_json(required(options, "--client-file")?)?)?;
            let pending = OAuthPending::begin(client)?;
            pending.save(expand_home(required(options, "--pending")?)?)?;
            write_json(
                &json!({"authorization_url":pending.authorization_url(),"pending_file":required(options,"--pending")?}),
                "-",
            )
        }
        "oauth-finish" => {
            let pending_path = expand_home(required(options, "--pending")?)?;
            let pending = OAuthPending::load(&pending_path)?;
            let credential = pending.finish(
                required(options, "--callback-url")?,
                expand_home(required(options, "--token-file")?)?,
                &transport,
            )?;
            std::fs::remove_file(pending_path)?;
            write_json(&json!({"credential":credential}), "-")
        }
        "account-add" => {
            let account: Account =
                serde_json::from_value(read_json(required(options, "--file")?)?)?;
            let mut store = AccountStore::open(accounts_path(options, &database)?)?;
            write_json(&json!({"account":store.connect(account,&transport)?}), "-")
        }
        "account-list" => {
            let store = AccountStore::open(accounts_path(options, &database)?)?;
            write_json(&json!({"accounts":store.list()}), "-")
        }
        "account-disconnect" => {
            let mut store = AccountStore::open(accounts_path(options, &database)?)?;
            write_json(
                &json!({"disconnected":store.disconnect(required(options,"--name")?)?}),
                "-",
            )
        }
        "account-sync" => sync_account(options, database),
        _ => Err(Error::invalid("unknown account command")),
    }
}

#[cfg(feature = "integrations")]
fn sync_account(options: &Options, database: PathBuf) -> Result<()> {
    use belief_audit::integrations::accounts::AccountStore;
    use belief_audit::integrations::transport::CurlTransport;
    let hypotheses = hypotheses(options)?;
    let extractor = extractor(options)?;
    let store = AccountStore::open(accounts_path(options, &database)?)?;
    let account = store.get(required(options, "--name")?)?;
    let batch = account.sync(&CurlTransport::default())?;
    let mut ledger = Ledger::open(database)?;
    let commercial = if batch.commercial.is_empty() {
        Vec::new()
    } else {
        ledger.import_commercial(&account.scope, &batch.commercial)?
    };
    let ingested = if batch.documents.is_empty() {
        None
    } else {
        Some(ledger.ingest_documents(
            &account.scope,
            &batch.documents,
            &hypotheses,
            extractor.as_ref(),
        )?)
    };
    write_json(
        &json!({"account":account.name,"ingest":ingested,"commercial_receipts":commercial}),
        "-",
    )
}
