//! Durable schedules and replay receipts, atomically published by the controller.
use company_os_core::application_functions::{Program, MAX_VALUE_BYTES};
use company_os_core::application_models::validate_state;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const MAX_ENTRIES: usize = 32;
const MIN_INTERVAL_MS: u64 = 1_000;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowState {
    #[serde(default)]
    pub schedules: Vec<Schedule>,
    #[serde(default)]
    pub events: Vec<EventReceipt>,
    #[serde(default)]
    pub triggers: Vec<RecordTrigger>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordTrigger {
    pub id: String,
    pub model: String,
    pub function: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    pub id: String,
    pub function: String,
    pub input: Value,
    pub next_due_ms: u64,
    #[serde(default)]
    pub interval_ms: Option<u64>,
    #[serde(default = "enabled")]
    pub enabled: bool,
}

fn enabled() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub event_id: String,
    pub function: String,
    pub input: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventReceipt {
    pub event_id: String,
    pub digest: String,
    pub output: Value,
}

fn bounded(value: &Value) -> Result<(), String> {
    if serde_json::to_vec(value).map_err(|e| e.to_string())?.len() > MAX_VALUE_BYTES {
        return Err("workflow value exceeds 64 KiB".into());
    }
    Ok(())
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.'))
}

fn validate_schedule(program: &Program, schedule: &Schedule) -> Result<(), String> {
    if !valid_id(&schedule.id)
        || schedule.id.len() > 96
        || !program.functions.contains_key(&schedule.function)
    {
        return Err("invalid schedule id or missing application function".into());
    }
    if schedule
        .interval_ms
        .is_some_and(|interval| interval < MIN_INTERVAL_MS)
    {
        return Err("schedule interval must be at least 1000 ms".into());
    }
    bounded(&schedule.input)
}

pub fn validate_workflows(program: &Program, state: &WorkflowState) -> Result<(), String> {
    if state.schedules.len() > MAX_ENTRIES
        || state.events.len() > MAX_ENTRIES
        || state.triggers.len() > MAX_ENTRIES
    {
        return Err("workflow exceeds 32 schedules or replay receipts".into());
    }
    let mut ids = BTreeSet::new();
    for schedule in &state.schedules {
        validate_schedule(program, schedule)?;
        if !ids.insert(&schedule.id) {
            return Err("duplicate schedule id".into());
        }
    }
    ids.clear();
    for trigger in &state.triggers {
        validate_trigger(program, trigger)?;
        if !ids.insert(&trigger.id) {
            return Err("duplicate trigger id".into());
        }
    }
    ids.clear();
    for event in &state.events {
        if !valid_id(&event.event_id)
            || !ids.insert(&event.event_id)
            || event.digest.len() != 64
            || !event.digest.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("invalid or duplicate event receipt".into());
        }
        bounded(&event.output)?;
    }
    Ok(())
}

pub fn upsert_schedule(
    program: &Program,
    state: &mut WorkflowState,
    schedule: Schedule,
) -> Result<(), String> {
    validate_schedule(program, &schedule)?;
    if let Some(index) = state.schedules.iter().position(|old| old.id == schedule.id) {
        state.schedules[index] = schedule;
    } else {
        if state.schedules.len() >= MAX_ENTRIES {
            return Err("workflow exceeds 32 schedules".into());
        }
        state.schedules.push(schedule);
    }
    Ok(())
}

fn validate_trigger(program: &Program, trigger: &RecordTrigger) -> Result<(), String> {
    if !valid_id(&trigger.id)
        || trigger.id.len() > 40
        || !program.models.contains_key(&trigger.model)
        || !program.functions.contains_key(&trigger.function)
    {
        return Err("invalid trigger id, model or function".into());
    }
    Ok(())
}

pub fn upsert_trigger(
    program: &Program,
    state: &mut WorkflowState,
    trigger: RecordTrigger,
) -> Result<(), String> {
    validate_trigger(program, &trigger)?;
    if let Some(index) = state.triggers.iter().position(|old| old.id == trigger.id) {
        state.triggers[index] = trigger;
    } else {
        if state.triggers.len() >= MAX_ENTRIES {
            return Err("workflow exceeds 32 triggers".into());
        }
        state.triggers.push(trigger);
    }
    Ok(())
}

pub fn remove_trigger(state: &mut WorkflowState, id: &str) -> Result<(), String> {
    let index = state
        .triggers
        .iter()
        .position(|trigger| trigger.id == id)
        .ok_or("trigger not found")?;
    state.triggers.remove(index);
    Ok(())
}

