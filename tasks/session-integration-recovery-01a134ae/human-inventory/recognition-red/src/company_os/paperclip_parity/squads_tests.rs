//! Zeron "teams" edit seams: squad PATCH and soft member removal, driven
//! through the HTTP handlers with a real owner principal token.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::{
    add_squad_member, list_squads, remove_squad_member, update_squad, SquadMemberBody,
    SquadUpdateBody,
};
use crate::company_os::http_api::VerifiedMutationAdmission;
use crate::console::ConsoleState;

struct Fixture {
    state: ConsoleState,
    company_id: Uuid,
    headers: HeaderMap,
    squad_id: Uuid,
    leader_id: Uuid,
    member_id: Uuid,
}

fn admission(company_id: Uuid) -> Extension<VerifiedMutationAdmission> {
    Extension(VerifiedMutationAdmission {
        company_id,
        actor: "owner".into(),
        platform_authority: false,
    })
}

async fn agent(pool: &PgPool, company_id: Uuid, name: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'worker','active') RETURNING id",
    )
    .bind(company_id)
    .bind(name)
    .fetch_one(pool)
    .await
    .expect("seed agent")
}

async fn fixture(pool: PgPool, slug: &str) -> Fixture {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(&pool)
            .await
            .expect("seed company");
    let bootstrap =
        crate::company_os::work_package_api::bootstrap_owner_principal(&pool, company_id, true)
            .await
            .expect("bootstrap owner principal");
    let mut headers = HeaderMap::new();
    headers.insert(
        crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        bootstrap["principal_token"]
            .as_str()
            .expect("principal token")
            .parse()
            .expect("principal header"),
    );
    let leader_id = agent(&pool, company_id, "team-lead").await;
    let member_id = agent(&pool, company_id, "team-member").await;
    let squad_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agent_squads(company_id,slug,name,description) VALUES($1,'alpha','Alpha','first') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed squad");
    let state = ConsoleState::new("/tmp/hsm-squad-edits".into(), Some(pool));
    Fixture {
        state,
        company_id,
        headers,
        squad_id,
        leader_id,
        member_id,
    }
}

async fn squad_json(fx: &Fixture) -> Value {
    let listed = list_squads(State(fx.state.clone()), Path(fx.company_id))
        .await
        .expect("list squads")
        .0;
    listed["squads"]
        .as_array()
        .expect("squads array")
        .iter()
        .find(|squad| squad["id"] == fx.squad_id.to_string())
        .cloned()
        .expect("squad is listed")
}

async fn receipt_count(pool: &PgPool, company_id: Uuid, action: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM governance_events WHERE company_id=$1 AND action=$2")
        .bind(company_id)
        .bind(action)
        .fetch_one(pool)
        .await
        .expect("count receipts")
}

