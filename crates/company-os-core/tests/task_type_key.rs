//! Task-type key parsing, which must agree with the database shape check in
//! migration 20261001010000.

use company_os_core::task_type::{parse_task_type_key, TASK_TYPE_KEY_MAX_LEN};

#[test]
fn absent_empty_or_blank_input_means_unknown() {
    assert_eq!(parse_task_type_key(None), Ok(None));
    assert_eq!(parse_task_type_key(Some("")), Ok(None));
    assert_eq!(parse_task_type_key(Some("   ")), Ok(None));
}

#[test]
fn every_template_id_in_the_library_is_a_valid_key() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../config/company-os-task-templates.v1.json"
    );
    let library: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).expect("template library"))
            .expect("template library json");
    let templates = library["templates"].as_array().expect("templates array");
    assert!(!templates.is_empty(), "the library has templates to check");
    for template in templates {
        let id = template["id"].as_str().expect("template id");
        assert_eq!(
            parse_task_type_key(Some(id)),
            Ok(Some(id.to_owned())),
            "template id {id} must be accepted unchanged"
        );
    }
}

#[test]
fn surrounding_whitespace_is_ignored_but_nothing_else_is_rewritten() {
    assert_eq!(
        parse_task_type_key(Some("  gv.board-minutes \n")),
        Ok(Some("gv.board-minutes".into()))
    );
    for refused in [
        "PM.Inbox",
        "pm inbox",
        ".leading-dot",
        "-leading-dash",
        "pm/inbox",
        "été",
    ] {
        assert!(
            parse_task_type_key(Some(refused)).is_err(),
            "{refused:?} must be refused, not normalized"
        );
    }
}

#[test]
fn the_length_limit_matches_the_database_check() {
    let longest = "a".repeat(TASK_TYPE_KEY_MAX_LEN);
    assert_eq!(
        parse_task_type_key(Some(&longest)),
        Ok(Some(longest.clone()))
    );
    let too_long = "a".repeat(TASK_TYPE_KEY_MAX_LEN + 1);
    assert!(parse_task_type_key(Some(&too_long)).is_err());
}
