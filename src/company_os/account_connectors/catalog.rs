//! First-party account identities and the reviewed, read-only provider tools.
//! OAuth, discovery, and execution use these same descriptors.

use serde_json::{json, Value};

#[derive(Clone, Copy)]
pub(crate) struct AccountConnector {
    pub key: &'static str,
    pub account_provider: &'static str,
    pub provider: &'static str,
    pub label: &'static str,
    pub display_name: &'static str,
    pub category: &'static str,
    pub scopes: &'static [&'static str],
    pub base_url: &'static str,
    pub notes: &'static str,
}

pub(crate) const CONNECTORS: &[AccountConnector] = &[
    AccountConnector {
        key: "microsoft_365_mail",
        account_provider: "microsoft_graph",
        provider: "microsoft",
        label: "Microsoft",
        display_name: "Outlook",
        category: "email",
        scopes: &["User.Read", "Mail.Read"],
        base_url: "https://graph.microsoft.com/v1.0",
        notes: "Find messages and read your Outlook mailbox with your agents.",
    },
    AccountConnector {
        key: "gmail_business",
        account_provider: "gmail",
        provider: "google",
        label: "Google",
        display_name: "Gmail",
        category: "email",
        scopes: &["https://www.googleapis.com/auth/gmail.readonly"],
        base_url: "https://gmail.googleapis.com/gmail/v1",
        notes: "Search and read Gmail messages with your agents.",
    },
    AccountConnector {
        key: "google_drive",
        account_provider: "google_drive",
        provider: "google",
        label: "Google",
        display_name: "Google Drive",
        category: "storage",
        scopes: &["https://www.googleapis.com/auth/drive.readonly"],
        base_url: "https://www.googleapis.com/drive/v3",
        notes: "Find files and read exported documents from Google Drive.",
    },
    AccountConnector {
        key: "google_calendar",
        account_provider: "google_calendar",
        provider: "google",
        label: "Google",
        display_name: "Google Calendar",
        category: "productivity",
        scopes: &["https://www.googleapis.com/auth/calendar.readonly"],
        base_url: "https://www.googleapis.com/calendar/v3",
        notes: "Look up calendars, upcoming events, and meeting details.",
    },
    AccountConnector {
        key: "google_sheets",
        account_provider: "google_sheets",
        provider: "google",
        label: "Google",
        display_name: "Google Sheets",
        category: "productivity",
        scopes: &["https://www.googleapis.com/auth/spreadsheets.readonly"],
        base_url: "https://sheets.googleapis.com/v4",
        notes: "Read spreadsheet data for reports and analysis.",
    },
    AccountConnector {
        key: "google_docs",
        account_provider: "google_docs",
        provider: "google",
        label: "Google",
        display_name: "Google Docs",
        category: "productivity",
        scopes: &["https://www.googleapis.com/auth/documents.readonly"],
        base_url: "https://docs.googleapis.com/v1",
        notes: "Read Google documents as context for your work.",
    },
    AccountConnector {
        key: "google_slides",
        account_provider: "google_slides",
        provider: "google",
        label: "Google",
        display_name: "Google Slides",
        category: "productivity",
        scopes: &["https://www.googleapis.com/auth/presentations.readonly"],
        base_url: "https://slides.googleapis.com/v1",
        notes: "Read presentations and their slide content.",
    },
    AccountConnector {
        key: "google_analytics",
        account_provider: "google_analytics",
        provider: "google",
        label: "Google",
        display_name: "Google Analytics",
        category: "growth",
        scopes: &["https://www.googleapis.com/auth/analytics.readonly"],
        base_url: "https://analyticsadmin.googleapis.com/v1beta",
        notes: "Look up your Analytics accounts and properties.",
    },
    AccountConnector {
        key: "youtube",
        account_provider: "youtube",
        provider: "google",
        label: "Google",
        display_name: "YouTube",
        category: "video",
        scopes: &["https://www.googleapis.com/auth/youtube.readonly"],
        base_url: "https://www.googleapis.com/youtube/v3",
        notes: "Look up channel and video information.",
    },
    // Ads also requires a separately approved developer token and an Executor
    // integration. OAuth alone must not label this account ready for tools.
    AccountConnector {
        key: "google_ads",
        account_provider: "google_ads",
        provider: "google",
        label: "Google",
        display_name: "Google Ads",
        category: "growth",
        scopes: &["https://www.googleapis.com/auth/adwords"],
        base_url: "https://googleads.googleapis.com",
        notes: "Google Ads requires a configured Ads integration in addition to sign-in.",
    },
    AccountConnector {
        key: "github",
        account_provider: "github",
        provider: "github",
        label: "GitHub",
        display_name: "GitHub",
        category: "dev",
        scopes: &["read:user"],
        base_url: "https://api.github.com",
        notes: "Read your GitHub profile and public repositories.",
    },
    AccountConnector {
        key: "slack",
        account_provider: "slack",
        provider: "slack",
        label: "Slack",
        display_name: "Slack",
        category: "comms",
        scopes: &["channels:read", "channels:history"],
        base_url: "https://slack.com/api",
        notes: "Read public channels shared with the Company OS Slack app.",
    },
    AccountConnector {
        key: "notion",
        account_provider: "notion",
        provider: "notion",
        label: "Notion",
        display_name: "Notion",
        category: "knowledge",
        scopes: &[],
        base_url: "https://api.notion.com/v1",
        notes: "Read the Notion pages you share with Company OS.",
    },
    AccountConnector {
        key: "stripe",
        account_provider: "stripe",
        provider: "stripe",
        label: "Stripe",
        display_name: "Stripe",
        category: "finance",
        scopes: &["read_only"],
        base_url: "https://api.stripe.com/v1",
        notes: "Read balances and payment records through Stripe Connect.",
    },
];

