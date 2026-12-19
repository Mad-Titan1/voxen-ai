//! Logs, errors (Sentry) and traces (OpenTelemetry). Each part switches on only
//! when its setting is present, so development needs none of them.

use opentelemetry::trace::TracerProvider as _;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

/// Keep this alive for the life of the process: dropping it flushes and stops
/// Sentry and the trace exporter.
pub struct Telemetry {
    _sentry: Option<sentry::ClientInitGuard>,
    tracer: Option<opentelemetry_sdk::trace::SdkTracerProvider>,
}

impl Drop for Telemetry {
    fn drop(&mut self) {
        if let Some(t) = self.tracer.take()
            && let Err(e) = t.shutdown()
        {
            eprintln!("trace exporter shutdown: {e}");
        }
    }
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

/// Sets up logging, plus Sentry when `SENTRY_DSN` is set and OpenTelemetry traces
/// when `OTEL_EXPORTER_OTLP_ENDPOINT` is set.
#[must_use]
pub fn init(service: &str) -> Telemetry {
    let filter =
        || EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,tower_http=info".into());
    let json = env("LOG_FORMAT").as_deref() == Some("json");
    let fmt = if json {
        tracing_subscriber::fmt::layer()
            .json()
            .with_filter(filter())
            .boxed()
    } else {
        tracing_subscriber::fmt::layer()
            .with_filter(filter())
            .boxed()
    };

    let sentry_guard = env("SENTRY_DSN").map(|dsn| {
        // send_default_pii stays false: call content and numbers stay in South Africa.
        let mut opts = sentry::ClientOptions::new()
            .dsn(&dsn)
            .maybe_release(sentry::release_name!());
        if let Some(e) = env("APP_ENV") {
            opts = opts.environment(e);
        }
        sentry::init(opts)
    });
    let sentry_layer = sentry_guard
        .as_ref()
        .map(|_| sentry::integrations::tracing::ErrorLayer::new().with_filter(filter()));

    let tracer = env("OTEL_EXPORTER_OTLP_ENDPOINT").and_then(|_| {
        // The exporter reads the endpoint and headers from the standard OTEL_* variables.
        match opentelemetry_otlp::SpanExporter::builder()
            .with_http()
            .build()
        {
            Ok(exporter) => Some(
                opentelemetry_sdk::trace::SdkTracerProvider::builder()
                    .with_batch_exporter(exporter)
                    .with_resource(
                        opentelemetry_sdk::Resource::builder()
                            .with_service_name(service.to_string())
                            .build(),
                    )
                    .build(),
            ),
            Err(e) => {
                eprintln!("OpenTelemetry exporter not started: {e}");
                None
            }
        }
    });
    let otel_layer = tracer.as_ref().map(|p| {
        tracing_opentelemetry::layer()
            .with_tracer(p.tracer(service.to_string()))
            .with_filter(filter())
    });

    tracing_subscriber::registry()
        .with(fmt)
        .with(sentry_layer)
        .with(otel_layer)
        .init();
    Telemetry {
        _sentry: sentry_guard,
        tracer,
    }
}
