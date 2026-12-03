use super::*;

async fn company_and_agent(pool: &PgPool) -> (Uuid, Uuid) {
    let company_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
           VALUES ($1, 'Zoom Co', '/tmp/chat-history', '{}')
           RETURNING id"#,
    )
    .bind(format!("zoom-{}", Uuid::new_v4()))
    .fetch_one(pool)
    .await
    .expect("company");
    let agent_id = agent(pool, company_id, "companion").await;
    (company_id, agent_id)
}

async fn agent(pool: &PgPool, company_id: Uuid, name: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO company_agents(company_id, name, role, status) \
         VALUES($1, $2, 'worker', 'active') RETURNING id",
    )
    .bind(company_id)
    .bind(name)
    .fetch_one(pool)
    .await
    .expect("agent")
}

/// A human identity and its companion thread with `agent_id`.
async fn thread_for(pool: &PgPool, company_id: Uuid, agent_id: Uuid) -> (Uuid, Uuid) {
    let (identity_id, companion_user_id): (Uuid, Uuid) = sqlx::query_as(
        r#"INSERT INTO user_identities(company_id, provider, provider_user_id)
           VALUES($1, 'test', $2) RETURNING id, internal_user_id"#,
    )
    .bind(company_id)
    .bind(format!("user-{}", Uuid::new_v4()))
    .fetch_one(pool)
    .await
    .expect("identity");
    let thread_id = open_companion_thread(
        pool,
        company_id,
        identity_id,
        companion_user_id,
        "tester",
        agent_id,
    )
    .await
    .expect("thread");
    (companion_user_id, thread_id)
}

async fn seed(pool: &PgPool) -> (Uuid, Uuid, Uuid, Uuid) {
    let (company_id, agent_id) = company_and_agent(pool).await;
    let (companion_user_id, thread_id) = thread_for(pool, company_id, agent_id).await;
    (company_id, agent_id, companion_user_id, thread_id)
}

async fn turn(
    pool: &PgPool,
    ids: (Uuid, Uuid, Uuid, Uuid),
    turn: i64,
    user: &str,
    assistant: &str,
) {
    let (company_id, agent_id, companion_user_id, thread_id) = ids;
    let turn_id = Uuid::new_v4();
    for (role, text) in [("user", user), ("assistant", assistant)] {
        append_message(
            pool,
            company_id,
            companion_user_id,
            agent_id,
            thread_id,
            turn_id,
            role,
            text,
            &format!("{role}-{turn}"),
        )
        .await
        .unwrap_or_else(|error| panic!("append {role} {turn}: {error}"));
    }
}

fn owner(ids: (Uuid, Uuid, Uuid, Uuid)) -> HistoryReader {
    HistoryReader::Owner {
        companion_user_id: ids.2,
        companion_agent_id: ids.1,
    }
}

fn range(start_turn_seq: i64, end_turn_seq: i64) -> ZoomTarget {
    ZoomTarget::Range {
        start_turn_seq,
        end_turn_seq,
    }
}

