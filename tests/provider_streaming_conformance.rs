//! Provider and streaming conformance matrix (runtime program Task 15).
//!
//! Feeds each provider parser deterministic byte chunks and asserts the
//! normalized `LlmStreamEvent` contract: UTF-8 chunk tails reassemble, partial
//! tool JSON accumulates, thinking is separated from text, usage is accounted,
//! aborts drop cleanly, and EOF before the provider finish marker is an error —
//! never a fabricated success. Business logic sees only the normalized events;
//! provider differences stay inside `src/llm/streaming.rs`.

use futures_util::{stream, StreamExt};
use hyper_stigmergy::llm::client::LlmProvider;
use hyper_stigmergy::llm::streaming::{
    anthropic_sse_events, ollama_ndjson_events, openai_sse_events, LlmStreamEvent,
};

type ChunkResult = Result<Vec<u8>, std::io::Error>;

fn chunks(parts: &[&[u8]]) -> impl futures_util::Stream<Item = ChunkResult> + Send + 'static {
    stream::iter(
        parts
            .iter()
            .map(|p| Ok(p.to_vec()))
            .collect::<Vec<ChunkResult>>(),
    )
}

async fn collect(
    mut s: std::pin::Pin<
        Box<dyn futures_util::Stream<Item = anyhow::Result<LlmStreamEvent>> + Send>,
    >,
) -> Vec<anyhow::Result<LlmStreamEvent>> {
    let mut out = Vec::new();
    while let Some(item) = s.next().await {
        out.push(item);
    }
    out
}

fn joined_text(events: &[anyhow::Result<LlmStreamEvent>]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            Ok(LlmStreamEvent::Delta { text }) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn joined_thinking(events: &[anyhow::Result<LlmStreamEvent>]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            Ok(LlmStreamEvent::Thinking { text }) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn tool_arguments(events: &[anyhow::Result<LlmStreamEvent>], index: usize) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            Ok(LlmStreamEvent::ToolCallDelta {
                index: i,
                arguments_fragment,
                ..
            }) if *i == index => Some(arguments_fragment.as_str()),
            _ => None,
        })
        .collect()
}

fn done_event(events: &[anyhow::Result<LlmStreamEvent>]) -> Option<&LlmStreamEvent> {
    events.iter().find_map(|e| match e {
        Ok(done @ LlmStreamEvent::Done { .. }) => Some(done),
        _ => None,
    })
}

// ── UTF-8 chunk tails ────────────────────────────────────────────────────────

#[tokio::test]
async fn openai_utf8_multibyte_split_across_chunks_reassembles() {
    let payload = r#"data: {"model":"m1","choices":[{"delta":{"content":"café 🚀 fin"}}]}"#;
    let bytes = payload.as_bytes();
    // Split inside the emoji's 4-byte UTF-8 sequence.
    let emoji_start = payload.find('🚀').unwrap();
    let cut = emoji_start + 2;
    let events = collect(openai_sse_events(
        chunks(&[&bytes[..cut], &bytes[cut..], b"\n\ndata: [DONE]\n\n"]),
        LlmProvider::OpenAi,
    ))
    .await;
    assert_eq!(joined_text(&events), "café 🚀 fin");
    assert!(done_event(&events).is_some());
}

#[tokio::test]
async fn anthropic_utf8_multibyte_split_across_chunks_reassembles() {
    let line = "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"héllo ✓\"}}\n\n";
    let bytes = line.as_bytes();
    let cut = line.find('é').unwrap() + 1; // inside the 2-byte é
    let tail = b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
    let events = collect(anthropic_sse_events(chunks(&[
        &bytes[..cut],
        &bytes[cut..],
        tail,
    ])))
    .await;
    assert_eq!(joined_text(&events), "héllo ✓");
}

// ── Cumulative partial tool JSON ─────────────────────────────────────────────

