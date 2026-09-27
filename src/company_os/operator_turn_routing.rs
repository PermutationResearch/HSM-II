//! Operator-turn routing predicates.
//!
//! These decide whether an operator chat message dispatches a worker — a
//! multi-turn agentic loop with tools and workspace access — or is answered
//! conversationally. That is Company OS policy, so it belongs inside the
//! governed runtime rather than in a Next route handler that the admission path
//! cannot see.
//!
//! Ported from `web/company-console/app/lib/agent-chat-server.ts`. Fifteen regex
//! heuristics do not survive a hand-port on inspection alone, so the port is
//! held to byte-identical agreement with the TypeScript over a recorded corpus
//! (see the parity test below). Regenerate the fixture with
//! `node scripts/operator-routing-parity-fixture.mjs` whenever the TypeScript
//! changes; the test then fails until this module follows.
//!
//! Two JavaScript semantics are reproduced deliberately rather than
//! approximated: string length is counted in UTF-16 code units, and `\b` stays
//! ASCII-only. Rust's defaults differ on both, and both differences are
//! reachable from ordinary operator text containing accents or CJK.

use regex::Regex;
use std::sync::LazyLock;

macro_rules! pattern {
    ($name:ident, $source:expr) => {
        static $name: LazyLock<Regex> =
            LazyLock::new(|| Regex::new($source).expect("operator routing pattern compiles"));
    };
}

/// JavaScript `String.prototype.length`: UTF-16 code units, not bytes or chars.
/// `"héllo".length` is 5 in JS, `.len()` is 6 in Rust, and the predicates below
/// gate on thresholds like 120 and 260 where that gap changes the verdict.
fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

const EXT: &str = "ts|tsx|mts|cts|js|jsx|mjs|cjs|rs|go|py|toml|json|ya?ml|md|sh|html|htm|css|scss|less|sql|graphql|vue|svelte|kt|kts|java|rb|ex|exs|swift|cpp|hpp|cc|hh|c|h|zsh|fish|ps1|lock|wasm|wgsl|txt|ini|nix|bazel|bzl|gradle";

/// Path roots that make a bare token look like a repository path.
pub const QUICK_TOOL_PATH_SEGMENT_ROOTS: &str = "src|apps|web|crates|packages|lib|tests?|scripts|\\.github|docs|migrations|app|components|pages|api|server|infra|tools|skills|e2e|playwright|benchmarks|examples|contracts|proto|internal|pkg|cmd";

// ── looksLikeExecutionIntent ─────────────────────────────────────────────────

pattern!(
    EXECUTION_IMPERATIVE,
    r"^(please\s+)?(run|do|execute|fix|implement|build|search|grep|read|edit|write|analyze|check|verify|look|find|show|inspect|test|deploy|review|validate|list|create|delete|remove|refactor|debug|investigate|fetch|pull|push|diff|lint|format|compile|install|update|patch)(?-u:\b)"
);
pattern!(
    EXECUTION_TOOL_VERB,
    r"(?i)(?-u:\b)(check|verify|inspect|validate|confirm|investigate|look\s+(?:at|into|for)|find\s+(?:all|where|any|the)|show\s+(?:me|the))(?-u:\b)"
);
pattern!(
    EXECUTION_TOOL_OBJECT,
    r"(?i)(?-u:\b)(test|tests|build|error|bug|issue|file|repo|code|workspace|log|output|result|function|method|class|module|route|endpoint|migration|schema)(?-u:\b)"
);

/// Imperative action verbs, or an action verb paired with a tool-work object.
pub fn looks_like_execution_intent(text: &str) -> bool {
    let lowered = text.trim().to_lowercase();
    if lowered.is_empty() {
        return false;
    }
    if EXECUTION_IMPERATIVE.is_match(&lowered) {
        return true;
    }
    EXECUTION_TOOL_VERB.is_match(&lowered) && EXECUTION_TOOL_OBJECT.is_match(&lowered)
}

// ── looksLikeCodingToolIntentBody ────────────────────────────────────────────

pattern!(CODE_FENCE, r"```");
pattern!(INLINE_CODE_SPAN, r"`[^`\n]{4,200}`");
pattern!(
    PATH_ROOT_TOKEN,
    r"(?i)(?-u:\b)(src/|apps/|web/|crates/|packages/|lib/|tests?/|scripts/|\.github/)\S+"
);
pattern!(
    FILE_WITH_COMMON_EXT,
    r"(?i)\S+\.(ts|tsx|mts|cts|js|jsx|mjs|cjs|rs|go|py|toml|json|ya?ml|md|sh)(?-u:\b)"
);
pattern!(
    TOOLCHAIN_COMMAND,
    r"(?i)(?-u:\b)(cargo|pnpm|npm|yarn|npx|bun|git|make|cmake|pytest|jest|vitest|deno|docker|kubectl)\s+"
);
pattern!(
    MANIFEST_FILENAME,
    r"(?i)(?-u:\b)(Cargo\.toml|package\.json|pnpm-lock|Dockerfile|go\.mod)(?-u:\b)"
);
pattern!(
    FAILURE_VOCABULARY,
    r"(?i)(?-u:\b)(bug|stack\s*trace|TypeError|panic|undefined is not|failing test|test failed)(?-u:\b)"
);

/// Code fences, paths, filenames, toolchain commands, or failure vocabulary.
/// Matches against the raw text, not the trimmed copy, exactly as the source does.
pub fn looks_like_coding_tool_intent_body(text: &str) -> bool {
    if text.trim().is_empty() {
        return false;
    }
    CODE_FENCE.is_match(text)
        || INLINE_CODE_SPAN.is_match(text)
        || PATH_ROOT_TOKEN.is_match(text)
        || FILE_WITH_COMMON_EXT.is_match(text)
        || TOOLCHAIN_COMMAND.is_match(text)
        || MANIFEST_FILENAME.is_match(text)
        || FAILURE_VOCABULARY.is_match(text)
}

pub fn looks_like_coding_tool_intent(text: &str) -> bool {
    looks_like_execution_intent(text) || looks_like_coding_tool_intent_body(text)
}

