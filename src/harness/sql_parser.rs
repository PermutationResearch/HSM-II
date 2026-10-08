//! Bounded SQL lexical analyzer for harness diagnostics.
//!
//! This is deliberately not an AST parser and must not be used for
//! authorization, statement validation, query rewriting, or lineage claims.
//! It provides best-effort hints for isolated harness reports only.

use regex::Regex;
use serde::{Deserialize, Serialize};
// ── Lexical summary types ──────────────────────────────────────────────

/// A best-effort lexical statement summary. It carries no security meaning.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SqlStatement {
    pub statement_type: StatementType,
    pub tables: Vec<TableReference>,
    pub columns: Vec<ColumnReference>,
    pub joins: Vec<JoinClause>,
    pub where_clause: Option<WhereClause>,
    pub group_by: Vec<String>,
    pub order_by: Vec<String>,
    pub limit: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum StatementType {
    Select,
    Insert,
    Update,
    Delete,
    CreateTable,
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TableReference {
    pub name: String,
    pub alias: Option<String>,
    pub database: Option<String>,
    pub schema: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ColumnReference {
    pub table: Option<String>,
    pub column: String,
    pub alias: Option<String>,
    pub is_aggregate: bool,
    pub aggregate_fn: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JoinClause {
    pub join_type: JoinType,
    pub table: TableReference,
    pub on_condition: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum JoinType {
    Inner,
    Left,
    Right,
    Full,
    Cross,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WhereClause {
    pub conditions: Vec<WhereCondition>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WhereCondition {
    pub column: String,
    pub operator: String,
    pub value: String,
    pub logic: LogicOperator,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum LogicOperator {
    And,
    Or,
    None,
}

// ── Analyzer ───────────────────────────────────────────────────────────

/// Produce a bounded lexical summary of a SQL statement.
///
/// Kept under the historical name for compatibility with the harness tests;
/// callers must not treat the result as a parsed AST.
pub fn parse_select(sql: &str) -> SqlStatement {
    let upper = sql.to_uppercase();
    let mut stmt = SqlStatement {
        statement_type: StatementType::Select,
        tables: Vec::new(),
        columns: Vec::new(),
        joins: Vec::new(),
        where_clause: None,
        group_by: Vec::new(),
        order_by: Vec::new(),
        limit: None,
    };

    // Determine statement type
    if upper.starts_with("SELECT") {
        stmt.statement_type = StatementType::Select;
    } else if upper.starts_with("INSERT") {
        stmt.statement_type = StatementType::Insert;
    } else if upper.starts_with("UPDATE") {
        stmt.statement_type = StatementType::Update;
    } else if upper.starts_with("DELETE") {
        stmt.statement_type = StatementType::Delete;
    } else if upper.starts_with("CREATE") {
        stmt.statement_type = StatementType::CreateTable;
    }

    // Extract the projection list. This is intentionally a shallow comma
    // split; nested expressions can be summarized imprecisely, but a named
    // projection must never be misreported as SELECT *.
    if stmt.statement_type == StatementType::Select {
        if let (Some(select_pos), Some(from_pos)) = (upper.find("SELECT"), upper.find("FROM")) {
            if from_pos > select_pos + 6 {
                stmt.columns = sql[select_pos + 6..from_pos]
                    .split(',')
                    .filter_map(parse_column_reference)
                    .collect();
            }
        }
    }

    // Extract tables from FROM clause
    if let Some(from_pos) = upper.find("FROM") {
        let after_from = sql[from_pos + 4..].trim_start();
        let end = find_clause_end(after_from);
        let table_str = &after_from[..end];
        for table_part in table_str.split(',') {
            let table_part = table_part.trim();
            if let Some(table) = parse_table_reference(table_part) {
                stmt.tables.push(table);
            }
        }
    }

    // Extract JOINs
    let mut search_start = 0;
    while let Some(join_pos) = upper[search_start..].find("JOIN") {
        let actual_pos = search_start + join_pos;
        let before_join = upper[..actual_pos].trim_end();
        let join_type = if before_join.ends_with("LEFT") {
            JoinType::Left
        } else if before_join.ends_with("RIGHT") {
            JoinType::Right
        } else if before_join.ends_with("FULL") {
            JoinType::Full
        } else if before_join.ends_with("CROSS") {
            JoinType::Cross
        } else {
            JoinType::Inner
        };

        let after_join = sql[actual_pos + 4..].trim_start();
        let end = find_clause_end(after_join);
        let table_str = &after_join[..end];

        if let Some(table) =
            parse_table_reference(table_str.split_whitespace().next().unwrap_or(""))
        {
            // Extract ON condition
            let on_pos = after_join.to_uppercase().find("ON");
            let on_condition = if let Some(pos) = on_pos {
                let after_on = after_join[pos + 2..].trim_start();
                let on_end = find_clause_end(after_on);
                after_on[..on_end].trim().to_string()
            } else {
                String::new()
            };

            stmt.joins.push(JoinClause {
                join_type,
                table,
                on_condition,
            });
        }
        search_start = actual_pos + 4;
    }

    // Extract WHERE clause
    if let Some(where_pos) = upper.find("WHERE") {
        let after_where = sql[where_pos + 5..].trim_start();
        let end = find_clause_end(after_where);
        let where_str = &after_where[..end];
        stmt.where_clause = parse_where_clause(where_str);
    }

    // Extract GROUP BY
    if let Some(group_pos) = upper.find("GROUP BY") {
        let after_group = sql[group_pos + 8..].trim_start();
        let end = find_clause_end(after_group);
        let group_str = &after_group[..end];
        stmt.group_by = group_str
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }

    // Extract ORDER BY
    if let Some(order_pos) = upper.find("ORDER BY") {
        let after_order = sql[order_pos + 8..].trim_start();
        let end = find_clause_end(after_order);
        let order_str = &after_order[..end];
        stmt.order_by = order_str
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }

    // Extract LIMIT
    if let Some(limit_pos) = upper.find("LIMIT") {
        let after_limit = sql[limit_pos + 5..].trim_start();
        let end = after_limit.find([';', '\n']).unwrap_or(after_limit.len());
        if let Ok(n) = after_limit[..end].trim().parse::<u32>() {
            stmt.limit = Some(n);
        }
    }

    stmt
}

fn find_clause_end(sql: &str) -> usize {
    let upper = sql.to_uppercase();
    let keywords = [
        "GROUP BY",
        "ORDER BY",
        "LIMIT",
        "HAVING",
        "UNION",
        "INTERSECT",
        "EXCEPT",
    ];
    let mut min_pos = sql.len();
    for kw in &keywords {
        if let Some(pos) = upper.find(kw) {
            min_pos = min_pos.min(pos);
        }
    }
    // Also check for closing paren or semicolon
    if let Some(pos) = sql.find(')') {
        min_pos = min_pos.min(pos);
    }
    if let Some(pos) = sql.find(';') {
        min_pos = min_pos.min(pos);
    }
    min_pos
}

fn parse_table_reference(s: &str) -> Option<TableReference> {
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.is_empty() {
        return None;
    }

    let name_part = parts[0];
    let alias = if parts.len() > 1 {
        Some(parts[1].to_string())
    } else {
        None
    };

    let (database, schema, name) = if name_part.contains('.') {
        let dots: Vec<&str> = name_part.split('.').collect();
        match dots.len() {
            3 => (
                Some(dots[0].to_string()),
                Some(dots[1].to_string()),
                dots[2].to_string(),
            ),
            2 => (None, Some(dots[0].to_string()), dots[1].to_string()),
            _ => (None, None, dots[0].to_string()),
        }
    } else {
        (None, None, name_part.to_string())
    };

    Some(TableReference {
        name,
        alias,
        database,
        schema,
    })
}

fn parse_column_reference(raw: &str) -> Option<ColumnReference> {
    let expression = raw.trim();
    if expression.is_empty() {
        return None;
    }
    let upper = expression.to_ascii_uppercase();
    let (value, alias) = if let Some(as_pos) = upper.rfind(" AS ") {
        (
            expression[..as_pos].trim(),
            Some(expression[as_pos + 4..].trim().to_string()),
        )
    } else {
        (expression, None)
    };
    let aggregate = value
        .find('(')
        .filter(|_| value.ends_with(')'))
        .map(|open| value[..open].trim().to_ascii_uppercase())
        .filter(|name| ["AVG", "COUNT", "MAX", "MIN", "SUM"].contains(&name.as_str()));
    let column_value = if let Some(open) = value.find('(').filter(|_| aggregate.is_some()) {
        value[open + 1..value.len() - 1].trim()
    } else {
        value
    };
    let (table, column) = column_value
        .rsplit_once('.')
        .map(|(table, column)| (Some(table.trim().to_string()), column.trim().to_string()))
        .unwrap_or((None, column_value.to_string()));
    Some(ColumnReference {
        table,
        column,
        alias,
        is_aggregate: aggregate.is_some(),
        aggregate_fn: aggregate,
    })
}

fn parse_where_clause(where_str: &str) -> Option<WhereClause> {
    if where_str.trim().is_empty() {
        return None;
    }

    let separator = Regex::new(r"(?i)\s+(AND|OR)\s+").expect("static WHERE separator regex");
    let mut conditions = Vec::new();
    let mut start = 0;
    let mut logic = LogicOperator::None;
    for capture in separator.captures_iter(where_str) {
        let whole = capture.get(0).expect("whole separator capture");
        if let Some(condition) = parse_where_condition(&where_str[start..whole.start()], logic) {
            conditions.push(condition);
        }
        logic = if capture
            .get(1)
            .is_some_and(|operator| operator.as_str().eq_ignore_ascii_case("OR"))
        {
            LogicOperator::Or
        } else {
            LogicOperator::And
        };
        start = whole.end();
    }
    if let Some(condition) = parse_where_condition(&where_str[start..], logic) {
        conditions.push(condition);
    }

    if conditions.is_empty() {
        None
    } else {
        Some(WhereClause { conditions })
    }
}

fn parse_where_condition(part: &str, logic: LogicOperator) -> Option<WhereCondition> {
    let trimmed = part.trim();
    let (column, value) = trimmed.split_once('=')?;
    Some(WhereCondition {
        column: column.trim().to_string(),
        operator: "=".into(),
        value: value.trim().trim_end_matches(';').to_string(),
        logic,
    })
}

// ── Analysis ───────────────────────────────────────────────────────────

/// Analyze a parsed SQL statement for insights.
pub fn analyze_statement(stmt: &SqlStatement) -> SqlAnalysis {
    let mut insights = Vec::new();

    // Check for SELECT *
    if stmt.statement_type == StatementType::Select
        && stmt.columns.iter().any(|column| column.column == "*")
    {
        insights.push("Uses SELECT * — consider specifying columns for efficiency".into());
    }

    // Check for missing WHERE
    if stmt.where_clause.is_none() && stmt.statement_type == StatementType::Select {
        insights.push("No WHERE clause — may return unfiltered results".into());
    }

    // Check for Cartesian product (cross join without ON)
    for join in &stmt.joins {
        if join.join_type == JoinType::Cross || join.on_condition.is_empty() {
            insights.push(format!(
                "Potential Cartesian product with {}",
                join.table.name
            ));
        }
    }

    // Check for LIMIT
    if stmt.limit.is_none() && stmt.statement_type == StatementType::Select {
        insights.push("No LIMIT clause — may return very large result set".into());
    }

    SqlAnalysis {
        statement_type: format!("{:?}", stmt.statement_type),
        table_count: stmt.tables.len() + stmt.joins.len(),
        has_where: stmt.where_clause.is_some(),
        has_limit: stmt.limit.is_some(),
        join_count: stmt.joins.len(),
        insights,
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SqlAnalysis {
    pub statement_type: String,
    pub table_count: usize,
    pub has_where: bool,
    pub has_limit: bool,
    pub join_count: usize,
    pub insights: Vec<String>,
}

#[cfg(test)]
// The module is deprecated for outside callers; its own tests exercise it on purpose.
#[allow(deprecated)]
mod tests {
    use super::*;

    #[test]
    fn parse_simple_select() {
        let stmt = parse_select("SELECT id, name FROM users WHERE active = 1");
        assert_eq!(stmt.statement_type, StatementType::Select);
        assert_eq!(stmt.tables.len(), 1);
        assert_eq!(stmt.tables[0].name, "users");
        assert_eq!(stmt.columns.len(), 2);
        assert_eq!(stmt.columns[0].column, "id");
        assert_eq!(stmt.columns[1].column, "name");
        assert!(stmt.where_clause.is_some());
    }

    #[test]
    fn parse_join() {
        let stmt =
            parse_select("SELECT u.name, o.total FROM users u JOIN orders o ON u.id = o.user_id");
        assert_eq!(stmt.tables.len(), 1);
        assert_eq!(stmt.joins.len(), 1);
        assert_eq!(stmt.joins[0].table.name, "orders");
        assert_eq!(stmt.joins[0].join_type, JoinType::Inner);
    }

    #[test]
    fn parse_left_join() {
        let stmt =
            parse_select("SELECT * FROM users LEFT JOIN orders ON users.id = orders.user_id");
        assert_eq!(stmt.joins.len(), 1);
        assert_eq!(stmt.joins[0].join_type, JoinType::Left);
    }

    #[test]
    fn parse_group_by() {
        let stmt = parse_select("SELECT category, COUNT(*) FROM products GROUP BY category");
        assert_eq!(stmt.group_by.len(), 1);
        assert_eq!(stmt.group_by[0], "category");
    }

    #[test]
    fn parse_limit() {
        let stmt = parse_select("SELECT * FROM users LIMIT 10");
        assert_eq!(stmt.limit, Some(10));
    }

    #[test]
    fn analyze_detects_select_star() {
        let stmt = parse_select("SELECT * FROM users");
        let analysis = analyze_statement(&stmt);
        assert!(analysis.insights.iter().any(|i| i.contains("SELECT *")));
    }

    #[test]
    fn analyze_does_not_report_named_columns_as_select_star() {
        let stmt = parse_select("SELECT id, users.name AS display_name FROM users");
        let analysis = analyze_statement(&stmt);
        assert!(!analysis.insights.iter().any(|i| i.contains("SELECT *")));
        assert_eq!(stmt.columns[1].table.as_deref(), Some("users"));
        assert_eq!(stmt.columns[1].alias.as_deref(), Some("display_name"));
    }

    #[test]
    fn where_logic_preserves_identifiers_and_or_semantics() {
        let stmt = parse_select(
            "SELECT id FROM orders WHERE status = 'open' OR owner = 'carol' AND active = 1",
        );
        let conditions = &stmt.where_clause.unwrap().conditions;
        assert_eq!(conditions.len(), 3);
        assert_eq!(conditions[0].column, "status");
        assert_eq!(conditions[1].column, "owner");
        assert_eq!(conditions[1].logic, LogicOperator::Or);
        assert_eq!(conditions[2].logic, LogicOperator::And);
    }

    #[test]
    fn analyze_detects_missing_where() {
        let stmt = parse_select("SELECT * FROM users");
        let analysis = analyze_statement(&stmt);
        assert!(analysis.insights.iter().any(|i| i.contains("No WHERE")));
    }

    #[test]
    fn parse_dotted_table() {
        let stmt = parse_select("SELECT * FROM analytics.events");
        assert_eq!(stmt.tables.len(), 1);
        // Dotted tables may be parsed as schema.table or database.table
        assert!(stmt.tables[0].name == "events" || stmt.tables[0].name == "analytics.events");
    }
}
