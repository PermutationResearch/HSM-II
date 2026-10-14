use super::*;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Registration {
    client_name: String,
    redirect_uris: Vec<String>,
}
fn client_json(row: &PgRow) -> Value {
    json!({"client_id":row.get::<Uuid,_>("id"),"client_name":row.get::<String,_>("client_name"),"redirect_uris":row.get::<Vec<String>,_>("redirect_uris"),"token_endpoint_auth_method":"none","grant_types":["authorization_code","refresh_token"],"response_types":["code"]})
}
pub(super) async fn register(
    State(st): State<ConsoleState>,
    Path(company): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<Registration>,
) -> ApiResult {
    let result=async {
        if !bounded(&body.client_name,128)||body.redirect_uris.is_empty()||body.redirect_uris.len()>8||!body.redirect_uris.iter().all(|u|safe_callback_url(u)){return Err(invalid())}
        let mut tx=begin(&st,company).await?;
        let (identity,actor)=bridge(&mut tx,company,&headers).await?;
        // Serializes the registration cap per company without locking human authorities.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))").bind(format!("outside-agent-clients:{company}"))
            .execute(&mut *tx).await.map_err(|e|db_err("outside agent client lock",e))?;
        let count:i64=sqlx::query_scalar("SELECT count(*) FROM company_outside_agent_clients WHERE company_id=$1 AND bridge_identity=$2").bind(company).bind(&identity).fetch_one(&mut *tx).await.map_err(|e|db_err("outside agent client count",e))?;
        if count>=1000{return Err(error(StatusCode::TOO_MANY_REQUESTS,"client_limit_reached"))}
        let row=sqlx::query("INSERT INTO company_outside_agent_clients(company_id,bridge_identity,client_name,redirect_uris) VALUES($1,$2,$3,$4) RETURNING id,client_name,redirect_uris")
            .bind(company).bind(&identity).bind(body.client_name).bind(body.redirect_uris).fetch_one(&mut *tx).await.map_err(|e|db_err("outside agent register",e))?;
        receipt(&mut tx,company,&actor,"outside_agent_client_registered",row.get("id"),json!({})).await?;
        commit(tx).await?;Ok(Json(client_json(&row)))
    }.await;
    finish(&st, company, result).await
}
pub(super) async fn get_client(
    State(st): State<ConsoleState>,
    Path((company, id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> ApiResult {
    let result = async {
        let mut tx = begin(&st, company).await?;
        let (identity, _) = bridge(&mut tx, company, &headers).await?;
        let row = lookup(&mut tx, company, &identity, &id.to_string()).await?;
        commit(tx).await?;
        Ok(Json(client_json(&row)))
    }
    .await;
    finish(&st, company, result).await
}
pub(super) async fn lookup(
    tx: &mut Transaction<'_, Postgres>,
    company: Uuid,
    identity: &str,
    id: &str,
) -> Result<PgRow, ApiError> {
    let id = Uuid::parse_str(id).map_err(|_| error(StatusCode::BAD_REQUEST, "invalid_client"))?;
    sqlx::query("SELECT id,client_name,redirect_uris FROM company_outside_agent_clients WHERE company_id=$1 AND bridge_identity=$2 AND id=$3")
        .bind(company).bind(identity).bind(id).fetch_optional(&mut **tx).await.map_err(|e|db_err("outside agent client lookup",e))?.ok_or_else(||error(StatusCode::BAD_REQUEST,"invalid_client"))
}
