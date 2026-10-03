//! Parser-backed admission and execution planning for operator-authored PostgreSQL reads.
//!
//! This module is the only place where the schema-catalog and governed-analytics surfaces decide
//! whether operator-authored SQL is structurally read-only. Executor controls remain independent:
//! callers must also use the tenant-bound read-only transaction and a database statement timeout.

use sqlparser::{
    ast::{Expr, Query, Select, SetExpr, Statement, Visit, Visitor},
    dialect::PostgreSqlDialect,
    parser::Parser,
};
use std::ops::ControlFlow;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReadQueryPlan {
    /// Canonical SQL emitted from the accepted AST and wrapped in an outer database row cap.
    pub(crate) execution_sql: String,
}

/// Parse exactly one PostgreSQL query and reject AST nodes that can mutate state or acquire locks.
pub(crate) fn parse_postgres_read_query(sql: &str) -> Result<Statement, String> {
    if sql.trim().is_empty() {
        return Err("SQL is empty".to_string());
    }

    let mut statements = Parser::parse_sql(&PostgreSqlDialect {}, sql)
        .map_err(|error| format!("invalid PostgreSQL query: {error}"))?;
    if statements.len() != 1 {
        return Err("exactly one SQL query is allowed".to_string());
    }

    let statement = statements.pop().expect("length checked");
    if !matches!(&statement, Statement::Query(_)) {
        return Err("only a SELECT or VALUES query is allowed".to_string());
    }

    let mut policy = ReadOnlyAstPolicy;
    if let ControlFlow::Break(reason) = statement.visit(&mut policy) {
        return Err(reason);
    }
    Ok(statement)
}

/// Apply the narrower approved-analytics contract: the outer query must be SELECT-shaped.
pub(crate) fn validate_postgres_select_query(sql: &str) -> Result<(), String> {
    let statement = parse_postgres_read_query(sql)?;
    let Statement::Query(query) = statement else {
        unreachable!("read policy only returns query statements");
    };
    if matches!(
        query.body.as_ref(),
        SetExpr::Select(_) | SetExpr::Query(_) | SetExpr::SetOperation { .. }
    ) {
        Ok(())
    } else {
        Err("approved analytics SQL must be SELECT or WITH … SELECT".to_string())
    }
}

/// Build executable SQL from the parsed AST, imposing a database-side outer row cap.
pub(crate) fn plan_postgres_read_query(sql: &str, limit: i64) -> Result<ReadQueryPlan, String> {
    if limit < 1 {
        return Err("query limit must be positive".to_string());
    }
    let statement = parse_postgres_read_query(sql)?;
    let fetch_limit = limit.saturating_add(1);
    Ok(ReadQueryPlan {
        execution_sql: format!(
            "SELECT * FROM (\n{statement}\n) AS __hsm_bounded_query LIMIT {fetch_limit}"
        ),
    })
}

struct ReadOnlyAstPolicy;

impl Visitor for ReadOnlyAstPolicy {
    type Break = String;

    fn pre_visit_statement(&mut self, statement: &Statement) -> ControlFlow<Self::Break> {
        if matches!(statement, Statement::Query(_)) {
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break(
                "data-changing statements are not allowed inside a read query".into(),
            )
        }
    }

    fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<Self::Break> {
        if query.locks.is_empty() {
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break("row-locking query clauses are not allowed".into())
        }
    }

