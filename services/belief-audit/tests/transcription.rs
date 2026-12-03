#![cfg(feature = "integrations")]

use belief_audit::integrations::transcription::{ApiTranscriber, LocalWhisper, Transcriber};
use belief_audit::integrations::transport::{
    percent_encode, request_json, validate_endpoint, Body, CurlTransport, Request, Response,
    Transport,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

fn audio(directory: &Path) -> PathBuf {
    let path = directory.join("call,with;punctuation.wav");
    let mut wav=b"RIFF\x24\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0data\0\0\0\0".to_vec();
    wav.extend_from_slice(&[0, 0, 0, 0]);
    std::fs::write(&path, wav).unwrap();
    path
}

struct Fixture {
    address: String,
    request: Receiver<Vec<u8>>,
    worker: Option<JoinHandle<()>>,
}

fn serve_fixture(listener: TcpListener, status: u16, body: Value, sender: Sender<Vec<u8>>) {
    let (mut stream, _) = listener.accept().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 4096];
    let boundary = loop {
        let count = stream.read(&mut buffer).unwrap();
        if count == 0 {
            return;
        }
        bytes.extend_from_slice(&buffer[..count]);
        if let Some(index) = bytes.windows(4).position(|b| b == b"\r\n\r\n") {
            break index + 4;
        }
    };
    let headers = String::from_utf8_lossy(&bytes[..boundary]);
    let length = headers
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map(|(_, value)| value.trim().parse::<usize>().unwrap())
        .unwrap_or(0);
    while bytes.len() < boundary + length {
        let count = stream.read(&mut buffer).unwrap();
        if count == 0 {
            break;
        }
        bytes.extend_from_slice(&buffer[..count]);
    }
    sender.send(bytes).unwrap();
    let payload = serde_json::to_vec(&body).unwrap();
    write!(stream,"HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",payload.len()).unwrap();
    stream.write_all(&payload).unwrap();
}

impl Fixture {
    fn start(status: u16, body: Value) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (sender, request) = mpsc::channel();
        let worker = thread::spawn(move || serve_fixture(listener, status, body, sender));
        Self {
            address,
            request,
            worker: Some(worker),
        }
    }
    fn endpoint(&self) -> String {
        format!("http://{}/v1/audio/transcriptions", self.address)
    }
    fn finish(mut self) -> Vec<u8> {
        let request = self
            .request
            .recv_timeout(Duration::from_secs(5))
            .expect("curl must send its request");
        self.worker
            .take()
            .unwrap()
            .join()
            .expect("fixture server must finish");
        request
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = TcpStream::connect(&self.address);
            let _ = worker.join();
        }
    }
}

#[test]
fn real_curl_uploads_audio_and_preserves_transcript_timing_and_provenance() {
    let directory = tempfile::tempdir().unwrap();
    let audio = audio(directory.path());
    let fixture = Fixture::start(
        200,
        json!({"text":"Customer needs this this month.","segments":[{"start":0.125,"end":1.75,"text":"Customer needs this this month.","speaker":"customer"}]}),
    );
    let mut transcriber = ApiTranscriber::new(
        fixture.endpoint(),
        "configured-transcription-model",
        Some("test-only-audio-secret".into()),
    );
    transcriber.response_format = "verbose_json".into();
    let result = transcriber.transcribe(&audio);
    let request = String::from_utf8_lossy(&fixture.finish()).into_owned();
    let transcript = result.unwrap();
    assert!(request.starts_with("POST /v1/audio/transcriptions HTTP/1.1"));
    assert!(request
        .to_lowercase()
        .contains("authorization: bearer test-only-audio-secret"));
    assert!(request.contains("name=\"file\""));
    assert!(request.contains("configured-transcription-model"));
    assert!(request.contains("verbose_json"));
    assert!(request.contains("RIFF"));
    assert_eq!(transcript.text, "Customer needs this this month.");
    assert_eq!(transcript.segments[0].start_ms, 125);
    assert_eq!(transcript.segments[0].end_ms, 1750);
    assert_eq!(transcript.segments[0].speaker.as_deref(), Some("customer"));
    assert_eq!(
        transcript.audio_digest,
        format!("sha256:{:x}", Sha256::digest(std::fs::read(audio).unwrap()))
    );
    assert!(!format!("{transcriber:?}").contains("test-only-audio-secret"));
}

#[test]
fn provider_refusals_and_debug_output_do_not_leak_credentials_or_raw_error_bodies() {
    let directory = tempfile::tempdir().unwrap();
    let audio = audio(directory.path());
    let fixture = Fixture::start(
        401,
        json!({"error":"echoed-test-secret and private source details"}),
    );
    let transcriber = ApiTranscriber::new(fixture.endpoint(), "model", Some("test-token".into()));
    let result = transcriber.transcribe(&audio);
    fixture.finish();
    let error = result.unwrap_err().to_string();
    assert!(error.contains("HTTP 401"));
    assert!(!error.contains("echoed-test-secret"));
    let request = Request {
        method: "POST".into(),
        url: "https://provider.test/?key=secret".into(),
        headers: vec![("Authorization".into(), "Bearer secret".into())],
        body: Body::Form(vec![("refresh_token".into(), "secret".into())]),
    };
    assert!(!format!("{request:?}").contains("secret"));
    assert!(!format!(
        "{:?}",
        Response {
            status: 400,
            body: b"private-source".to_vec()
        }
    )
    .contains("private-source"));
}