pub(crate) fn connector(key: &str) -> Option<AccountConnector> {
    CONNECTORS.iter().find(|item| item.key == key).copied()
}

pub(crate) fn account_label(spec: AccountConnector, data: &Value) -> Option<&str> {
    let valid = |value: &&str| {
        !value.trim().is_empty() && value.len() <= 512 && !value.chars().any(char::is_control)
    };
    if spec.provider == "google" {
        data.get("email")
            .and_then(Value::as_str)
            .filter(valid)
            .filter(|_| data.get("email_verified").and_then(Value::as_bool) == Some(true))
    } else {
        data.get("mail")
            .and_then(Value::as_str)
            .filter(valid)
            .or_else(|| {
                data.get("userPrincipalName")
                    .and_then(Value::as_str)
                    .filter(valid)
            })
    }
}

pub(crate) fn catalog_templates() -> Vec<Value> {
    CONNECTORS.iter().map(|spec| json!({
        "key": spec.key, "label": spec.display_name, "category": spec.category,
        "provider_key": spec.account_provider, "auth_mode": "oauth2",
        "native_runtime": if tools(*spec).is_empty() { "executor_mcp" } else { "openapi_http" },
        "notes": spec.notes, "builtin": true, "scope": "platform",
        "trigger_kinds": ["manual"], "endpoint_url": null,
        "account_connector": true, "native_tool_count": tools(*spec).len(),
        "connection_mode":"oauth", "connect_label":"Connect",
    })).collect()
}

/// Merge the reviewed app catalog with effective registry rows. Rows include
/// disabled overrides so an absent/disabled app is never silently resurrected.
pub(crate) fn merge_catalog(mut registry: Vec<Value>) -> Vec<Value> {
    for app in catalog_templates() {
        if let Some(row) = registry.iter_mut().find(|row| row["key"] == app["key"]) {
            // Only augment the original platform descriptor. Company overrides
            // retain their identity, status, and runtime.
            if row["builtin"] == true
                && row["scope"] == "platform"
                && row["provider_key"] == app["provider_key"]
                && row["auth_mode"] == "oauth2"
            {
                for key in [
                    "label",
                    "notes",
                    "native_runtime",
                    "account_connector",
                    "native_tool_count",
                ] {
                    row[key] = app[key].clone();
                }
            }
        } else {
            registry.push(app);
        }
    }
    registry.retain(|row| {
        row.get("status")
            .and_then(Value::as_str)
            .is_none_or(|status| status == "available")
    });
    registry
}

