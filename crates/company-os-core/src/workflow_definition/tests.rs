use super::*;
use serde_json::Value;

const VALID_WORKFLOW: &str = r#"---
name: Implement reviewed change
version: 2
description: A literal workflow
tags: [delivery, reviewed]
inputs:
  issue: string
outputs:
  artifact: string
---

```hsm-workflow
<Sequence id="root" label="Delivery">
  <Task id="implement" label="Implement" />
  <Review id="review" label="Independent review" independent="true" />
</Sequence>
```
"#;

fn error_codes(source: &str) -> Vec<&'static str> {
    compile_workflow_markdown(source)
        .expect_err("source should be rejected")
        .iter()
        .map(|diagnostic| diagnostic.code)
        .collect()
}

fn source_with_tree(tree: &str) -> String {
    format!("---\nname: Boundary workflow\nversion: 1\n---\n\n```hsm-workflow\n{tree}\n```\n")
}

fn nested_sequence_source(node_count: usize) -> String {
    assert!(node_count >= 2);
    let mut tree = String::new();
    for index in 0..node_count - 1 {
        tree.push_str(&format!("<Sequence id=\"s{index}\">"));
    }
    tree.push_str("<Task id=\"leaf\" />");
    for _ in 0..node_count - 1 {
        tree.push_str("</Sequence>");
    }
    source_with_tree(&tree)
}

fn wide_sequence_source(node_count: usize) -> String {
    assert!(node_count >= 2);
    let mut tree = String::from("<Sequence id=\"root\">");
    for index in 0..node_count - 1 {
        tree.push_str(&format!("<Task id=\"t{index}\" />"));
    }
    tree.push_str("</Sequence>");
    source_with_tree(&tree)
}

fn serialized_valid_definition() -> Value {
    serde_json::to_value(
        compile_workflow_markdown(VALID_WORKFLOW)
            .expect("valid workflow")
            .definition(),
    )
    .expect("serialize valid definition")
}

#[test]
fn valid_implement_reviewed_example_compiles() {
    let compiled = compile_workflow_markdown(VALID_WORKFLOW).expect("valid workflow");

    assert_eq!(
        compiled.definition().schema(),
        WORKFLOW_DEFINITION_SCHEMA_V2
    );
    assert_eq!(compiled.definition().name(), "Implement reviewed change");
    assert_eq!(compiled.definition().version(), 2);
    assert_eq!(compiled.definition().tags(), ["delivery", "reviewed"]);
    let WorkflowNode::Sequence(root) = compiled.definition().root() else {
        panic!("expected sequence root");
    };
    assert_eq!(root.children().len(), 2);
}

#[test]
fn canonical_json_and_hash_are_deterministic() {
    let first = compile_workflow_markdown(VALID_WORKFLOW).expect("first compile");
    let second = compile_workflow_markdown(VALID_WORKFLOW).expect("second compile");

    assert_eq!(first.canonical_json(), second.canonical_json());
    assert_eq!(first.content_hash(), second.content_hash());
    assert!(first.content_hash().starts_with("sha256:"));
    assert_eq!(first.content_hash().len(), 71);
}

#[test]
fn serialized_workflows_match_independently_sorted_canonical_json() {
    let with_wait = source_with_tree(
        r#"<Parallel id="parallel" maxConcurrency="2"><Wait id="wait" predicate="ready"/><Task id="task"/></Parallel>"#,
    );
    for source in [VALID_WORKFLOW, PUBLISHED_PHASE1_WORKFLOW, &with_wait] {
        let compiled = compile_workflow_markdown(source).expect("valid source");
        let definition = compiled.definition();
        let mut sorted = serde_json::to_value(definition).expect("workflow JSON tree");
        sorted.sort_all_objects();
        let expected = serde_json::to_string(&sorted).expect("sorted workflow");
        let wire = serde_json::to_string(definition).expect("direct workflow encoding");
        assert_eq!(wire, expected);
        assert_eq!(compiled.canonical_json(), expected);
        let decoded: WorkflowDefinition = serde_json::from_str(&wire).expect("validated decode");
        assert_eq!(&decoded, definition);
    }
}

