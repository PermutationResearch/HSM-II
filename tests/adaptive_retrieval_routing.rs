//! Pins the adaptive-retrieval-v2 routing policy through the public benchmark
//! seam: a temporal phrase without an explicit bitemporal filter keeps the
//! temporal intent for telemetry but ranks on content only, because without an
//! anchor date the recency and temporal channels rank by ingestion order.

use std::collections::BTreeSet;

use hyper_stigmergy::eval::full_blend_bench::{auto_route_traces, route_distribution};
use hyper_stigmergy::eval::longmemeval_bench::{BenchCorpus, BenchQuery};

fn corpus(questions: &[(&str, &str)]) -> BenchCorpus {
    BenchCorpus {
        sessions: Vec::new(),
        queries: questions
            .iter()
            .map(|(id, question)| BenchQuery {
                question_id: (*id).to_string(),
                question: (*question).to_string(),
                answer_session_ids: BTreeSet::new(),
            })
            .collect(),
    }
}

fn has(channels: &[String], name: &str) -> bool {
    channels.iter().any(|channel| channel == name)
}

#[test]
fn temporal_phrase_without_filter_ranks_on_content_only() {
    let traces = auto_route_traces(&corpus(&[
        (
            "order",
            "Which event did I attend first, the 'Effective Time Management' workshop or the 'Data Analysis using Python' webinar?",
        ),
        ("since", "What changed since last month in the refund policy?"),
        ("month", "Which vehicle did I take care of first in February, the bike or the car?"),
    ]));
    assert_eq!(traces.len(), 3, "every question yields one trace");
    for trace in &traces {
        assert_eq!(trace.intent, "temporal", "question {}", trace.question_id);
        assert_eq!(
            trace.lexical_mode, "websearch_or",
            "question {}",
            trace.question_id
        );
        assert!(
            has(&trace.enabled_channels, "lexical"),
            "question {}",
            trace.question_id
        );
        assert!(
            has(&trace.enabled_channels, "dense"),
            "question {}",
            trace.question_id
        );
        assert!(
            !has(&trace.enabled_channels, "temporal"),
            "question {}",
            trace.question_id
        );
        assert!(
            !has(&trace.enabled_channels, "recency"),
            "question {}",
            trace.question_id
        );
        for channel in ["temporal", "recency"] {
            assert_eq!(
                trace
                    .skipped_channel_reasons
                    .get(channel)
                    .map(String::as_str),
                Some("temporal_phrase_without_filter_ranks_on_content"),
                "question {} channel {channel}",
                trace.question_id
            );
        }
        assert!(
            trace
                .matched_signals
                .iter()
                .any(|signal| signal.starts_with("temporal:")),
            "question {} keeps the temporal signal for telemetry",
            trace.question_id
        );
    }
}

#[test]
fn non_temporal_questions_keep_their_routes() {
    let traces = auto_route_traces(&corpus(&[
        (
            "semantic",
            "Explain how our refund policy handles unusual customer circumstances",
        ),
        (
            "exact",
            "What is the name of the restaurant I mentioned wanting to try for my anniversary dinner?",
        ),
    ]));
    assert_eq!(traces[0].intent, "semantic");
    assert!(has(&traces[0].enabled_channels, "dense"));
    assert!(!has(&traces[0].enabled_channels, "temporal"));
    assert_eq!(
        traces[0]
            .skipped_channel_reasons
            .get("temporal")
            .map(String::as_str),
        Some("no_temporal_intent_or_filter")
    );
    assert_eq!(traces[1].intent, "exact_factual");
    assert!(!has(&traces[1].enabled_channels, "dense"));
    let distribution = route_distribution(&traces);
    assert_eq!(distribution.get("semantic"), Some(&1));
    assert_eq!(distribution.get("exact_factual"), Some(&1));
}