#[test]
fn curl_preserves_json_source_quotes_unicode_and_newlines() {
    let fixture = Fixture::start(200, json!({"ok":true}));
    let payload = json!({"source":"Customer said \"We need it\".\nNext line: Ω 🦀\\path"});
    let result = request_json(
        &CurlTransport::default(),
        Request {
            method: "POST".into(),
            url: fixture.endpoint(),
            headers: vec![],
            body: Body::Json(payload.clone()),
        },
    );
    let request = fixture.finish();
    let boundary = request.windows(4).position(|b| b == b"\r\n\r\n").unwrap() + 4;
    assert_eq!(result.unwrap(), json!({"ok":true}));
    assert_eq!(
        serde_json::from_slice::<Value>(&request[boundary..]).unwrap(),
        payload
    );
}

struct Reply(Value);
impl Transport for Reply {
    fn send(&self, _: Request) -> belief_audit::Result<Response> {
        Ok(Response {
            status: 200,
            body: serde_json::to_vec(&self.0).unwrap(),
        })
    }
}

#[test]
fn empty_text_and_reversed_segment_times_are_refused() {
    let directory = tempfile::tempdir().unwrap();
    let audio = audio(directory.path());
    let transcriber = ApiTranscriber::new(
        "http://localhost:8000/v1/audio/transcriptions",
        "model",
        None,
    );
    for value in [
        json!({"text":" "}),
        json!({"text":"speech","segments":[{"start":2,"end":1,"text":"speech"}]}),
        json!({"text":"speech","segments":[{"start":-1,"end":1,"text":"speech"}]}),
    ] {
        assert!(transcriber.transcribe_with(&Reply(value), &audio).is_err());
    }
}

#[test]
fn endpoint_validation_and_query_encoding_keep_local_services_explicit() {
    for good in [
        "https://api.provider.test/v1/audio/transcriptions",
        "http://127.0.0.1:8000/v1",
        "http://[::1]:8000/v1",
        "http://localhost/v1",
    ] {
        validate_endpoint(good).unwrap();
    }
    for bad in [
        "file:///tmp/audio",
        "http://public-provider.test",
        "https://user:password@provider.test",
        "http://localhost.evil.test/v1",
        "https://api.provider.test/\nheader",
        "http://localhost:0",
    ] {
        assert!(validate_endpoint(bad).is_err(), "{bad}");
    }
    assert_eq!(
        percent_encode("customer+one@example.test /Ω"),
        "customer%2Bone%40example.test%20%2F%CE%A9"
    );
}

#[cfg(unix)]
fn executable(path: &Path, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, script).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

#[cfg(unix)]
fn quoted(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}

#[cfg(unix)]
#[test]
fn curl_secrets_are_stdin_configuration_not_process_arguments() {
    let directory = tempfile::tempdir().unwrap();
    let args = directory.path().join("args");
    let config = directory.path().join("config");
    let curl = directory.path().join("curl-fixture");
    executable(
        &curl,
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > {}\ncat > {}\nprintf '{{\"ok\":true}}\\n200'\n",
            quoted(&args),
            quoted(&config)
        ),
    );
    let output = request_json(
        &CurlTransport::new(curl),
        Request {
            method: "POST".into(),
            url: "https://provider.test/oauth".into(),
            headers: vec![("Authorization".into(), "Bearer fixture-secret".into())],
            body: Body::Form(vec![("refresh_token".into(), "refresh-secret".into())]),
        },
    )
    .unwrap();
    assert_eq!(output, json!({"ok":true}));
    let arguments = std::fs::read_to_string(args).unwrap();
    assert!(!arguments.contains("fixture-secret"));
    assert!(!arguments.contains("refresh-secret"));
    assert!(!arguments.contains("provider.test"));
    let input = std::fs::read_to_string(config).unwrap();
    assert!(input.contains("fixture-secret"));
    assert!(input.contains("refresh-secret"));
}

#[cfg(unix)]
#[test]
fn local_whisper_reads_actual_output_and_cleans_only_its_workspace() {
    let directory = tempfile::tempdir().unwrap();
    let audio = audio(directory.path());
    let model = directory.path().join("model.bin");
    std::fs::write(&model, b"fixture model").unwrap();
    let whisper = directory.path().join("whisper-fixture");
    let trace = directory.path().join("prefix");
    executable(&whisper,&format!("#!/bin/sh\nwhile [ \"$#\" -gt 0 ]; do\n if [ \"$1\" = '-of' ]; then shift; prefix=$1; fi\n shift\ndone\nprintf '%s' \"$prefix\" > {}\nprintf '%s' '{{\"transcription\":[{{\"offsets\":{{\"from\":125,\"to\":1750}},\"text\":\" Customer needs this this month.\"}}]}}' > \"$prefix.json\"\n",quoted(&trace)));
    let transcript = LocalWhisper::new(whisper, model)
        .transcribe(&audio)
        .unwrap();
    assert_eq!(transcript.engine, "whisper.cpp");
    assert_eq!(transcript.segments[0].start_ms, 125);
    assert!(transcript.text.contains("Customer needs this this month."));
    let prefix = PathBuf::from(std::fs::read_to_string(trace).unwrap());
    assert!(
        !prefix.parent().unwrap().exists(),
        "derived temporary output should be removed after joining whisper"
    );
    assert!(audio.exists(), "source audio must be preserved");
}

#[cfg(unix)]
#[test]
fn zero_exit_without_whisper_output_is_a_failure() {
    let directory = tempfile::tempdir().unwrap();
    let audio = audio(directory.path());
    let model = directory.path().join("model.bin");
    std::fs::write(&model, b"fixture model").unwrap();
    let whisper = directory.path().join("whisper-fixture");
    executable(&whisper, "#!/bin/sh\nexit 0\n");
    let error = LocalWhisper::new(whisper, model)
        .transcribe(&audio)
        .unwrap_err();
    assert!(error.to_string().contains("did not produce JSON"));
}