// ── looksPurelyConversationalChitChat ────────────────────────────────────────

pattern!(SLASH_OR_BACKTICK, r"[/`]");
pattern!(DOTTED_SUFFIX, r"\.\w{1,6}(?-u:\b)");
pattern!(
    GREETING_ONLY,
    r"(?i)^(hi|hello|hey|thanks|thank you|thx|ok+|okay|yes|no|bye|good morning|good night)[\s!.?,]*$"
);

/// Short social replies that stay on the conversational path. The greeting has
/// to fill the whole message: "ok, please fix the bug" is not chitchat.
pub fn looks_purely_conversational_chit_chat(text: &str) -> bool {
    let trimmed = text.trim();
    if utf16_len(trimmed) > 120 {
        return false;
    }
    if SLASH_OR_BACKTICK.is_match(trimmed) {
        return false;
    }
    if DOTTED_SUFFIX.is_match(trimmed) {
        return false;
    }
    GREETING_ONLY.is_match(trimmed) || utf16_len(trimmed) <= 4
}

// ── looksLikePureAnswerRequest / normalizePureAnswerRequestPrompt ────────────

pattern!(
    ANSWER_REQUEST_WORK_OBJECT,
    r"(?i)(?-u:\b)(file|repo|repository|workspace|code|task|issue|bug|test|tests|build|command|terminal|directory|folder|project|skill|tool|endpoint|migration|schema)(?-u:\b)"
);
pattern!(
    ANSWER_REQUEST_VERB,
    r"(?i)^(please\s+)?(say|answer|reply|respond|summari[sz]e|explain|describe|tell me)(?-u:\b)"
);
pattern!(
    LEADING_GREETING,
    r"(?i)^(?:hi|hello|hey|thanks|thank you|thx|ok+|okay)[\s!.?,]*(?:\r?\n|\s+)"
);

/// Strips one leading greeting so "hi, please answer briefly" is still an
/// answer request.
pub fn normalize_pure_answer_request_prompt(text: &str) -> String {
    LEADING_GREETING.replace(text.trim(), "").trim().to_string()
}

/// A request for prose, with no work object anywhere in it.
pub fn looks_like_pure_answer_request(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || utf16_len(trimmed) > 260 {
        return false;
    }
    if SLASH_OR_BACKTICK.is_match(trimmed) {
        return false;
    }
    if looks_like_coding_tool_intent_body(trimmed) {
        return false;
    }
    let answer_text = normalize_pure_answer_request_prompt(trimmed);
    if answer_text.is_empty() {
        return false;
    }
    if ANSWER_REQUEST_WORK_OBJECT.is_match(trimmed) {
        return false;
    }
    ANSWER_REQUEST_VERB.is_match(&answer_text)
}

// ── looksLikeQuickToolIntent ─────────────────────────────────────────────────

static SEGMENT_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)(?-u:\b)(?:{QUICK_TOOL_PATH_SEGMENT_ROOTS})/\S+"
    ))
    .expect("segment path pattern compiles")
});
static DEEP_REL_FILE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"(?i)[\w.-]+(?:/[\w.-]+)+\.(?:{EXT})(?-u:\b)"))
        .expect("deep relative file pattern compiles")
});
static BACKTICK_FILEISH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        "(?i)`[^`\\n]{{1,240}}\\.(?:{EXT})(?-u:\\b)[^`\\n]{{0,40}}`"
    ))
    .expect("backtick fileish pattern compiles")
});
static FILE_WITH_EXT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"(?i)(?-u:\b)[\w./-]*[\w.-]+\.(?:{EXT})(?-u:\b)"))
        .expect("file with extension pattern compiles")
});

pattern!(REL_DOT_PATH, r"(?i)(?:^|[\s(\[{<,])\.{1,2}/[\w./-]+");
pattern!(
    WELL_KNOWN_MANIFEST,
    r"(?i)(?-u:\b)Cargo\.toml(?-u:\b)|(?-u:\b)package\.json(?-u:\b)|(?-u:\b)pnpm-lock\.yaml(?-u:\b)|(?-u:\b)Dockerfile(?-u:\b)|(?-u:\b)go\.mod(?-u:\b)|(?-u:\b)flake\.nix(?-u:\b)|(?-u:\b)(?:WORKSPACE|MODULE\.bazel)(?-u:\b)"
);
pattern!(
    BACKTICK_PATH_LIKE,
    r"(?i)`[^`\n]*(?:/|\./|\.\./)[^`\n]{1,240}`"
);
pattern!(ANY_BACKTICK_SPAN, r"`[^`\n]{2,260}`");
pattern!(
    READ_PHRASING_POLITE,
    r"(?i)(?-u:\b)(can you|could you|please)\s+(read|open|show|view|display|print|peek at|pull up|grab|load)(?-u:\b)"
);
pattern!(
    READ_PHRASING_WANT,
    r"(?i)(?-u:\b)(show me|let me see|i(?:'d)?\s+like to see|i need to see|want to see|take a look at)(?-u:\b)"
);
pattern!(
    READ_PHRASING_CONTENTS,
    r"(?i)(?-u:\b)(what'?s?\s+in|what is in|contents of|content of|look inside|open up|snippet from|paste)(?-u:\b)"
);
pattern!(
    READ_PHRASING_BARE,
    r#"(?i)(?-u:\b)(read|open|view|show)\s+['"`]?[\w./-]"#
);
pattern!(
    READ_PHRASING_HEAD_TAIL,
    r#"(?i)(?-u:\b)(head|tail)\s+['"`]?[\w./-]"#
);
pattern!(
    READ_PHRASING_GREP,
    r"(?i)(?-u:\b)(grep|rg)(?-u:\b).{0,160}(?-u:\b)in(?-u:\b)"
);
pattern!(
    EDIT_PHRASING_POLITE,
    r"(?i)(?-u:\b)(can you|could you|please)\s+(change|update|edit|modify|patch|fix|replace|rename)(?-u:\b)"
);
static EDIT_PHRASING_TARGETED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        "(?i)(?-u:\\b)(change|update|edit|modify|replace|append to|delete|remove from)\\s+.{{0,140}}(`[^`]{{2,200}}`|\\./|(?:src|web|apps|lib|tests?|app|components)/|\\S+\\.(?:{EXT})(?-u:\\b))"
    ))
    .expect("targeted edit phrasing pattern compiles")
});