#[test]
fn canonical_json_matches_golden_vector() {
    let compiled = compile_workflow_markdown(VALID_WORKFLOW).expect("valid workflow");
    let expected = concat!(
        "{\"description\":\"A literal workflow\",",
        "\"inputs\":{\"issue\":\"string\"},",
        "\"name\":\"Implement reviewed change\",",
        "\"outputs\":{\"artifact\":\"string\"},",
        "\"root\":{\"children\":[",
        "{\"id\":\"implement\",\"kind\":\"task\",\"label\":\"Implement\"},",
        "{\"id\":\"review\",\"independent\":true,\"kind\":\"review\",",
        "\"label\":\"Independent review\"}],",
        "\"id\":\"root\",\"kind\":\"sequence\",\"label\":\"Delivery\"},",
        "\"schema\":\"hsm.company_os.workflow_definition.v2\",",
        "\"tags\":[\"delivery\",\"reviewed\"],\"version\":2}"
    );

    assert_eq!(compiled.canonical_json(), expected);
    assert_eq!(
        compiled.content_hash(),
        "sha256:d0187da8ba412e83a6149ff8d83a6be1fe2dea92bdcdb4a353c76b9a98dfc35a"
    );
}

#[test]
fn equivalent_source_layout_has_same_artifact() {
    let alternate = VALID_WORKFLOW
        .replace(
            "<Sequence id=\"root\" label=\"Delivery\">",
            "<Sequence   label=\"Delivery\" id=\"root\">\n",
        )
        .replace(
            "<Task id=\"implement\" label=\"Implement\" />",
            "<Task label=\"Implement\" id=\"implement\"/>",
        )
        .replace(
            "<Review id=\"review\" label=\"Independent review\" independent=\"true\" />",
            "<Review independent=\"true\" label=\"Independent review\" id=\"review\"/>",
        );
    let expected = compile_workflow_markdown(VALID_WORKFLOW).expect("canonical source");
    let actual = compile_workflow_markdown(&alternate).expect("equivalent source");

    assert_eq!(actual.canonical_json(), expected.canonical_json());
    assert_eq!(actual.content_hash(), expected.content_hash());
}

#[test]
fn semantic_serde_roundtrip_preserves_definition() {
    let definition = compile_workflow_markdown(VALID_WORKFLOW)
        .expect("valid workflow")
        .definition()
        .clone();
    let encoded = serde_json::to_vec(&definition).expect("serialize definition");
    let decoded: WorkflowDefinition =
        serde_json::from_slice(&encoded).expect("deserialize definition");

    assert_eq!(decoded, definition);
}

#[test]
fn deserialization_rejects_wrong_schema() {
    let mut value = serialized_valid_definition();
    value["schema"] = Value::String("hsm.company_os.workflow_definition.v1".to_owned());

    assert!(serde_json::from_value::<WorkflowDefinition>(value).is_err());
}

#[test]
fn deserialization_rejects_empty_sequence() {
    let mut value = serialized_valid_definition();
    value["root"]["children"] = Value::Array(Vec::new());

    assert!(serde_json::from_value::<WorkflowDefinition>(value).is_err());
}

#[test]
fn deserialization_rejects_false_review() {
    let mut value = serialized_valid_definition();
    value["root"]["children"][1]["independent"] = Value::Bool(false);

    assert!(serde_json::from_value::<WorkflowDefinition>(value).is_err());
}

#[test]
fn deserialization_rejects_duplicate_ids() {
    let mut value = serialized_valid_definition();
    value["root"]["children"][1]["id"] = Value::String("implement".to_owned());

    assert!(serde_json::from_value::<WorkflowDefinition>(value).is_err());
}

#[test]
fn deserialization_rejects_too_many_tags() {
    let mut value = serialized_valid_definition();
    value["tags"] =
        Value::Array(std::iter::repeat_n(Value::String("tag".to_owned()), MAX_TAGS + 1).collect());

    assert!(serde_json::from_value::<WorkflowDefinition>(value).is_err());
}

#[test]
fn deserialization_rejects_non_roundtrippable_collection_literals() {
    for value in [
        {
            let mut value = serialized_valid_definition();
            value["tags"][0] = Value::String(" padded".to_owned());
            value
        },
        {
            let mut value = serialized_valid_definition();
            value["capabilities"] = serde_json::json!(["code,review"]);
            value
        },
        {
            let mut value = serialized_valid_definition();
            value["inputs"] = serde_json::json!({"bad:key": "string"});
            value
        },
    ] {
        serde_json::from_value::<WorkflowDefinition>(value)
            .expect_err("validated IR must remain source-format roundtrippable");
    }
}

