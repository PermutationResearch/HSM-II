use super::*;

#[derive(Default)]
pub(super) struct Frontmatter {
    pub(super) name: Option<String>,
    pub(super) version: Option<u32>,
    pub(super) description: Option<String>,
    pub(super) tags: Vec<String>,
    pub(super) inputs: BTreeMap<String, String>,
    pub(super) outputs: BTreeMap<String, String>,
    pub(super) dri_policy: Option<String>,
    pub(super) capabilities: Vec<String>,
    pub(super) budgets: Option<WorkflowBudgets>,
}

pub(super) fn split_frontmatter(source: &str) -> CompileResult<(&str, usize, usize)> {
    if !source.starts_with("---\n") {
        return Err(vec![diagnostic(
            source,
            "workflow.frontmatter",
            "workflow must begin with an exact --- frontmatter delimiter",
            0,
            3.min(source.len()),
        )]);
    }
    let start = 4;
    let Some(end) = source[start..].find("\n---\n").map(|v| start + v) else {
        return Err(vec![diagnostic(
            source,
            "workflow.frontmatter",
            "frontmatter is missing its exact closing --- delimiter",
            0,
            3,
        )]);
    };
    Ok((&source[start..end], start, end + 5))
}

pub(super) fn parse_frontmatter(
    source: &str,
    text: &str,
    offset: usize,
) -> CompileResult<Frontmatter> {
    let mut out = Frontmatter::default();
    let mut seen = BTreeSet::new();
    let mut active_map = None;
    let mut cursor = 0;
    for raw in text.split('\n') {
        let at = offset + cursor;
        cursor += raw.len() + 1;
        if raw.trim().is_empty() {
            continue;
        }
        if let Some(line) = raw.strip_prefix("  ") {
            let Some(map) = active_map else {
                return Err(vec![diagnostic(
                    source,
                    "workflow.frontmatter",
                    "unexpected indented frontmatter entry",
                    at,
                    raw.len(),
                )]);
            };
            let (key, value) = split_key_value(source, line, at + 2)?;
            if map == "budgets" {
                parse_budget(source, &mut out, key, value, at, raw.len())?;
                continue;
            }
            validate_string(source, key, at + 2, "frontmatter key")?;
            validate_string(source, value, at + 3 + key.len(), "frontmatter type")?;
            let values = if map == "inputs" {
                &mut out.inputs
            } else {
                &mut out.outputs
            };
            if values.insert(key.into(), value.into()).is_some() {
                return Err(vec![diagnostic(
                    source,
                    "workflow.duplicate_frontmatter_field",
                    format!("duplicate {map} key `{key}`"),
                    at + 2,
                    key.len(),
                )]);
            }
            continue;
        }
        active_map = None;
        let (key, value) = split_key_value(source, raw, at)?;
        if !matches!(
            key,
            "name"
                | "version"
                | "description"
                | "tags"
                | "inputs"
                | "outputs"
                | "driPolicy"
                | "capabilities"
                | "budgets"
        ) {
            return Err(vec![diagnostic(
                source,
                "workflow.unknown_frontmatter_field",
                format!("unknown frontmatter field `{key}`"),
                at,
                key.len(),
            )]);
        }
        if !seen.insert(key.to_owned()) {
            return Err(vec![diagnostic(
                source,
                "workflow.duplicate_frontmatter_field",
                format!("duplicate frontmatter field `{key}`"),
                at,
                key.len(),
            )]);
        }
        match key {
            "name" => {
                validate_string(source, value, at + key.len() + 1, key)?;
                out.name = Some(value.into());
            }
            "version" => {
                let version = value
                    .parse::<u32>()
                    .ok()
                    .filter(|v| *v > 0)
                    .ok_or_else(|| {
                        vec![diagnostic(
                            source,
                            "workflow.invalid_frontmatter",
                            "version must be a positive integer",
                            at + key.len() + 1,
                            value.len(),
                        )]
                    })?;
                out.version = Some(version);
            }
            "description" => {
                validate_string(source, value, at + key.len() + 1, key)?;
                out.description = Some(value.into());
            }
            "driPolicy" => {
                validate_string(source, value, at + key.len() + 1, key)?;
                out.dri_policy = Some(value.into());
            }
            "tags" => out.tags = parse_inline_list(source, value, at, "tags")?,
            "capabilities" => {
                out.capabilities = parse_inline_list(source, value, at, "capabilities")?
            }
            "inputs" | "outputs" | "budgets" => {
                if !value.is_empty() {
                    return Err(vec![diagnostic(
                        source,
                        "workflow.invalid_frontmatter",
                        format!("{key} must be an indented literal map"),
                        at + key.len() + 1,
                        value.len(),
                    )]);
                }
                if key == "budgets" {
                    out.budgets = Some(WorkflowBudgets::default());
                }
                active_map = Some(key);
            }
            _ => unreachable!(),
        }
    }
    if out.name.is_none() {
        return Err(vec![diagnostic(
            source,
            "workflow.missing_frontmatter_field",
            "required frontmatter field `name` is missing",
            offset,
            1,
        )]);
    }
    if out.version.is_none() {
        return Err(vec![diagnostic(
            source,
            "workflow.missing_frontmatter_field",
            "required frontmatter field `version` is missing",
            offset,
            1,
        )]);
    }
    Ok(out)
}