/// A read or edit request that names something path-shaped. This is the
/// fast-path that answers file questions without a full worker dispatch.
pub fn looks_like_quick_tool_intent(text: &str) -> bool {
    if std::env::var("HSM_OPERATOR_CHAT_DISABLE_QUICK_TOOL").as_deref() == Ok("1") {
        return false;
    }
    let trimmed = text.trim();
    if trimmed.is_empty() || utf16_len(trimmed) > 12_000 {
        return false;
    }
    if looks_purely_conversational_chit_chat(text) {
        return false;
    }
    if CODE_FENCE.is_match(text) {
        return false;
    }
    let has_path_like = SEGMENT_PATH.is_match(trimmed)
        || REL_DOT_PATH.is_match(trimmed)
        || DEEP_REL_FILE.is_match(trimmed)
        || WELL_KNOWN_MANIFEST.is_match(trimmed)
        || BACKTICK_PATH_LIKE.is_match(trimmed)
        || BACKTICK_FILEISH.is_match(trimmed)
        || FILE_WITH_EXT.is_match(trimmed)
        || ANY_BACKTICK_SPAN.is_match(trimmed);
    if !has_path_like {
        return false;
    }
    let read_phrasing = READ_PHRASING_POLITE.is_match(trimmed)
        || READ_PHRASING_WANT.is_match(trimmed)
        || READ_PHRASING_CONTENTS.is_match(trimmed)
        || READ_PHRASING_BARE.is_match(trimmed)
        || READ_PHRASING_HEAD_TAIL.is_match(trimmed)
        || READ_PHRASING_GREP.is_match(trimmed);
    let edit_phrasing =
        EDIT_PHRASING_POLITE.is_match(trimmed) || EDIT_PHRASING_TARGETED.is_match(trimmed);
    read_phrasing || edit_phrasing
}

// ── looksLikeSkillsOrCatalogQuestion ─────────────────────────────────────────

pattern!(
    MENTIONS_SKILLS,
    r"(?i)(?-u:\b)skills?(?-u:\b)|(?-u:\b)SKILL\.md(?-u:\b)|(?-u:\b)skill_md_read(?-u:\b)|(?-u:\b)skills_list(?-u:\b)"
);
pattern!(
    SKILLS_ASKING,
    r"(?i)(?-u:\b)(what'?s?\s+in|what\s+is\s+in|tell me|show me|describe|list|contents?|catalog)(?-u:\b)"
);
pattern!(BARE_WHAT, r"(?i)(?-u:\b)what(?-u:\b)");
pattern!(
    SKILLS_CONTEXT,
    r"(?i)(?-u:\b)(integrat|added|merged|paperclip|on[- ]disk|repo)(?-u:\b)"
);
pattern!(
    POLITE_REQUEST,
    r"(?i)(?-u:\b)(can you|could you|please)(?-u:\b)"
);

pub fn looks_like_skills_or_catalog_question(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || utf16_len(trimmed) > 8000 {
        return false;
    }
    if looks_purely_conversational_chit_chat(text) {
        return false;
    }
    if !MENTIONS_SKILLS.is_match(trimmed) {
        return false;
    }
    SKILLS_ASKING.is_match(trimmed)
        || BARE_WHAT.is_match(trimmed)
        || SKILLS_CONTEXT.is_match(trimmed)
        || POLITE_REQUEST.is_match(trimmed)
}

// ── looksLikeImplicitWorkspacePointer ────────────────────────────────────────

pattern!(EXPLICIT_RUN_VERB, r"(?-u:\b)(?:run|execute|dispatch)\s+");
pattern!(
    WORKSPACE_POINTER,
    r"(?i)(?-u:\b)(?:it'?s|its)\s+in\s+(?:the\s+)?(?:files?|file|repo|repository|workspace|codebase|tree)(?-u:\b)|(?-u:\b)in\s+(?:the\s+)?(?:files?|repo|repository|workspace|codebase)\s+(?:here|already|now)(?-u:\b)|(?-u:\b)look\s+(?:in|at)\s+(?:the\s+)?(?:files?|repo|workspace)(?-u:\b)|(?-u:\b)(?:on|under)\s+dis(?:k|c)(?-u:\b)|(?-u:\b)files(?-u:\b).*(?-u:\b)company(?-u:\b)|(?-u:\b)what(?:'s|s|\s+are)\s+(?:the\s+)?files(?-u:\b).*(?-u:\b)company(?-u:\b)|(?-u:\b)what\s+files(?-u:\b).*(?-u:\b)(?:company|repo|workspace|codebase)(?-u:\b)|(?-u:\b)which\s+files(?-u:\b).*(?-u:\b)(?:company|repo|workspace)(?-u:\b)|(?-u:\b)(list|enumerate|show)\s+(?:me\s+)?(?:all\s+)?(?:the\s+)?(?:files|directories|folders)(?-u:\b).*(?-u:\b)(?:company|repo|workspace)(?-u:\b)"
);

/// "it's in the files" — the operator is pointing at the workspace without
/// naming a path.
pub fn looks_like_implicit_workspace_pointer(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || utf16_len(trimmed) > 600 {
        return false;
    }
    if looks_purely_conversational_chit_chat(text) {
        return false;
    }
    if EXPLICIT_RUN_VERB.is_match(trimmed) {
        return false;
    }
    WORKSPACE_POINTER.is_match(trimmed)
}

// ── looksLikeOperatorCollaborativePlanning ───────────────────────────────────

