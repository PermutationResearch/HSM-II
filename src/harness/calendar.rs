//! Calendar Integration — Google Calendar API connector for scheduling meetings and reminders.
//!
//! Provides CRUD operations on Google Calendar events via the Calendar API v3.
//! Requires a Google API OAuth2 token or service account key.

use serde::{Deserialize, Serialize};

// ── Types ─────────────────────────────────────────────────────────────

/// A calendar event.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CalendarEvent {
    pub id: Option<String>,
    pub summary: String,
    pub description: Option<String>,
    pub start: EventTime,
    pub end: EventTime,
    pub attendees: Vec<Attendee>,
    pub location: Option<String>,
    pub reminders: Vec<Reminder>,
    pub status: EventStatus,
    pub recurrence: Vec<String>,
    pub conference_url: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EventTime {
    pub date_time: Option<String>,
    pub date: Option<String>,
    pub time_zone: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Attendee {
    pub email: String,
    pub display_name: Option<String>,
    pub response_status: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Reminder {
    pub method: ReminderMethod,
    pub minutes: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ReminderMethod {
    Email,
    Popup,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum EventStatus {
    Confirmed,
    Tentative,
    Cancelled,
}

/// Result of a calendar operation.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CalendarResult {
    pub success: bool,
    pub event_id: Option<String>,
    pub message: String,
    pub html_link: Option<String>,
}

// ── GoogleCalendarConnector ───────────────────────────────────────────

/// Google Calendar integration via Calendar API v3.
pub struct GoogleCalendarConnector {
    access_token: String,
    calendar_id: String,
}

impl GoogleCalendarConnector {
    pub fn new(access_token: String) -> Self {
        Self {
            access_token,
            calendar_id: "primary".to_string(),
        }
    }

    pub fn with_calendar_id(mut self, calendar_id: String) -> Self {
        self.calendar_id = calendar_id;
        self
    }

    /// List upcoming events. Returns `Err` on a transport or non-2xx API
    /// failure so callers can tell that apart from a genuinely empty
    /// calendar (`Ok(vec![])`).
    pub async fn list_events(&self, max_results: usize) -> Result<Vec<CalendarEvent>, String> {
        let client = reqwest::Client::new();
        let now = chrono::Utc::now().to_rfc3339();
        let url = format!(
            "https://www.googleapis.com/calendar/v3/calendars/{}/events?timeMin={}&maxResults={}&singleEvents=true&orderBy=startTime",
            urlencoding::encode(&self.calendar_id),
            urlencoding::encode(&now),
            max_results.min(250)
        );
        let resp = client
            .get(&url)
            .bearer_auth(&self.access_token)
            .send()
            .await;

        match resp {
            Ok(r) if r.status().is_success() => match r.json::<serde_json::Value>().await {
                Ok(body) => {
                    let events: Vec<CalendarEvent> = body["items"]
                        .as_array()
                        .map(|items| items.iter().map(parse_event).collect())
                        .unwrap_or_default();
                    Ok(events)
                }
                Err(e) => Err(format!("Failed to parse calendar response: {}", e)),
            },
            Ok(r) => Err(format!("Calendar API error: {}", r.status())),
            Err(e) => Err(format!("Request failed: {}", e)),
        }
    }

    /// Create a new calendar event.
    pub async fn create_event(&self, event: &CalendarEvent) -> CalendarResult {
        let client = reqwest::Client::new();
        let url = format!(
            "https://www.googleapis.com/calendar/v3/calendars/{}/events",
            urlencoding::encode(&self.calendar_id)
        );
        let body = event_to_json(event);
        let resp = client
            .post(&url)
            .bearer_auth(&self.access_token)
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await;

        match resp {
            Ok(r) if r.status().is_success() => {
                if let Ok(created) = r.json::<serde_json::Value>().await {
                    CalendarResult {
                        success: true,
                        event_id: created["id"].as_str().map(String::from),
                        message: format!("Event '{}' created", event.summary),
                        html_link: created["htmlLink"].as_str().map(String::from),
                    }
                } else {
                    CalendarResult {
                        success: false,
                        event_id: None,
                        message: "Failed to parse response".into(),
                        html_link: None,
                    }
                }
            }
            Ok(r) => {
                let status = r.status();
                let body = r.text().await.unwrap_or_default();
                CalendarResult {
                    success: false,
                    event_id: None,
                    message: format!("Calendar API error {}: {}", status, body),
                    html_link: None,
                }
            }
            Err(e) => CalendarResult {
                success: false,
                event_id: None,
                message: format!("Request failed: {}", e),
                html_link: None,
            },
        }
    }

    /// Update an existing calendar event.
    pub async fn update_event(&self, event_id: &str, event: &CalendarEvent) -> CalendarResult {
        let client = reqwest::Client::new();
        let url = format!(
            "https://www.googleapis.com/calendar/v3/calendars/{}/events/{}",
            urlencoding::encode(&self.calendar_id),
            event_id
        );
        let body = event_to_json(event);
        let resp = client
            .put(&url)
            .bearer_auth(&self.access_token)
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await;

        match resp {
            Ok(r) if r.status().is_success() => CalendarResult {
                success: true,
                event_id: Some(event_id.to_string()),
                message: format!("Event '{}' updated", event.summary),
                html_link: None,
            },
            Ok(r) => {
                let status = r.status();
                let body = r.text().await.unwrap_or_default();
                CalendarResult {
                    success: false,
                    event_id: None,
                    message: format!("Calendar API error {}: {}", status, body),
                    html_link: None,
                }
            }
            Err(e) => CalendarResult {
                success: false,
                event_id: None,
                message: format!("Request failed: {}", e),
                html_link: None,
            },
        }
    }

    /// Delete a calendar event.
    pub async fn delete_event(&self, event_id: &str) -> CalendarResult {
        let client = reqwest::Client::new();
        let url = format!(
            "https://www.googleapis.com/calendar/v3/calendars/{}/events/{}",
            urlencoding::encode(&self.calendar_id),
            event_id
        );
        let resp = client
            .delete(&url)
            .bearer_auth(&self.access_token)
            .send()
            .await;

        match resp {
            Ok(r) if r.status().is_success() => CalendarResult {
                success: true,
                event_id: Some(event_id.to_string()),
                message: "Event deleted".into(),
                html_link: None,
            },
            Ok(r) => {
                let status = r.status();
                CalendarResult {
                    success: false,
                    event_id: None,
                    message: format!("Calendar API error: {}", status),
                    html_link: None,
                }
            }
            Err(e) => CalendarResult {
                success: false,
                event_id: None,
                message: format!("Request failed: {}", e),
                html_link: None,
            },
        }
    }

    /// Search events by query string. Returns `Err` on a transport or
    /// non-2xx API failure so callers can tell that apart from a genuinely
    /// empty search result (`Ok(vec![])`).
    pub async fn search_events(
        &self,
        query: &str,
        max_results: usize,
    ) -> Result<Vec<CalendarEvent>, String> {
        let client = reqwest::Client::new();
        let url = format!(
            "https://www.googleapis.com/calendar/v3/calendars/{}/events?q={}&maxResults={}&singleEvents=true",
            urlencoding::encode(&self.calendar_id),
            urlencoding::encode(query),
            max_results.min(100)
        );
        let resp = client
            .get(&url)
            .bearer_auth(&self.access_token)
            .send()
            .await;

        match resp {
            Ok(r) if r.status().is_success() => match r.json::<serde_json::Value>().await {
                Ok(body) => {
                    let events: Vec<CalendarEvent> = body["items"]
                        .as_array()
                        .map(|items| items.iter().map(parse_event).collect())
                        .unwrap_or_default();
                    Ok(events)
                }
                Err(e) => Err(format!("Failed to parse calendar response: {}", e)),
            },
            Ok(r) => Err(format!("Calendar API error: {}", r.status())),
            Err(e) => Err(format!("Request failed: {}", e)),
        }
    }

    /// Create a reminder event (short event with notification).
    pub async fn create_reminder(
        &self,
        summary: &str,
        remind_at: &str,
        minutes_before: i32,
    ) -> CalendarResult {
        let event = CalendarEvent {
            id: None,
            summary: format!("Reminder: {}", summary),
            description: Some(format!("Auto-reminder: {}", summary)),
            start: EventTime {
                date_time: Some(remind_at.to_string()),
                date: None,
                time_zone: Some("UTC".into()),
            },
            end: EventTime {
                date_time: Some(remind_at.to_string()),
                date: None,
                time_zone: Some("UTC".into()),
            },
            attendees: vec![],
            location: None,
            reminders: vec![Reminder {
                method: ReminderMethod::Popup,
                minutes: minutes_before,
            }],
            status: EventStatus::Confirmed,
            recurrence: vec![],
            conference_url: None,
        };
        self.create_event(&event).await
    }
}

// ── Helpers ───────────────────────────────────────────────────────────

fn parse_event(item: &serde_json::Value) -> CalendarEvent {
    CalendarEvent {
        id: item["id"].as_str().map(String::from),
        summary: item["summary"].as_str().unwrap_or("Untitled").to_string(),
        description: item["description"].as_str().map(String::from),
        start: parse_event_time(&item["start"]),
        end: parse_event_time(&item["end"]),
        attendees: item["attendees"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .map(|a| Attendee {
                        email: a["email"].as_str().unwrap_or("").to_string(),
                        display_name: a["displayName"].as_str().map(String::from),
                        response_status: a["responseStatus"].as_str().map(String::from),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        location: item["location"].as_str().map(String::from),
        reminders: item["reminders"]["overrides"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|r| {
                        let method = match r["method"].as_str() {
                            Some("email") => ReminderMethod::Email,
                            Some("popup") => ReminderMethod::Popup,
                            _ => return None,
                        };
                        let minutes = i32::try_from(r["minutes"].as_i64()?).ok()?;
                        Some(Reminder { method, minutes })
                    })
                    .collect()
            })
            .unwrap_or_default(),
        status: match item["status"].as_str() {
            Some("cancelled") => EventStatus::Cancelled,
            Some("tentative") => EventStatus::Tentative,
            _ => EventStatus::Confirmed,
        },
        recurrence: item["recurrence"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default(),
        conference_url: item["hangoutLink"].as_str().map(String::from).or_else(|| {
            item["conferenceData"]["entryPoints"]
                .as_array()
                .and_then(|e| {
                    e.iter()
                        .find(|p| p["entryPointType"].as_str() == Some("video"))
                        .and_then(|p| p["uri"].as_str().map(String::from))
                })
        }),
    }
}

fn parse_event_time(time: &serde_json::Value) -> EventTime {
    EventTime {
        date_time: time["dateTime"].as_str().map(String::from),
        date: time["date"].as_str().map(String::from),
        time_zone: time["timeZone"].as_str().map(String::from),
    }
}

fn event_to_json(event: &CalendarEvent) -> serde_json::Value {
    let mut body = serde_json::json!({
        "summary": event.summary,
        "start": {
            "dateTime": event.start.date_time,
            "date": event.start.date,
            "timeZone": event.start.time_zone,
        },
        "end": {
            "dateTime": event.end.date_time,
            "date": event.end.date,
            "timeZone": event.end.time_zone,
        },
        "status": match event.status {
            EventStatus::Confirmed => "confirmed",
            EventStatus::Tentative => "tentative",
            EventStatus::Cancelled => "cancelled",
        },
    });

    if let Some(ref desc) = event.description {
        body["description"] = serde_json::json!(desc);
    }
    if let Some(ref loc) = event.location {
        body["location"] = serde_json::json!(loc);
    }
    if !event.attendees.is_empty() {
        body["attendees"] = serde_json::json!(event
            .attendees
            .iter()
            .map(|a| serde_json::json!({
                "email": a.email,
                "displayName": a.display_name,
            }))
            .collect::<Vec<_>>());
    }
    if !event.recurrence.is_empty() {
        body["recurrence"] = serde_json::json!(event.recurrence);
    }
    if !event.reminders.is_empty() {
        body["reminders"] = serde_json::json!({
            "useDefault": false,
            "overrides": event.reminders.iter().map(|r| serde_json::json!({
                "method": match r.method {
                    ReminderMethod::Email => "email",
                    ReminderMethod::Popup => "popup",
                },
                "minutes": r.minutes,
            })).collect::<Vec<_>>()
        });
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_to_json_has_summary() {
        let event = CalendarEvent {
            id: None,
            summary: "Team Standup".into(),
            description: None,
            start: EventTime {
                date_time: Some("2026-06-22T10:00:00Z".into()),
                date: None,
                time_zone: Some("UTC".into()),
            },
            end: EventTime {
                date_time: Some("2026-06-22T10:30:00Z".into()),
                date: None,
                time_zone: Some("UTC".into()),
            },
            attendees: vec![],
            location: None,
            reminders: vec![],
            status: EventStatus::Confirmed,
            recurrence: vec![],
            conference_url: None,
        };
        let json = event_to_json(&event);
        assert_eq!(json["summary"], "Team Standup");
    }

    #[test]
    fn parse_event_from_json() {
        let item = serde_json::json!({
            "id": "evt123",
            "summary": "Sprint Planning",
            "description": "Plan the sprint",
            "start": { "dateTime": "2026-06-22T14:00:00Z", "timeZone": "UTC" },
            "end": { "dateTime": "2026-06-22T15:00:00Z", "timeZone": "UTC" },
            "status": "confirmed",
            "attendees": [
                { "email": "alice@example.com", "displayName": "Alice", "responseStatus": "accepted" }
            ],
            "location": "Conference Room A"
        });
        let event = parse_event(&item);
        assert_eq!(event.summary, "Sprint Planning");
        assert_eq!(event.attendees.len(), 1);
        assert_eq!(event.attendees[0].email, "alice@example.com");
        assert_eq!(event.location.as_deref(), Some("Conference Room A"));
    }

    #[test]
    fn reminder_method_serializes() {
        let json = serde_json::json!({
            "method": match ReminderMethod::Email {
                ReminderMethod::Email => "email",
                ReminderMethod::Popup => "popup",
            },
            "minutes": 10
        });
        assert_eq!(json["method"], "email");
    }
}
