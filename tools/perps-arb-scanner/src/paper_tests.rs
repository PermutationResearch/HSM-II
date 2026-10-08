use super::*;
use serde_json::json;

fn spot_signal() -> Signal {
    Signal {
        observed_at_unix_ms: 1_800_000_000_000,
        lane: "solana_cex_dex".to_owned(),
        market: "SOL_USDC".to_owned(),
        route_key: "SOL_USDC:pool:meteora_buy_backpack_sell:10".to_owned(),
        buy_venue: "meteora:pool".to_owned(),
        sell_venue: "backpack".to_owned(),
        settlement: Settlement::PrefundedTwoLeg,
        base_size: "10".to_owned(),
        quote_symbol: "USDC".to_owned(),
        buy_cost_quote: "1500".to_owned(),
        sell_proceeds_quote: "1510".to_owned(),
        gross_edge_quote: "10".to_owned(),
        gross_edge_bps: "66.67".to_owned(),
        net_edge_quote: None,
        status: "indicative".to_owned(),
        max_data_age_ms: Some(100),
        agent_assessment: None,
        detail: json!({}),
    }
}

#[test]
fn signal_creates_candidate_without_claiming_a_fill_or_known_fees() {
    let ledger = PaperLedger::new(None);
    ledger.observe(&spot_signal()).unwrap();
    let trade = ledger.trades(1).pop().unwrap();
    assert_eq!(trade.fill_status, "observed_not_filled");
    assert_eq!(trade.buy_leg.filled_base, "0");
    assert_eq!(trade.sell_leg.filled_base, "0");
    assert_eq!(trade.funding_status, "not_applicable");
    assert_eq!(trade.funding_cashflow_quote.as_deref(), Some("0"));
    assert_eq!(trade.quoted_net_edge_quote, None);
    assert_eq!(trade.entry_cashflow_quote, None);
}

#[test]
fn partial_fills_keep_legs_separate_and_expose_unmatched_inventory() {
    let ledger = PaperLedger::new(None);
    ledger.observe(&spot_signal()).unwrap();
    let trade_id = ledger.trades(1)[0].id.clone();
    let after_buy = ledger
        .record_fill(PaperFillRequest {
            event_id: "fill-1".to_owned(),
            trade_id: trade_id.clone(),
            leg_id: LegId::Buy,
            quantity_base: "6".to_owned(),
            price_quote: "150".to_owned(),
            fee_quote: Some("0.2".to_owned()),
            reported_at_unix_ms: Some(1_800_000_000_001),
            source: Some("simulator".to_owned()),
        })
        .unwrap();
    assert_eq!(after_buy.buy_leg.fill_status, "partial");
    assert_eq!(after_buy.sell_leg.fill_status, "not_filled");
    assert_eq!(after_buy.unmatched_base, "6");
    let after_sell = ledger
        .record_fill(PaperFillRequest {
            event_id: "fill-1".to_owned(),
            trade_id,
            leg_id: LegId::Sell,
            quantity_base: "4".to_owned(),
            price_quote: "151".to_owned(),
            fee_quote: None,
            reported_at_unix_ms: Some(1_800_000_000_002),
            source: Some("simulator".to_owned()),
        })
        .unwrap();
    assert_eq!(after_sell.unmatched_base, "2");
    assert_eq!(after_sell.fill_status, "partial_or_unbalanced");
    assert_eq!(
        after_sell.buy_leg.average_fill_price_quote.as_deref(),
        Some("150")
    );
    assert_eq!(after_sell.buy_leg.fees_quote.as_deref(), Some("0.2"));
    assert_eq!(after_sell.sell_leg.fees_quote, None);
    assert_eq!(after_sell.entry_cashflow_quote, None);
    assert_eq!(after_sell.mark_to_market_pnl_quote, None);
}

#[test]
fn spot_leg_rejects_funding_and_perpetual_cashflow_is_signed() {
    let ledger = PaperLedger::new(None);
    ledger.observe(&spot_signal()).unwrap();
    let trade_id = ledger.trades(1)[0].id.clone();
    let error = ledger
        .record_funding(PaperFundingRequest {
            event_id: "funding-1".to_owned(),
            trade_id,
            leg_id: LegId::Sell,
            cashflow_quote: "0.25".to_owned(),
            funding_rate: None,
            reported_at_unix_ms: None,
            source: None,
        })
        .unwrap_err();
    assert!(error
        .to_string()
        .contains("only accepted for a leg identified as perpetual"));
}