pattern!(
    TASK_FILING,
    r"(?i)(?-u:\b)(create a task|file a task|open a ticket|file these)(?-u:\b)"
);
pattern!(
    PLANNING_PHRASING,
    r"(?i)(?-u:\b)plan(?-u:\b).*(?-u:\b)week(?-u:\b)|(?-u:\b)weekly plan(?-u:\b)|(?-u:\b)plan with me(?-u:\b)|(?-u:\b)help me plan(?-u:\b)|(?-u:\b)anything else we can plan(?-u:\b)|(?-u:\b)what should we focus on(?-u:\b)|(?-u:\b)priorities (?:for|this) week(?-u:\b)"
);

pub fn looks_like_operator_collaborative_planning(text: &str) -> bool {
    let lowered = text.trim().to_lowercase();
    if lowered.is_empty() || utf16_len(&lowered) > 800 {
        return false;
    }
    if TASK_FILING.is_match(&lowered) {
        return false;
    }
    PLANNING_PHRASING.is_match(&lowered)
}

// ── looksLikeOperatorMetaQuestion ────────────────────────────────────────────

pattern!(
    META_QUESTION,
    r"(?i)(?-u:\b)what\s+are\s+you\s+capable(?-u:\b)|(?-u:\b)what\s+can\s+you\s+do(?-u:\b)|(?-u:\b)what\s+do\s+you\s+do(?-u:\b)|(?-u:\b)who\s+are\s+you(?-u:\b)|(?-u:\b)manage\s+(?:the\s+)?company(?-u:\b)|(?-u:\b)(can|could)\s+you\s+manage(?-u:\b)"
);
pattern!(COMPANY_OS_MENTION, r"(?i)(?-u:\b)company\s+os(?-u:\b)");

pub fn looks_like_operator_meta_question(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || utf16_len(trimmed) > 600 {
        return false;
    }
    if looks_purely_conversational_chit_chat(text) {
        return false;
    }
    if looks_like_operator_collaborative_planning(text) {
        return false;
    }
    META_QUESTION.is_match(trimmed)
        || (COMPANY_OS_MENTION.is_match(trimmed) && BARE_WHAT.is_match(trimmed))
}

// ── looksLikeCapabilityQuestion ──────────────────────────────────────────────

pattern!(
    ASKS_CAPABILITY,
    r"(?i)(?-u:\b)(can you|could you|you can|are you able to|do you have access to|are you allowed to)(?-u:\b)|(?-u:\b)do you (?:read|access|see|open|modify|edit|write)(?-u:\b)"
);
pattern!(
    MENTIONS_RESOURCES,
    r"(?i)(?-u:\b)(file|files|repo|repository|workspace|directory|folder|codebase|internal|company)(?-u:\b)"
);
pattern!(
    URGENCY_MARKER,
    r"(?i)(?-u:\b)(please|go ahead|now|right now)(?-u:\b)"
);
pattern!(
    CONCRETE_TARGET,
    r"(?i)(?-u:\b)(read|open|show|list|edit|write|update|patch)(?-u:\b).{0,140}(?-u:\b)(?:`[^`]+`|\.{1,2}/|src/|web/|app/|Cargo\.toml|package\.json)(?-u:\b)"
);

/// Asking *whether* you can, not asking you to. A concrete target flips it back
/// to execution.
pub fn looks_like_capability_question(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || utf16_len(trimmed) > 500 {
        return false;
    }
    if looks_like_operator_meta_question(text) {
        return true;
    }
    if !ASKS_CAPABILITY.is_match(trimmed) {
        return false;
    }
    if !MENTIONS_RESOURCES.is_match(trimmed) {
        return false;
    }
    let asks_concrete_execution =
        URGENCY_MARKER.is_match(trimmed) || CONCRETE_TARGET.is_match(trimmed);
    !asks_concrete_execution
}

// ── looksLikeRepoInfoQuestion ────────────────────────────────────────────────

pattern!(
    ASKS_FOR_INFO,
    r"(?i)(?-u:\b)(what(?:'s| is| are)?|which|show|list|enumerate|where)(?-u:\b)"
);
pattern!(TRAILING_QUESTION_MARK, r"\?$");
pattern!(
    MENTIONS_WORK_OBJECT,
    r"(?i)(?-u:\b)(file|files|repo|repository|workspace|codebase|directory|directories|folder|folders|tree|skill|skills)(?-u:\b)"
);
pattern!(
    IMPLIES_LOCAL_CONTEXT,
    r"(?i)(?-u:\b)(internal|company|here|in (?:the )?(?:repo|repository|workspace|project|company)|of (?:the )?company)(?-u:\b)"
);

pub fn looks_like_repo_info_question(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || utf16_len(trimmed) > 800 {
        return false;
    }
    if looks_purely_conversational_chit_chat(text) {
        return false;
    }
    if looks_like_capability_question(text) {
        return false;
    }
    if !(ASKS_FOR_INFO.is_match(trimmed) || TRAILING_QUESTION_MARK.is_match(trimmed)) {
        return false;
    }
    if !MENTIONS_WORK_OBJECT.is_match(trimmed) {
        return false;
    }
    IMPLIES_LOCAL_CONTEXT.is_match(trimmed)
}

// ── looksLikeTechnicalQuestion ───────────────────────────────────────────────

pattern!(
    QUESTION_SHAPED,
    r"(?i)^(what|how|why|where|which|when|explain|describe|tell me(?:\s+about)?|walk me through|show me how|help me understand)(?-u:\b)"
);
pattern!(
    CODE_SUBJECT,
    r"(?i)(?-u:\b)(module|function|fn|method|class|struct|trait|impl|enum|type|interface|route|endpoint|schema|config|service|handler|middleware|guard|hook|component|util|helper|macro|plugin|provider|action|evaluator|worker|agent|loop|pipeline|trace|capture|sft|hermes|skill|tool|crate|lib|src|api|auth|token|session|db|database|query|migration|test|build|compile|deploy|task|persona|note|memory|workspace|repo|codebase|execute|dispatch|routing|streaming|agentic|runtime|harness)(?-u:\b)"
);

