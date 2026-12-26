#[tokio::test]
async fn test_real_tool_execution_read_file() {
    let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
    super::super::register_all_tools(&mut registry);

    // Execute read_file on Cargo.toml (should exist)
    let call = ToolCall {
        name: "read_file".to_string(),
        parameters: json!({"path": "Cargo.toml"}),
        call_id: "test_read".to_string(),
        harness_run: None,
        idempotency_key: None,
    };

    let result = registry.execute(call).await;
    assert!(
        result.output.success,
        "read_file failed: {:?}",
        result.output.error
    );
    assert!(
        !result.output.result.is_empty(),
        "read_file returned empty result"
    );
    assert!(
        result.output.result.contains("[package]"),
        "Cargo.toml should contain [package]"
    );
}

#[tokio::test]
async fn test_real_tool_execution_calculator() {
    let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
    super::super::register_all_tools(&mut registry);

    let call = ToolCall {
        name: "calculator".to_string(),
        parameters: json!({"expression": "2 + 2"}),
        call_id: "test_calc".to_string(),
        harness_run: None,
        idempotency_key: None,
    };

    let result = registry.execute(call).await;
    assert!(
        result.output.success,
        "calculator failed: {:?}",
        result.output.error
    );
    assert!(
        result.output.result.contains("4"),
        "2+2 should equal 4, got: {}",
        result.output.result
    );
}

#[tokio::test]
async fn test_real_tool_execution_system_info() {
    let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
    super::super::register_all_tools(&mut registry);

    let call = ToolCall {
        name: "system_info".to_string(),
        parameters: json!({}),
        call_id: "test_sysinfo".to_string(),
        harness_run: None,
        idempotency_key: None,
    };

    let result = registry.execute(call).await;
    assert!(
        result.output.success,
        "system_info failed: {:?}",
        result.output.error
    );
    assert!(
        !result.output.result.is_empty(),
        "system_info returned empty result"
    );
}

#[tokio::test]
async fn test_real_tool_execution_grep() {
    let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
    super::super::register_all_tools(&mut registry);

    let call = ToolCall {
        name: "grep".to_string(),
        parameters: json!({"pattern": "fn main", "path": "src/"}),
        call_id: "test_grep".to_string(),
        harness_run: None,
        idempotency_key: None,
    };

    let result = registry.execute(call).await;
    assert!(
        result.output.success,
        "grep failed: {:?}",
        result.output.error
    );
    // Should find at least one fn main in src/
    assert!(
        !result.output.result.is_empty(),
        "grep for 'fn main' in src/ returned empty"
    );
}

#[tokio::test]
async fn test_real_tool_execution_list_directory() {
    let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
    super::super::register_all_tools(&mut registry);

    let call = ToolCall {
        name: "list_directory".to_string(),
        parameters: json!({"path": "src/"}),
        call_id: "test_ls".to_string(),
        harness_run: None,
        idempotency_key: None,
    };

    let result = registry.execute(call).await;
    assert!(
        result.output.success,
        "list_directory failed: {:?}",
        result.output.error
    );
    assert!(
        !result.output.result.is_empty(),
        "list_directory returned empty"
    );
}

#[tokio::test]
async fn test_real_tool_execution_git_status() {
    let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
    super::super::register_all_tools(&mut registry);

    let call = ToolCall {
        name: "git_status".to_string(),
        parameters: json!({}),
        call_id: "test_git".to_string(),
        harness_run: None,
        idempotency_key: None,
    };

    let result = registry.execute(call).await;
    // git_status should succeed if we're in a git repo
    assert!(
        result.output.success,
        "git_status failed: {:?}",
        result.output.error
    );
}
