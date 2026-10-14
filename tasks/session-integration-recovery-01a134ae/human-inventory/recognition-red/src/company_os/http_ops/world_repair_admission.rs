//! Exact executor-owned repair routes. Authentication stays in each handler.
//! A caller-chosen definition name or path suffix must not escape admission.

pub(super) fn world_repair_executor_route(path: &str) -> bool {
    let Some(tail) = path.strip_prefix("/api/company/companies/") else {
        return false;
    };
    let parts: Vec<&str> = tail.split('/').collect();
    if parts.first().is_none_or(|company| !uuid_shape(company)) {
        return false;
    }
    match parts.as_slice() {
        [_, "world", "repairs", "intake"] => true,
        [_, "world", "repairs", episode, "publication", action] => {
            uuid_shape(episode) && matches!(*action, "begin" | "observe" | "reconcile")
        }
        [_, "world", "repairs", episode, "gates", "observe"] => uuid_shape(episode),
        [_, "world", "repairs", episode, "claim"] => uuid_shape(episode),
        _ => false,
    }
}

fn uuid_shape(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    const COMPANY: &str = "11111111-1111-4111-8111-111111111111";
    const EPISODE: &str = "22222222-2222-4222-8222-222222222222";

    #[test]
    fn exact_intake_and_publication_are_handler_authenticated() {
        assert!(world_repair_executor_route(&format!(
            "/api/company/companies/{COMPANY}/world/repairs/intake"
        )));
        assert!(world_repair_executor_route(&format!(
            "/api/company/companies/{COMPANY}/world/repairs/{EPISODE}/gates/observe"
        )));
        assert!(world_repair_executor_route(&format!(
            "/api/company/companies/{COMPANY}/world/repairs/{EPISODE}/claim"
        )));
        for action in ["begin", "observe", "reconcile"] {
            assert!(world_repair_executor_route(&format!(
                "/api/company/companies/{COMPANY}/world/repairs/{EPISODE}/publication/{action}"
            )));
        }
    }

    #[test]
    fn decisions_and_lookalike_paths_keep_normal_admission() {
        for tail in [
            "world/repair-enrollment".to_string(),
            format!("world/repairs/{EPISODE}/triage"),
            format!("world/repairs/{EPISODE}/candidate"),
            format!("world/repairs/{EPISODE}/verification"),
            "world/heads/intake/rollback".to_string(),
            "world/repairs/intake/extra".to_string(),
            "world/repairs/not-an-episode/publication/observe".to_string(),
            format!("world/repairs/{EPISODE}/publication/observe/extra"),
        ] {
            assert!(
                !world_repair_executor_route(&format!("/api/company/companies/{COMPANY}/{tail}")),
                "unexpected executor bypass: {tail}"
            );
        }
        assert!(!world_repair_executor_route(
            "/api/company/companies/invalid/world/repairs/intake"
        ));
    }
}