fn update_body(value: Value) -> Json<SquadUpdateBody> {
    Json(serde_json::from_value(value).expect("squad update body"))
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn squad_patch_updates_fields_keeps_slug_and_is_receipted(pool: PgPool) {
    let fx = fixture(pool.clone(), "squad-patch").await;

    let updated = update_squad(
        State(fx.state.clone()),
        Path((fx.company_id, fx.squad_id)),
        fx.headers.clone(),
        admission(fx.company_id),
        update_body(json!({
            "name": "  Alpha Team ",
            "description": "renamed",
            "leader_agent_id": fx.leader_id,
            "status": "paused",
        })),
    )
    .await
    .expect("owner updates squad")
    .0;
    assert_eq!(updated["receipt"], "squad_updated");
    assert_eq!(updated["squad"]["slug"], "alpha", "slug is stable identity");
    assert_eq!(updated["squad"]["name"], "Alpha Team");
    assert_eq!(updated["squad"]["description"], "renamed");
    assert_eq!(
        updated["squad"]["leader_agent_id"],
        fx.leader_id.to_string()
    );
    assert_eq!(updated["squad"]["status"], "paused");
    assert_eq!(
        receipt_count(&pool, fx.company_id, "squad_updated").await,
        1
    );

    let listed = squad_json(&fx).await;
    assert_eq!(listed["name"], "Alpha Team");
    assert_eq!(listed["leader_agent_id"], fx.leader_id.to_string());
    assert_eq!(listed["status"], "paused");

    // An explicit null clears the leader; absent fields stay as they were.
    let cleared = update_squad(
        State(fx.state.clone()),
        Path((fx.company_id, fx.squad_id)),
        fx.headers.clone(),
        admission(fx.company_id),
        update_body(json!({ "leader_agent_id": null })),
    )
    .await
    .expect("owner clears leader")
    .0;
    assert_eq!(cleared["squad"]["leader_agent_id"], Value::Null);
    assert_eq!(cleared["squad"]["name"], "Alpha Team");
    assert_eq!(cleared["squad"]["status"], "paused");

    let empty = update_squad(
        State(fx.state.clone()),
        Path((fx.company_id, fx.squad_id)),
        fx.headers.clone(),
        admission(fx.company_id),
        update_body(json!({})),
    )
    .await
    .expect_err("an empty patch is refused");
    assert_eq!(empty.0, StatusCode::BAD_REQUEST);
    assert_eq!(empty.1["error"], "squad_update_empty");

    let bad_status = update_squad(
        State(fx.state.clone()),
        Path((fx.company_id, fx.squad_id)),
        fx.headers.clone(),
        admission(fx.company_id),
        update_body(json!({ "status": "archived" })),
    )
    .await
    .expect_err("unknown status is refused");
    assert_eq!(bad_status.0, StatusCode::BAD_REQUEST);
    assert_eq!(bad_status.1["error"], "squad_status_invalid");

    let other_company: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('squad-patch-other','other') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("other company");
    let foreign_leader = agent(&pool, other_company, "foreign-lead").await;
    let foreign = update_squad(
        State(fx.state.clone()),
        Path((fx.company_id, fx.squad_id)),
        fx.headers.clone(),
        admission(fx.company_id),
        update_body(json!({ "leader_agent_id": foreign_leader })),
    )
    .await
    .expect_err("a leader from another company is refused");
    assert_eq!(foreign.0, StatusCode::BAD_REQUEST);

    let missing = update_squad(
        State(fx.state.clone()),
        Path((fx.company_id, Uuid::new_v4())),
        fx.headers.clone(),
        admission(fx.company_id),
        update_body(json!({ "name": "ghost" })),
    )
    .await
    .expect_err("unknown squad is 404");
    assert_eq!(missing.0, StatusCode::NOT_FOUND);
    assert_eq!(
        receipt_count(&pool, fx.company_id, "squad_updated").await,
        2,
        "refused patches leave no receipt"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn squad_member_removal_is_soft_receipted_and_hidden_from_listing(pool: PgPool) {
    let fx = fixture(pool.clone(), "squad-member-remove").await;
    add_squad_member(
        State(fx.state.clone()),
        Path((fx.company_id, fx.squad_id)),
        fx.headers.clone(),
        admission(fx.company_id),
        Json(SquadMemberBody {
            member_agent_id: Some(fx.member_id),
            member_ref: None,
            role: Some("reviewer".into()),
            routing_weight: None,
        }),
    )
    .await
    .expect("owner adds member");
    let listed = squad_json(&fx).await;
    assert_eq!(listed["members"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        listed["members"][0]["member_agent_id"],
        fx.member_id.to_string()
    );
    assert_eq!(listed["members"][0]["role"], "reviewer");
    assert_eq!(listed["members"][0]["status"], "active");

    let removed = remove_squad_member(
        State(fx.state.clone()),
        Path((fx.company_id, fx.squad_id, fx.member_id)),
        fx.headers.clone(),
        admission(fx.company_id),
    )
    .await
    .expect("owner removes member")
    .0;
    assert_eq!(removed["removed"], true);
    assert_eq!(removed["status"], "disabled");
    assert_eq!(removed["receipt"], "squad_member_removed");
    assert_eq!(
        receipt_count(&pool, fx.company_id, "squad_member_removed").await,
        1
    );

    let listed = squad_json(&fx).await;
    assert_eq!(
        listed["members"].as_array().map(Vec::len),
        Some(0),
        "a removed member no longer appears: {listed}"
    );
    assert_eq!(listed["member_count"], 0);
    let kept: String = sqlx::query_scalar(
        "SELECT status FROM company_agent_squad_members WHERE company_id=$1 AND squad_id=$2 AND member_agent_id=$3",
    )
    .bind(fx.company_id)
    .bind(fx.squad_id)
    .bind(fx.member_id)
    .fetch_one(&pool)
    .await
    .expect("row is kept for history");
    assert_eq!(kept, "disabled");

    let replay = remove_squad_member(
        State(fx.state.clone()),
        Path((fx.company_id, fx.squad_id, fx.member_id)),
        fx.headers.clone(),
        admission(fx.company_id),
    )
    .await
    .expect("removing a removed member is idempotent")
    .0;
    assert_eq!(replay["removed"], false);
    assert_eq!(
        receipt_count(&pool, fx.company_id, "squad_member_removed").await,
        1,
        "an idempotent replay mints no second receipt"
    );

    let never_member = remove_squad_member(
        State(fx.state.clone()),
        Path((fx.company_id, fx.squad_id, fx.leader_id)),
        fx.headers.clone(),
        admission(fx.company_id),
    )
    .await
    .expect_err("no member row is 404");
    assert_eq!(never_member.0, StatusCode::NOT_FOUND);

    // Re-adding re-activates the same row through the existing upsert.
    add_squad_member(
        State(fx.state.clone()),
        Path((fx.company_id, fx.squad_id)),
        fx.headers.clone(),
        admission(fx.company_id),
        Json(SquadMemberBody {
            member_agent_id: Some(fx.member_id),
            member_ref: None,
            role: None,
            routing_weight: None,
        }),
    )
    .await
    .expect("owner re-adds member");
    let listed = squad_json(&fx).await;
    assert_eq!(listed["members"].as_array().map(Vec::len), Some(1));
}