#[tokio::test]
async fn openai_tool_call_fragments_accumulate_to_complete_json() {
    let events = collect(openai_sse_events(
        chunks(&[
            br#"data: {"model":"m1","choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"lookup","arguments":""}}]}}]}"#,
            b"\n\n",
            br#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"city\":"}}]}}]}"#,
            b"\n\n",
            br#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"Oslo\"}"}}]}}]}"#,
            b"\n\ndata: [DONE]\n\n",
        ]),
        LlmProvider::OpenAi,
    ))
    .await;

    let named = events.iter().any(|e| {
        matches!(
            e,
            Ok(LlmStreamEvent::ToolCallDelta { index: 0, id: Some(id), name: Some(name), .. })
                if id == "call_1" && name == "lookup"
        )
    });
    assert!(named, "first fragment must carry id and name: {events:?}");
    let args = tool_arguments(&events, 0);
    assert_eq!(args, r#"{"city":"Oslo"}"#);
    serde_json::from_str::<serde_json::Value>(&args).expect("accumulated fragments parse as JSON");
}

#[tokio::test]
async fn anthropic_tool_input_json_accumulates() {
    let events = collect(anthropic_sse_events(chunks(&[
        b"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"lookup\"}}\n\n",
        b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"city\\\":\"}}\n\n",
        b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\"Oslo\\\"}\"}}\n\n",
        b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    ])))
    .await;

    let named = events.iter().any(|e| {
        matches!(
            e,
            Ok(LlmStreamEvent::ToolCallDelta { index: 1, id: Some(id), name: Some(name), .. })
                if id == "toolu_1" && name == "lookup"
        )
    });
    assert!(
        named,
        "content_block_start must carry id and name: {events:?}"
    );
    let args = tool_arguments(&events, 1);
    assert_eq!(args, r#"{"city":"Oslo"}"#);
}

// ── Thinking separation ──────────────────────────────────────────────────────

#[tokio::test]
async fn anthropic_thinking_is_separated_from_text() {
    let events = collect(anthropic_sse_events(chunks(&[
        b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"weighing options\"}}\n\n",
        b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"final answer\"}}\n\n",
        b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    ])))
    .await;
    assert_eq!(joined_thinking(&events), "weighing options");
    assert_eq!(joined_text(&events), "final answer");
}

// ── Usage accounting ─────────────────────────────────────────────────────────

#[tokio::test]
async fn openai_usage_reported_on_final_chunk() {
    let events = collect(openai_sse_events(
        chunks(&[
            br#"data: {"model":"m1","choices":[{"delta":{"content":"hi"}}]}"#,
            b"\n\n",
            br#"data: {"choices":[],"usage":{"prompt_tokens":11,"completion_tokens":5,"total_tokens":16}}"#,
            b"\n\ndata: [DONE]\n\n",
        ]),
        LlmProvider::OpenAi,
    ))
    .await;
    match done_event(&events) {
        Some(LlmStreamEvent::Done {
            usage: Some(usage), ..
        }) => {
            assert_eq!(usage.prompt_tokens, 11);
            assert_eq!(usage.completion_tokens, 5);
            assert_eq!(usage.total_tokens, 16);
        }
        other => panic!("expected Done with usage, got {other:?}"),
    }
}

#[tokio::test]
async fn anthropic_usage_merges_input_and_output_tokens() {
    let events = collect(anthropic_sse_events(chunks(&[
        b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-x\",\"usage\":{\"input_tokens\":40,\"output_tokens\":1}}}\n\n",
        b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
        b"event: message_delta\ndata: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":9}}\n\n",
        b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    ])))
    .await;
    match done_event(&events) {
        Some(LlmStreamEvent::Done {
            model,
            usage: Some(usage),
            ..
        }) => {
            assert_eq!(model, "claude-x");
            assert_eq!(usage.prompt_tokens, 40, "input tokens from message_start");
            assert_eq!(
                usage.completion_tokens, 9,
                "output tokens from message_delta"
            );
            assert_eq!(usage.total_tokens, 49);
        }
        other => panic!("expected Done with merged usage, got {other:?}"),
    }
}