#[test]
fn tree_preview_preserves_source_child_order() {
    let definition = compile_workflow_markdown(VALID_WORKFLOW)
        .expect("valid workflow")
        .definition()
        .clone();
    let preview = WorkflowTreePreview::from_definition(&definition);

    assert_eq!(preview.id(), "root");
    assert_eq!(preview.kind(), WorkflowNodeKind::Sequence);
    assert_eq!(preview.children()[0].id(), "implement");
    assert_eq!(preview.children()[1].id(), "review");
}

#[test]
fn rejects_unknown_tag() {
    let source = VALID_WORKFLOW.replace("<Task id=", "<Script id=");
    assert!(error_codes(&source).contains(&"workflow.unknown_tag"));
}

#[test]
fn rejects_unknown_attribute() {
    let source = VALID_WORKFLOW.replace("label=\"Implement\"", "handler=\"run\"");
    assert!(error_codes(&source).contains(&"workflow.unknown_attribute"));
}

#[test]
fn rejects_executable_braces() {
    let source = VALID_WORKFLOW.replace("label=\"Implement\"", "label={executeCallback(issue)}");
    assert!(error_codes(&source).contains(&"workflow.executable_syntax"));
}

#[test]
fn rejects_duplicate_ids() {
    let source = VALID_WORKFLOW.replace("id=\"review\"", "id=\"implement\"");
    assert!(error_codes(&source).contains(&"workflow.duplicate_id"));
}

#[test]
fn rejects_more_than_maximum_tags() {
    let tags = std::iter::repeat_n("tag", 1_025)
        .collect::<Vec<_>>()
        .join(", ");
    let source = VALID_WORKFLOW.replace("tags: [delivery, reviewed]", &format!("tags: [{tags}]"));

    assert!(error_codes(&source).contains(&"workflow.limit_exceeded"));
}

#[test]
fn accepts_multibyte_id_within_character_limit() {
    let id = "é".repeat(MAX_ID_LENGTH);
    let source = VALID_WORKFLOW.replace("id=\"implement\"", &format!("id=\"{id}\""));

    compile_workflow_markdown(&source).expect("128-character id should be accepted");
}

#[test]
fn accepts_multibyte_string_within_character_limit() {
    let description = "é".repeat(MAX_STRING_LENGTH);
    let source = VALID_WORKFLOW.replace(
        "description: A literal workflow",
        &format!("description: {description}"),
    );

    compile_workflow_markdown(&source).expect("4096-character description should be accepted");
}

#[test]
fn accepts_source_at_byte_limit() {
    let source = format!(
        "{VALID_WORKFLOW}{}",
        " ".repeat(MAX_SOURCE_BYTES - VALID_WORKFLOW.len())
    );

    compile_workflow_markdown(&source).expect("source at byte ceiling should compile");
}

#[test]
fn rejects_source_over_byte_limit() {
    let source = format!(
        "{VALID_WORKFLOW}{}",
        " ".repeat(MAX_SOURCE_BYTES + 1 - VALID_WORKFLOW.len())
    );

    assert!(error_codes(&source).contains(&"workflow.source_too_large"));
}

#[test]
fn accepts_tree_at_depth_limit() {
    compile_workflow_markdown(&nested_sequence_source(MAX_DEPTH))
        .expect("tree at depth ceiling should compile");
}

#[test]
fn rejects_tree_over_depth_limit() {
    assert!(
        error_codes(&nested_sequence_source(MAX_DEPTH + 1)).contains(&"workflow.limit_exceeded")
    );
}

#[test]
fn accepts_tree_at_node_limit() {
    compile_workflow_markdown(&wide_sequence_source(MAX_NODES))
        .expect("tree at node ceiling should compile");
}

#[test]
fn rejects_tree_over_node_limit() {
    assert!(error_codes(&wide_sequence_source(MAX_NODES + 1)).contains(&"workflow.limit_exceeded"));
}

#[test]
fn accepts_parallel_at_concurrency_limit() {
    let source = source_with_tree(concat!(
        "<Sequence id=\"root\"><Parallel id=\"parallel\" maxConcurrency=\"64\">",
        "<Task id=\"task\" /></Parallel></Sequence>"
    ));

    compile_workflow_markdown(&source).expect("parallel bound ceiling should compile");
}

