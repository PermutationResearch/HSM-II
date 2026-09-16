use super::*;

mod frontmatter;
use frontmatter::{parse_frontmatter, split_frontmatter};

pub(super) fn parse_definition(source: &str) -> CompileResult<WorkflowDefinition> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(vec![diagnostic(
            source,
            "workflow.source_too_large",
            format!("workflow source exceeds {MAX_SOURCE_BYTES} bytes"),
            0,
            1,
        )]);
    }

    let (frontmatter_source, frontmatter_offset, body_offset) = split_frontmatter(source)?;
    let frontmatter = parse_frontmatter(source, frontmatter_source, frontmatter_offset)?;
    let (workflow_source, workflow_offset) = extract_workflow_fence(source, body_offset)?;
    if let Some(relative) = workflow_source.find(['{', '}']) {
        return Err(vec![diagnostic(
            source,
            "workflow.executable_syntax",
            "executable brace syntax is forbidden in workflow definitions",
            workflow_offset + relative,
            1,
        )]);
    }

    let mut parser = Parser::new(source, workflow_source, workflow_offset);
    let root = parser.parse_document()?;
    Ok(WorkflowDefinition {
        schema: WORKFLOW_DEFINITION_SCHEMA_V2.to_owned(),
        name: frontmatter.name.expect("validated required name"),
        version: frontmatter.version.expect("validated required version"),
        description: frontmatter.description,
        tags: frontmatter.tags,
        inputs: frontmatter.inputs,
        outputs: frontmatter.outputs,
        dri_policy: frontmatter.dri_policy,
        capabilities: frontmatter.capabilities,
        budgets: frontmatter.budgets,
        root,
    })
}

fn extract_workflow_fence(source: &str, body_offset: usize) -> CompileResult<(&str, usize)> {
    let body = &source[body_offset..];
    let mut opening = None;
    let mut cursor = 0;
    for line in body.split_inclusive('\n') {
        let bare = line.strip_suffix('\n').unwrap_or(line);
        if bare == "```hsm-workflow" {
            if opening.is_some() {
                return Err(vec![diagnostic(
                    source,
                    "workflow.fence",
                    "exactly one hsm-workflow fence is allowed",
                    body_offset + cursor,
                    bare.len(),
                )]);
            }
            opening = Some(body_offset + cursor + line.len());
        }
        cursor += line.len();
    }
    let Some(content_start) = opening else {
        return Err(vec![diagnostic(
            source,
            "workflow.fence",
            "exactly one fenced hsm-workflow block is required",
            body_offset,
            1,
        )]);
    };
    let after_open = &source[content_start..];
    let Some(relative_close) = after_open.find("\n```\n").or_else(|| {
        after_open
            .strip_suffix("\n```")
            .map(|stripped| stripped.len())
    }) else {
        return Err(vec![diagnostic(
            source,
            "workflow.fence",
            "hsm-workflow fence is missing its exact closing fence",
            content_start,
            1,
        )]);
    };
    let content_end = content_start + relative_close;
    let after_close = if source[content_end..].starts_with("\n```\n") {
        content_end + 5
    } else {
        content_end + 4
    };
    if source[after_close..]
        .lines()
        .any(|line| line == "```hsm-workflow")
    {
        return Err(vec![diagnostic(
            source,
            "workflow.fence",
            "exactly one hsm-workflow fence is allowed",
            after_close,
            1,
        )]);
    }
    Ok((&source[content_start..content_end], content_start))
}

#[derive(Debug)]
struct ParsedTag {
    name: String,
    attributes: BTreeMap<String, ParsedAttribute>,
    self_closing: bool,
    offset: usize,
}

#[derive(Debug)]
struct ParsedAttribute {
    value: String,
    name_offset: usize,
    value_offset: usize,
}

struct Parser<'a> {
    full_source: &'a str,
    input: &'a str,
    base_offset: usize,
    cursor: usize,
    ids: BTreeSet<String>,
    node_count: usize,
}

