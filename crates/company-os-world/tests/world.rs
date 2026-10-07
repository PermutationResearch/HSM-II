use std::collections::BTreeMap;

use company_os_world::{CallOptions, Effect, ErrorKind, Example, StateWrite, World};
use serde_json::json;

fn examples(value: serde_json::Value) -> Vec<Example> {
    serde_json::from_value(value).expect("examples parse")
}

fn world_of(defs: &[(&str, serde_json::Value)]) -> World {
    World::load(
        defs.iter()
            .map(|(src, ex)| (src.to_string(), examples(ex.clone())))
            .collect(),
    )
    .expect("world loads")
}

const LINE_TOTAL: &str = r#"(defn line-total "qty times price" [line] (* (:qty line) (get line "price")))"#;
const INVOICE_TOTAL: &str = r#"(defn invoice-total [lines] (reduce + 0 (map line-total lines)))"#;

fn invoice_world() -> World {
    world_of(&[
        (LINE_TOTAL, json!([{"args": [{"qty": 2, "price": 5}], "expect": 10}])),
        (
            INVOICE_TOTAL,
            json!([{"args": [[{"qty": 2, "price": 5}, {"qty": 1, "price": 3}]], "expect": 13}]),
        ),
    ])
}

#[test]
fn a_checked_definition_reports_its_shape_and_passes_its_examples() {
    let report = World::new().check(
        r#"(defn greet "Says hello." [who] (str "hello, " who))"#,
        &examples(json!([{"args": ["Ada"], "expect": "hello, Ada"}])),
    );
    assert!(report.ok, "report: {report:?}");
    assert_eq!(report.name.as_deref(), Some("greet"));
    assert_eq!(report.doc, "Says hello.");
    assert_eq!(report.params, vec!["who"]);
    assert_eq!(report.effect, Effect::Pure);
    assert_eq!(report.examples.len(), 1);
    assert!(report.examples[0].ok);
    assert_eq!(report.source_sha256.len(), 64);
}

#[test]
fn unknown_names_fail_the_check_before_any_example_runs() {
    let report = World::new().check(
        "(defn total [xs] (summ xs))",
        &examples(json!([{"args": [[1]], "expect": 1}])),
    );
    assert!(!report.ok);
    assert!(report.issues.iter().any(|i| i.code == "unknown_names" && i.message.contains("summ")));
    assert!(report.examples.is_empty(), "examples must not run when names are unknown");
}

#[test]
fn a_definition_without_examples_is_not_acceptable() {
    let report = World::new().check("(defn one [] 1)", &[]);
    assert!(!report.ok);
    assert!(report.issues.iter().any(|i| i.code == "examples"));
}

#[test]
fn an_example_without_an_expectation_is_rejected() {
    let report = World::new().check("(defn one [] 1)", &examples(json!([{"args": []}])));
    assert!(!report.ok);
    assert!(report.issues.iter().any(|i| i.message.contains("needs \"expect\"")));
}

#[test]
fn a_wrong_example_reports_expected_and_actual() {
    let report = World::new().check("(defn double [x] (* x 3))", &examples(json!([{"args": [2], "expect": 4}])));
    assert!(!report.ok);
    let mismatch = report.examples[0].mismatch.clone().unwrap();
    assert!(mismatch.contains("expected 4, got 6"), "mismatch: {mismatch}");
}

#[test]
fn an_example_can_expect_an_error() {
    let report = World::new().check(
        r#"(defn positive! [x] (if (pos? x) x (fail "must be positive" {:got x})))"#,
        &examples(json!([
            {"args": [3], "expect": 3},
            {"args": [-1], "expect_error": "must be positive"}
        ])),
    );
    assert!(report.ok, "report: {report:?}");
}