/// Question-shaped and about something in the codebase — the worker should
/// answer from files rather than from training data.
pub fn looks_like_technical_question(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || utf16_len(trimmed) < 15 {
        return false;
    }
    if looks_purely_conversational_chit_chat(text) {
        return false;
    }
    if looks_like_capability_question(text) {
        return false;
    }
    if !(TRAILING_QUESTION_MARK.is_match(trimmed) || QUESTION_SHAPED.is_match(trimmed)) {
        return false;
    }
    CODE_SUBJECT.is_match(trimmed)
}

// ── looksLikeActionableWorkTurn ──────────────────────────────────────────────

pattern!(
    ACTION_VERB,
    r"(?i)(?-u:\b)(run|execute|fix|implement|build|debug|refactor|analy(?:s|z)e|investigate|inspect|open|read|show|list|edit|write|update|patch|create|delete|remove)(?-u:\b)"
);
pattern!(
    WORK_OBJECT,
    r"(?i)(?-u:\b)(file|files|repo|repository|workspace|code|task|issue|bug|test|tests|build|command|terminal|directory|folder|project|skill|skills|tool|tools)(?-u:\b)"
);

/// The composite verdict. Order matters: the early returns are precedence
/// rules, not shortcuts — a capability question outranks the action-verb check
/// below it, which is why "can you read files" does not dispatch a worker.
pub fn looks_like_actionable_work_turn(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    if looks_purely_conversational_chit_chat(text) {
        return false;
    }
    if looks_like_operator_meta_question(text) {
        return true;
    }
    if looks_like_operator_collaborative_planning(text) {
        return true;
    }
    if looks_like_capability_question(text) {
        return false;
    }
    if looks_like_repo_info_question(text) {
        return true;
    }
    if looks_like_coding_tool_intent(text) {
        return true;
    }
    if looks_like_quick_tool_intent(text) {
        return true;
    }
    if looks_like_skills_or_catalog_question(text) {
        return true;
    }
    if looks_like_implicit_workspace_pointer(text) {
        return true;
    }
    if looks_like_technical_question(text) {
        return true;
    }
    ACTION_VERB.is_match(trimmed) && WORK_OBJECT.is_match(trimmed)
}

// ── isReceiptOnlyNoToolReport ────────────────────────────────────────────────

pattern!(
    RECEIPT_ONLY_USE,
    r"(?-u:\b)(?:use|using)\s+only\s+(?:this\s+)?(?:new\s+authoritative\s+|exact\s+|tool\s+|ci\s+)?receipt(?-u:\b)"
);
pattern!(
    RECEIPT_ONLY_FROM,
    r"(?-u:\b)from\s+(?:this\s+)?(?:exact\s+)?(?:ci\s+)?receipt\s+only(?-u:\b)"
);
pattern!(
    NO_TOOLS_DO_NOT,
    r"(?-u:\b)do\s+not\s+(?:run|use|call)\s+(?:any\s+)?tools?(?-u:\b)"
);
pattern!(
    NO_TOOLS_WITHOUT,
    r"(?-u:\b)without\s+(?:running|using|calling)\s+(?:any\s+)?tools?(?-u:\b)"
);

/// True only when the operator explicitly constrains the turn to a supplied
/// receipt and explicitly forbids tool use. Paths and command text inside the
/// receipt are evidence to discuss, not instructions to execute. Ported from
/// `web/company-console/app/lib/receipt-only-routing.mjs`.
pub fn is_receipt_only_no_tool_report(text: &str) -> bool {
    let normalized = text.trim().to_lowercase();
    if normalized.is_empty() || !normalized.contains("receipt") {
        return false;
    }
    let receipt_only =
        RECEIPT_ONLY_USE.is_match(&normalized) || RECEIPT_ONLY_FROM.is_match(&normalized);
    let no_tools = NO_TOOLS_DO_NOT.is_match(&normalized) || NO_TOOLS_WITHOUT.is_match(&normalized);
    receipt_only && no_tools
}

// ── looksLikeCompanyEmailOperationalIntent ───────────────────────────────────

pattern!(
    EMAIL_NOUN,
    r"(?i)(?-u:\b)(email|e-mail|mail|mailbox|inbox|outlook|office\s*365|microsoft\s*365|message|thread)(?-u:\b)"
);
pattern!(
    EMAIL_ACTION,
    r"(?i)(?-u:\b)(find|search|locate|read|open|show|check|review|summari[sz]e|triage|draft|write|prepare|reply|respond|answer|send|forward|archive|delete|move|label)(?-u:\b)"
);
pattern!(
    EMAIL_CONNECTOR_SETUP,
    r"(?i)(?-u:\b)(connect|configure|set\s*up|setup|sign\s*in|log\s*in|authenticate|install|enable|integrate)(?-u:\b)"
);
pattern!(
    EMAIL_CAPABILITY_ONLY,
    r"(?i)^(?:how|what|why|can|could|does|do|is|are)(?-u:\b).{0,240}(?-u:\b)(company\s+os|email|mail|outlook)(?-u:\b)"
);
pattern!(
    EMAIL_WHAT_WHICH,
    r"(?i)(?-u:\b)(?:what|which)(?-u:\b).{0,100}(?-u:\b)(?:email|message|thread)(?-u:\b)"
);
pattern!(LEADING_TOKEN, r"^\S+\s+");

/// Operational email turns require live provider evidence, not chat-only
/// recall from training data. Ported from
/// `web/company-console/app/lib/company-email-turn-policy.mjs`.
pub fn looks_like_company_email_operational_intent(text: &str) -> bool {
    let candidate = text.trim();
    if candidate.is_empty() || !EMAIL_NOUN.is_match(candidate) {
        return false;
    }
    if EMAIL_CONNECTOR_SETUP.is_match(candidate) {
        return false;
    }
    if EMAIL_CAPABILITY_ONLY.is_match(candidate) {
        let rest = LEADING_TOKEN.replace(candidate, "");
        if !EMAIL_ACTION.is_match(&rest) {
            return false;
        }
    }
    EMAIL_ACTION.is_match(candidate) || EMAIL_WHAT_WHICH.is_match(candidate)
}

// ── Turn signals ─────────────────────────────────────────────────────────────

