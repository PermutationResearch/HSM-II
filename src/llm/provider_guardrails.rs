//! Deployment-resolved provider routing, capacity, and stream watchdog policy.
//!
//! Company OS RuntimePolicy remains the activation authority. This module is
//! the deployment adapter used by the legacy `LlmClient`: it validates new
//! provider guardrail environment settings, builds the portable router, and
//! wraps already-open provider streams with semantic progress watchdogs.

use std::{collections::BTreeMap, pin::Pin, time::Duration};

use anyhow::{anyhow, Result};
use async_stream::try_stream;
use futures_util::{Stream, StreamExt};
use hsm_agent_transport::{ProviderRoutePolicy, ProviderRouter, ReversionPolicy};
use tokio::sync::OwnedSemaphorePermit;

const DEFAULT_FIRST_EVENT_TIMEOUT_MS: u64 = 30_000;
const DEFAULT_IDLE_EVENT_TIMEOUT_MS: u64 = 60_000;
const MAX_WATCHDOG_TIMEOUT_MS: u64 = 10 * 60 * 1000;
const DEFAULT_PROVIDER_MAX_CONCURRENCY: usize = 8;

pub(crate) type GuardedStream<T> = Pin<Box<dyn Stream<Item = anyhow::Result<T>> + Send>>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct StreamWatchdogPolicy {
    pub first_event_timeout: Duration,
    pub idle_event_timeout: Duration,
}