#[test]
fn replacing_a_helper_reruns_the_examples_of_its_dependents() {
    let world = invoice_world();
    // Same examples as before for line-total itself would still fail; give it
    // examples that match the new (wrong) behaviour so only the regression trips.
    let report = world.check(
        r#"(defn line-total [line] (+ (:qty line) (:price line)))"#,
        &examples(json!([{"args": [{"qty": 2, "price": 5}], "expect": 7}])),
    );
    assert!(report.replaces_existing);
    assert_eq!(report.dependents, vec!["invoice-total"]);
    assert!(!report.ok);
    assert_eq!(report.regressions.len(), 1);
    assert_eq!(report.regressions[0].definition, "invoice-total");
}

#[test]
fn a_compatible_replacement_passes_its_dependents() {
    let world = invoice_world();
    let report = world.check(
        r#"(defn line-total [line] (* (get line :price) (get line :qty)))"#,
        &examples(json!([{"args": [{"qty": 2, "price": 5}], "expect": 10}])),
    );
    assert!(report.ok, "report: {report:?}");
    assert!(report.regressions.is_empty());
}

#[test]
fn calls_run_without_a_model_and_read_json_fields_by_keyword_or_string() {
    let world = invoice_world();
    let out = world.call(
        "invoice-total",
        &[json!([{"qty": 3, "price": 2.5}, {"qty": 1, "price": 1}])],
        BTreeMap::new(),
        &CallOptions::default(),
    );
    assert!(out.ok, "{out:?}");
    assert_eq!(out.value, Some(json!(8.5)));
    assert!(out.fuel_used > 0);
    assert_eq!(out.effect, Effect::Pure);
}

#[test]
fn calling_an_unknown_definition_is_not_found() {
    let out = World::new().call("nope", &[], BTreeMap::new(), &CallOptions::default());
    assert!(!out.ok);
    assert_eq!(out.error.unwrap().kind, ErrorKind::NotFound);
}

const RECORD_SALE: &str = r#"(defn record-sale! [amount]
  (state-update! "sales/total" (fn [t] (+ (or t 0) amount)))
  (state-put! "sales/last" amount)
  (state-get "sales/total"))"#;

#[test]
fn state_writes_are_returned_for_the_host_to_commit() {
    let world = world_of(&[(RECORD_SALE, json!([{"args": [5], "expect": 5}]))]);
    let mut state = BTreeMap::new();
    state.insert("sales/total".to_string(), json!(10));
    let out = world.call(
        "record-sale!",
        &[json!(5)],
        state,
        &CallOptions { allow_writes: true, ..CallOptions::default() },
    );
    assert!(out.ok, "{out:?}");
    assert_eq!(out.value, Some(json!(15)));
    assert_eq!(out.effect, Effect::WritesState);
    assert_eq!(
        out.writes,
        vec![
            StateWrite { key: "sales/last".into(), value: Some(json!(5)) },
            StateWrite { key: "sales/total".into(), value: Some(json!(15)) },
        ]
    );
}

#[test]
fn a_writing_definition_fails_when_writes_are_not_allowed() {
    let world = world_of(&[(RECORD_SALE, json!([{"args": [5], "expect": 5}]))]);
    let out = world.call("record-sale!", &[json!(5)], BTreeMap::new(), &CallOptions::default());
    assert!(!out.ok);
    assert_eq!(out.error.unwrap().kind, ErrorKind::Effect);
    assert!(out.writes.is_empty());
}

#[test]
fn a_failing_call_commits_no_writes() {
    let world = world_of(&[(
        r#"(defn put-then-fail! [] (state-put! "a" 1) (fail "boom"))"#,
        json!([{"args": [], "expect_error": "boom"}]),
    )]);
    let out = world.call(
        "put-then-fail!",
        &[],
        BTreeMap::new(),
        &CallOptions { allow_writes: true, ..CallOptions::default() },
    );
    assert!(!out.ok);
    assert!(out.writes.is_empty());
}