/// The predicate verdicts the lane cascade consumes. A pure function of the
/// operator's text — the request shape and environment only enter below.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TurnSignals {
    pub chitchat: bool,
    pub capability_only: bool,
    pub execution: bool,
    pub quick_tool: bool,
    pub actionable: bool,
    pub repo_or_tech: bool,
    pub coding: bool,
}

/// A pure-answer request suppresses every work signal: "explain recursion"
/// must not dispatch a worker just because "explain" is question-shaped. A
/// receipt-only, no-tools report is folded into the pure-answer gate (and
/// additionally suppresses `quick_tool`) so a "use only this receipt, do not
/// run tools" turn is answered from the receipt rather than dispatched.
pub fn build_turn_signals(text: &str) -> TurnSignals {
    let receipt_only_no_tool = is_receipt_only_no_tool_report(text);
    let pure_answer = receipt_only_no_tool || looks_like_pure_answer_request(text);
    let quick_tool = !receipt_only_no_tool && looks_like_quick_tool_intent(text);
    let execution =
        !pure_answer && (looks_like_execution_intent(text) || looks_like_coding_tool_intent(text));
    let actionable = !pure_answer
        && (looks_like_actionable_work_turn(text)
            || looks_like_company_email_operational_intent(text));
    let repo_or_tech = !pure_answer
        && (looks_like_repo_info_question(text)
            || looks_like_technical_question(text)
            || looks_like_operator_meta_question(text)
            || looks_like_operator_collaborative_planning(text));
    TurnSignals {
        chitchat: pure_answer || looks_purely_conversational_chit_chat(text),
        capability_only: looks_like_capability_question(text)
            && !repo_or_tech
            && !execution
            && !actionable,
        execution,
        quick_tool,
        actionable,
        repo_or_tech,
        coding: !pure_answer && looks_like_coding_tool_intent(text),
    }
}

// ── Lane cascade ─────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnLane {
    Chat,
    WorkerLite,
    WorkerFull,
}

impl TurnLane {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::WorkerLite => "worker_lite",
            Self::WorkerFull => "worker_full",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperatorIntent {
    Ask,
    Inspect,
    Execute,
}

impl OperatorIntent {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Inspect => "inspect",
            Self::Execute => "execute",
        }
    }
}

/// Request shape and configuration, passed explicitly. The TypeScript reads
/// `process.env` inside the cascade; taking the values as inputs keeps the
/// decision a pure function and lets the parity test drive every combination
/// without mutating the environment.
#[derive(Clone, Copy, Debug)]
pub struct PlanInputs<'a> {
    pub has_chat_backend: bool,
    /// Per-request override (meta-harness and forced-dispatch callers).
    pub force_worker_dispatch: bool,
    /// `HSM_OPERATOR_CHAT_WORKER_FIRST`
    pub worker_first: bool,
    /// `HSM_FORCE_OPERATOR_WORKER_DISPATCH`
    pub force_worker_dispatch_env: bool,
    pub provider: &'a str,
}

/// The routing decision for one operator turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnRoute {
    pub lane: TurnLane,
    pub reason: &'static str,
    pub operator_intent: OperatorIntent,
    /// "worker" or "conversational".
    pub stream_mode: &'static str,
    pub route_debug: String,
    pub route_worker: bool,
    pub execution_intent: bool,
    pub coding_intent: bool,
    pub quick_tool_intent: bool,
}

fn map_intent(lane: TurnLane, signals: &TurnSignals) -> OperatorIntent {
    match lane {
        TurnLane::Chat => OperatorIntent::Ask,
        TurnLane::WorkerFull => OperatorIntent::Execute,
        TurnLane::WorkerLite => {
            if signals.execution || signals.quick_tool {
                OperatorIntent::Execute
            } else {
                OperatorIntent::Inspect
            }
        }
    }
}

/// Conservative lane selection from precomputed signals. No model calls.
///
/// Branch order is the policy. Three branches in the original cascade are
/// unreachable. `actionable_coding_work` requires `signals.coding`, but
/// `coding` and the second disjunct of `execution` gate on the same
/// `looks_like_coding_tool_intent` predicate, so `coding` true always makes
/// `execution` true too, and the `signals.execution || ...` branch above
/// always matches first. `worker_first_actionable` and
/// `no_chat_backend_actionable` both require `signals.actionable`, which the
/// `repo_or_tech || actionable` branch above them consumes first. They are
/// kept here so this is a behaviour-preserving port rather than a silent
/// policy change; the test `unreachable_cascade_branches_stay_unreachable`
/// pins that reading.
pub fn plan_operator_turn(signals: &TurnSignals, inputs: PlanInputs<'_>) -> TurnRoute {
    let (lane, reason) = if inputs.force_worker_dispatch_env || inputs.force_worker_dispatch {
        (
            TurnLane::WorkerFull,
            if inputs.force_worker_dispatch {
                "request_force_worker_dispatch"
            } else {
                "forced_worker_dispatch"
            },
        )
    } else if signals.execution || (signals.quick_tool && signals.coding) {
        (
            TurnLane::WorkerFull,
            if signals.quick_tool {
                "quick_tool_execution"
            } else {
                "execution_or_coding_intent"
            },
        )
    } else if signals.actionable && signals.coding {
        (TurnLane::WorkerFull, "actionable_coding_work")
    } else if signals.repo_or_tech || signals.actionable {
        (
            TurnLane::WorkerLite,
            if signals.repo_or_tech {
                "repo_or_system_inspect"
            } else {
                "actionable_ambiguous"
            },
        )
    } else if inputs.worker_first
        && inputs.has_chat_backend
        && inputs.provider == "ollama"
        && !signals.chitchat
    {
        (TurnLane::WorkerLite, "ollama_no_chat_tools_conservative")
    } else if inputs.worker_first && signals.actionable && !signals.chitchat {
        (TurnLane::WorkerLite, "worker_first_actionable")
    } else if !inputs.has_chat_backend && signals.actionable {
        (TurnLane::WorkerLite, "no_chat_backend_actionable")
    } else if signals.capability_only && signals.chitchat {
        (TurnLane::Chat, "short_capability_or_chitchat")
    } else if signals.chitchat {
        (TurnLane::Chat, "pure_chitchat")
    } else {
        (TurnLane::WorkerLite, "non_trivial_default_worker_lite")
    };

    let on_worker = lane != TurnLane::Chat;
    let operator_intent = map_intent(lane, signals);
    TurnRoute {
        lane,
        reason,
        operator_intent,
        stream_mode: if on_worker {
            "worker"
        } else {
            "conversational"
        },
        route_debug: format!("{}:{}", lane.as_str(), reason),
        route_worker: on_worker,
        execution_intent: lane == TurnLane::WorkerFull
            || operator_intent == OperatorIntent::Execute,
        coding_intent: lane == TurnLane::WorkerFull,
        quick_tool_intent: reason.contains("quick_tool"),
    }
}

