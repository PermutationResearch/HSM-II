//! Communication Drafting — writes emails, Slack messages, and meeting notes.
//!
//! Uses LLM-generated templates and existing connectors to produce
//! structured communications across channels.

use serde::{Deserialize, Serialize};

// ── Types ─────────────────────────────────────────────────────────────

/// Communication channel.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Channel {
    Email,
    Slack,
    Teams,
    Telegram,
    MeetingNotes,
    General,
}

/// Draft communication.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CommunicationDraft {
    pub channel: Channel,
    pub to: Vec<String>,
    pub subject: Option<String>,
    pub body: String,
    pub tone: DraftTone,
    pub context: Option<String>,
    pub action_items: Vec<String>,
    pub follow_up: Option<FollowUp>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum DraftTone {
    Professional,
    Friendly,
    Formal,
    Concise,
    Persuasive,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FollowUp {
    pub days_later: u32,
    pub reminder_message: String,
}

/// Draft generation result.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DraftResult {
    pub success: bool,
    pub draft: CommunicationDraft,
    pub message: String,
}

/// Meeting notes structure.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MeetingNotes {
    pub title: String,
    pub date: String,
    pub attendees: Vec<String>,
    pub agenda: Vec<String>,
    pub discussion: Vec<DiscussionItem>,
    pub action_items: Vec<ActionItem>,
    pub decisions: Vec<String>,
    pub next_meeting: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiscussionItem {
    pub topic: String,
    pub summary: String,
    pub outcome: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActionItem {
    pub task: String,
    pub owner: Option<String>,
    pub due_date: Option<String>,
    pub priority: ActionPriority,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ActionPriority {
    Low,
    Medium,
    High,
    Urgent,
}

// ── CommunicationDrafter ──────────────────────────────────────────────

/// Creates structured communications across channels.
pub struct CommunicationDrafter;

impl Default for CommunicationDrafter {
    fn default() -> Self {
        Self::new()
    }
}

impl CommunicationDrafter {
    pub fn new() -> Self {
        Self
    }

    /// Draft an email.
    pub fn draft_email(
        &self,
        to: Vec<String>,
        subject: &str,
        key_points: &[String],
        tone: DraftTone,
    ) -> DraftResult {
        let body = self.compose_email_body(key_points, &tone);
        DraftResult {
            success: true,
            draft: CommunicationDraft {
                channel: Channel::Email,
                to,
                subject: Some(subject.to_string()),
                body,
                tone,
                context: None,
                action_items: vec![],
                follow_up: Some(FollowUp {
                    days_later: 3,
                    reminder_message: format!("Following up on: {}", subject),
                }),
            },
            message: "Email draft created".into(),
        }
    }

    /// Draft a Slack message.
    pub fn draft_slack_message(
        &self,
        channel: &str,
        message: &str,
        thread_ts: Option<String>,
    ) -> DraftResult {
        let body = if let Some(ts) = thread_ts {
            format!("{}\n\n(thread: {})", message, ts)
        } else {
            message.to_string()
        };

        DraftResult {
            success: true,
            draft: CommunicationDraft {
                channel: Channel::Slack,
                to: vec![channel.to_string()],
                subject: None,
                body,
                tone: DraftTone::Concise,
                context: None,
                action_items: vec![],
                follow_up: None,
            },
            message: "Slack message draft created".into(),
        }
    }

    /// Generate meeting notes from structured input.
    pub fn generate_meeting_notes(
        &self,
        title: &str,
        attendees: &[String],
        agenda: &[String],
        discussion: Vec<DiscussionItem>,
        decisions: Vec<String>,
    ) -> MeetingNotes {
        let action_items = discussion
            .iter()
            .filter(|d| d.outcome.is_some())
            .map(|d| ActionItem {
                task: d.outcome.clone().unwrap_or_default(),
                owner: None,
                due_date: None,
                priority: ActionPriority::Medium,
            })
            .collect();

        MeetingNotes {
            title: title.to_string(),
            date: chrono::Utc::now().format("%Y-%m-%d %H:%M").to_string(),
            attendees: attendees.to_vec(),
            agenda: agenda.to_vec(),
            discussion,
            action_items,
            decisions,
            next_meeting: None,
        }
    }

    /// Format meeting notes as Markdown.
    pub fn meeting_notes_to_markdown(&self, notes: &MeetingNotes) -> String {
        let mut md = format!(
            "# {}\n\n**Date:** {}\n**Attendees:** {}\n\n",
            notes.title,
            notes.date,
            notes.attendees.join(", ")
        );

        md.push_str("## Agenda\n\n");
        for item in &notes.agenda {
            md.push_str(&format!("- {}\n", item));
        }

        md.push_str("\n## Discussion\n\n");
        for item in &notes.discussion {
            md.push_str(&format!("### {}\n\n{}\n", item.topic, item.summary));
            if let Some(ref outcome) = item.outcome {
                md.push_str(&format!("**Outcome:** {}\n", outcome));
            }
        }

        if !notes.decisions.is_empty() {
            md.push_str("\n## Decisions\n\n");
            for decision in &notes.decisions {
                md.push_str(&format!("- {}\n", decision));
            }
        }

        if !notes.action_items.is_empty() {
            md.push_str("\n## Action Items\n\n");
            md.push_str("| Task | Owner | Due | Priority |\n");
            md.push_str("|------|-------|-----|----------|\n");
            for item in &notes.action_items {
                md.push_str(&format!(
                    "| {} | {} | {} | {:?} |\n",
                    item.task,
                    item.owner.as_deref().unwrap_or("TBD"),
                    item.due_date.as_deref().unwrap_or("TBD"),
                    item.priority
                ));
            }
        }

        if let Some(ref next) = notes.next_meeting {
            md.push_str(&format!("\n## Next Meeting\n\n{}\n", next));
        }

        md
    }

    /// Draft a follow-up email.
    pub fn draft_follow_up(&self, original_subject: &str, days_ago: u32) -> DraftResult {
        let body = format!(
            "Hi,\n\nI wanted to follow up on \"{}\" from {} days ago.\n\n\
             Could you provide an update on the status?\n\nBest regards",
            original_subject, days_ago
        );
        DraftResult {
            success: true,
            draft: CommunicationDraft {
                channel: Channel::Email,
                to: vec![],
                subject: Some(format!("Re: {} (follow-up)", original_subject)),
                body,
                tone: DraftTone::Professional,
                context: Some(format!("Original subject: {}", original_subject)),
                action_items: vec![],
                follow_up: None,
            },
            message: "Follow-up draft created".into(),
        }
    }

    /// Draft a meeting summary for distribution.
    pub fn draft_meeting_summary(
        &self,
        notes: &MeetingNotes,
        recipients: Vec<String>,
    ) -> DraftResult {
        let body = self.meeting_notes_to_markdown(notes);
        DraftResult {
            success: true,
            draft: CommunicationDraft {
                channel: Channel::Email,
                to: recipients,
                subject: Some(format!("Meeting Notes: {}", notes.title)),
                body,
                tone: DraftTone::Professional,
                context: Some(format!("Meeting on {}", notes.date)),
                action_items: notes.action_items.iter().map(|a| a.task.clone()).collect(),
                follow_up: None,
            },
            message: "Meeting summary draft created".into(),
        }
    }

    fn compose_email_body(&self, key_points: &[String], tone: &DraftTone) -> String {
        let greeting = match tone {
            DraftTone::Formal => "Dear recipient,",
            DraftTone::Professional => "Hi,",
            DraftTone::Friendly => "Hey there!",
            DraftTone::Concise => "",
            DraftTone::Persuasive => "Hi,",
        };

        let closing = match tone {
            DraftTone::Formal => "Best regards,\n[Your Name]",
            DraftTone::Professional => "Best,\n[Your Name]",
            DraftTone::Friendly => "Cheers,\n[Your Name]",
            DraftTone::Concise => "[Your Name]",
            DraftTone::Persuasive => "Looking forward to your response.\n[Your Name]",
        };

        let mut body = String::new();
        if !greeting.is_empty() {
            body.push_str(greeting);
            body.push_str("\n\n");
        }

        for point in key_points {
            body.push_str(&format!("- {}\n", point));
        }

        body.push('\n');
        body.push_str(closing);
        body
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_email_basic() {
        let drafter = CommunicationDrafter::new();
        let result = drafter.draft_email(
            vec!["alice@example.com".into()],
            "Q1 Report",
            &["Revenue up 15%".into(), "Costs down 8%".into()],
            DraftTone::Professional,
        );
        assert!(result.success);
        assert_eq!(result.draft.to[0], "alice@example.com");
        assert!(result.draft.body.contains("Revenue up 15%"));
    }

    #[test]
    fn draft_slack_message_basic() {
        let drafter = CommunicationDrafter::new();
        let result = drafter.draft_slack_message("#general", "Deployed v2.0", None);
        assert!(result.success);
        assert!(result.draft.body.contains("Deployed v2.0"));
    }

    #[test]
    fn generate_meeting_notes_basic() {
        let drafter = CommunicationDrafter::new();
        let notes = drafter.generate_meeting_notes(
            "Sprint Review",
            &["Alice".into(), "Bob".into()],
            &["Demo features".into()],
            vec![DiscussionItem {
                topic: "Feature X".into(),
                summary: "Demoed the new feature".into(),
                outcome: Some("Ship next week".into()),
            }],
            vec!["Ship Feature X".into()],
        );
        assert_eq!(notes.attendees.len(), 2);
        assert_eq!(notes.action_items.len(), 1);
    }

    #[test]
    fn meeting_notes_to_markdown_format() {
        let drafter = CommunicationDrafter::new();
        let notes = drafter.generate_meeting_notes(
            "Standup",
            &["Team".into()],
            &["Updates".into()],
            vec![],
            vec![],
        );
        let md = drafter.meeting_notes_to_markdown(&notes);
        assert!(md.contains("# Standup"));
        assert!(md.contains("## Agenda"));
    }
}