impl<'a> Parser<'a> {
    fn new(full_source: &'a str, input: &'a str, base_offset: usize) -> Self {
        Self {
            full_source,
            input,
            base_offset,
            cursor: 0,
            ids: BTreeSet::new(),
            node_count: 0,
        }
    }

    fn parse_document(&mut self) -> CompileResult<WorkflowNode> {
        self.skip_whitespace();
        if self.cursor == self.input.len() {
            return self.fail(
                "workflow.malformed_root",
                "workflow fence must contain exactly one root node",
                self.cursor,
                1,
            );
        }
        let root = self.parse_node(1)?;
        self.skip_whitespace();
        if self.cursor != self.input.len() {
            let code = if self.remaining().starts_with('<') {
                "workflow.multiple_roots"
            } else {
                "workflow.arbitrary_text"
            };
            return self.fail(
                code,
                "workflow fence must contain one root and no arbitrary text",
                self.cursor,
                1,
            );
        }
        Ok(root)
    }

    fn parse_node(&mut self, depth: usize) -> CompileResult<WorkflowNode> {
        if depth > MAX_DEPTH {
            return self.fail(
                "workflow.limit_exceeded",
                format!("workflow nesting exceeds maximum depth {MAX_DEPTH}"),
                self.cursor,
                1,
            );
        }
        self.node_count += 1;
        if self.node_count > MAX_NODES {
            return self.fail(
                "workflow.limit_exceeded",
                format!("workflow exceeds maximum node count {MAX_NODES}"),
                self.cursor,
                1,
            );
        }
        let tag = self.parse_opening_tag()?;
        let known = [
            "Sequence", "Task", "Parallel", "Loop", "Approval", "Review", "Wait",
        ];
        if !known.contains(&tag.name.as_str()) {
            return self.fail(
                "workflow.unknown_tag",
                format!("unknown workflow tag `{}`", tag.name),
                tag.offset + 1,
                tag.name.len(),
            );
        }
        let allowed: &[&str] = match tag.name.as_str() {
            "Sequence" => &["id", "label"],
            "Task" => &[
                "id",
                "label",
                "profile",
                "output",
                "when",
                "capabilities",
                "tools",
                "sandbox",
                "egress",
                "contextBudgetTokens",
                "tokenBudget",
                "adapterClasses",
                "fallback",
                "handbookKnowledge",
            ],
            "Parallel" => &["id", "label", "maxConcurrency"],
            "Loop" => &["id", "label", "maxIterations", "until"],
            "Approval" => &["id", "label", "authority", "when"],
            "Review" => &[
                "id",
                "label",
                "independent",
                "profile",
                "output",
                "when",
                "capabilities",
                "tools",
                "sandbox",
                "egress",
                "contextBudgetTokens",
                "tokenBudget",
                "adapterClasses",
                "fallback",
                "handbookKnowledge",
            ],
            "Wait" => &["id", "label", "predicate"],
            _ => unreachable!(),
        };
        for (name, attribute) in &tag.attributes {
            if !allowed.contains(&name.as_str()) {
                return self.fail(
                    "workflow.unknown_attribute",
                    format!("unknown attribute `{name}` on `{}`", tag.name),
                    attribute.name_offset,
                    name.len(),
                );
            }
        }
        let id = self.required_string(&tag, "id")?;
        if id.chars().count() > MAX_ID_LENGTH {
            return self.fail(
                "workflow.limit_exceeded",
                format!("node id exceeds {MAX_ID_LENGTH} characters"),
                tag.offset,
                1,
            );
        }
        if !self.ids.insert(id.clone()) {
            return self.fail(
                "workflow.duplicate_id",
                format!("duplicate workflow node id `{id}`"),
                tag.offset,
                1,
            );
        }
        let label = self.optional_string(&tag, "label")?;
        let is_container = matches!(tag.name.as_str(), "Sequence" | "Parallel" | "Loop");
        let children = if tag.self_closing {
            Vec::new()
        } else {
            self.parse_children(&tag.name, depth, is_container)?
        };

        match tag.name.as_str() {
            "Sequence" => {
                if children.is_empty() {
                    return self.fail(
                        "workflow.invalid_children",
                        "Sequence requires at least one child",
                        tag.offset,
                        tag.name.len() + 2,
                    );
                }
                Ok(WorkflowNode::Sequence(SequenceNode {
                    id,
                    label,
                    children,
                }))
            }
            "Task" => Ok(WorkflowNode::Task(TaskNode {
                id,
                label,
                execution_policy: self.execution_policy(&tag)?,
            })),
            "Parallel" => {
                let max_concurrency = self.required_u32(&tag, "maxConcurrency")?;
                if !(1..=MAX_PARALLEL_CONCURRENCY).contains(&max_concurrency) {
                    let attribute = tag.attributes.get("maxConcurrency").expect("required");
                    return self.fail(
                        "workflow.invalid_bound",
                        format!(
                            "Parallel maxConcurrency must be between 1 and {MAX_PARALLEL_CONCURRENCY}"
                        ),
                        attribute.value_offset,
                        attribute.value.len(),
                    );
                }
                if children.is_empty() {
                    return self.fail(
                        "workflow.invalid_children",
                        "Parallel requires at least one child",
                        tag.offset,
                        1,
                    );
                }
                Ok(WorkflowNode::Parallel(ParallelNode {
                    id,
                    label,
                    max_concurrency,
                    children,
                }))
            }
            "Loop" => {
                let max_iterations = self.required_u32(&tag, "maxIterations")?;
                if !(1..=MAX_LOOP_ITERATIONS).contains(&max_iterations) {
                    let attribute = tag.attributes.get("maxIterations").expect("required");
                    return self.fail(
                        "workflow.invalid_bound",
                        format!("Loop maxIterations must be between 1 and {MAX_LOOP_ITERATIONS}"),
                        attribute.value_offset,
                        attribute.value.len(),
                    );
                }
                let until = PredicateLiteral(self.required_string(&tag, "until")?);
                if children.is_empty() {
                    return self.fail(
                        "workflow.invalid_children",
                        "Loop requires at least one child",
                        tag.offset,
                        1,
                    );
                }
                Ok(WorkflowNode::Loop(LoopNode {
                    id,
                    label,
                    max_iterations,
                    until,
                    children,
                }))
            }
            "Approval" => Ok(WorkflowNode::Approval(ApprovalNode {
                id,
                label,
                authority: self.required_string(&tag, "authority")?,
                when: self.optional_string(&tag, "when")?.map(PredicateLiteral),
            })),
            "Review" => {
                if !tag.attributes.contains_key("independent") {
                    return self.fail(
                        "workflow.independent_review_required",
                        "Review must declare independent=\"true\" in the v2 contract",
                        tag.offset,
                        1,
                    );
                }
                let independent = self.required_bool(&tag, "independent")?;
                if !independent {
                    let attribute = tag.attributes.get("independent").expect("required");
                    return self.fail(
                        "workflow.independent_review_required",
                        "Review must declare independent=\"true\" in the v2 contract",
                        attribute.value_offset,
                        attribute.value.len(),
                    );
                }
                Ok(WorkflowNode::Review(ReviewNode {
                    id,
                    label,
                    independent,
                    execution_policy: self.execution_policy(&tag)?,
                }))
            }
            "Wait" => Ok(WorkflowNode::Wait(WaitNode {
                id,
                label,
                predicate: PredicateLiteral(self.required_string(&tag, "predicate")?),
            })),
            _ => unreachable!(),
        }
    }