pub(crate) struct AccountTool {
    pub key: &'static str,
    pub title: &'static str,
    pub path: &'static str,
    pub path_params: &'static [&'static str],
    pub query: Value,
    pub required_query: &'static [&'static str],
}

fn tool(
    key: &'static str,
    title: &'static str,
    path: &'static str,
    path_params: &'static [&'static str],
    query: Value,
    required_query: &'static [&'static str],
) -> AccountTool {
    AccountTool {
        key,
        title,
        path,
        path_params,
        query,
        required_query,
    }
}

pub(crate) fn tools(spec: AccountConnector) -> Vec<AccountTool> {
    let text = json!({"type":"string"});
    match spec.key {
        "microsoft_365_mail" => vec![
            tool(
                "outlook_list_messages",
                "Search Outlook messages",
                "/me/messages",
                &[],
                json!({
                    "$top":{"type":"integer","minimum":1,"maximum":100},
                    "$search":{"type":"string","description":"Microsoft Graph mail search, for example \"subject:invoice\"."},
                    "$filter":text, "$select":text, "$orderby":text, "$skip":{"type":"integer","minimum":0}
                }),
                &[],
            ),
            tool(
                "outlook_get_message",
                "Read an Outlook message",
                "/me/messages/{message_id}",
                &["message_id"],
                json!({"$select":text}),
                &[],
            ),
        ],
        "gmail_business" => vec![
            tool(
                "gmail_list_messages",
                "Search Gmail messages",
                "/users/me/messages",
                &[],
                json!({"q":{"type":"string","description":"Gmail search, for example from:billing@example.com newer_than:7d."},"maxResults":{"type":"integer","minimum":1,"maximum":100},"pageToken":text}),
                &[],
            ),
            tool(
                "gmail_get_message",
                "Read a Gmail message",
                "/users/me/messages/{message_id}",
                &["message_id"],
                json!({"format":{"type":"string","enum":["full","metadata","minimal"]}}),
                &[],
            ),
        ],
        "google_drive" => vec![
            tool(
                "drive_list_files",
                "Search Google Drive files",
                "/files",
                &[],
                json!({"q":text,"fields":text,"pageSize":{"type":"integer","minimum":1,"maximum":100},"pageToken":text}),
                &[],
            ),
            tool(
                "drive_get_file",
                "Read Google Drive file details",
                "/files/{file_id}",
                &["file_id"],
                json!({"fields":text}),
                &[],
            ),
            tool(
                "drive_export_file",
                "Read a Google Drive document export",
                "/files/{file_id}/export",
                &["file_id"],
                json!({"mimeType":{"type":"string","enum":["text/plain","text/csv","text/html","application/json"]}}),
                &["mimeType"],
            ),
        ],
        "google_calendar" => vec![
            tool(
                "calendar_list_calendars",
                "List Google calendars",
                "/users/me/calendarList",
                &[],
                json!({"pageToken":text}),
                &[],
            ),
            tool(
                "calendar_list_events",
                "Read Google Calendar events",
                "/calendars/{calendar_id}/events",
                &["calendar_id"],
                json!({"timeMin":text,"timeMax":text,"q":text,"singleEvents":{"type":"boolean"},"maxResults":{"type":"integer","minimum":1,"maximum":100},"pageToken":text}),
                &[],
            ),
        ],
        "google_sheets" => vec![
            tool(
                "sheets_get_spreadsheet",
                "Read spreadsheet details",
                "/spreadsheets/{spreadsheet_id}",
                &["spreadsheet_id"],
                json!({"fields":text}),
                &[],
            ),
            tool(
                "sheets_get_values",
                "Read spreadsheet cells",
                "/spreadsheets/{spreadsheet_id}/values/{range}",
                &["spreadsheet_id", "range"],
                json!({}),
                &[],
            ),
        ],
        "google_docs" => vec![tool(
            "docs_get_document",
            "Read a Google document",
            "/documents/{document_id}",
            &["document_id"],
            json!({}),
            &[],
        )],
        "google_slides" => vec![tool(
            "slides_get_presentation",
            "Read a Google presentation",
            "/presentations/{presentation_id}",
            &["presentation_id"],
            json!({}),
            &[],
        )],
        "google_analytics" => vec![tool(
            "analytics_list_accounts",
            "List Analytics accounts and properties",
            "/accountSummaries",
            &[],
            json!({"pageToken":text}),
            &[],
        )],
        "youtube" => vec![
            tool(
                "youtube_list_channels",
                "Read YouTube channel details",
                "/channels",
                &[],
                json!({"part":text,"id":text,"mine":{"type":"boolean"},"forHandle":text,"maxResults":{"type":"integer","minimum":1,"maximum":50},"pageToken":text}),
                &["part"],
            ),
            tool(
                "youtube_list_videos",
                "Read YouTube video details",
                "/videos",
                &[],
                json!({"part":text,"id":text,"maxResults":{"type":"integer","minimum":1,"maximum":50},"pageToken":text}),
                &["part", "id"],
            ),
        ],
        "github" => vec![
            tool(
                "github_list_repositories",
                "List public GitHub repositories",
                "/user/repos",
                &[],
                json!({"visibility":{"type":"string","enum":["public"]},"per_page":{"type":"integer","minimum":1,"maximum":100},"page":{"type":"integer","minimum":1}}),
                &[],
            ),
            tool(
                "github_read_profile",
                "Read GitHub profile",
                "/user",
                &[],
                json!({}),
                &[],
            ),
        ],
        "slack" => vec![
            tool(
                "slack_list_channels",
                "List shared Slack channels",
                "/conversations.list",
                &[],
                json!({"cursor":text,"limit":{"type":"integer","minimum":1,"maximum":100},"types":{"type":"string","enum":["public_channel"]}}),
                &[],
            ),
            tool(
                "slack_read_channel",
                "Read shared Slack channel history",
                "/conversations.history",
                &[],
                json!({"channel":text,"cursor":text,"limit":{"type":"integer","minimum":1,"maximum":15}}),
                &["channel"],
            ),
        ],
        "notion" => vec![
            tool(
                "notion_read_page",
                "Read a shared Notion page",
                "/pages/{page_id}",
                &["page_id"],
                json!({}),
                &[],
            ),
            tool(
                "notion_read_blocks",
                "Read shared Notion page content",
                "/blocks/{block_id}/children",
                &["block_id"],
                json!({"start_cursor":text,"page_size":{"type":"integer","minimum":1,"maximum":100}}),
                &[],
            ),
        ],
        "stripe" => vec![
            tool(
                "stripe_read_balance",
                "Read Stripe balance",
                "/balance",
                &[],
                json!({}),
                &[],
            ),
            tool(
                "stripe_list_payments",
                "List Stripe payments",
                "/payment_intents",
                &[],
                json!({"limit":{"type":"integer","minimum":1,"maximum":100},"starting_after":text}),
                &[],
            ),
        ],
        _ => vec![],
    }
}