    fn pre_visit_select(&mut self, select: &Select) -> ControlFlow<Self::Break> {
        if select.into.is_none() {
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break("SELECT INTO is not allowed".into())
        }
    }

    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<Self::Break> {
        let Expr::Function(function) = expr else {
            return ControlFlow::Continue(());
        };
        let Some(name) = function.name.0.last().and_then(|part| part.as_ident()) else {
            return ControlFlow::Break("dynamic function names are not allowed".into());
        };
        let name = name.value.to_ascii_lowercase();
        let forbidden = matches!(
            name.as_str(),
            "set_config"
                | "pg_notify"
                | "pg_sleep"
                | "pg_sleep_for"
                | "pg_sleep_until"
                | "pg_read_file"
                | "pg_read_binary_file"
                | "pg_ls_dir"
                | "pg_stat_file"
                | "pg_ls_logdir"
                | "pg_ls_waldir"
                | "pg_ls_archive_statusdir"
                | "lo_import"
                | "lo_export"
                | "dblink"
                | "dblink_connect"
                | "dblink_connect_u"
                | "dblink_disconnect"
                | "dblink_exec"
                | "nextval"
                | "setval"
                | "pg_logical_emit_message"
                | "pg_create_restore_point"
                | "pg_switch_wal"
                | "pg_reload_conf"
                | "pg_cancel_backend"
                | "pg_terminate_backend"
        ) || name.starts_with("pg_advisory_");
        if forbidden {
            ControlFlow::Break(format!("effectful function {name} is not allowed"))
        } else {
            ControlFlow::Continue(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_postgres_read_query_shapes() {
        for sql in [
            "SELECT 1",
            "WITH sample AS (SELECT 1 AS value) SELECT value FROM sample",
            "VALUES (1), (2)",
            "SELECT 'delete; drop; limit 999' AS harmless_text; -- trailing comment",
            "SELECT $1::uuid AS company_id",
        ] {
            assert!(parse_postgres_read_query(sql).is_ok(), "rejected {sql:?}");
        }
    }

    #[test]
    fn rejects_non_query_and_multiple_statements() {
        for sql in [
            "",
            "DELETE FROM company_tasks",
            "EXPLAIN SELECT 1",
            "SELECT 1; SELECT 2",
            "COPY company_tasks TO STDOUT",
            "CALL mutate_company()",
        ] {
            assert!(parse_postgres_read_query(sql).is_err(), "accepted {sql:?}");
        }
    }

    #[test]
    fn approved_analytics_requires_select_shaped_outer_query() {
        assert!(validate_postgres_select_query("SELECT 1").is_ok());
        assert!(
            validate_postgres_select_query("WITH sample AS (VALUES (1)) SELECT * FROM sample")
                .is_ok()
        );
        assert!(validate_postgres_select_query("VALUES (1)").is_err());
        assert!(validate_postgres_select_query("TABLE company_tasks").is_err());
    }

    #[test]
    fn rejects_writes_and_locks_nested_in_query_ast() {
        for sql in [
            "WITH changed AS (DELETE FROM company_tasks RETURNING *) SELECT * FROM changed",
            "SELECT 1 INTO TEMP TABLE leaked",
            "SELECT * FROM company_tasks FOR UPDATE",
            "WITH locked AS (SELECT * FROM company_tasks FOR SHARE) SELECT * FROM locked",
        ] {
            assert!(parse_postgres_read_query(sql).is_err(), "accepted {sql:?}");
        }
    }

    #[test]
    fn rejects_known_effectful_postgres_functions() {
        for sql in [
            "SELECT set_config('statement_timeout', '0', false)",
            "SELECT pg_catalog.\"pg_notify\"('channel', 'payload')",
            "SELECT pg_advisory_lock(42)",
            "SELECT pg_read_file('/etc/passwd')",
            "SELECT dblink_exec('remote', 'DELETE FROM tasks')",
            "SELECT nextval('task_sequence')",
        ] {
            assert!(parse_postgres_read_query(sql).is_err(), "accepted {sql:?}");
        }
        assert!(
            parse_postgres_read_query("SELECT count(*), pg_typeof(1) FROM company_tasks").is_ok()
        );
    }

    #[test]
    fn plan_uses_parsed_statement_and_always_adds_outer_cap() {
        let plan = plan_postgres_read_query(
            "WITH sample AS (SELECT * FROM generate_series(1, 1000) LIMIT 1) \
             SELECT ' limit 999 ' AS note FROM generate_series(1, 1000);",
            10,
        )
        .expect("safe query plan");

        assert!(plan.execution_sql.contains("LIMIT 1"));
        assert!(
            plan.execution_sql
                .ends_with(") AS __hsm_bounded_query LIMIT 11")
        );
        assert!(!plan.execution_sql.contains(';'));
    }
}