/// Every `(start, end)` range named by a line header in an assembled cover.
fn header_ranges(context: &str) -> Vec<(i64, i64)> {
    let mut ranges = Vec::new();
    for marker in ["[summary turns ", "[older turns ", "[older turn "] {
        let mut rest = context;
        while let Some(at) = rest.find(marker) {
            rest = &rest[at + marker.len()..];
            let spec: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '-')
                .collect();
            let (start, end) = match spec.split_once('-') {
                Some((start, end)) => (start.parse().unwrap(), end.parse().unwrap()),
                None => {
                    let unit: i64 = spec.parse().unwrap();
                    (unit, unit)
                }
            };
            ranges.push((start, end));
        }
    }
    ranges.sort();
    ranges
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn zoom_recovers_exact_messages_from_a_leaf_summary(pool: PgPool) {
    let ids = seed(&pool).await;
    turn(&pool, ids, 1, "what is due Friday?", "the Dupont invoice").await;
    turn(&pool, ids, 2, "who owns it?", "finance").await;

    let zoom = zoom_summary(&pool, ids.0, owner(ids), ids.3, range(1, 2))
        .await
        .unwrap();
    assert_eq!(zoom.level, Some(1));
    assert!(zoom.children.is_empty());
    assert_eq!(zoom.messages.len(), 4);
    assert!(zoom
        .messages
        .iter()
        .any(|m| m.role == "user" && m.content == "what is due Friday?"));
    assert!(zoom
        .messages
        .iter()
        .any(|m| m.role == "assistant" && m.content == "finance"));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn zoom_returns_children_for_a_higher_level_node(pool: PgPool) {
    let ids = seed(&pool).await;
    for n in 1..=4_i64 {
        turn(
            &pool,
            ids,
            n,
            &format!("question {n}"),
            &format!("answer {n}"),
        )
        .await;
    }

    let zoom = zoom_summary(&pool, ids.0, owner(ids), ids.3, range(1, 4))
        .await
        .unwrap();
    assert_eq!(zoom.level, Some(2));
    assert_eq!(zoom.children.len(), 2);
    assert!(zoom
        .children
        .iter()
        .any(|c| c.start_turn_seq == 1 && c.end_turn_seq == 2));
    assert!(zoom
        .children
        .iter()
        .any(|c| c.start_turn_seq == 3 && c.end_turn_seq == 4));
    assert!(zoom.uncovered.is_empty(), "{:?}", zoom.uncovered);

    // Zooming by a child's node id lands on the exact leaf turns.
    let leaf = zoom_summary(
        &pool,
        ids.0,
        owner(ids),
        ids.3,
        ZoomTarget::Node(zoom.children[1].node_id),
    )
    .await
    .unwrap();
    assert_eq!((leaf.start_turn_seq, leaf.end_turn_seq), (3, 4));
    assert_eq!(leaf.messages.len(), 4);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn zoom_falls_back_to_raw_transcript_when_no_node_exists(pool: PgPool) {
    let (company_id, agent_id, companion_user_id, thread_id) = seed(&pool).await;

    // A lone user turn has no completed pair, so no summary node exists;
    // the range must still resolve to the exact raw message.
    append_message(
        &pool,
        company_id,
        companion_user_id,
        agent_id,
        thread_id,
        Uuid::new_v4(),
        "user",
        "solo question",
        "solo-1",
    )
    .await
    .unwrap();

    let zoom = zoom_summary(
        &pool,
        company_id,
        HistoryReader::Owner {
            companion_user_id,
            companion_agent_id: agent_id,
        },
        thread_id,
        range(1, 1),
    )
    .await
    .unwrap();
    assert_eq!(zoom.level, None);
    assert_eq!(zoom.messages.len(), 1);
    assert_eq!(zoom.messages[0].content, "solo question");
}

/// A deep node must represent its whole span. extractive-pairwise-v1 kept a
/// byte prefix of each child, so an 8-turn node carried nested range headers
/// and the earliest turns while the latest turns were cut first.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn every_summary_level_represents_its_whole_span(pool: PgPool) {
    let ids = seed(&pool).await;
    for n in 1..=8_i64 {
        turn(
            &pool,
            ids,
            n,
            &format!("Please remember project Codename{n} and its long rationale about quarterly planning and budget allocation across several departments."),
            &format!("Recorded Codename{n} with owner Team{n}; I will keep the full context for later reference in the operating plan."),
        )
        .await;
    }
    let root = zoom_summary(&pool, ids.0, owner(ids), ids.3, range(1, 8))
        .await
        .unwrap();
    assert_eq!(root.level, Some(3));
    let text = root.summary_text.expect("root text");
    for n in [1, 8] {
        assert!(
            text.contains(&format!("Codename{n}")),
            "level-3 node must still mention turn {n}: {text}"
        );
    }
    assert!(text.len() <= summary_byte_limit(3), "{} bytes", text.len());
}

/// Context assembly never silently drops an old range: 63 old turns
/// decompose into five nodes plus a raw turn, whose v1 text overflowed the
/// 3 KiB tree budget, and the walk used to `break`, losing turns 1-32.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn context_covers_every_old_turn_within_its_budget(pool: PgPool) {
    let ids = seed(&pool).await;
    for n in 1..=71_i64 {
        turn(
            &pool,
            ids,
            n,
            &format!("Turn {n} question about vendor Vendor{n} payment schedules and the approvals needed before the end of the quarter."),
            &format!("Turn {n} answer: Vendor{n} is paid net 30 after the controller approves the invoice batch and the budget owner signs off."),
        )
        .await;
    }
    let context = load_context(&pool, ids.0, ids.2, ids.1, ids.3, "", 0)
        .await
        .unwrap();
    assert_eq!(context.max_turn_seq, 71);
    let summary = &context.summary_context;
    assert!(
        summary.len() <= SUMMARY_CONTEXT_BYTES,
        "{} bytes",
        summary.len()
    );
    let tree_start = summary.find("\n\n").expect("preamble") + 2;
    assert!(
        summary.len() - tree_start <= SUMMARY_TREE_BYTES,
        "tree {} bytes",
        summary.len() - tree_start
    );
    let ranges = header_ranges(summary);
    let mut next = 1;
    for (start, end) in &ranges {
        assert_eq!(
            *start, next,
            "gap or overlap before {start}: {ranges:?}\n{summary}"
        );
        next = end + 1;
    }
    assert_eq!(
        next, 64,
        "old turns 1..=63 must all be covered: {ranges:?}\n{summary}"
    );
    assert!(
        summary.contains(&format!("thread {}", ids.3)),
        "zoom handle missing"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn recall_accepts_one_word_and_honors_a_bounded_limit(pool: PgPool) {
    let ids = seed(&pool).await;
    for n in 1..=20_i64 {
        let user = if n <= 8 {
            format!("note {n} about Dupont")
        } else {
            format!("note {n}")
        };
        turn(&pool, ids, n, &user, &format!("ok {n}")).await;
    }
    // Turns 13..=20 are recent; 1..=8 mention Dupont among the older turns.
    let single = load_context(
        &pool,
        ids.0,
        ids.2,
        ids.1,
        ids.3,
        "Dupont",
        DEFAULT_RECALL_LIMIT,
    )
    .await
    .unwrap();
    assert!(
        single
            .summary_context
            .contains("### Exact older transcript matches"),
        "a one-word query must recall: {}",
        single.summary_context
    );
    let hits = |context: &TranscriptContext| context.summary_context.matches("\n- Turn ").count();
    assert_eq!(hits(&single), DEFAULT_RECALL_LIMIT);

    let five = load_context(&pool, ids.0, ids.2, ids.1, ids.3, "Dupont", 5)
        .await
        .unwrap();
    assert_eq!(hits(&five), 5);

    let clamped = load_context(&pool, ids.0, ids.2, ids.1, ids.3, "Dupont", 500)
        .await
        .unwrap();
    assert_eq!(hits(&clamped), 8, "all eight older matches, under the cap");
    assert!(hits(&clamped) <= MAX_CONTEXT_RECALL_LIMIT);

    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(&pool, ids.0)
        .await
        .unwrap();
    let searched = search_history_tx(&mut tx, ids.0, owner(ids), ids.3, "Dupont", 500)
        .await
        .unwrap();
    assert_eq!(searched.len(), 8);
    let one = search_history_tx(&mut tx, ids.0, owner(ids), ids.3, "Dupont", 1)
        .await
        .unwrap();
    assert_eq!(one.len(), 1);
}

/// Retention keys on the age of the SOURCE turns, not the node's own
/// created_at: a leaf written now over expired turns must stay hidden.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn retention_hides_summaries_whose_source_turns_expired(pool: PgPool) {
    let ids = seed(&pool).await;
    let (company_id, agent_id, companion_user_id, thread_id) = ids;
    // Turn 1 and turn 2's user message are 40 days old; turn 2's reply lands
    // now, which builds the [1-2] leaf today.
    let turn_one = Uuid::new_v4();
    let turn_two = Uuid::new_v4();
    for (turn_id, seq, role, content, key) in [
        (turn_one, 1_i64, "user", "old secret question", "old-u1"),
        (turn_one, 1, "assistant", "old secret answer", "old-a1"),
        (turn_two, 2, "user", "old follow up", "old-u2"),
    ] {
        sqlx::query(
            r#"INSERT INTO chat_thread_messages(
                   thread_id, role, content, turn_id, turn_seq, idempotency_key, created_at
               ) VALUES($1,$2,$3,$4,$5,$6, now() - interval '40 days')"#,
        )
        .bind(thread_id)
        .bind(role)
        .bind(content)
        .bind(turn_id)
        .bind(seq)
        .bind(key)
        .execute(&pool)
        .await
        .expect("old message");
    }
    sqlx::query("UPDATE chat_threads SET next_turn_seq=2 WHERE id=$1")
        .bind(thread_id)
        .execute(&pool)
        .await
        .expect("advance turns");
    append_message(
        &pool,
        company_id,
        companion_user_id,
        agent_id,
        thread_id,
        turn_two,
        "assistant",
        "fresh reply",
        "new-a2",
    )
    .await
    .expect("fresh reply");
    let node_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM chat_thread_summary_nodes WHERE thread_id=$1 AND level=1",
    )
    .bind(thread_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(node_count, 1, "the leaf was written today");

    sqlx::query(
        r#"INSERT INTO company_retention_policies(company_id, policy_key, subject_type, retention_days)
           VALUES($1, 'messages-30d', 'messages', 30)"#,
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("retention policy");

    let zoom = zoom_summary(&pool, company_id, owner(ids), thread_id, range(1, 2))
        .await
        .unwrap();
    assert_eq!(zoom.level, None, "the expired leaf must be hidden");
    assert!(zoom.summary_text.is_none());
    assert_eq!(zoom.messages.len(), 1, "{:?}", zoom.messages);
    assert_eq!(zoom.messages[0].content, "fresh reply");

    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(&pool, company_id)
        .await
        .unwrap();
    let overview = thread_overview_tx(&mut tx, company_id, owner(ids), thread_id)
        .await
        .unwrap();
    assert!(overview.children.is_empty(), "{:?}", overview.children);
    assert_eq!(
        overview.uncovered,
        vec![TurnRange {
            start_turn_seq: 1,
            end_turn_seq: 2
        }]
    );
}

/// The thread row lock serializes appends, so a retry racing its original
/// with the same idempotency key reports `duplicate: true` rather than a
/// unique-violation error.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn concurrent_retry_with_one_idempotency_key_is_a_duplicate(pool: PgPool) {
    let (company_id, agent_id, companion_user_id, thread_id) = seed(&pool).await;
    let turn_id = Uuid::new_v4();
    let append = || {
        append_message(
            &pool,
            company_id,
            companion_user_id,
            agent_id,
            thread_id,
            turn_id,
            "user",
            "same question",
            "retry-key",
        )
    };
    for _ in 0..5 {
        let (first, second) = tokio::join!(append(), append());
        let first = first.expect("first append");
        let second = second.expect("racing retry must not error");
        assert_eq!(first.message_id, second.message_id);
        assert_eq!(first.turn_seq, 1);
        assert_eq!(second.turn_seq, 1);
    }
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM chat_thread_messages WHERE thread_id=$1 AND idempotency_key='retry-key'",
    )
    .bind(thread_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 1);
    let next: i64 = sqlx::query_scalar("SELECT next_turn_seq FROM chat_threads WHERE id=$1")
        .bind(thread_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(next, 1, "a duplicate must not allocate a turn");
}