/// Compare typed records once. Trigger-produced changes must not recursively
/// feed this function during the same controller transaction.
pub fn changed_record_events(
    program: &Program,
    workflows: &WorkflowState,
    before: &Value,
    after: &Value,
) -> Result<Vec<Event>, String> {
    validate_workflows(program, workflows)?;
    validate_state(program, before)?;
    validate_state(program, after)?;
    let mut triggers: Vec<_> = workflows.triggers.iter().collect();
    triggers.sort_by(|a, b| (&a.model, &a.id).cmp(&(&b.model, &b.id)));
    let mut events = Vec::new();
    for trigger in triggers {
        let collect = |state: &Value| -> BTreeMap<String, Value> {
            state
                .get("records")
                .and_then(|v| v.get(&trigger.model))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|row| {
                    row.get("id")
                        .and_then(Value::as_str)
                        .map(|id| (id.into(), row.clone()))
                })
                .collect()
        };
        let old = collect(before);
        let new = collect(after);
        let ids: BTreeSet<_> = old.keys().chain(new.keys()).collect();
        for id in ids {
            if old.get(id) == new.get(id) {
                continue;
            }
            if events.len() >= 128 {
                return Err("record change exceeds 128 trigger events".into());
            }
            let input = json!({"model":trigger.model,"before":old.get(id),"after":new.get(id)});
            bounded(&input)?;
            let bytes = serde_json::to_vec(&input).map_err(|e| e.to_string())?;
            events.push(Event {
                event_id: format!("trigger:{}:{:x}", trigger.id, Sha256::digest(bytes)),
                function: trigger.function.clone(),
                input,
            });
        }
    }
    Ok(events)
}

fn scheduled_id(schedule: &Schedule) -> String {
    format!("schedule:{}:{}", schedule.id, schedule.next_due_ms)
}

/// Select one event per schedule using controller time. Missed intervals coalesce.
pub fn due_events(state: &WorkflowState, now_ms: u64) -> Vec<Event> {
    let mut schedules: Vec<_> = state
        .schedules
        .iter()
        .filter(|s| s.enabled && s.next_due_ms <= now_ms)
        .collect();
    schedules.sort_by(|a, b| (a.next_due_ms, &a.id).cmp(&(b.next_due_ms, &b.id)));
    schedules
        .into_iter()
        .map(|s| Event {
            event_id: scheduled_id(s),
            function: s.function.clone(),
            input: s.input.clone(),
        })
        .collect()
}

/// Advance after execution succeeds; refuse overflow without changing state.
pub fn complete_schedule(
    state: &mut WorkflowState,
    event_id: &str,
    now_ms: u64,
) -> Result<(), String> {
    let schedule = state
        .schedules
        .iter_mut()
        .find(|s| scheduled_id(s) == event_id)
        .ok_or("scheduled event no longer current")?;
    if !schedule.enabled || schedule.next_due_ms > now_ms {
        return Err("schedule not due".into());
    }
    if let Some(interval) = schedule.interval_ms {
        if interval < MIN_INTERVAL_MS {
            return Err("invalid schedule interval".into());
        }
        let slots = (now_ms - schedule.next_due_ms) / interval;
        match slots
            .checked_add(1)
            .and_then(|n| n.checked_mul(interval))
            .and_then(|n| schedule.next_due_ms.checked_add(n))
        {
            Some(next) => schedule.next_due_ms = next,
            None => return Err("schedule deadline overflow".into()),
        }
    } else {
        schedule.enabled = false;
    }
    Ok(())
}