    #[allow(clippy::excessive_nesting, reason = "workflow tag lexer")]
    fn parse_opening_tag(&mut self) -> CompileResult<ParsedTag> {
        let offset = self.cursor;
        if !self.consume("<") || self.remaining().starts_with('/') {
            return self.fail(
                "workflow.malformed_tag",
                "expected a literal opening workflow tag",
                self.cursor,
                1,
            );
        }
        let name = self.parse_identifier();
        if name.is_empty() {
            return self.fail(
                "workflow.malformed_tag",
                "workflow tag name is missing",
                self.cursor,
                1,
            );
        }
        let name = name.to_owned();
        let mut attributes = BTreeMap::new();
        loop {
            let had_whitespace = self.skip_whitespace();
            if self.consume("/>") {
                return Ok(ParsedTag {
                    name,
                    attributes,
                    self_closing: true,
                    offset,
                });
            }
            if self.consume(">") {
                return Ok(ParsedTag {
                    name,
                    attributes,
                    self_closing: false,
                    offset,
                });
            }
            if !had_whitespace {
                return self.fail(
                    "workflow.malformed_tag",
                    "attributes must be separated by whitespace",
                    self.cursor,
                    1,
                );
            }
            let attribute_offset = self.cursor;
            let attribute = self.parse_identifier();
            if attribute.is_empty() {
                return self.fail(
                    "workflow.malformed_tag",
                    "expected an attribute name",
                    self.cursor,
                    1,
                );
            }
            let attribute = attribute.to_owned();
            self.skip_whitespace();
            if !self.consume("=") {
                return self.fail(
                    "workflow.unquoted_attribute",
                    format!("attribute `{attribute}` requires a quoted literal value"),
                    self.cursor,
                    1,
                );
            }
            self.skip_whitespace();
            let quote = if self.consume("\"") {
                '"'
            } else if self.consume("'") {
                '\''
            } else {
                return self.fail(
                    "workflow.unquoted_attribute",
                    format!("attribute `{attribute}` requires a quoted literal value"),
                    self.cursor,
                    1,
                );
            };
            let value_start = self.cursor;
            while let Some(character) = self.remaining().chars().next() {
                if character == quote {
                    break;
                }
                if matches!(character, '<' | '>' | '{' | '}') {
                    return self.fail(
                        "workflow.invalid_literal",
                        "attribute values must be inert literal strings",
                        self.cursor,
                        character.len_utf8(),
                    );
                }
                self.cursor += character.len_utf8();
            }
            if self.cursor == self.input.len() {
                return self.fail(
                    "workflow.malformed_tag",
                    "unterminated quoted attribute value",
                    value_start,
                    1,
                );
            }
            let value = self.input[value_start..self.cursor].to_owned();
            self.cursor += quote.len_utf8();
            if value.is_empty() || value.chars().count() > MAX_STRING_LENGTH {
                return self.fail(
                    "workflow.invalid_literal",
                    format!("attribute values must contain 1..={MAX_STRING_LENGTH} characters"),
                    value_start,
                    value.len().max(1),
                );
            }
            let parsed = ParsedAttribute {
                value,
                name_offset: attribute_offset,
                value_offset: value_start,
            };
            if attributes.insert(attribute.clone(), parsed).is_some() {
                return self.fail(
                    "workflow.duplicate_attribute",
                    format!("duplicate attribute `{attribute}`"),
                    attribute_offset,
                    attribute.len(),
                );
            }
        }
    }