/// The read surface is principal-scoped: an agent reads only threads it is
/// the companion in, a person only their own; anything else is NotFound.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn zoom_readers_are_scoped_to_their_own_threads(pool: PgPool) {
    let ids = seed(&pool).await;
    let (company_id, agent_id, companion_user_id, thread_id) = ids;
    turn(&pool, ids, 1, "hello there", "hi").await;
    turn(&pool, ids, 2, "second", "reply").await;
    let other_agent = agent(&pool, company_id, "other").await;
    let (other_user, other_thread) = thread_for(&pool, company_id, other_agent).await;

    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(&pool, company_id)
        .await
        .unwrap();
    let companion = HistoryReader::Companion { agent_id };
    let listed = list_readable_threads_tx(&mut tx, company_id, companion)
        .await
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].thread_id, thread_id);
    assert_eq!(
        listed[0].companion_agent_id.as_deref(),
        Some(agent_id.to_string().as_str())
    );
    zoom_summary_tx(&mut tx, company_id, companion, thread_id, range(1, 2))
        .await
        .expect("the companion reads its own thread");
    assert!(matches!(
        zoom_summary_tx(&mut tx, company_id, companion, other_thread, range(1, 1)).await,
        Err(ChatHistoryError::NotFound)
    ));
    assert!(matches!(
        zoom_summary_tx(
            &mut tx,
            company_id,
            HistoryReader::Companion {
                agent_id: other_agent
            },
            thread_id,
            range(1, 2)
        )
        .await,
        Err(ChatHistoryError::NotFound)
    ));

    let human = HistoryReader::Human { companion_user_id };
    assert_eq!(
        list_readable_threads_tx(&mut tx, company_id, human)
            .await
            .unwrap()
            .len(),
        1
    );
    search_history_tx(&mut tx, company_id, human, thread_id, "hello", 3)
        .await
        .expect("the person reads their own thread");
    assert!(matches!(
        search_history_tx(
            &mut tx,
            company_id,
            HistoryReader::Human {
                companion_user_id: other_user
            },
            thread_id,
            "hello",
            3
        )
        .await,
        Err(ChatHistoryError::NotFound)
    ));
    // A different company's tenant context sees nothing either.
    let (stranger_company, _) = company_and_agent(&pool).await;
    let mut stranger =
        company_os_core::database::begin_read_only_tenant_transaction(&pool, stranger_company)
            .await
            .unwrap();
    assert!(matches!(
        zoom_summary_tx(
            &mut stranger,
            stranger_company,
            companion,
            thread_id,
            range(1, 2)
        )
        .await,
        Err(ChatHistoryError::NotFound)
    ));
}