fn digest(event: &Event) -> Result<String, String> {
    if !valid_id(&event.event_id) || event.function.is_empty() || event.function.len() > 128 {
        return Err("invalid event identity or function".into());
    }
    bounded(&event.input)?;
    let bytes = serde_json::to_vec(&(&event.function, &event.input)).map_err(|e| e.to_string())?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

/// Replay returns saved output; capacity refuses without forgetting old IDs.
pub fn lookup_event(state: &WorkflowState, event: &Event) -> Result<Option<Value>, String> {
    let digest = digest(event)?;
    match state.events.iter().find(|r| r.event_id == event.event_id) {
        Some(receipt) if receipt.digest == digest => Ok(Some(receipt.output.clone())),
        Some(_) => Err("event id reused with different function or input".into()),
        None => Ok(None),
    }
}

pub fn remember_event(
    state: &mut WorkflowState,
    event: &Event,
    output: Value,
) -> Result<(), String> {
    bounded(&output)?;
    let digest = digest(event)?;
    if let Some(previous) = lookup_event(state, event)? {
        if previous != output {
            return Err("event replay output changed".into());
        }
        return Ok(());
    }
    if state.events.len() >= MAX_ENTRIES {
        return Err("workflow replay receipt capacity reached (32)".into());
    }
    state.events.push(EventReceipt {
        event_id: event.event_id.clone(),
        digest,
        output,
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn program() -> Program {
        serde_json::from_value(json!({"schema":"hsm.company_os.application.v1","functions":{"remind":{"output":{"op":"input","pointer":""}}}})).unwrap()
    }
    fn schedule(id: &str, due: u64, interval: Option<u64>) -> Schedule {
        serde_json::from_value(json!({"id":id,"function":"remind","input":{"customer":"c1"},"next_due_ms":due,"interval_ms":interval})).unwrap()
    }
    fn event(id: &str) -> Event {
        serde_json::from_value(json!({"event_id":id,"function":"remind","input":null})).unwrap()
    }

    #[test]
    fn schedules_survive_serialization_and_coalesce_missed_intervals() {
        let mut state = WorkflowState::default();
        let first_schedule = schedule("follow_up", 1000, Some(2000));
        upsert_schedule(&program(), &mut state, first_schedule).unwrap();
        let mut restored: WorkflowState =
            serde_json::from_value(serde_json::to_value(state).unwrap()).unwrap();
        assert!(due_events(&restored, 999).is_empty());
        let events = due_events(&restored, 8500);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event_id, "schedule:follow_up:1000");
        complete_schedule(&mut restored, &events[0].event_id, 8500).unwrap();
        assert_eq!(restored.schedules[0].next_due_ms, 9000);
        assert!(due_events(&restored, 8500).is_empty());
        assert!(complete_schedule(&mut restored, &events[0].event_id, 8500).is_err());
        let overflow = schedule("overflow", u64::MAX - 1, Some(1000));
        upsert_schedule(&program(), &mut restored, overflow).unwrap();
        let event = due_events(&restored, u64::MAX).pop().unwrap();
        assert!(complete_schedule(&mut restored, &event.event_id, u64::MAX)
            .unwrap_err()
            .contains("overflow"));
        assert_eq!(restored.schedules[1].next_due_ms, u64::MAX - 1);
    }

    #[test]
    fn replay_preserves_original_output_and_rejects_changed_input() {
        let mut state = WorkflowState::default();
        let event = Event {
            event_id: "record:customer_1".into(),
            function: "remind".into(),
            input: json!({"customer":"c1"}),
        };
        assert_eq!(lookup_event(&state, &event).unwrap(), None);
        remember_event(&mut state, &event, json!({"reminder":"r1"})).unwrap();
        let restored: WorkflowState =
            serde_json::from_value(serde_json::to_value(&state).unwrap()).unwrap();
        assert_eq!(
            lookup_event(&restored, &event).unwrap(),
            Some(json!({"reminder":"r1"}))
        );
        let changed = Event {
            input: json!({"customer":"c2"}),
            ..event.clone()
        };
        assert!(lookup_event(&restored, &changed).is_err());
        assert!(remember_event(&mut state, &event, json!({"reminder":"r2"})).is_err());
        assert_eq!(state.events.len(), 1);
    }

    #[test]
    fn replay_capacity_never_forgets_previously_accepted_ids() {
        let mut state = WorkflowState::default();
        for index in 0..32 {
            let event = event(&format!("e{index}"));
            remember_event(&mut state, &event, json!(index)).unwrap();
        }
        let extra = event("extra");
        assert!(remember_event(&mut state, &extra, Value::Null).is_err());
        let first = event("e0");
        assert_eq!(lookup_event(&state, &first).unwrap(), Some(json!(0)));
    }
    #[test]
    fn record_triggers_detect_created_updated_deleted_records_once() {
        let program:Program=serde_json::from_value(json!({"schema":"hsm.company_os.application.v1","models":{"customers":{"fields":{"name":{"kind":"string","required":true}}}},"functions":{"changed":{"output":{"op":"input","pointer":""}}}})).unwrap();
        let mut workflows = WorkflowState::default();
        upsert_trigger(
            &program,
            &mut workflows,
            RecordTrigger {
                id: "follow_up".into(),
                model: "customers".into(),
                function: "changed".into(),
            },
        )
        .unwrap();
        let before = json!({"records":{"customers":[{"id":"c1","name":"Ada"},{"id":"c2","name":"Grace"},{"id":"c4","name":"Same"}]}});
        let after = json!({"records":{"customers":[{"id":"c1","name":"Ada updated"},{"id":"c3","name":"New"},{"id":"c4","name":"Same"}]}});
        let events = changed_record_events(&program, &workflows, &before, &after).unwrap();
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].input["before"]["name"], "Ada");
        assert_eq!(events[0].input["after"]["name"], "Ada updated");
        assert!(events[1].input["after"].is_null());
        assert!(events[2].input["before"].is_null());
        assert_eq!(
            events[0].event_id,
            changed_record_events(&program, &workflows, &before, &after).unwrap()[0].event_id
        );
        assert!(changed_record_events(&program, &workflows, &after, &after)
            .unwrap()
            .is_empty());
        remove_trigger(&mut workflows, "follow_up").unwrap();
        assert!(changed_record_events(&program, &workflows, &before, &after)
            .unwrap()
            .is_empty());
        assert!(remove_trigger(&mut workflows, "follow_up").is_err());
    }
}
