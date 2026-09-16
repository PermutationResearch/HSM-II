use std::fmt::Write;

use super::*;

pub fn format_workflow_markdown(definition: &WorkflowDefinition) -> String {
    let mut out = String::from("---\n");
    writeln!(out, "name: {}", definition.name).unwrap();
    writeln!(out, "version: {}", definition.version).unwrap();
    if let Some(value) = &definition.description {
        writeln!(out, "description: {value}").unwrap();
    }
    write_list(&mut out, "tags", &definition.tags);
    write_map(&mut out, "inputs", &definition.inputs);
    write_map(&mut out, "outputs", &definition.outputs);
    if let Some(value) = &definition.dri_policy {
        writeln!(out, "driPolicy: {value}").unwrap();
    }
    write_list(&mut out, "capabilities", &definition.capabilities);
    if let Some(value) = &definition.budgets {
        out.push_str("budgets:\n");
        budget(&mut out, "maxTokens", value.max_tokens);
        budget(&mut out, "maxSpendMicros", value.max_spend_micros);
        budget(&mut out, "maxDurationSeconds", value.max_duration_seconds);
        if let Some(number) = value.max_parallelism {
            writeln!(out, "  maxParallelism: {number}").unwrap();
        }
    }
    out.push_str("---\n\n```hsm-workflow\n");
    write_node(&mut out, &definition.root, 0);
    out.push_str("```\n");
    out
}

fn write_list(out: &mut String, name: &str, values: &[String]) {
    if !values.is_empty() {
        writeln!(out, "{name}: [{}]", values.join(", ")).unwrap();
    }
}

fn write_map(out: &mut String, name: &str, values: &BTreeMap<String, String>) {
    if values.is_empty() {
        return;
    }
    writeln!(out, "{name}:").unwrap();
    for (key, value) in values {
        writeln!(out, "  {key}: {value}").unwrap();
    }
}

fn budget(out: &mut String, name: &str, value: Option<u64>) {
    if let Some(value) = value {
        writeln!(out, "  {name}: {value}").unwrap();
    }
}

fn attr(out: &mut String, name: &str, value: &str) {
    write!(out, " {name}=\"{value}\"").unwrap();
}

fn identity(out: &mut String, id: &str, label: Option<&String>) {
    attr(out, "id", id);
    if let Some(label) = label {
        attr(out, "label", label);
    }
}

fn policy(out: &mut String, value: &NodeExecutionPolicy) {
    for (name, item) in [
        ("profile", &value.profile),
        ("output", &value.output),
        ("when", &value.when),
    ] {
        if let Some(item) = item {
            attr(out, name, item);
        }
    }
    policy_list(out, "capabilities", &value.capabilities);
    policy_list(out, "tools", &value.tools);
    for (name, item) in [("sandbox", &value.sandbox), ("egress", &value.egress)] {
        if let Some(item) = item {
            attr(out, name, item);
        }
    }
    if let Some(value) = value.context_budget_tokens {
        attr(out, "contextBudgetTokens", &value.to_string());
    }
    if let Some(value) = value.token_budget {
        attr(out, "tokenBudget", &value.to_string());
    }
    policy_list(out, "adapterClasses", &value.adapter_classes);
    if let Some(value) = &value.fallback {
        attr(out, "fallback", value);
    }
    if let Some(value) = &value.handbook_knowledge {
        attr(out, "handbookKnowledge", value);
    }
}

fn policy_list(out: &mut String, name: &str, values: &[String]) {
    if !values.is_empty() {
        attr(out, name, &values.join(","));
    }
}

fn write_node(out: &mut String, node: &WorkflowNode, depth: usize) {
    let indent = "  ".repeat(depth);
    out.push_str(&indent);
    match node {
        WorkflowNode::Sequence(node) => {
            out.push_str("<Sequence");
            identity(out, &node.id, node.label.as_ref());
            out.push_str(">\n");
            children(out, &node.children, depth);
            out.push_str(&indent);
            out.push_str("</Sequence>\n");
        }
        WorkflowNode::Task(node) => {
            out.push_str("<Task");
            identity(out, &node.id, node.label.as_ref());
            policy(out, &node.execution_policy);
            out.push_str(" />\n");
        }
        WorkflowNode::Parallel(node) => {
            out.push_str("<Parallel");
            identity(out, &node.id, node.label.as_ref());
            attr(out, "maxConcurrency", &node.max_concurrency.to_string());
            out.push_str(">\n");
            children(out, &node.children, depth);
            out.push_str(&indent);
            out.push_str("</Parallel>\n");
        }
        WorkflowNode::Loop(node) => {
            out.push_str("<Loop");
            identity(out, &node.id, node.label.as_ref());
            attr(out, "maxIterations", &node.max_iterations.to_string());
            attr(out, "until", node.until.as_str());
            out.push_str(">\n");
            children(out, &node.children, depth);
            out.push_str(&indent);
            out.push_str("</Loop>\n");
        }
        WorkflowNode::Approval(node) => {
            out.push_str("<Approval");
            identity(out, &node.id, node.label.as_ref());
            attr(out, "authority", &node.authority);
            if let Some(value) = &node.when {
                attr(out, "when", value.as_str());
            }
            out.push_str(" />\n");
        }
        WorkflowNode::Review(node) => {
            out.push_str("<Review");
            identity(out, &node.id, node.label.as_ref());
            policy(out, &node.execution_policy);
            attr(out, "independent", "true");
            out.push_str(" />\n");
        }
        WorkflowNode::Wait(node) => {
            out.push_str("<Wait");
            identity(out, &node.id, node.label.as_ref());
            attr(out, "predicate", node.predicate.as_str());
            out.push_str(" />\n");
        }
    }
}

fn children(out: &mut String, values: &[WorkflowNode], depth: usize) {
    for child in values {
        write_node(out, child, depth + 1);
    }
}