/// The summary trees FORCE row security, so even the table owner reads
/// nothing without a signed tenant context and only its tenant with one.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn summary_nodes_force_tenant_rls_on_the_table_owner(pool: PgPool) {
    let ids = seed(&pool).await;
    for n in 1..=4_i64 {
        turn(&pool, ids, n, &format!("q{n}"), &format!("a{n}")).await;
    }
    let other = seed(&pool).await;
    turn(&pool, other, 1, "e", "f").await;
    turn(&pool, other, 2, "g", "h").await;

    let mut tx = pool.begin().await.unwrap();
    // The sqlx fixture's objects are owned by the bootstrap superuser, which
    // bypasses RLS unconditionally; hand the tables (and the policy's tenant
    // function) to the production owner role for this transaction so FORCE is
    // what is under test. Everything is rolled back.
    for statement in [
        "ALTER TABLE public.chat_thread_summary_nodes OWNER TO hsm_company_migration_owner",
        "ALTER TABLE public.agent_channel_summary_nodes OWNER TO hsm_company_migration_owner",
        "GRANT EXECUTE ON FUNCTION public.app_current_company_id() TO hsm_company_migration_owner",
    ] {
        sqlx::query(statement)
            .execute(&mut *tx)
            .await
            .unwrap_or_else(|error| panic!("{statement}: {error}"));
    }
    sqlx::query("SET LOCAL ROLE hsm_company_migration_owner")
        .execute(&mut *tx)
        .await
        .expect("become the owner");
    assert_eq!(count_nodes(&mut tx).await, 0, "no tenant context, no rows");

    sqlx::query("RESET ROLE").execute(&mut *tx).await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(ids.0)
        .execute(&mut *tx)
        .await
        .expect("tenant context");
    sqlx::query("SET LOCAL ROLE hsm_company_migration_owner")
        .execute(&mut *tx)
        .await
        .expect("become the owner again");
    assert_eq!(
        count_nodes(&mut tx).await,
        3,
        "own tenant: two leaves and their parent"
    );
    let foreign: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM public.chat_thread_summary_nodes WHERE company_id<>$1",
    )
    .bind(ids.0)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(
        foreign, 0,
        "another tenant's rows stay invisible to the owner"
    );

    sqlx::query("RESET ROLE").execute(&mut *tx).await.unwrap();
    let channel_force: bool = sqlx::query_scalar(
        "SELECT relforcerowsecurity FROM pg_class WHERE oid='public.agent_channel_summary_nodes'::regclass",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert!(channel_force);
    tx.rollback().await.unwrap();
}

async fn count_nodes(tx: &mut Transaction<'_, Postgres>) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM public.chat_thread_summary_nodes")
        .fetch_one(&mut **tx)
        .await
        .expect("count nodes")
}