fn parse_budget(
    source: &str,
    out: &mut Frontmatter,
    key: &str,
    value: &str,
    at: usize,
    len: usize,
) -> CompileResult<()> {
    let parsed = value
        .parse::<u64>()
        .ok()
        .filter(|v| *v > 0)
        .ok_or_else(|| {
            vec![diagnostic(
                source,
                "workflow.invalid_frontmatter",
                format!("budget `{key}` must be a positive integer"),
                at + 2,
                len,
            )]
        })?;
    let budgets = out.budgets.as_mut().expect("active budgets map");
    let slot = match key {
        "maxTokens" => &mut budgets.max_tokens,
        "maxSpendMicros" => &mut budgets.max_spend_micros,
        "maxDurationSeconds" => &mut budgets.max_duration_seconds,
        "maxParallelism" if parsed <= 64 => {
            budgets.max_parallelism = Some(parsed as u32);
            return Ok(());
        }
        "maxParallelism" => {
            return Err(vec![diagnostic(
                source,
                "workflow.invalid_bound",
                "maxParallelism must be between 1 and 64",
                at + 2,
                len,
            )])
        }
        _ => {
            return Err(vec![diagnostic(
                source,
                "workflow.unknown_frontmatter_field",
                format!("unknown budget field `{key}`"),
                at + 2,
                key.len(),
            )])
        }
    };
    if slot.replace(parsed).is_some() {
        return Err(vec![diagnostic(
            source,
            "workflow.duplicate_frontmatter_field",
            format!("duplicate budget key `{key}`"),
            at + 2,
            key.len(),
        )]);
    }
    Ok(())
}

fn split_key_value<'a>(
    source: &str,
    line: &'a str,
    offset: usize,
) -> CompileResult<(&'a str, &'a str)> {
    let Some((key, value)) = line.split_once(':') else {
        return Err(vec![diagnostic(
            source,
            "workflow.invalid_frontmatter",
            "frontmatter entries must use `key: value` syntax",
            offset,
            line.len(),
        )]);
    };
    if key.is_empty() || key.trim() != key {
        return Err(vec![diagnostic(
            source,
            "workflow.invalid_frontmatter",
            "frontmatter keys may not be empty or padded",
            offset,
            key.len(),
        )]);
    }
    Ok((key, value.strip_prefix(' ').unwrap_or(value)))
}

fn parse_inline_list(
    source: &str,
    value: &str,
    offset: usize,
    field: &str,
) -> CompileResult<Vec<String>> {
    if !(value.starts_with('[') && value.ends_with(']')) {
        return Err(vec![diagnostic(
            source,
            "workflow.invalid_frontmatter",
            format!("{field} must be a literal inline string list"),
            offset,
            value.len().max(1),
        )]);
    }
    let inner = &value[1..value.len() - 1];
    if inner.trim().is_empty() {
        return Ok(Vec::new());
    }
    let values = inner
        .split(',')
        .map(str::trim)
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if values.len() > MAX_TAGS {
        return Err(vec![diagnostic(
            source,
            "workflow.limit_exceeded",
            format!("{field} exceeds maximum count {MAX_TAGS}"),
            offset,
            value.len(),
        )]);
    }
    for value in &values {
        validate_string(source, value, offset, field)?;
    }
    Ok(values)
}