#[test]
fn rejects_parallel_over_concurrency_limit() {
    let source = source_with_tree(concat!(
        "<Sequence id=\"root\"><Parallel id=\"parallel\" maxConcurrency=\"65\">",
        "<Task id=\"task\" /></Parallel></Sequence>"
    ));

    assert!(error_codes(&source).contains(&"workflow.invalid_bound"));
}

#[test]
fn accepts_loop_at_iteration_limit() {
    let source = source_with_tree(concat!(
        "<Sequence id=\"root\"><Loop id=\"loop\" maxIterations=\"10000\" until=\"done\">",
        "<Task id=\"task\" /></Loop></Sequence>"
    ));

    compile_workflow_markdown(&source).expect("loop bound ceiling should compile");
}

#[test]
fn rejects_loop_over_iteration_limit() {
    let source = source_with_tree(concat!(
        "<Sequence id=\"root\"><Loop id=\"loop\" maxIterations=\"10001\" until=\"done\">",
        "<Task id=\"task\" /></Loop></Sequence>"
    ));

    assert!(error_codes(&source).contains(&"workflow.invalid_bound"));
}

#[test]
fn rejects_parallel_without_bound() {
    let source = VALID_WORKFLOW.replace(
        "<Task id=\"implement\" label=\"Implement\" />",
        "<Parallel id=\"work\"><Task id=\"one\" /></Parallel>",
    );
    assert!(error_codes(&source).contains(&"workflow.missing_attribute"));
}

#[test]
fn rejects_parallel_with_zero_bound() {
    let source = VALID_WORKFLOW.replace(
        "<Task id=\"implement\" label=\"Implement\" />",
        "<Parallel id=\"work\" maxConcurrency=\"0\"><Task id=\"one\" /></Parallel>",
    );
    assert!(error_codes(&source).contains(&"workflow.invalid_bound"));
}

#[test]
fn rejects_loop_without_bound() {
    let source = VALID_WORKFLOW.replace(
        "<Task id=\"implement\" label=\"Implement\" />",
        "<Loop id=\"work\" until=\"done\"><Task id=\"one\" /></Loop>",
    );
    assert!(error_codes(&source).contains(&"workflow.missing_attribute"));
}

#[test]
fn rejects_loop_without_stop_condition() {
    let source = VALID_WORKFLOW.replace(
        "<Task id=\"implement\" label=\"Implement\" />",
        "<Loop id=\"work\" maxIterations=\"3\"><Task id=\"one\" /></Loop>",
    );
    assert!(error_codes(&source).contains(&"workflow.missing_attribute"));
}

#[test]
fn rejects_loop_with_zero_bound() {
    let source = VALID_WORKFLOW.replace(
        "<Task id=\"implement\" label=\"Implement\" />",
        "<Loop id=\"work\" maxIterations=\"0\" until=\"done\"><Task id=\"one\" /></Loop>",
    );
    assert!(error_codes(&source).contains(&"workflow.invalid_bound"));
}

#[test]
fn rejects_review_without_independence() {
    let source = VALID_WORKFLOW.replace(" independent=\"true\"", "");
    assert!(error_codes(&source).contains(&"workflow.independent_review_required"));
}

#[test]
fn rejects_review_with_false_independence() {
    let source = VALID_WORKFLOW.replace("independent=\"true\"", "independent=\"false\"");
    assert!(error_codes(&source).contains(&"workflow.independent_review_required"));
}

#[test]
fn rejects_malformed_fence() {
    let source = VALID_WORKFLOW.replace("```hsm-workflow", "```workflow");
    assert!(error_codes(&source).contains(&"workflow.fence"));
}

#[test]
fn rejects_multiple_roots() {
    let source = VALID_WORKFLOW.replace("</Sequence>", "</Sequence>\n<Task id=\"extra\" />");
    assert!(error_codes(&source).contains(&"workflow.multiple_roots"));
}

