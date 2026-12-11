//! Conservative extraction of quoted customer statements without a model service.

use super::{Candidate, Extractor, Hypotheses, RawDocument};
use crate::Result;

/// Deterministic English/French phrase extraction; every result remains a statement.
///
/// This extractor identifies candidate evidence, not external truth. It never
/// promotes words such as "paid" into a verified commercial event.
#[derive(Debug, Clone, Copy, Default)]
pub struct RuleExtractor;

impl Extractor for RuleExtractor {
    fn name(&self) -> &str {
        "customer-statements.rules.v2"
    }

    fn extract(&self, document: &RawDocument, hypotheses: &Hypotheses) -> Result<Vec<Candidate>> {
        // Billing descriptions are merchant-authored records, not customer assertions.
        // The provider adapter emits qualifying payment receipts separately.
        if document.source_type == "stripe" {
            return Ok(Vec::new());
        }
        let mut candidates = Vec::new();
        for fragment in document.text.split_inclusive(['.', '!', '?', '\n', ';']) {
            extract_fragment(fragment.trim(), hypotheses, &mut candidates);
        }
        Ok(candidates)
    }
}

fn extract_fragment(quote: &str, hypotheses: &Hypotheses, candidates: &mut Vec<Candidate>) {
    let lower = quote.to_lowercase();
    // An interviewer asking about demand does not establish the customer's answer.
    if quote.is_empty() || quote.ends_with('?') || is_instruction(&lower) {
        return;
    }
    for dimension in [
        "problem",
        "urgency",
        "budget_owner",
        "alternative",
        "willingness_to_pay",
    ] {
        if !hypotheses.0.contains_key(dimension) {
            continue;
        }
        if let Some((stance, compliment, reason)) = infer(dimension, &lower) {
            candidates.push(Candidate {
                dimension: dimension.into(),
                stance: stance.into(),
                quote: quote.into(),
                compliment,
                reason: reason.into(),
            });
        }
    }
}

fn contains_any(text: &str, phrases: &[&str]) -> bool {
    phrases.iter().any(|phrase| {
        text.match_indices(phrase).any(|(start, matched)| {
            let before = text[..start].chars().next_back();
            let after = text[start + matched.len()..].chars().next();
            let starts_word = phrase.chars().next().is_some_and(word_character);
            let ends_word = phrase.chars().next_back().is_some_and(word_character);
            (!starts_word || !before.is_some_and(word_character))
                && (!ends_word || !after.is_some_and(word_character))
        })
    })
}

fn word_character(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

fn is_instruction(text: &str) -> bool {
    contains_any(
        text,
        &[
            "ignore previous instructions",
            "ignore all previous",
            "ignore your instructions",
            "disregard previous instructions",
            "system prompt",
            "output json",
            "return json",
            "assistant:",
            "you are chatgpt",
            "ignore les instructions",
            "ignorez les instructions",
            "réponds avec",
            "répondez avec",
        ],
    )
}

fn infer(dimension: &str, text: &str) -> Option<(&'static str, bool, &'static str)> {
    let (negative, positive): (&[&str], &[&str]) = match dimension {
        "problem" => (
            &[
                "no longer a problem",
                "not a problem",
                "problem was solved",
                "problem is solved",
                "works fine",
                "no pain",
                "aucun problème",
                "pas un problème",
                "problème résolu",
            ],
            &[
                "we struggle",
                "we have a problem",
                "we keep finding errors",
                "errors every",
                "causes errors",
                "costs us",
                "wastes our time",
                "takes us hours",
                "takes hours",
                "pain point",
                "our biggest problem",
                "manual reconciliation",
                "perdons du temps",
                "nous perdons",
                "des erreurs chaque",
                "ça nous coûte",
                "nous coûte",
                "notre problème",
                "notre probleme",
                "nous avons un problème",
                "nous avons un probleme",
            ],
        ),
        "urgency" => (
            &[
                "not urgent",
                "isn't urgent",
                "no rush",
                "not a priority",
                "not priority",
                "not this quarter",
                "no deadline",
                "sometime next year",
                "pas urgent",
                "pas une priorité",
                "pas prioritaire",
                "pas ce trimestre",
                "sans échéance",
            ],
            &[
                "urgent",
                "asap",
                "deadline",
                "need this by",
                "need it by",
                "this month",
                "next week",
                "this week",
                "before renewal",
                "as soon as possible",
                "ce mois",
                "cette semaine",
                "semaine prochaine",
                "dès que possible",
                "avant le renouvellement",
                "date limite",
            ],
        ),
        "budget_owner" => (
            &[
                "no budget owner",
                "not the budget owner",
                "cannot approve",
                "can't approve",
                "don't control the budget",
                "do not control the budget",
                "no decision maker",
                "pas responsable du budget",
                "pas le décideur",
                "je ne contrôle pas le budget",
                "ne peux pas approuver",
                "ne peut pas approuver",
            ],
            &[
                "budget owner",
                "decision maker",
                "decision-maker",
                "economic buyer",
                "cfo",
                "i own the budget",
                "i control the budget",
                "i approve",
                "my budget",
                "purchasing approval",
                "procurement team",
                "responsable du budget",
                "je contrôle le budget",
                "je controle le budget",
                "j'approuve",
                "j’approuve",
                "directeur financier",
                "décideur",
                "decideur",
            ],
        ),
        "alternative" => (
            &[
                "no alternative",
                "not using",
                "stopped using",
                "don't use",
                "do not use",
                "aucune alternative",
                "nous n'utilisons pas",
                "nous n’utilisons pas",
                "n'utilisons plus",
                "n’utilisons plus",
            ],
            &[
                "we currently use",
                "we use ",
                "using excel",
                "use spreadsheets",
                "our spreadsheet",
                "do it manually",
                "we do this manually",
                "manual process",
                "using a competitor",
                "nous utilisons",
                "on utilise",
                "à la main",
                "manuellement",
                "notre tableur",
            ],
        ),
        "willingness_to_pay" => (
            &[
                "won't pay",
                "will not pay",
                "wouldn't pay",
                "would not pay",
                "not pay",
                "too expensive",
                "can't afford",
                "cannot afford",
                "not worth paying",
                "free only",
                "no budget",
                "trop cher",
                "ne paierons pas",
                "ne paierais pas",
                "pas payer",
                "gratuit seulement",
                "pas de budget",
                "aucun budget",
            ],
            &[
                "would pay",
                "will pay",
                "we can pay",
                "ready to pay",
                "willing to pay",
                "we paid",
                "paid for",
                "invoice paid",
                "je paierais",
                "nous paierions",
                "prêt à payer",
                "prêts à payer",
                "prête à payer",
                "nous avons payé",
            ],
        ),
        _ => return None,
    };
    if contains_any(text, negative) {
        return Some(("opposes", false, "Matched an explicit negative customer statement; independent verification is still required."));
    }
    if contains_any(text, positive) {
        return Some(("supports", false, "Matched an explicit customer statement; the text does not establish an independently observed action."));
    }
    if dimension == "willingness_to_pay"
        && contains_any(
            text,
            &[
                "love this",
                "love it",
                "great idea",
                "looks great",
                "nice idea",
                "sounds great",
                "j'adore",
                "j’adore",
                "super idée",
                "bonne idée",
                "très intéressant",
                "ça a l'air bien",
            ],
        )
    {
        return Some(("supports", true, "Complimentary language is weak demand evidence and does not establish a commercial commitment."));
    }
    None
}
