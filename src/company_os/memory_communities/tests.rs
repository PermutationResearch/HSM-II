use super::*;

fn company() -> Uuid {
    Uuid::from_u128(1)
}

fn node(id: u128, revision: &str) -> CommunityNodeInput {
    CommunityNodeInput {
        company_id: company(),
        memory_id: Uuid::from_u128(id),
        source_version: revision.to_string(),
        is_latest: true,
    }
}

fn edge(from: u128, to: u128, relation: &str) -> CommunityEdgeInput {
    CommunityEdgeInput {
        company_id: company(),
        from_memory_id: Uuid::from_u128(from),
        to_memory_id: Uuid::from_u128(to),
        relation_type: relation.to_string(),
        weight: 1.0,
        source_version: format!("edge-{from}-{to}-{relation}"),
    }
}

fn valid_artifact(community: &MemoryCommunity) -> CommunitySummaryArtifact {
    CommunitySummaryArtifact {
        schema_version: COMMUNITY_SUMMARY_SCHEMA_VERSION,
        policy_version: COMMUNITY_POLICY_VERSION.to_string(),
        company_id: community.company_id,
        community_id: community.community_id.clone(),
        graph_version: community.graph_version.clone(),
        source_version: community.source_version.clone(),
        member_ids: community.member_ids(),
        summary_text: "A source-grounded community summary.".to_string(),
        citations: community
            .member_sources
            .iter()
            .map(|member| CommunitySummaryCitation {
                memory_id: member.memory_id,
                source_version: member.source_version.clone(),
            })
            .collect(),
    }
}

#[test]
fn synthesis_is_deterministic_across_input_order() {
    let nodes = vec![node(1, "r1"), node(2, "r2"), node(3, "r3"), node(4, "r4")];
    let edges = vec![
        edge(1, 2, "supports"),
        edge(3, 4, "extends"),
        CommunityEdgeInput {
            weight: 0.1,
            ..edge(2, 3, "related")
        },
    ];
    let first =
        synthesize_memory_communities(company(), &nodes, &edges, &CommunityBudgets::default())
            .unwrap();
    let mut reversed_nodes = nodes;
    reversed_nodes.reverse();
    let mut reversed_edges = edges;
    reversed_edges.reverse();
    let second = synthesize_memory_communities(
        company(),
        &reversed_nodes,
        &reversed_edges,
        &CommunityBudgets::default(),
    )
    .unwrap();
    assert_eq!(first, second);
    assert_eq!(first.communities.len(), 2);
}

#[test]
fn source_and_graph_changes_invalidate_the_relevant_artifact() {
    let nodes = vec![node(1, "r1"), node(2, "r2")];
    let edges = vec![edge(1, 2, "supports")];
    let original =
        synthesize_memory_communities(company(), &nodes, &edges, &CommunityBudgets::default())
            .unwrap();
    let artifact = valid_artifact(&original.communities[0]);
    assert_eq!(
        community_summary_status(
            Some(&artifact),
            &original.communities[0],
            &CommunityBudgets::default()
        ),
        CommunitySummaryStatus::Current
    );

    let revised = synthesize_memory_communities(
        company(),
        &[node(1, "r1"), node(2, "r2-new")],
        &edges,
        &CommunityBudgets::default(),
    )
    .unwrap();
    assert_eq!(original.graph_version, revised.graph_version);
    assert_ne!(original.source_version, revised.source_version);
    assert!(matches!(
        community_summary_status(
            Some(&artifact),
            &revised.communities[0],
            &CommunityBudgets::default()
        ),
        CommunitySummaryStatus::Stale { ref reasons }
            if reasons.contains(&CommunitySummaryStaleReason::SourceVersion)
    ));

    let changed_edge = vec![edge(1, 2, "extends")];
    let rewired = synthesize_memory_communities(
        company(),
        &nodes,
        &changed_edge,
        &CommunityBudgets::default(),
    )
    .unwrap();
    assert_ne!(original.graph_version, rewired.graph_version);
    assert!(matches!(
        community_summary_status(
            Some(&artifact),
            &rewired.communities[0],
            &CommunityBudgets::default()
        ),
        CommunitySummaryStatus::Stale { ref reasons }
            if reasons.contains(&CommunitySummaryStaleReason::GraphVersion)
    ));
}