#[cfg(test)]
mod parity_tests {
    use super::*;
    use serde_json::Value;

    /// Recorded from the TypeScript definitions. Colocated with this module
    /// rather than under `tests/` so the fixture travels with the code it pins.
    const FIXTURE: &str = include_str!("operator_turn_routing_parity.json");

    fn evaluate(name: &str, text: &str) -> bool {
        match name {
            "looksLikeExecutionIntent" => looks_like_execution_intent(text),
            "looksLikeCodingToolIntentBody" => looks_like_coding_tool_intent_body(text),
            "looksLikeCodingToolIntent" => looks_like_coding_tool_intent(text),
            "looksPurelyConversationalChitChat" => looks_purely_conversational_chit_chat(text),
            "looksLikePureAnswerRequest" => looks_like_pure_answer_request(text),
            "looksLikeQuickToolIntent" => looks_like_quick_tool_intent(text),
            "looksLikeSkillsOrCatalogQuestion" => looks_like_skills_or_catalog_question(text),
            "looksLikeImplicitWorkspacePointer" => looks_like_implicit_workspace_pointer(text),
            "looksLikeOperatorCollaborativePlanning" => {
                looks_like_operator_collaborative_planning(text)
            }
            "looksLikeOperatorMetaQuestion" => looks_like_operator_meta_question(text),
            "looksLikeCapabilityQuestion" => looks_like_capability_question(text),
            "looksLikeRepoInfoQuestion" => looks_like_repo_info_question(text),
            "looksLikeTechnicalQuestion" => looks_like_technical_question(text),
            "looksLikeActionableWorkTurn" => looks_like_actionable_work_turn(text),
            "isReceiptOnlyNoToolReport" => is_receipt_only_no_tool_report(text),
            "looksLikeCompanyEmailOperationalIntent" => {
                looks_like_company_email_operational_intent(text)
            }
            other => panic!("fixture names a predicate this module does not implement: {other}"),
        }
    }

    #[test]
    fn rust_predicates_agree_with_the_typescript_they_replace() {
        let fixture: Value = serde_json::from_str(FIXTURE).expect("parity fixture parses");
        let cases = fixture["cases"].as_array().expect("fixture has cases");
        assert!(
            cases.len() >= 100,
            "parity corpus shrank to {} cases; regenerate it",
            cases.len()
        );

        let boolean_predicates: Vec<&str> = fixture["boolean_predicates"]
            .as_array()
            .expect("fixture lists boolean predicates")
            .iter()
            .map(|name| name.as_str().expect("predicate name is a string"))
            .collect();

        let mut divergences = Vec::new();
        for case in cases {
            let text = case["text"].as_str().expect("case text is a string");
            for name in &boolean_predicates {
                let expected = case["verdicts"][name]
                    .as_bool()
                    .unwrap_or_else(|| panic!("fixture missing {name} for {text:?}"));
                let actual = evaluate(name, text);
                if actual != expected {
                    divergences.push(format!(
                        "  {name}({text:?}) — TypeScript {expected}, Rust {actual}"
                    ));
                }
            }
            let expected_prompt = case["verdicts"]["normalizePureAnswerRequestPrompt"]
                .as_str()
                .expect("fixture has the normalized prompt");
            let actual_prompt = normalize_pure_answer_request_prompt(text);
            if actual_prompt != expected_prompt {
                divergences.push(format!(
                    "  normalizePureAnswerRequestPrompt({text:?}) — TypeScript {expected_prompt:?}, Rust {actual_prompt:?}"
                ));
            }
        }

        assert!(
            divergences.is_empty(),
            "{} routing divergences between Rust and the TypeScript it replaces:\n{}",
            divergences.len(),
            divergences.join("\n")
        );
    }

    /// The two places a Rust port silently diverges, pinned directly so the
    /// reason for `utf16_len` and `(?-u:\b)` survives a refactor that "cleans
    /// them up". Both inputs are in the parity corpus; these assertions say
    /// what makes them load-bearing.
    #[test]
    fn javascript_string_semantics_are_reproduced_not_approximated() {
        // JS `"🙂🙂🙂".length` is 6, so the `<= 4` chitchat clause rejects it.
        // Rust `.chars().count()` is 3, which would accept it.
        assert_eq!(utf16_len("🙂🙂🙂"), 6);
        assert_eq!("🙂🙂🙂".chars().count(), 3);
        assert!(!looks_purely_conversational_chit_chat("🙂🙂🙂"));
        assert!(looks_purely_conversational_chit_chat("🙂🙂"));

        // JS `\b` is ASCII-only: "é" is not a word character, so a boundary
        // exists after "check" and the tool verb matches. Rust's default
        // Unicode `\b` sees no boundary and would miss it.
        assert!(looks_like_execution_intent("checké the tests file"));
        assert!(Regex::new(r"(?i)\bcheck\b")
            .expect("control pattern compiles")
            .is_match("checké the tests file")
            .eq(&false));
    }