#[tokio::test]
async fn anthropic_usage_counts_cached_input_in_the_prompt() {
    let events = collect(anthropic_sse_events(chunks(&[
        b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-x\",\"usage\":{\"input_tokens\":40,\"cache_read_input_tokens\":6000,\"cache_creation_input_tokens\":200,\"output_tokens\":1}}}\n\n",
        b"event: message_delta\ndata: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":9}}\n\n",
        b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    ])))
    .await;
    match done_event(&events) {
        Some(LlmStreamEvent::Done {
            usage: Some(usage), ..
        }) => {
            assert_eq!(
                usage.prompt_tokens, 6240,
                "run budgets must see the full prompt, not the uncached remainder"
            );
            assert_eq!(usage.prompt_tokens_details.cached_tokens, 6000);
            assert_eq!(usage.prompt_tokens_details.cache_write_tokens, 200);
            assert_eq!(usage.total_tokens, 6249);
        }
        other => panic!("expected Done with cached usage, got {other:?}"),
    }
}

#[tokio::test]
async fn openai_usage_reports_cached_prompt_tokens() {
    let events = collect(openai_sse_events(
        chunks(&[
            br#"data: {"choices":[],"usage":{"prompt_tokens":1000,"completion_tokens":5,"total_tokens":1005,"prompt_tokens_details":{"cached_tokens":900}}}"#,
            b"\n\ndata: [DONE]\n\n",
        ]),
        LlmProvider::OpenAi,
    ))
    .await;
    match done_event(&events) {
        Some(LlmStreamEvent::Done {
            usage: Some(usage), ..
        }) => {
            assert_eq!(usage.prompt_tokens, 1000);
            assert_eq!(usage.prompt_tokens_details.cached_tokens, 900);
        }
        other => panic!("expected Done with usage, got {other:?}"),
    }
}

#[tokio::test]
async fn ollama_usage_from_eval_counts() {
    let events = collect(ollama_ndjson_events(chunks(&[
        br#"{"model":"llama3","message":{"content":"hi"},"done":false}"#,
        b"\n",
        br#"{"model":"llama3","message":{"content":""},"done":true,"prompt_eval_count":7,"eval_count":3}"#,
        b"\n",
    ])))
    .await;
    match done_event(&events) {
        Some(LlmStreamEvent::Done {
            usage: Some(usage), ..
        }) => {
            assert_eq!(usage.prompt_tokens, 7);
            assert_eq!(usage.completion_tokens, 3);
            assert_eq!(usage.total_tokens, 10);
        }
        other => panic!("expected Done with eval-count usage, got {other:?}"),
    }
}

// ── EOF before the provider finish marker is failure, not success ────────────

#[tokio::test]
async fn openai_eof_without_done_marker_is_error() {
    let events = collect(openai_sse_events(
        chunks(&[
            br#"data: {"model":"m1","choices":[{"delta":{"content":"partial"}}]}"#,
            b"\n\n",
        ]),
        LlmProvider::OpenAi,
    ))
    .await;
    assert!(
        done_event(&events).is_none(),
        "no fabricated Done: {events:?}"
    );
    assert!(
        matches!(events.last(), Some(Err(_))),
        "EOF before [DONE] must surface an error: {events:?}"
    );
}

#[tokio::test]
async fn anthropic_eof_without_message_stop_is_error() {
    let events = collect(anthropic_sse_events(chunks(&[
        b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"partial\"}}\n\n",
    ])))
    .await;
    assert!(
        done_event(&events).is_none(),
        "no fabricated Done: {events:?}"
    );
    assert!(matches!(events.last(), Some(Err(_))));
}

#[tokio::test]
async fn ollama_eof_without_done_frame_is_error() {
    let events = collect(ollama_ndjson_events(chunks(&[
        br#"{"model":"llama3","message":{"content":"partial"},"done":false}"#,
        b"\n",
    ])))
    .await;
    assert!(
        done_event(&events).is_none(),
        "no fabricated Done: {events:?}"
    );
    assert!(matches!(events.last(), Some(Err(_))));
}

// ── Abort ────────────────────────────────────────────────────────────────────