#[test]
fn diagnostic_has_useful_one_based_line_and_column() {
    let source = VALID_WORKFLOW.replace("<Task id=", "<Unknown id=");
    let diagnostics = compile_workflow_markdown(&source).expect_err("invalid workflow");
    let diagnostic = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "workflow.unknown_tag")
        .expect("unknown-tag diagnostic");

    assert!(diagnostic.span.line >= 12);
    assert!(diagnostic.span.column >= 1);
    assert!(diagnostic.message.contains("Unknown"));
}

#[test]
fn numeric_literal_diagnostic_points_to_attribute_value() {
    let source = source_with_tree(concat!(
        "<Sequence id=\"root\">\n",
        "  <Parallel id=\"parallel\" maxConcurrency=\"nope\">",
        "<Task id=\"task\" /></Parallel>\n",
        "</Sequence>"
    ));
    let diagnostics = compile_workflow_markdown(&source).expect_err("invalid numeric literal");
    let diagnostic = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "workflow.invalid_literal")
        .expect("numeric-literal diagnostic");
    let (line_index, line) = source
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains("nope"))
        .expect("line containing invalid value");
    let expected_column = line.find("nope").expect("invalid value column") + 1;

    assert_eq!(diagnostic.span.line, line_index + 1);
    assert_eq!(diagnostic.span.column, expected_column);
    assert_eq!(diagnostic.span.end_column, expected_column + "nope".len());
}

const PUBLISHED_PHASE1_WORKFLOW: &str = r#"---
name: Implement reviewed change
version: 1
driPolicy: owning-dri
capabilities: [code, review]
budgets:
  maxTokens: 12000
  maxSpendMicros: 500000
  maxDurationSeconds: 1800
  maxParallelism: 4
---

```hsm-workflow
<Sequence id="root">
  <Task id="implement" profile="auto" output="implementation" capabilities="code,tests" tools="editor,shell" sandbox="workspace" egress="restricted" contextBudgetTokens="8000" tokenBudget="6000" adapterClasses="coding,review" fallback="standard" />
  <Loop id="review-loop" maxIterations="3" until="review.approved">
    <Task id="validate" profile="standard" output="validation" />
    <Review id="review" profile="reviewer" independent="true" />
    <Task id="repair" profile="auto" when="!review.approved" />
  </Loop>
  <Approval id="ship-gate" authority="dri" when="risk.consequential" />
</Sequence>
```
"#;

#[test]
fn phase1_published_tree_and_declarations_round_trip() {
    let compiled =
        compile_workflow_markdown(PUBLISHED_PHASE1_WORKFLOW).expect("published workflow");
    let definition = compiled.definition();
    assert_eq!(definition.dri_policy(), Some("owning-dri"));
    assert_eq!(definition.capabilities(), ["code", "review"]);
    let budgets = definition.budgets().expect("declared budgets");
    assert_eq!(budgets.max_tokens(), Some(12_000));
    assert_eq!(budgets.max_spend_micros(), Some(500_000));
    assert_eq!(budgets.max_duration_seconds(), Some(1_800));
    assert_eq!(budgets.max_parallelism(), Some(4));

    let WorkflowNode::Sequence(root) = definition.root() else {
        panic!("expected sequence")
    };
    let WorkflowNode::Task(implement) = &root.children()[0] else {
        panic!("expected implement task")
    };
    let policy = implement.execution_policy();
    assert_eq!(policy.profile(), Some("auto"));
    assert_eq!(policy.output(), Some("implementation"));
    assert_eq!(policy.capabilities(), ["code", "tests"]);
    assert_eq!(policy.tools(), ["editor", "shell"]);
    assert_eq!(policy.context_budget_tokens(), Some(8_000));
    assert_eq!(policy.token_budget(), Some(6_000));
    assert_eq!(policy.adapter_classes(), ["coding", "review"]);
    assert_eq!(policy.fallback(), Some("standard"));

    let WorkflowNode::Loop(review_loop) = &root.children()[1] else {
        panic!("expected review loop")
    };
    assert_eq!(review_loop.children().len(), 3);
    assert_eq!(review_loop.children()[0].id(), "validate");
    assert_eq!(review_loop.children()[1].id(), "review");
    assert_eq!(review_loop.children()[2].id(), "repair");
    let WorkflowNode::Review(review) = &review_loop.children()[1] else {
        panic!("expected review")
    };
    assert_eq!(review.execution_policy().profile(), Some("reviewer"));
    let WorkflowNode::Task(repair) = &review_loop.children()[2] else {
        panic!("expected repair task")
    };
    assert_eq!(repair.execution_policy().when(), Some("!review.approved"));
    let WorkflowNode::Approval(approval) = &root.children()[2] else {
        panic!("expected approval")
    };
    assert_eq!(
        approval.when().map(PredicateLiteral::as_str),
        Some("risk.consequential")
    );

    let formatted = format_workflow_markdown(definition);
    let reparsed = compile_workflow_markdown(&formatted).expect("formatted source");
    assert_eq!(reparsed.definition(), definition);
    assert_eq!(reparsed.canonical_json(), compiled.canonical_json());
    assert_eq!(reparsed.content_hash(), compiled.content_hash());
    assert_eq!(format_workflow_markdown(reparsed.definition()), formatted);

    let encoded = serde_json::to_vec(definition).expect("serialize");
    let decoded: WorkflowDefinition = serde_json::from_slice(&encoded).expect("validated decode");
    assert_eq!(&decoded, definition);
}