    #[test]
    fn turn_signals_and_lane_selection_agree_with_the_typescript() {
        let fixture: Value = serde_json::from_str(FIXTURE).expect("parity fixture parses");

        let signal_cases = fixture["signal_cases"]
            .as_array()
            .expect("fixture has signal cases");
        let mut divergences = Vec::new();
        for case in signal_cases {
            let text = case["text"].as_str().expect("case text is a string");
            let expected = &case["signals"];
            let actual = build_turn_signals(text);
            for (name, actual_value) in [
                ("chitchat", actual.chitchat),
                ("capabilityOnly", actual.capability_only),
                ("execution", actual.execution),
                ("quickTool", actual.quick_tool),
                ("actionable", actual.actionable),
                ("repoOrTech", actual.repo_or_tech),
                ("coding", actual.coding),
            ] {
                let expected_value = expected[name]
                    .as_bool()
                    .unwrap_or_else(|| panic!("fixture missing signal {name} for {text:?}"));
                if actual_value != expected_value {
                    divergences.push(format!(
                        "  signal {name}({text:?}) — TypeScript {expected_value}, Rust {actual_value}"
                    ));
                }
            }
        }

        let combos = fixture["plan_combos"]
            .as_array()
            .expect("fixture has plan combos");
        let texts: Vec<&str> = signal_cases
            .iter()
            .map(|case| case["text"].as_str().expect("case text is a string"))
            .collect();
        let plan_cases = fixture["plan_cases"]
            .as_array()
            .expect("fixture has plan cases");
        assert!(
            plan_cases.len() >= 500,
            "turn-plan corpus shrank to {} rows; regenerate it",
            plan_cases.len()
        );

        for case in plan_cases {
            let text = texts[case["text_index"].as_u64().expect("text index") as usize];
            let combo = &combos[case["combo_index"].as_u64().expect("combo index") as usize];
            let route = plan_operator_turn(
                &build_turn_signals(text),
                PlanInputs {
                    has_chat_backend: combo["hasChatBackend"].as_bool().expect("hasChatBackend"),
                    force_worker_dispatch: combo["forceWorkerDispatch"]
                        .as_bool()
                        .expect("forceWorkerDispatch"),
                    worker_first: combo["workerFirst"].as_str() == Some("1"),
                    force_worker_dispatch_env: combo["forceEnv"].as_str() == Some("1"),
                    provider: combo["provider"].as_str().expect("provider"),
                },
            );
            let combo_name = combo["name"].as_str().unwrap_or("?");
            for (field, expected, actual) in [
                (
                    "route_debug",
                    case["route_debug"]
                        .as_str()
                        .expect("route_debug")
                        .to_string(),
                    route.route_debug.clone(),
                ),
                (
                    "operator_intent",
                    case["operator_intent"]
                        .as_str()
                        .expect("intent")
                        .to_string(),
                    route.operator_intent.as_str().to_string(),
                ),
                (
                    "stream_mode",
                    case["stream_mode"]
                        .as_str()
                        .expect("stream_mode")
                        .to_string(),
                    route.stream_mode.to_string(),
                ),
            ] {
                if expected != actual {
                    divergences.push(format!(
                        "  {field}[{combo_name}]({text:?}) — TypeScript {expected}, Rust {actual}"
                    ));
                }
            }
            for (field, expected, actual) in [
                (
                    "route_worker",
                    case["route_worker"].as_bool(),
                    route.route_worker,
                ),
                (
                    "execution_intent",
                    case["execution_intent"].as_bool(),
                    route.execution_intent,
                ),
                (
                    "coding_intent",
                    case["coding_intent"].as_bool(),
                    route.coding_intent,
                ),
                (
                    "quick_tool_intent",
                    case["quick_tool_intent"].as_bool(),
                    route.quick_tool_intent,
                ),
            ] {
                let expected = expected.unwrap_or_else(|| panic!("fixture missing {field}"));
                if expected != actual {
                    divergences.push(format!(
                        "  {field}[{combo_name}]({text:?}) — TypeScript {expected}, Rust {actual}"
                    ));
                }
            }
        }

        assert!(
            divergences.is_empty(),
            "{} turn-plan divergences between Rust and the TypeScript it replaces:\n{}",
            divergences.len(),
            divergences.join("\n")
        );
    }

    /// Branch order makes three cascade arms dead: `execution` (which `coding`
    /// always implies, since both gate on `looks_like_coding_tool_intent`)
    /// consumes `actionable_coding_work` first, and `repo_or_tech ||
    /// actionable` consumes the other two before either can be reached.
    /// Ported as-is so behaviour is preserved, and pinned here so the next
    /// person deletes them deliberately rather than discovering it by
    /// accident.
    #[test]
    fn unreachable_cascade_branches_stay_unreachable() {
        let fixture: Value = serde_json::from_str(FIXTURE).expect("parity fixture parses");
        let reached: Vec<&str> = fixture["plan_cases"]
            .as_array()
            .expect("fixture has plan cases")
            .iter()
            .filter_map(|case| case["reason"].as_str())
            .collect();
        for dead in [
            "actionable_coding_work",
            "worker_first_actionable",
            "no_chat_backend_actionable",
        ] {
            assert!(
                !reached.contains(&dead),
                "{dead} became reachable — the cascade changed shape; re-derive the ordering"
            );
        }
        // The signals that would enter those arms do occur, so their absence is
        // ordering, not a corpus gap.
        let actionable = fixture["signal_cases"]
            .as_array()
            .expect("fixture has signal cases")
            .iter()
            .filter(|case| case["signals"]["actionable"].as_bool().unwrap_or(false))
            .count();
        assert!(actionable > 0, "no corpus case is actionable at all");
    }

    /// A corpus that exercises no branch would pass the parity test while
    /// proving nothing.
    #[test]
    fn the_parity_corpus_exercises_both_branches_of_every_predicate() {
        let fixture: Value = serde_json::from_str(FIXTURE).expect("parity fixture parses");
        let cases = fixture["cases"].as_array().expect("fixture has cases");
        for name in fixture["boolean_predicates"]
            .as_array()
            .expect("fixture lists boolean predicates")
        {
            let name = name.as_str().expect("predicate name is a string");
            let hits = cases
                .iter()
                .filter(|case| case["verdicts"][name].as_bool().unwrap_or(false))
                .count();
            assert!(hits > 0, "no corpus case makes {name} true");
            assert!(hits < cases.len(), "every corpus case makes {name} true");
        }
    }
}