#[tokio::test]
async fn dropping_a_stream_mid_flight_aborts_cleanly() {
    let mut s = openai_sse_events(
        chunks(&[
            br#"data: {"model":"m1","choices":[{"delta":{"content":"one"}}]}"#,
            b"\n\n",
            br#"data: {"choices":[{"delta":{"content":"two"}}]}"#,
            b"\n\ndata: [DONE]\n\n",
        ]),
        LlmProvider::OpenAi,
    );
    let first = s.next().await;
    assert!(matches!(first, Some(Ok(LlmStreamEvent::Delta { .. }))));
    drop(s); // must not panic or hang
}

// ── VCR fixtures: recorded-format transcripts + redaction + evidence manifest ─
//
// The fixtures are hand-authored from public wire-format documentation
// (clean-room invariant: no recorded traffic, no credentials by construction).
// Each transcript replays at several chunk sizes — including sizes that split
// multibyte UTF-8 — and must produce the same canonical events every time.

fn fixture_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/llm_streaming")
}

fn fixture_bytes(name: &str) -> Vec<u8> {
    std::fs::read(fixture_dir().join(name))
        .unwrap_or_else(|e| panic!("fixture {name} unreadable: {e}"))
}

fn byte_chunks(
    bytes: Vec<u8>,
    size: usize,
) -> impl futures_util::Stream<Item = ChunkResult> + Send + 'static {
    stream::iter(
        bytes
            .chunks(size.max(1))
            .map(|c| Ok(c.to_vec()))
            .collect::<Vec<ChunkResult>>(),
    )
}

/// Chunk sizes chosen to split SSE lines, JSON tokens, and multibyte chars.
const REPLAY_CHUNK_SIZES: [usize; 3] = [3, 7, 4096];

#[tokio::test]
async fn openai_fixture_replays_to_canonical_events_at_any_chunk_size() {
    let bytes = fixture_bytes("openai_chat_stream.sse");
    for size in REPLAY_CHUNK_SIZES {
        let events = collect(openai_sse_events(
            byte_chunks(bytes.clone(), size),
            LlmProvider::OpenAi,
        ))
        .await;
        assert_eq!(
            joined_text(&events),
            "Grüß dich, 世界 🌍",
            "chunk size {size}"
        );
        assert_eq!(
            joined_thinking(&events),
            "plan: greet, then call the weather tool",
            "chunk size {size}"
        );
        let args: serde_json::Value =
            serde_json::from_str(&tool_arguments(&events, 0)).expect("complete tool JSON");
        assert_eq!(args["city"], "Montréal");
        assert_eq!(args["unit"], "celsius");
        match done_event(&events) {
            Some(LlmStreamEvent::Done { model, usage, .. }) => {
                assert_eq!(model, "gpt-fixture-mini");
                let usage = usage.as_ref().expect("usage on final chunk");
                assert_eq!(
                    (
                        usage.prompt_tokens,
                        usage.completion_tokens,
                        usage.total_tokens
                    ),
                    (42, 17, 59)
                );
            }
            other => panic!("missing Done at chunk size {size}: {other:?}"),
        }
    }
}

#[tokio::test]
async fn anthropic_fixture_replays_to_canonical_events_at_any_chunk_size() {
    let bytes = fixture_bytes("anthropic_messages_stream.sse");
    for size in REPLAY_CHUNK_SIZES {
        let events = collect(anthropic_sse_events(byte_chunks(bytes.clone(), size))).await;
        assert_eq!(
            joined_text(&events),
            "La marée monte à 🌊",
            "chunk size {size}"
        );
        assert_eq!(
            joined_thinking(&events),
            "consider the tides before answering",
            "chunk size {size}"
        );
        // The tool_use opener carries id/name; fragments accumulate on index 2.
        let opener = events
            .iter()
            .find_map(|e| match e {
                Ok(LlmStreamEvent::ToolCallDelta {
                    index: 2,
                    id: Some(id),
                    name: Some(name),
                    ..
                }) => Some((id.clone(), name.clone())),
                _ => None,
            })
            .expect("tool_use opener with id and name");
        assert_eq!(
            opener,
            ("toolu_fixture_0".to_string(), "tide_table".to_string())
        );
        let args: serde_json::Value =
            serde_json::from_str(&tool_arguments(&events, 2)).expect("complete tool JSON");
        assert_eq!(args["harbor"], "Saint-Malo");
        match done_event(&events) {
            Some(LlmStreamEvent::Done { model, usage, .. }) => {
                assert_eq!(model, "claude-fixture-1");
                let usage = usage.as_ref().expect("merged usage");
                assert_eq!(
                    (
                        usage.prompt_tokens,
                        usage.completion_tokens,
                        usage.total_tokens
                    ),
                    (31, 23, 54)
                );
            }
            other => panic!("missing Done at chunk size {size}: {other:?}"),
        }
    }
}