#[test]
fn summary_requires_exact_member_citation_coverage() {
    let plan = synthesize_memory_communities(
        company(),
        &[node(1, "r1"), node(2, "r2")],
        &[edge(1, 2, "supports")],
        &CommunityBudgets::default(),
    )
    .unwrap();
    let community = &plan.communities[0];
    let valid = valid_artifact(community);
    validate_community_summary(&valid, community, &CommunityBudgets::default()).unwrap();

    let mut missing = valid.clone();
    missing.citations.pop();
    assert!(matches!(
        validate_community_summary(&missing, community, &CommunityBudgets::default()),
        Err(CommunityError::InvalidArtifact(_))
    ));

    let mut outsider = valid;
    outsider.citations[0].memory_id = Uuid::from_u128(99);
    assert!(matches!(
        validate_community_summary(&outsider, community, &CommunityBudgets::default()),
        Err(CommunityError::InvalidArtifact(_))
    ));
}

#[test]
fn rejects_cross_tenant_nodes_and_edges_before_filtering() {
    let foreign = Uuid::from_u128(2);
    let mut stale_foreign = node(9, "foreign-history");
    stale_foreign.company_id = foreign;
    stale_foreign.is_latest = false;
    assert!(matches!(
        synthesize_memory_communities(
            company(),
            &[node(1, "r1"), stale_foreign],
            &[],
            &CommunityBudgets::default()
        ),
        Err(CommunityError::TenantMismatch {
            input_kind: "node",
            ..
        })
    ));

    let mut foreign_edge = edge(1, 2, "related");
    foreign_edge.company_id = foreign;
    assert!(matches!(
        synthesize_memory_communities(
            company(),
            &[node(1, "r1"), node(2, "r2")],
            &[foreign_edge],
            &CommunityBudgets::default()
        ),
        Err(CommunityError::TenantMismatch {
            input_kind: "edge",
            ..
        })
    ));
}

#[test]
fn outputs_are_bounded_and_omissions_are_digest_anchored() {
    let nodes = (1..=12).map(|id| node(id, "r1")).collect::<Vec<_>>();
    let budgets = CommunityBudgets {
        max_nodes: 12,
        max_edges: 12,
        max_communities: 3,
        max_members_per_community: 2,
        max_citations_per_summary: 2,
        ..CommunityBudgets::default()
    };
    let plan = synthesize_memory_communities(company(), &nodes, &[], &budgets).unwrap();
    assert_eq!(plan.communities.len(), 3);
    assert!(
        plan.communities
            .iter()
            .all(|community| community.member_sources.len() <= 2)
    );
    assert_eq!(plan.omitted_node_count, 9);
    assert!(plan.omitted_members_digest.is_some());

    let oversized = synthesize_memory_communities(
        company(),
        &nodes,
        &[],
        &CommunityBudgets {
            max_nodes: 11,
            ..budgets
        },
    );
    assert!(matches!(
        oversized,
        Err(CommunityError::TooManyNodes { .. })
    ));
}

#[test]
fn non_latest_nodes_and_their_edges_do_not_change_versions() {
    let base = synthesize_memory_communities(
        company(),
        &[node(1, "r1")],
        &[],
        &CommunityBudgets::default(),
    )
    .unwrap();
    let mut historical = node(2, "old");
    historical.is_latest = false;
    let with_history = synthesize_memory_communities(
        company(),
        &[node(1, "r1"), historical],
        &[edge(1, 2, "related")],
        &CommunityBudgets::default(),
    )
    .unwrap();
    assert_eq!(base.graph_version, with_history.graph_version);
    assert_eq!(base.source_version, with_history.source_version);
    assert_eq!(base.communities, with_history.communities);
}