    #[allow(clippy::excessive_nesting, reason = "recursive workflow child parser")]
    fn parse_children(
        &mut self,
        parent: &str,
        depth: usize,
        is_container: bool,
    ) -> CompileResult<Vec<WorkflowNode>> {
        let mut children = Vec::new();
        loop {
            self.skip_whitespace();
            if self.consume("</") {
                let closing_offset = self.cursor;
                let closing = self.parse_identifier().to_owned();
                self.skip_whitespace();
                if !self.consume(">") {
                    return self.fail(
                        "workflow.malformed_tag",
                        "malformed closing tag",
                        closing_offset,
                        closing.len().max(1),
                    );
                }
                if closing != parent {
                    return self.fail(
                        "workflow.closing_tag_mismatch",
                        format!("expected closing tag `</{parent}>`, found `</{closing}>`"),
                        closing_offset,
                        closing.len().max(1),
                    );
                }
                return Ok(children);
            }
            if self.cursor == self.input.len() {
                return self.fail(
                    "workflow.malformed_tag",
                    format!("missing closing tag `</{parent}>`"),
                    self.cursor.saturating_sub(1),
                    1,
                );
            }
            if !self.remaining().starts_with('<') {
                return self.fail(
                    "workflow.arbitrary_text",
                    "arbitrary text is forbidden inside workflow nodes",
                    self.cursor,
                    1,
                );
            }
            if !is_container {
                return self.fail(
                    "workflow.leaf_has_children",
                    format!("leaf node `{parent}` may not contain children"),
                    self.cursor,
                    1,
                );
            }
            children.push(self.parse_node(depth + 1)?);
        }
    }

