//! Who answers a Zeron group turn.
//!
//! Rule (mention a bot, that bot answers):
//!
//! 1. A message that `@mentions` one or more of the room's agents goes only to
//!    those agents.
//! 2. Otherwise a room with exactly one agent sends it to that agent.
//! 3. Otherwise every agent in the room gets it (the original behavior).
//!
//! A mention is `@` at the start of the text or after whitespace, followed by
//! letters, digits and `-`. It matches an agent when it normalizes to the
//! agent's handle, which is exactly what the Zeron `@` picker inserts
//! (`crates/ui/src/company/agent_groups.rs::agent_handle`): the roster name
//! lowercased, every run of characters other than letters and digits collapsed
//! to one `-`, leading and trailing `-` dropped. "Vera Lin" is `@vera-lin`.
//! Matching is case-insensitive. An `@handle` that names no room member is
//! ignored, an email address (`a@b.com`) is not a mention, and a repeated
//! mention selects its agent once.
//!
//! Std-only on purpose, so its tests run without the root crate:
//! `rustc --edition 2021 --test src/company_os/agent_channel/group_mentions.rs`.

/// How a group turn chose its recipients.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GroupRouting {
    /// The message mentioned at least one room member.
    Mentioned,
    /// No member was mentioned and the room has one agent.
    SingleMember,
    /// No member was mentioned; every agent in the room answers.
    AllMembers,
}

impl GroupRouting {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Mentioned => "mentioned",
            Self::SingleMember => "single_member",
            Self::AllMembers => "all_members",
        }
    }
}

/// An agent's handle without the leading `@`. Mirrors Zeron's `agent_handle`
/// byte for byte (that function prefixes `@`).
pub(crate) fn agent_handle(name: &str) -> String {
    let mut handle = String::new();
    for c in name.trim().chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            handle.push(c);
        } else if !handle.is_empty() && !handle.ends_with('-') {
            handle.push('-');
        }
    }
    handle.trim_end_matches('-').to_owned()
}

/// Normalized handles of every `@mention` in `text`, in order, repeats kept.
pub(crate) fn mentioned_handles(text: &str) -> Vec<String> {
    let mut handles = Vec::new();
    let mut previous: Option<char> = None;
    let mut chars = text.char_indices();
    while let Some((at, c)) = chars.next() {
        let starts_token = previous.map_or(true, char::is_whitespace);
        previous = Some(c);
        if c != '@' || !starts_token {
            continue;
        }
        let rest = &text[at + c.len_utf8()..];
        let token: String = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '-')
            .collect();
        let handle = agent_handle(&token);
        if !handle.is_empty() {
            handles.push(handle);
        }
    }
    handles
}

/// Indices into `member_names` (room order) of the agents that answer `text`.
/// Never empty when `member_names` is not empty.
pub(crate) fn select_group_recipients(
    member_names: &[&str],
    text: &str,
) -> (GroupRouting, Vec<usize>) {
    let mentions = mentioned_handles(text);
    let mentioned: Vec<usize> = member_names
        .iter()
        .enumerate()
        .filter(|(_, name)| {
            let handle = agent_handle(name);
            !handle.is_empty() && mentions.iter().any(|mention| *mention == handle)
        })
        .map(|(index, _)| index)
        .collect();
    if !mentioned.is_empty() {
        return (GroupRouting::Mentioned, mentioned);
    }
    match member_names.len() {
        1 => (GroupRouting::SingleMember, vec![0]),
        n => (GroupRouting::AllMembers, (0..n).collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: [&str; 3] = ["Vera Lin", "Builder", "Rin"];

    #[test]
    fn handles_match_the_zeron_picker() {
        // Zeron: `@` + these. Spaces and punctuation collapse to one `-`.
        assert_eq!(agent_handle("Vera Lin"), "vera-lin");
        assert_eq!(agent_handle("  Ops — Night  Shift! "), "ops-night-shift");
        assert_eq!(agent_handle("Rin"), "rin");
        assert_eq!(agent_handle("***"), "");
        assert_eq!(agent_handle("Élodie"), "élodie");
        // Zeron's own `handles_are_lowercase_slugs` cases.
        assert_eq!(agent_handle("CEO of RPL.gg"), "ceo-of-rpl-gg");
        assert_eq!(agent_handle("  Hermes "), "hermes");
        assert_eq!(agent_handle("--x--"), "x");
    }

    #[test]
    fn mentioning_one_of_three_routes_to_that_one() {
        assert_eq!(
            select_group_recipients(&ROOM, "@builder can you ship it?"),
            (GroupRouting::Mentioned, vec![1])
        );
    }

    #[test]
    fn mentioning_two_routes_to_both_in_room_order() {
        assert_eq!(
            select_group_recipients(&ROOM, "@rin and @vera-lin, compare notes"),
            (GroupRouting::Mentioned, vec![0, 2])
        );
    }

    #[test]
    fn no_mention_in_a_one_agent_room_goes_to_that_agent() {
        assert_eq!(
            select_group_recipients(&["Rin"], "hello"),
            (GroupRouting::SingleMember, vec![0])
        );
    }

    #[test]
    fn no_mention_in_a_multi_agent_room_goes_to_everyone() {
        assert_eq!(
            select_group_recipients(&ROOM, "status update, everyone?"),
            (GroupRouting::AllMembers, vec![0, 1, 2])
        );
    }

    #[test]
    fn an_unknown_handle_is_ignored() {
        assert_eq!(
            select_group_recipients(&ROOM, "@nobody please help"),
            (GroupRouting::AllMembers, vec![0, 1, 2])
        );
        assert_eq!(
            select_group_recipients(&ROOM, "@nobody and @rin"),
            (GroupRouting::Mentioned, vec![2])
        );
    }

    #[test]
    fn mentions_are_case_insensitive() {
        assert_eq!(
            select_group_recipients(&ROOM, "@VERA-Lin hi"),
            (GroupRouting::Mentioned, vec![0])
        );
    }

    #[test]
    fn a_name_with_spaces_is_mentioned_by_its_picker_handle() {
        // The picker inserts `@vera-lin `; trailing punctuation ends the token.
        assert_eq!(
            select_group_recipients(&ROOM, "thanks @vera-lin."),
            (GroupRouting::Mentioned, vec![0])
        );
        // The first word alone names nobody.
        assert_eq!(
            select_group_recipients(&ROOM, "@vera lin?"),
            (GroupRouting::AllMembers, vec![0, 1, 2])
        );
    }

    #[test]
    fn a_repeated_mention_selects_its_agent_once() {
        assert_eq!(
            select_group_recipients(&ROOM, "@rin @rin @RIN"),
            (GroupRouting::Mentioned, vec![2])
        );
    }

    #[test]
    fn an_email_address_is_not_a_mention() {
        assert!(mentioned_handles("write to rin@b.com").is_empty());
        assert_eq!(
            select_group_recipients(&ROOM, "mail a@b.com or rin@rin.io"),
            (GroupRouting::AllMembers, vec![0, 1, 2])
        );
    }

    #[test]
    fn mention_tokens_follow_whitespace_or_start() {
        assert_eq!(
            mentioned_handles("@rin\n@builder\t@Vera-Lin!"),
            vec!["rin", "builder", "vera-lin"]
        );
        assert!(mentioned_handles("@ rin").is_empty());
        assert!(mentioned_handles("(@rin)").is_empty());
    }
}
