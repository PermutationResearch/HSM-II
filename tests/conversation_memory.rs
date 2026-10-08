//! The Company OS conversation memory (OptChat summary tree) against a real
//! Postgres: projection of thread and room messages onto a dense log,
//! compression through the `Compressor` seam, retention/moderation
//! visibility, and the schema's refusal of gaps and orphan merges.
//!
//! An integration test (not a unit test in `chat_memory_store.rs`) so it links
//! against the library build instead of the very large lib test harness.

use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use std::time::Instant;

use async_trait::async_trait;
use hyper_stigmergy::company_os::chat_memory_store::{
    compress, CompressBudget, Compressor, CompressorTurn, ConversationMemory, MemoryScope,
};
use sqlx::PgPool;
use uuid::Uuid;
async fn seed(pool: &PgPool) -> (Uuid, Uuid) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug, display_name) VALUES($1, 'Memory Co') RETURNING id",
    )
    .bind(format!("memory-{}", Uuid::new_v4()))
    .fetch_one(pool)
    .await
    .expect("company");
    let thread_id: Uuid = sqlx::query_scalar(
        "INSERT INTO chat_threads(company_id, actor) VALUES($1, 'owner') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("thread");
    (company_id, thread_id)
}

async fn say(pool: &PgPool, thread_id: Uuid, role: &str, content: &str) {
    sqlx::query(
        "INSERT INTO chat_thread_messages(thread_id, role, content, created_at)
         VALUES($1, $2, $3, clock_timestamp())",
    )
    .bind(thread_id)
    .bind(role)
    .bind(content)
    .execute(pool)
    .await
    .expect("message");
}

/// Answers every request with a short line naming the step, and records
/// what it was asked.
struct Scripted {
    asked: Mutex<Vec<String>>,
    fail: bool,
}

#[async_trait]
impl Compressor for Scripted {
    async fn complete(&self, _system: &str, turns: &[CompressorTurn]) -> Result<String, String> {
        let CompressorTurn::User(text) = &turns[0] else {
            unreachable!()
        };
        self.asked.lock().unwrap().push(text.clone());
        if self.fail {
            return Err("provider down".into());
        }
        let n = self.asked.lock().unwrap().len();
        Ok(format!("summary {n}: {}", "z".repeat(300)))
    }
}