#[test]
fn perp_fills_convert_back_to_market_units_and_project_current_funding() {
    let mut signal = spot_signal();
    signal.lane = "rh_stocks".to_owned();
    signal.market = "AAPL".to_owned();
    signal.settlement = Settlement::BasisHedge;
    signal.base_size = "2".to_owned();
    signal.buy_venue = "robinhood:v4:aapl".to_owned();
    signal.sell_venue = "hyperliquid:xyz:AAPL".to_owned();
    signal.detail = json!({
        "legs": {
            "buy_leg": {"pool": "pool"},
            "sell_leg": {"hedge_shares": "4", "funding_rate_hourly": "0.001"}
        }
    });
    let ledger = PaperLedger::new(None);
    ledger.observe(&signal).unwrap();
    let trade_id = ledger.trades(1)[0].id.clone();
    let trade = ledger
        .record_fill(PaperFillRequest {
            event_id: "fill-1".to_owned(),
            trade_id: trade_id.clone(),
            leg_id: LegId::Sell,
            quantity_base: "2".to_owned(),
            price_quote: "100".to_owned(),
            fee_quote: Some("0.1".to_owned()),
            reported_at_unix_ms: None,
            source: None,
        })
        .unwrap();
    assert_eq!(trade.sell_leg.target_base, "4");
    assert_eq!(trade.unmatched_base, "-1");
    assert_eq!(
        trade.projected_funding_per_hour_quote.as_deref(),
        Some("0.2"),
        "positive funding is received by the short at the reported hourly rate"
    );
    let trade = ledger
        .record_funding(PaperFundingRequest {
            event_id: "funding-1".to_owned(),
            trade_id,
            leg_id: LegId::Sell,
            cashflow_quote: "0.15".to_owned(),
            funding_rate: Some("0.001".to_owned()),
            reported_at_unix_ms: Some(1_800_000_003_600),
            source: Some("venue_funding".to_owned()),
        })
        .unwrap();
    assert_eq!(trade.funding_status, "reported");
    assert_eq!(trade.funding_cashflow_quote.as_deref(), Some("0.15"));
}
#[test]
fn retries_survive_restart_and_active_positions_survive_churn() {
    let dir = std::env::temp_dir().join(format!("paper-retry-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let ledger = PaperLedger::new(Some(&dir));
    ledger.observe(&spot_signal()).unwrap();
    let id = ledger.trades(1)[0].id.clone();
    let request: PaperFillRequest = serde_json::from_value(json!({"event_id":"fill","trade_id":id,"leg_id":"buy","quantity_base":"2","price_quote":"150"})).unwrap();
    ledger.record_fill(request.clone()).unwrap();
    let ledger = PaperLedger::new(Some(&dir));
    assert_eq!(
        ledger
            .record_fill(request.clone())
            .unwrap()
            .buy_leg
            .filled_base,
        "2"
    );
    for n in 1..=MAX_TRADES + 1 {
        let mut signal = spot_signal();
        signal.observed_at_unix_ms += n as u64;
        ledger.observe(&signal).unwrap();
    }
    assert_eq!(
        ledger.record_fill(request).unwrap().buy_leg.filled_base,
        "2"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn corrupt_history_disables_writes_and_preserves_evidence() {
    let dir = std::env::temp_dir().join(format!("paper-corrupt-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("paper-trades.jsonl");
    fs::write(&path, b"invalid\n").unwrap();
    let ledger = PaperLedger::new(Some(&dir));
    assert!(ledger.recovery_status().is_some());
    assert!(ledger.observe(&spot_signal()).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"invalid\n");
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn funding_retries_survive_restart_and_conflicting_ids_are_rejected() {
    let dir = std::env::temp_dir().join(format!("paper-funding-retry-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let ledger = PaperLedger::new(Some(&dir));
    let mut signal = spot_signal();
    signal.sell_venue = "hyperliquid".to_owned();
    ledger.observe(&signal).unwrap();
    let id = ledger.trades(1)[0].id.clone();
    let fill: PaperFillRequest = serde_json::from_value(json!({"event_id":"fill","trade_id":id,"leg_id":"sell","quantity_base":"2","price_quote":"150"})).unwrap();
    ledger.record_fill(fill).unwrap();
    let funding: PaperFundingRequest = serde_json::from_value(
        json!({"event_id":"funding","trade_id":id,"leg_id":"sell","cashflow_quote":"0.25"}),
    )
    .unwrap();
    ledger.record_funding(funding.clone()).unwrap();
    let ledger = PaperLedger::new(Some(&dir));
    assert_eq!(
        ledger
            .record_funding(funding.clone())
            .unwrap()
            .funding_cashflow_quote
            .as_deref(),
        Some("0.25")
    );
    let mut conflict = funding;
    conflict.cashflow_quote = "0.5".to_owned();
    assert!(ledger.record_funding(conflict).is_err());
    fs::remove_dir_all(dir).unwrap();
}