pub(crate) fn descriptor(
    spec: AccountConnector,
    tool: &AccountTool,
    accounts: &[(String, String)],
) -> Value {
    let mut properties = tool.query.as_object().cloned().unwrap_or_default();
    properties.insert("account_id".into(), json!({
        "type":"string", "format":"uuid",
        "description":"Choose the connected account authorized for this task. Account selection is required and never inferred from the most recent login.",
        "oneOf": accounts.iter().map(|(id,label)| json!({"const":id,"title":label})).collect::<Vec<_>>()
    }));
    let mut required = vec!["account_id"];
    for name in tool.path_params {
        properties.insert((*name).into(), json!({"type":"string","minLength":1}));
        required.push(name);
    }
    required.extend(tool.required_query);
    json!({
        "tool_key":format!("company_accounts.{}",tool.key), "display_name":tool.title,
        "description":format!("{} using the selected {} account. Read-only access. {}",tool.title,spec.display_name,spec.notes),
        "schema":{"type":"object","properties":properties,"required":required,"additionalProperties":false},
        "meta":{
            "source_kind":"openapi_http", "connection_source":"native_oauth",
            "connector_key":spec.key,"provider_key":spec.account_provider,
            "credential_key":spec.account_provider,"required_scopes":spec.scopes,
            "auth_scheme":"bearer","base_url":spec.base_url,"path":tool.path,"method":"GET",
            "path_params":tool.path_params,"query_params":tool.query.as_object().map(|q| q.keys().collect::<Vec<_>>()).unwrap_or_default(),
            "effect_class":"read_only","content_type":"application/json"
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microsoft_null_mail_uses_the_verified_account_name() {
        let spec = connector("microsoft_365_mail").unwrap();
        for mail in [Value::Null, json!(""), json!(" ")] {
            let data = json!({"mail":mail,"userPrincipalName":"work@example.com"});
            assert_eq!(account_label(spec, &data), Some("work@example.com"));
        }
        assert_eq!(
            account_label(
                connector("gmail_business").unwrap(),
                &json!({"email":"unverified@example.com","email_verified":false})
            ),
            None
        );
    }

    #[test]
    fn seeded_registry_still_exposes_outlook_and_preserves_disabled_override() {
        let rows = merge_catalog(vec![
            json!({"key":"github","status":"available"}),
            json!({"key":"google_drive","status":"disabled","scope":"company"}),
        ]);
        assert!(rows
            .iter()
            .any(|row| row["key"] == "microsoft_365_mail" && row["label"] == "Outlook"));
        assert!(!rows.iter().any(|row| row["key"] == "google_drive"));
        assert_eq!(rows.iter().filter(|row| row["key"] == "github").count(), 1);
    }

    #[test]
    fn company_override_keeps_its_auth_and_runtime() {
        let override_row = json!({"key":"gmail_business","scope":"company","builtin":false,"provider_key":"private","auth_mode":"bearer","native_runtime":"custom","status":"available"});
        let rows = merge_catalog(vec![override_row.clone()]);
        assert_eq!(
            rows.iter().find(|row| row["key"] == "gmail_business"),
            Some(&override_row)
        );
    }

    #[test]
    fn account_tool_discovery_offers_explicit_accounts_and_only_read_operations() {
        let accounts = vec![
            (
                "10000000-0000-0000-0000-000000000001".into(),
                "work@example.com".into(),
            ),
            (
                "20000000-0000-0000-0000-000000000002".into(),
                "personal@example.com".into(),
            ),
        ];
        let mut count = 0;
        for spec in CONNECTORS {
            for tool in tools(*spec) {
                let public = descriptor(*spec, &tool, &accounts);
                assert_eq!(
                    public["schema"]["properties"]["account_id"]["oneOf"][1]["title"],
                    "personal@example.com"
                );
                assert!(public["schema"]["required"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("account_id")));
                assert_eq!(public["meta"]["method"], "GET");
                assert_eq!(public["meta"]["required_scopes"], json!(spec.scopes));
                assert!(!public.to_string().contains("access_token"));
                count += 1;
            }
        }
        assert_eq!(count, 24);
        assert!(
            tools(connector("google_ads").unwrap()).is_empty(),
            "Ads needs a developer-token integration; sign-in cannot advertise runnable tools"
        );
    }
}