fn budget() -> CompressBudget {
    CompressBudget {
        max_calls: 100,
        deadline: Instant::now() + std::time::Duration::from_secs(60),
        jobs: 4,
        tries: 3,
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn the_whole_thread_reaches_the_view_not_only_the_last_twenty_turns(pool: PgPool) {
    let (company_id, thread_id) = seed(&pool).await;
    say(
        &pool,
        thread_id,
        "user",
        "the launch codename is BLUE HERON; remember it",
    )
    .await;
    say(&pool, thread_id, "assistant", "noted: BLUE HERON").await;
    for turn in 0..30 {
        say(&pool, thread_id, "user", &format!("status check {turn}")).await;
        say(&pool, thread_id, "assistant", &format!("all green {turn}")).await;
    }
    say(&pool, thread_id, "system", "[typed-controller] diagnostic").await;

    let memory = ConversationMemory::open(&pool, company_id, MemoryScope::Thread(thread_id))
        .await
        .unwrap();
    assert_eq!(memory.tree.len(), 62, "system rows are not conversation");
    let view = memory.render();
    assert!(
        view.contains("0+1|user: the launch codename is BLUE HERON"),
        "{view}"
    );
    assert!(view.contains("61+1|talk: all green 29"), "{view}");
}

#[sqlx::test(migrations = "./migrations")]
async fn projection_keeps_sequences_stable_across_turns(pool: PgPool) {
    let (company_id, thread_id) = seed(&pool).await;
    say(&pool, thread_id, "user", "first").await;
    ConversationMemory::open(&pool, company_id, MemoryScope::Thread(thread_id))
        .await
        .unwrap();
    say(&pool, thread_id, "assistant", "second").await;
    let memory = ConversationMemory::open(&pool, company_id, MemoryScope::Thread(thread_id))
        .await
        .unwrap();
    assert_eq!(memory.tree.len(), 2);
    assert_eq!(memory.zoom(&pool, 0, 1).await.unwrap(), "0+0|user: first");
    assert_eq!(memory.zoom(&pool, 1, 1).await.unwrap(), "1+0|talk: second");
    let again = ConversationMemory::open(&pool, company_id, MemoryScope::Thread(thread_id))
        .await
        .unwrap();
    assert_eq!(again.tree.len(), 2, "reopening must not project twice");
}

#[sqlx::test(migrations = "./migrations")]
async fn compressed_summaries_are_stored_and_serve_the_next_turn(pool: PgPool) {
    let (company_id, thread_id) = seed(&pool).await;
    for turn in 0..4 {
        say(
            &pool,
            thread_id,
            "user",
            &format!("long question {turn} {}", "q".repeat(700)),
        )
        .await;
        say(
            &pool,
            thread_id,
            "assistant",
            &format!("long answer {turn} {}", "a".repeat(700)),
        )
        .await;
    }
    let mut memory = ConversationMemory::open(&pool, company_id, MemoryScope::Thread(thread_id))
        .await
        .unwrap();
    let compressor = Scripted {
        asked: Mutex::new(Vec::new()),
        fail: false,
    };
    let report = compress(
        &mut memory,
        &pool,
        &compressor,
        budget(),
        &AtomicBool::new(false),
    )
    .await;
    assert_eq!(report.error, None);
    assert!(report.compressed >= 8, "{report:?}");
    assert_eq!(report.pending_after, 0, "{report:?}");
    let asked = compressor.asked.lock().unwrap().clone();
    assert!(
        asked[0].starts_with("<chat>\n\n</chat>"),
        "the first leaf has no context: {}",
        asked[0]
    );
    assert!(
        asked[1].starts_with("<chat>\nsummary 1:"),
        "the next leaf sees the view so far: {}",
        asked[1]
    );

    let next = ConversationMemory::open(&pool, company_id, MemoryScope::Thread(thread_id))
        .await
        .unwrap();
    let view = next.render();
    assert!(view.contains("summary 1:"), "{view}");
    assert!(!view.contains("not summarized yet"), "{view}");
    let recent = next.recent_messages(2);
    assert_eq!(
        recent.len(),
        2,
        "summarized messages still feed skill routing"
    );
    assert!(
        recent[1].0 == "assistant" && recent[1].1.starts_with("long answer 3"),
        "{recent:?}"
    );
    let stored: i64 =
        sqlx::query_scalar("SELECT count(*) FROM conversation_memory_nodes WHERE thread_id=$1")
            .bind(thread_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(stored >= 8 + 4, "leaves and merges are stored: {stored}");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_failing_compressor_leaves_nodes_unbuilt_without_failing_the_turn(pool: PgPool) {
    let (company_id, thread_id) = seed(&pool).await;
    say(&pool, thread_id, "user", &"long ".repeat(200)).await;
    let mut memory = ConversationMemory::open(&pool, company_id, MemoryScope::Thread(thread_id))
        .await
        .unwrap();
    let compressor = Scripted {
        asked: Mutex::new(Vec::new()),
        fail: true,
    };
    let report = compress(
        &mut memory,
        &pool,
        &compressor,
        budget(),
        &AtomicBool::new(false),
    )
    .await;
    assert_eq!(report.failures, 1, "{report:?}");
    assert_eq!(
        report.calls, 1,
        "a failed node is not retried in the same pass"
    );
    assert!(memory.render().contains("not summarized yet"));
}

#[sqlx::test(migrations = "./migrations")]
async fn the_log_and_tree_refuse_gaps_and_unknown_children(pool: PgPool) {
    let (company_id, thread_id) = seed(&pool).await;
    say(&pool, thread_id, "user", "hello").await;
    let message_id: Uuid =
        sqlx::query_scalar("SELECT id FROM chat_thread_messages WHERE thread_id=$1")
            .bind(thread_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let gap = sqlx::query(
        "INSERT INTO conversation_memory_log(company_id, scope_kind, scope_id, thread_id, seq,
             thread_message_id, kind)
         VALUES($1,'thread',$2,$2,5,$3,'user')",
    )
    .bind(company_id)
    .bind(thread_id)
    .bind(message_id)
    .execute(&pool)
    .await;
    assert!(gap.is_err(), "a sequence gap must be refused");
    let orphan = sqlx::query(
        "INSERT INTO conversation_memory_nodes(company_id, scope_kind, scope_id, thread_id, level,
             idx, summary_text, source, algorithm_version, source_oldest_at)
         VALUES($1,'thread',$2,$2,1,0,'x','compressor','optchat-v1',now())",
    )
    .bind(company_id)
    .bind(thread_id)
    .execute(&pool)
    .await;
    assert!(orphan.is_err(), "a merge without children must be refused");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_room_memory_names_speakers_and_honours_moderation(pool: PgPool) {
    let (company_id, _) = seed(&pool).await;
    let channel_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_channels(company_id, kind, name, created_by)
         VALUES($1, 'named', 'zeron-group:launch', 'owner') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("room");
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id, name, role, status)
         VALUES($1, 'Ana', 'worker', 'active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("agent");
    let mut ids = Vec::new();
    for (sequence, (sender, body)) in [
        ("owner".to_owned(), "ship it Friday"),
        (agent_id.to_string(), "on it"),
        ("owner".to_owned(), "my card number is 4111"),
    ]
    .into_iter()
    .enumerate()
    {
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_channel_messages(company_id, channel_id, sequence, sender,
                 idempotency_key, body, attachment_refs)
             VALUES($1,$2,$3,$4,$5,$6,'[]'::jsonb) RETURNING id",
        )
        .bind(company_id)
        .bind(channel_id)
        .bind(sequence as i64)
        .bind(&sender)
        .bind(format!("room-{sequence}"))
        .bind(body)
        .fetch_one(&pool)
        .await
        .expect("room message");
        ids.push(id);
    }
    sqlx::query(
        "INSERT INTO agent_channel_moderation_events(company_id, message_id, sequence, action, actor, reason)
         VALUES($1,$2,0,'hide','owner','pasted a secret')",
    )
    .bind(company_id)
    .bind(ids[2])
    .execute(&pool)
    .await
    .expect("moderation");

    let memory = ConversationMemory::open(&pool, company_id, MemoryScope::Room(channel_id))
        .await
        .unwrap();
    let view = memory.render();
    assert!(view.contains("0+1|user: owner: ship it Friday"), "{view}");
    assert!(
        view.contains("1+1|talk: Ana: on it"),
        "the bot speaks as talk, by name: {view}"
    );
    assert!(
        !view.contains("4111"),
        "a hidden message never reaches the view: {view}"
    );
    assert!(memory
        .zoom(&pool, 2, 1)
        .await
        .unwrap()
        .contains("not visible"));
    assert_eq!(
        memory.zoom(&pool, 1, 1).await.unwrap(),
        "1+0|talk: Ana: on it"
    );
}
