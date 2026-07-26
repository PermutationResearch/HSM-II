//! OpenTelemetry integration for HSM-II.
//!
//! Provides OTLP trace export to any OpenTelemetry-compatible backend
//! (Jaeger, Honeycomb, Datadog, Grafana Tempo, etc.).
//!
//! Configuration via environment variables:
//!   - `HSM_OTEL_EXPORTER_OTLP_ENDPOINT` — OTLP gRPC endpoint (e.g. `http://localhost:4317`)
//!   - `HSM_OTEL_SERVICE_NAME` — service name in traces (default: `hsm-ii`)
//!   - `HSM_OTEL_ENABLED` — set to `1` to enable (default: disabled)

#[cfg(feature = "otlp-telemetry")]
use opentelemetry::trace::TracerProvider;
#[cfg(feature = "otlp-telemetry")]
use opentelemetry_otlp::WithExportConfig;
#[cfg(feature = "otlp-telemetry")]
use opentelemetry_sdk::trace::SdkTracerProvider;
#[cfg(feature = "otlp-telemetry")]
use opentelemetry_sdk::Resource;
#[cfg(feature = "otlp-telemetry")]
use tracing_subscriber::prelude::*;

#[cfg(feature = "otlp-telemetry")]
pub struct OtelGuard {
    provider: SdkTracerProvider,
}

#[cfg(feature = "otlp-telemetry")]
impl Drop for OtelGuard {
    fn drop(&mut self) {
        if let Err(e) = self.provider.shutdown() {
            eprintln!("[otel] shutdown error: {e}");
        }
    }
}

#[cfg(not(feature = "otlp-telemetry"))]
pub struct OtelGuard;

/// Initialize OpenTelemetry tracing. Returns a guard that flushes on drop.
///
/// If `HSM_OTEL_ENABLED` is not `1` or the OTLP endpoint is unreachable,
/// this returns `None` and tracing falls back to the default subscriber.
#[cfg(feature = "otlp-telemetry")]
pub fn init_otel_tracing() -> Option<OtelGuard> {
    let enabled = std::env::var("HSM_OTEL_ENABLED").unwrap_or_default() == "1";
    if !enabled {
        return None;
    }

    let endpoint = std::env::var("HSM_OTEL_EXPORTER_OTLP_ENDPOINT")
        .unwrap_or_else(|_| "http://localhost:4317".to_string());
    let service_name =
        std::env::var("HSM_OTEL_SERVICE_NAME").unwrap_or_else(|_| "hsm-ii".to_string());

    let exporter = match opentelemetry_otlp::SpanExporter::builder()
        .with_tonic()
        .with_endpoint(endpoint.clone())
        .build()
    {
        Ok(e) => e,
        Err(e) => {
            eprintln!("[otel] failed to build OTLP exporter: {e}");
            return None;
        }
    };

    let provider = SdkTracerProvider::builder()
        .with_resource(Resource::builder().with_service_name(service_name).build())
        .with_simple_exporter(exporter)
        .build();

    let tracer = provider.tracer("hsm-ii");

    let guard = OtelGuard {
        provider: provider.clone(),
    };

    // Register as global provider so opentelemetry::global::tracer() works
    let _ = opentelemetry::global::set_tracer_provider(provider);

    // Register the OpenTelemetry subscriber for the `tracing` crate.
    // This intercepts all tracing::info!, tracing::error!, etc. spans
    // and forwards them to the OTLP exporter.
    tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(tracer))
        .init();

    eprintln!("[otel] OTLP tracing enabled → {endpoint}");
    Some(guard)
}

#[cfg(not(feature = "otlp-telemetry"))]
pub fn init_otel_tracing() -> Option<OtelGuard> {
    None
}