    fn required_string(&self, tag: &ParsedTag, name: &str) -> CompileResult<String> {
        let attribute = self.required_attribute(tag, name)?;
        validate_string(
            self.full_source,
            &attribute.value,
            self.base_offset + attribute.value_offset,
            name,
        )?;
        Ok(attribute.value.clone())
    }

    fn optional_string(&self, tag: &ParsedTag, name: &str) -> CompileResult<Option<String>> {
        tag.attributes
            .get(name)
            .map(|attribute| {
                validate_string(
                    self.full_source,
                    &attribute.value,
                    self.base_offset + attribute.value_offset,
                    name,
                )?;
                Ok(attribute.value.clone())
            })
            .transpose()
    }

    fn required_u32(&self, tag: &ParsedTag, name: &str) -> CompileResult<u32> {
        let attribute = self.required_attribute(tag, name)?;
        attribute.value.parse::<u32>().map_err(|_| {
            vec![diagnostic(
                self.full_source,
                "workflow.invalid_literal",
                format!("attribute `{name}` must be a u32 literal"),
                self.base_offset + attribute.value_offset,
                attribute.value.len(),
            )]
        })
    }

    fn optional_u64(&self, tag: &ParsedTag, name: &str) -> CompileResult<Option<u64>> {
        tag.attributes
            .get(name)
            .map(|attribute| {
                let value = attribute.value.parse::<u64>().map_err(|_| {
                    vec![diagnostic(
                        self.full_source,
                        "workflow.invalid_literal",
                        format!("attribute `{name}` must be a positive integer"),
                        self.base_offset + attribute.value_offset,
                        attribute.value.len(),
                    )]
                })?;
                if value == 0 {
                    return self.fail(
                        "workflow.invalid_bound",
                        format!("attribute `{name}` must be a positive integer"),
                        attribute.value_offset,
                        attribute.value.len(),
                    );
                }
                Ok(value)
            })
            .transpose()
    }

    #[allow(clippy::excessive_nesting, reason = "typed execution-policy parser")]
    fn execution_policy(&self, tag: &ParsedTag) -> CompileResult<NodeExecutionPolicy> {
        let list = |name| -> CompileResult<Vec<String>> {
            self.optional_string(tag, name)?
                .map_or(Ok(Vec::new()), |value| {
                    let values = value
                        .split(',')
                        .map(str::trim)
                        .map(str::to_owned)
                        .collect::<Vec<_>>();
                    if values.iter().any(String::is_empty) {
                        return self.fail(
                            "workflow.invalid_literal",
                            format!("attribute `{name}` must be a comma-delimited string list"),
                            tag.offset,
                            1,
                        );
                    }
                    Ok(values)
                })
        };
        Ok(NodeExecutionPolicy {
            profile: self.optional_string(tag, "profile")?,
            output: self.optional_string(tag, "output")?,
            when: self.optional_string(tag, "when")?,
            capabilities: list("capabilities")?,
            tools: list("tools")?,
            sandbox: self.optional_string(tag, "sandbox")?,
            egress: self.optional_string(tag, "egress")?,
            context_budget_tokens: self.optional_u64(tag, "contextBudgetTokens")?,
            token_budget: self.optional_u64(tag, "tokenBudget")?,
            adapter_classes: list("adapterClasses")?,
            fallback: self.optional_string(tag, "fallback")?,
            handbook_knowledge: self.optional_string(tag, "handbookKnowledge")?,
        })
    }