#[test]
fn workflow_step_can_require_the_current_approved_handbook() {
    let source =
        source_with_tree("<Task id=\"prepare-minutes\" handbookKnowledge=\"required_current\" />");
    let compiled = compile_workflow_markdown(&source).expect("handbook-bound workflow");
    let WorkflowNode::Task(task) = compiled.definition().root() else {
        panic!("expected task root")
    };
    let serialized = serde_json::to_value(task.execution_policy()).expect("serialize policy");
    assert_eq!(
        serialized["handbookKnowledge"], "required_current",
        "the immutable workflow policy must retain the handbook requirement"
    );

    let formatted = format_workflow_markdown(compiled.definition());
    assert!(formatted.contains("handbookKnowledge=\"required_current\""));
    let reparsed = compile_workflow_markdown(&formatted).expect("formatted handbook policy");
    assert_eq!(reparsed.canonical_json(), compiled.canonical_json());
}

#[test]
fn phase1_invalid_declarations_fail_closed() {
    for source in [
        PUBLISHED_PHASE1_WORKFLOW.replace("maxTokens: 12000", "maxTokens: 0"),
        PUBLISHED_PHASE1_WORKFLOW.replace("maxTokens: 12000", "unknownBudget: 1"),
        PUBLISHED_PHASE1_WORKFLOW.replace("profile=\"auto\"", "provider=\"vendor\""),
        PUBLISHED_PHASE1_WORKFLOW.replace("profile=\"auto\"", "model=\"vendor/model\""),
    ] {
        compile_workflow_markdown(&source).expect_err("invalid declaration must reject");
    }
}

#[test]
fn governed_repository_recipes_compile_and_round_trip() {
    let recipes = [
        (
            "implement-reviewed",
            include_str!("../../../../.hsm/workflows/implement-reviewed.workflow.md"),
        ),
        (
            "research-plan-implement",
            include_str!("../../../../.hsm/workflows/research-plan-implement.workflow.md"),
        ),
        (
            "debug-until-green",
            include_str!("../../../../.hsm/workflows/debug-until-green.workflow.md"),
        ),
        (
            "parallel-ticket-fleet",
            include_str!("../../../../.hsm/workflows/parallel-ticket-fleet.workflow.md"),
        ),
        (
            "council-debate-and-gate",
            include_str!("../../../../.hsm/workflows/council-debate-and-gate.workflow.md"),
        ),
        (
            "migration-with-approval",
            include_str!("../../../../.hsm/workflows/migration-with-approval.workflow.md"),
        ),
    ];
    let mut hashes = std::collections::BTreeSet::new();
    for (slug, source) in recipes {
        let compiled = compile_workflow_markdown(source)
            .unwrap_or_else(|diagnostics| panic!("{slug} must compile: {diagnostics:?}"));
        assert!(hashes.insert(compiled.content_hash().to_owned()), "{slug}");
        let formatted = format_workflow_markdown(compiled.definition());
        let reparsed = compile_workflow_markdown(&formatted)
            .unwrap_or_else(|diagnostics| panic!("{slug} formatter output: {diagnostics:?}"));
        assert_eq!(
            reparsed.canonical_json(),
            compiled.canonical_json(),
            "{slug}"
        );
        assert_eq!(reparsed.content_hash(), compiled.content_hash(), "{slug}");
    }
}