#[tokio::test]
async fn ollama_fixture_replays_to_canonical_events_at_any_chunk_size() {
    let bytes = fixture_bytes("ollama_chat_stream.ndjson");
    for size in REPLAY_CHUNK_SIZES {
        let events = collect(ollama_ndjson_events(byte_chunks(bytes.clone(), size))).await;
        assert_eq!(
            joined_text(&events),
            "Bonjour le monde 🦙",
            "chunk size {size}"
        );
        assert_eq!(
            joined_thinking(&events),
            "short plan: answer in French",
            "chunk size {size}"
        );
        match done_event(&events) {
            Some(LlmStreamEvent::Done { model, usage, .. }) => {
                assert_eq!(model, "llama-fixture:8b");
                let usage = usage.as_ref().expect("eval-count usage");
                assert_eq!(
                    (
                        usage.prompt_tokens,
                        usage.completion_tokens,
                        usage.total_tokens
                    ),
                    (11, 7, 18)
                );
            }
            other => panic!("missing Done at chunk size {size}: {other:?}"),
        }
    }
}

#[test]
fn fixture_manifest_is_complete_and_hashes_match() {
    use sha2::{Digest, Sha256};

    let manifest: serde_json::Value =
        serde_json::from_slice(&fixture_bytes("manifest.json")).expect("manifest parses");
    assert_eq!(manifest["schema"], "hsm.llm_streaming_fixture_manifest.v1");
    let entries = manifest["fixtures"].as_array().expect("fixtures array");
    assert!(!entries.is_empty());

    let mut listed = std::collections::BTreeSet::new();
    for entry in entries {
        let file = entry["file"].as_str().expect("fixture file name");
        let expected = entry["sha256"].as_str().expect("fixture sha256");
        let actual = format!("{:x}", Sha256::digest(fixture_bytes(file)));
        assert_eq!(actual, expected, "hash drift in {file} — evidence is stale");
        assert!(
            listed.insert(file.to_string()),
            "duplicate manifest entry {file}"
        );
        assert!(
            !entry["proves"].as_array().unwrap_or(&Vec::new()).is_empty(),
            "{file} must state what it proves"
        );
    }

    // Every transcript on disk must be covered by the manifest — no silent,
    // unaccounted fixtures.
    for dir_entry in std::fs::read_dir(fixture_dir()).expect("fixture dir") {
        let name = dir_entry.expect("dir entry").file_name();
        let name = name.to_string_lossy();
        if name == "manifest.json" {
            continue;
        }
        assert!(
            listed.contains(name.as_ref()),
            "fixture {name} on disk but missing from manifest.json"
        );
    }
}

#[test]
fn fixtures_contain_no_credential_material() {
    const FORBIDDEN: [&str; 8] = [
        "sk-",
        "bearer",
        "api_key",
        "api-key",
        "authorization",
        "access_token",
        "refresh_token",
        "client_secret",
    ];
    for dir_entry in std::fs::read_dir(fixture_dir()).expect("fixture dir") {
        let path = dir_entry.expect("dir entry").path();
        // The manifest documents the redaction rules (and so names the
        // forbidden patterns); the guard applies to the transcripts themselves.
        if path.file_name().is_some_and(|n| n == "manifest.json") {
            continue;
        }
        let lower =
            String::from_utf8_lossy(&std::fs::read(&path).expect("readable")).to_lowercase();
        for pattern in FORBIDDEN {
            assert!(
                !lower.contains(pattern),
                "redaction guard: {} contains forbidden pattern {pattern:?}",
                path.display()
            );
        }
    }
}