    fn required_bool(&self, tag: &ParsedTag, name: &str) -> CompileResult<bool> {
        let attribute = self.required_attribute(tag, name)?;
        match attribute.value.as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => self.fail(
                "workflow.invalid_literal",
                format!("attribute `{name}` must be a bool literal"),
                attribute.value_offset,
                attribute.value.len(),
            ),
        }
    }

    fn required_attribute<'b>(
        &self,
        tag: &'b ParsedTag,
        name: &str,
    ) -> CompileResult<&'b ParsedAttribute> {
        tag.attributes.get(name).ok_or_else(|| {
            vec![diagnostic(
                self.full_source,
                "workflow.missing_attribute",
                format!("`{}` requires attribute `{name}`", tag.name),
                self.base_offset + tag.offset,
                tag.name.len() + 2,
            )]
        })
    }

    fn parse_identifier(&mut self) -> &str {
        let start = self.cursor;
        while let Some(character) = self.remaining().chars().next() {
            if !(character.is_ascii_alphanumeric() || matches!(character, '_' | '-')) {
                break;
            }
            self.cursor += character.len_utf8();
        }
        &self.input[start..self.cursor]
    }

    fn skip_whitespace(&mut self) -> bool {
        let start = self.cursor;
        while let Some(character) = self.remaining().chars().next() {
            if !character.is_ascii_whitespace() {
                break;
            }
            self.cursor += character.len_utf8();
        }
        self.cursor != start
    }

    fn consume(&mut self, token: &str) -> bool {
        if self.remaining().starts_with(token) {
            self.cursor += token.len();
            true
        } else {
            false
        }
    }

    fn remaining(&self) -> &str {
        &self.input[self.cursor..]
    }

    fn fail<T>(
        &self,
        code: &'static str,
        message: impl Into<String>,
        relative_offset: usize,
        length: usize,
    ) -> CompileResult<T> {
        Err(vec![diagnostic(
            self.full_source,
            code,
            message,
            self.base_offset + relative_offset.min(self.input.len()),
            length,
        )])
    }
}

fn validate_string(source: &str, value: &str, offset: usize, field: &str) -> CompileResult<()> {
    if value.is_empty() || value.chars().count() > MAX_STRING_LENGTH {
        return Err(vec![diagnostic(
            source,
            "workflow.invalid_literal",
            format!("{field} must contain 1..={MAX_STRING_LENGTH} characters"),
            offset,
            value.len().max(1),
        )]);
    }
    if value.contains(['{', '}', '<', '>']) {
        return Err(vec![diagnostic(
            source,
            "workflow.executable_syntax",
            format!("{field} must be an inert literal string"),
            offset,
            value.len(),
        )]);
    }
    Ok(())
}

pub(super) fn diagnostic(
    source: &str,
    code: &'static str,
    message: impl Into<String>,
    offset: usize,
    length: usize,
) -> WorkflowDiagnostic {
    let mut offset = offset.min(source.len());
    while !source.is_char_boundary(offset) {
        offset -= 1;
    }
    let mut end = offset.saturating_add(length).min(source.len());
    while end < source.len() && !source.is_char_boundary(end) {
        end += 1;
    }
    let (line, column) = line_column(source, offset);
    let (end_line, end_column) = line_column(source, end);
    WorkflowDiagnostic {
        code,
        message: message.into(),
        span: SourceSpan {
            line,
            column,
            end_line,
            end_column,
        },
    }
}

fn line_column(source: &str, offset: usize) -> (usize, usize) {
    let prefix = &source[..offset.min(source.len())];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
    let column = prefix
        .rsplit_once('\n')
        .map_or(prefix, |(_, tail)| tail)
        .chars()
        .count()
        + 1;
    (line, column)
}