#[test]
fn effects_propagate_through_callers() {
    let world = world_of(&[
        (RECORD_SALE, json!([{"args": [5], "expect": 5}])),
        ("(defn checkout! [amount] (record-sale! amount))", json!([{"args": [1], "expect": 1}])),
        (r#"(defn total-sales [] (state-get "sales/total" 0))"#, json!([{"args": [], "expect": 0}])),
    ]);
    assert_eq!(world.effect_of("checkout!"), Effect::WritesState);
    assert_eq!(world.effect_of("total-sales"), Effect::ReadsState);
}

#[test]
fn example_writes_can_be_asserted() {
    let report = World::new().check(
        RECORD_SALE,
        &examples(json!([{
            "args": [2],
            "state": {"sales/total": 1},
            "expect": 3,
            "expect_writes": [
                {"key": "sales/total", "value": 3},
                {"key": "sales/last", "value": 2}
            ]
        }])),
    );
    assert!(report.ok, "report: {report:?}");
    assert_eq!(report.effect, Effect::WritesState);
}

#[test]
fn runaway_recursion_stops_with_a_bounded_error() {
    let world = world_of(&[("(defn forever [n] (forever (inc n)))", json!([]))]);
    let out = world.call("forever", &[json!(0)], BTreeMap::new(), &CallOptions::default());
    assert!(!out.ok);
    let kind = out.error.unwrap().kind;
    assert!(matches!(kind, ErrorKind::Depth | ErrorKind::Fuel), "kind: {kind:?}");
}

#[test]
fn a_busy_loop_runs_out_of_fuel() {
    let world = world_of(&[("(defn spin [] (reduce + (range 90000)))", json!([]))]);
    let out = world.call("spin", &[], BTreeMap::new(), &CallOptions { fuel: 1_000, ..CallOptions::default() });
    assert_eq!(out.error.unwrap().kind, ErrorKind::Fuel);
}

#[test]
fn errors_name_the_definitions_that_were_running() {
    let world = world_of(&[
        ("(defn inner [x] (/ 1 x))", json!([])),
        ("(defn outer [x] (inner x))", json!([])),
    ]);
    let out = world.call("outer", &[json!(0)], BTreeMap::new(), &CallOptions::default());
    let error = out.error.unwrap();
    assert_eq!(error.kind, ErrorKind::Arithmetic);
    assert_eq!(error.stack, vec!["inner", "outer"]);
}

#[test]
fn expressions_can_read_but_never_write() {
    let world = world_of(&[(RECORD_SALE, json!([]))]);
    let mut state = BTreeMap::new();
    state.insert("sales/total".to_string(), json!(4));
    let read = world.eval_expression(r#"(* 2 (state-get "sales/total"))"#, state.clone(), &CallOptions::default());
    assert_eq!(read.value, Some(json!(8)));
    let write = world.eval_expression(
        "(record-sale! 1)",
        state,
        &CallOptions { allow_writes: true, ..CallOptions::default() },
    );
    assert_eq!(write.error.unwrap().kind, ErrorKind::Effect);
}

#[test]
fn names_cannot_shadow_builtins_or_be_malformed() {
    for bad in ["(defn map [x] x)", "(defn Total [x] x)", "(defn a--b [x] x)", "(defn if [x] x)"] {
        let report = World::new().check(bad, &examples(json!([{"args": [1], "expect": 1}])));
        assert!(!report.ok, "{bad} should be rejected");
        assert!(report.examples.is_empty());
    }
}

#[test]
fn malformed_source_is_a_parse_issue() {
    let report = World::new().check("(defn broken [x] (+ x 1)", &[]);
    assert!(report.issues.iter().any(|i| i.code == "parse"));
    let two = World::new().check("(defn a [] 1) (defn b [] 2)", &[]);
    assert!(two.issues.iter().any(|i| i.code == "syntax"));
}

fn eval(expr: &str) -> serde_json::Value {
    let out = World::new().eval_expression(expr, BTreeMap::new(), &CallOptions::default());
    assert!(out.ok, "{expr}: {:?}", out.error);
    out.value.unwrap()
}

fn eval_err(expr: &str) -> ErrorKind {
    let out = World::new().eval_expression(expr, BTreeMap::new(), &CallOptions::default());
    out.error.unwrap_or_else(|| panic!("{expr} should fail")).kind
}

#[test]
fn the_language_covers_everyday_data_work() {
    assert_eq!(eval("(let [a 2 b (* a 3)] (+ a b))"), json!(8));
    assert_eq!(eval("(-> {:a 1} (assoc :b 2) (update :a inc))"), json!({"a": 2, "b": 2}));
    assert_eq!(eval("(->> [3 1 2] (map inc) (filter odd?) (sort))"), json!([3]));
    assert_eq!(eval("(cond (> 1 2) :no (= 1 1) :yes :else :never)"), json!("yes"));
    assert_eq!(
        eval(r#"(sort-by :n [{:n 3 :id "c"} {:n 1 :id "a"}])"#),
        json!([{"n": 1, "id": "a"}, {"n": 3, "id": "c"}])
    );
    assert_eq!(eval_err("(group-by even? [1 2 3 4])"), ErrorKind::Type, "boolean keys are rejected");
    assert_eq!(eval("(group-by (fn [x] (if (even? x) :even :odd)) [1 2 3])"), json!({"even": [2], "odd": [1, 3]}));
    assert_eq!(eval("(frequencies [:a :b :a])"), json!({"a": 2, "b": 1}));
    assert_eq!(eval("(round 2.345 2)"), json!(2.35));
    assert_eq!(eval("(round 2.5)"), json!(3));
    assert_eq!(eval("(/ 10 4)"), json!(2.5));
    assert_eq!(eval("(/ 10 5)"), json!(2));
    assert_eq!(eval("(mod -7 3)"), json!(2));
    assert_eq!(eval(r#"(join ", " (split "a b c" " "))"#), json!("a, b, c"));
    assert_eq!(eval(r#"(str "n=" 1 nil :k)"#), json!("n=1:k"));
    assert_eq!(eval("(get-in {:a {:b [10 20]}} [:a :b 1])"), json!(20));
    assert_eq!(eval("(assoc-in {} [:a :b] 1)"), json!({"a": {"b": 1}}));
    assert_eq!(eval("((fn fact [n] (if (<= n 1) 1 (* n (fact (dec n))))) 10)"), json!(3628800));
    assert_eq!(eval("(apply + 1 2 [3 4])"), json!(10));
    assert_eq!(eval("(some (fn [x] (when (> x 2) x)) [1 2 3 4])"), json!(3));
    assert_eq!(eval("(into {} [[:a 1] [:b 2]])"), json!({"a": 1, "b": 2}));
    assert_eq!(eval("(parse-int \"x\")"), json!(null));
    assert_eq!(eval("((fn [& xs] (count xs)) 1 2 3)"), json!(3));
}

#[test]
fn the_language_fails_loudly_on_bad_input() {
    assert_eq!(eval_err("(+ 9223372036854775807 1)"), ErrorKind::Arithmetic);
    assert_eq!(eval_err("(/ 1 0)"), ErrorKind::Arithmetic);
    assert_eq!(eval_err("(+ 1 \"2\")"), ErrorKind::Type);
    assert_eq!(eval_err("(nth [1] 5)"), ErrorKind::Index);
    assert_eq!(eval_err("(range 1000000)"), ErrorKind::Limit);
    assert_eq!(eval_err("(undefined-thing 1)"), ErrorKind::Unbound);
    assert_eq!(eval_err("((fn [a b] a) 1)"), ErrorKind::Arity);
    assert_eq!(eval_err("(fail \"stop\")"), ErrorKind::User);
    assert_eq!(eval_err("(fn [x] x)"), ErrorKind::Type, "functions cannot leave the world");
}

#[test]
fn inspect_lists_definitions_with_their_call_graph() {
    let world = invoice_world();
    let summaries = world.inspect();
    let line = summaries.iter().find(|s| s.name == "line-total").unwrap();
    assert_eq!(line.doc, "qty times price");
    assert_eq!(line.called_by, vec!["invoice-total"]);
    let invoice = summaries.iter().find(|s| s.name == "invoice-total").unwrap();
    assert_eq!(invoice.calls, vec!["line-total"]);
    assert_eq!(invoice.example_count, 1);
}
