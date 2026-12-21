use std::time::Duration;
fn runtime_renewal_retry_after(error: &str, expires_at: i64, now: i64) -> Option<Duration> {
    let remaining = expires_at.saturating_sub(now);
    (remaining > 0 && temporary_runtime_renewal_failure(error))
        .then(|| Duration::from_secs(remaining.min(15) as u64))
}

fn temporary_runtime_renewal_failure(error: &str) -> bool {
    error == "Company OS runtime renewal is temporarily unavailable"
        || error.starts_with("Company OS access renewal is temporarily unavailable")
        || error.starts_with("Company OS device key is temporarily unavailable")
        || error.starts_with("Company OS authorization check failed:")
        || error
            .strip_prefix("Company OS authorization check returned HTTP ")
            .and_then(|status| status.parse::<u16>().ok())
            .is_some_and(|status| status == 429 || (500..600).contains(&status))
}

    #[test]
    fn live_run_renewal_retries_transient_failures_only_before_expiry() {
        for temporary in [
            "Company OS runtime renewal is temporarily unavailable",
            "Company OS authorization check failed: connection refused",
            "Company OS authorization check returned HTTP 503",
            "Company OS access renewal is temporarily unavailable (HTTP 429)",
            "Company OS device key is temporarily unavailable; unlock this Mac and retry",
        ] {
            assert_eq!(
                runtime_renewal_retry_after(temporary, 900, 780),
                Some(Duration::from_secs(15)),
                "temporary outage must preserve live authority"
            );
            assert_eq!(
                runtime_renewal_retry_after(temporary, 900, 897),
                Some(Duration::from_secs(3)),
                "retry cannot extend past the signed expiry"
            );
            assert_eq!(
                runtime_renewal_retry_after(temporary, 900, 900),
                None,
                "expired authority must fail closed"
            );
        }
        for refusal in [
            "This device is no longer authorized for the selected company",
            "Company OS rejected the principal authorization",
            "Company OS authorization check returned HTTP 403",
            "Company OS runtime renewal contradicts the admitted run",
            "Update and restart Company OS to renew desktop run authority",
        ] {
            assert_eq!(
                runtime_renewal_retry_after(refusal, 900, 780),
                None,
                "revocation or incompatible authority must never be retried"
            );
        }
    }