impl Default for StreamWatchdogPolicy {
    fn default() -> Self {
        Self {
            first_event_timeout: Duration::from_millis(DEFAULT_FIRST_EVENT_TIMEOUT_MS),
            idle_event_timeout: Duration::from_millis(DEFAULT_IDLE_EVENT_TIMEOUT_MS),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ProviderGuardrailConfig {
    pub route: ProviderRoutePolicy,
    pub stream: StreamWatchdogPolicy,
}

impl Default for ProviderGuardrailConfig {
    fn default() -> Self {
        Self {
            route: ProviderRoutePolicy {
                default_max_concurrency: DEFAULT_PROVIDER_MAX_CONCURRENCY,
                ..ProviderRoutePolicy::default()
            },
            stream: StreamWatchdogPolicy::default(),
        }
    }
}

impl ProviderGuardrailConfig {
    pub(crate) fn from_env() -> Result<Self> {
        let reversion = std::env::var("HSM_LLM_PROVIDER_REVERSION")
            .ok()
            .map(|raw| parse_reversion(&raw))
            .transpose()?
            .unwrap_or_default();
        let default_max_concurrency = bounded_usize_env(
            "HSM_LLM_PROVIDER_MAX_CONCURRENCY",
            DEFAULT_PROVIDER_MAX_CONCURRENCY,
            1,
            1024,
        )?;
        let provider_max_concurrency = std::env::var("HSM_LLM_PROVIDER_CONCURRENCY")
            .ok()
            .map(|raw| parse_provider_concurrency(&raw))
            .transpose()?
            .unwrap_or_default();
        let first_event_timeout = bounded_duration_env(
            "HSM_LLM_STREAM_FIRST_EVENT_TIMEOUT_MS",
            DEFAULT_FIRST_EVENT_TIMEOUT_MS,
        )?;
        let idle_event_timeout = bounded_duration_env(
            "HSM_LLM_STREAM_IDLE_TIMEOUT_MS",
            DEFAULT_IDLE_EVENT_TIMEOUT_MS,
        )?;
        Ok(Self {
            route: ProviderRoutePolicy {
                reversion,
                default_max_concurrency,
                provider_max_concurrency,
            },
            stream: StreamWatchdogPolicy {
                first_event_timeout,
                idle_event_timeout,
            },
        })
    }

    pub(crate) fn build_router(
        &self,
        labels: impl IntoIterator<Item = impl Into<String>>,
    ) -> Result<ProviderRouter> {
        ProviderRouter::new(labels, self.route.clone()).map_err(Into::into)
    }

    pub(crate) fn max_concurrency_for(&self, provider: &str) -> usize {
        self.route
            .provider_max_concurrency
            .get(provider)
            .copied()
            .unwrap_or(self.route.default_max_concurrency)
    }
}

pub(crate) async fn wait_for_first_event<T>(
    stream: &mut GuardedStream<T>,
    policy: StreamWatchdogPolicy,
    provider: &str,
) -> Result<T>
where
    T: Send + 'static,
{
    match tokio::time::timeout(policy.first_event_timeout, stream.next()).await {
        Err(_) => Err(anyhow!(
            "provider `{provider}` first-event watchdog elapsed after {} ms",
            policy.first_event_timeout.as_millis()
        )),
        Ok(None) => Err(anyhow!(
            "provider `{provider}` stream ended before its first semantic event"
        )),
        Ok(Some(event)) => event,
    }
}

pub(crate) fn prepend_and_watch_idle<T>(
    first: T,
    mut stream: GuardedStream<T>,
    policy: StreamWatchdogPolicy,
    provider: String,
    permit: OwnedSemaphorePermit,
    distributed_lease: Option<Box<dyn Send>>,
) -> GuardedStream<T>
where
    T: Send + 'static,
{
    Box::pin(try_stream! {
        // Capacity is held for the full body lifetime, not merely until the
        // provider returns response headers.
        let _permit = permit;
        let _distributed_lease = distributed_lease;
        yield first;
        loop {
            match tokio::time::timeout(policy.idle_event_timeout, stream.next()).await {
                Err(_) => Err(anyhow!(
                    "provider `{provider}` idle-stream watchdog elapsed after {} ms",
                    policy.idle_event_timeout.as_millis()
                ))?,
                Ok(Some(event)) => yield event?,
                Ok(None) => break,
            }
        }
    })
}

fn parse_reversion(raw: &str) -> Result<ReversionPolicy> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "next_request" | "primary_next_request" => Ok(ReversionPolicy::NextRequest),
        "sticky" | "sticky_until_failure" => Ok(ReversionPolicy::Sticky),
        value => Err(anyhow!(
            "HSM_LLM_PROVIDER_REVERSION must be `next_request` or `sticky` (got `{value}`)"
        )),
    }
}

fn parse_provider_concurrency(raw: &str) -> Result<BTreeMap<String, usize>> {
    let mut result = BTreeMap::new();
    for entry in raw
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
    {
        let (provider, maximum) = entry.split_once('=').ok_or_else(|| {
            anyhow!("HSM_LLM_PROVIDER_CONCURRENCY entries must use provider=limit")
        })?;
        let provider = provider.trim().to_ascii_lowercase();
        if provider.is_empty() {
            return Err(anyhow!(
                "HSM_LLM_PROVIDER_CONCURRENCY contains an empty provider"
            ));
        }
        let maximum = maximum.trim().parse::<usize>().map_err(|_| {
            anyhow!("HSM_LLM_PROVIDER_CONCURRENCY limit for `{provider}` is not an integer")
        })?;
        if !(1..=1024).contains(&maximum) {
            return Err(anyhow!(
                "HSM_LLM_PROVIDER_CONCURRENCY limit for `{provider}` must be 1..=1024"
            ));
        }
        if result.insert(provider.clone(), maximum).is_some() {
            return Err(anyhow!(
                "HSM_LLM_PROVIDER_CONCURRENCY repeats provider `{provider}`"
            ));
        }
    }
    Ok(result)
}

fn bounded_usize_env(name: &str, default: usize, min: usize, max: usize) -> Result<usize> {
    let Some(raw) = std::env::var(name).ok() else {
        return Ok(default);
    };
    let value = raw
        .trim()
        .parse::<usize>()
        .map_err(|_| anyhow!("{name} must be an integer"))?;
    if !(min..=max).contains(&value) {
        return Err(anyhow!("{name} must be between {min} and {max}"));
    }
    Ok(value)
}

fn bounded_duration_env(name: &str, default_ms: u64) -> Result<Duration> {
    let value = std::env::var(name)
        .ok()
        .map(|raw| {
            raw.trim()
                .parse::<u64>()
                .map_err(|_| anyhow!("{name} must be an integer number of milliseconds"))
        })
        .transpose()?
        .unwrap_or(default_ms);
    if !(1..=MAX_WATCHDOG_TIMEOUT_MS).contains(&value) {
        return Err(anyhow!(
            "{name} must be between 1 and {MAX_WATCHDOG_TIMEOUT_MS} milliseconds"
        ));
    }
    Ok(Duration::from_millis(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{stream, StreamExt};

    #[test]
    fn deployment_config_parsers_are_explicit_and_fail_closed() {
        assert_eq!(
            parse_reversion("next_request").unwrap(),
            ReversionPolicy::NextRequest
        );
        assert_eq!(parse_reversion("sticky").unwrap(), ReversionPolicy::Sticky);
        assert!(parse_reversion("magic").is_err());

        let parsed = parse_provider_concurrency("openai=4, anthropic=2").unwrap();
        assert_eq!(parsed.get("openai"), Some(&4));
        assert_eq!(parsed.get("anthropic"), Some(&2));
        assert!(parse_provider_concurrency("openai=0").is_err());
        assert!(parse_provider_concurrency("openai=2,openai=3").is_err());
    }

    #[tokio::test]
    async fn first_event_watchdog_refuses_a_silent_stream() {
        let mut silent: GuardedStream<u8> = Box::pin(stream::pending());
        let error = wait_for_first_event(
            &mut silent,
            StreamWatchdogPolicy {
                first_event_timeout: Duration::from_millis(5),
                idle_event_timeout: Duration::from_secs(1),
            },
            "silent",
        )
        .await
        .expect_err("silent stream must time out");
        assert!(error.to_string().contains("first-event watchdog"));
    }

    #[tokio::test]
    async fn idle_watchdog_starts_after_the_first_semantic_event() {
        let router = ProviderGuardrailConfig::default()
            .build_router(["slow"])
            .unwrap();
        let permit = router.acquire(0).await.unwrap();
        let tail: GuardedStream<u8> = Box::pin(stream::pending());
        let mut guarded = prepend_and_watch_idle(
            7,
            tail,
            StreamWatchdogPolicy {
                first_event_timeout: Duration::from_secs(1),
                idle_event_timeout: Duration::from_millis(5),
            },
            "slow".to_owned(),
            permit,
            None,
        );
        assert_eq!(guarded.next().await.unwrap().unwrap(), 7);
        let error = guarded
            .next()
            .await
            .expect("watchdog emits one terminal error")
            .expect_err("silent tail must time out");
        assert!(error.to_string().contains("idle-stream watchdog"));
    }
}
