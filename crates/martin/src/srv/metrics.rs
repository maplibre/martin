//! Prometheus metrics of the HTTP requests Martin serves, and the route that serves all metrics.

use std::collections::HashMap;
use std::time::Instant;

use actix_web::body::MessageBody;
use actix_web::dev::{ServiceRequest, ServiceResponse};
use actix_web::error::ErrorInternalServerError;
use actix_web::http::Method;
use actix_web::middleware::Next;
use actix_web::web::Data;
use actix_web::{Error, HttpResponse, get};
use prometheus::{HistogramOpts, HistogramVec, IntCounterVec, Opts, Registry, TextEncoder};

/// Labels of both request metrics, before the configured constant labels.
const LABELS: [&str; 3] = ["endpoint", "method", "status"];

/// The `endpoint` of requests whose path matches no route.
const UNMATCHED_ENDPOINT: &str = "UNKNOWN";

/// Request counts and durations, and the registry they are served from.
pub struct HttpMetrics {
    registry: Registry,
    requests_total: IntCounterVec,
    requests_duration_seconds: HistogramVec,
}

impl HttpMetrics {
    /// Registers `martin_http_requests_total` and `martin_http_requests_duration_seconds` in `registry`,
    /// with `const_labels` on every series.
    pub fn new(registry: Registry, const_labels: HashMap<String, String>) -> prometheus::Result<Self> {
        let requests_total = IntCounterVec::new(
            Opts::new("http_requests_total", "Total number of HTTP requests")
                .namespace("martin")
                .const_labels(const_labels.clone()),
            &LABELS,
        )?;
        registry.register(Box::new(requests_total.clone()))?;
        let requests_duration_seconds = HistogramVec::new(
            HistogramOpts::new(
                "http_requests_duration_seconds",
                "HTTP request duration in seconds for all requests",
            )
            .namespace("martin")
            .const_labels(const_labels),
            &LABELS,
        )?;
        registry.register(Box::new(requests_duration_seconds.clone()))?;
        Ok(Self {
            registry,
            requests_total,
            requests_duration_seconds,
        })
    }
}

/// Middleware that counts and times every request.
///
/// No label value is taken from the request as sent: `endpoint` is the matched route pattern
/// or `UNKNOWN`, `method` a standard method name or `OTHER`, and `status` the response status.
pub async fn record(
    metrics: Data<HttpMetrics>,
    req: ServiceRequest,
    next: Next<impl MessageBody>,
) -> Result<ServiceResponse<impl MessageBody>, Error> {
    let started = Instant::now();
    let res = next.call(req).await?;
    let endpoint = res.request().match_pattern();
    let status = res.status();
    let labels = [
        endpoint.as_deref().unwrap_or(UNMATCHED_ENDPOINT),
        method_label(res.request().method()),
        status.as_str(),
    ];
    metrics
        .requests_duration_seconds
        .with_label_values(&labels)
        .observe(started.elapsed().as_secs_f64());
    metrics.requests_total.with_label_values(&labels).inc();
    Ok(res)
}

/// The `method` label: the name of a standard method, or `OTHER` for any extension method.
fn method_label(method: &Method) -> &'static str {
    match *method {
        Method::GET => "GET",
        Method::HEAD => "HEAD",
        Method::POST => "POST",
        Method::PUT => "PUT",
        Method::DELETE => "DELETE",
        Method::OPTIONS => "OPTIONS",
        Method::PATCH => "PATCH",
        Method::CONNECT => "CONNECT",
        Method::TRACE => "TRACE",
        Method::ExtensionInline(_) | Method::ExtensionAllocated(_) => "OTHER",
    }
}

/// Serves every metric in the registry in the Prometheus text format.
///
/// Without [`HttpMetrics`] app data, as in an app built from [`crate::srv::router`] alone, it serves the default registry.
#[get("/_/metrics")]
pub async fn get_metrics(metrics: Option<Data<HttpMetrics>>) -> actix_web::Result<HttpResponse> {
    let families = metrics.map_or_else(prometheus::gather, |metrics| metrics.registry.gather());
    let body = TextEncoder::new()
        .encode_to_string(&families)
        .map_err(ErrorInternalServerError)?;
    Ok(HttpResponse::Ok()
        .content_type("text/plain; version=0.0.4; charset=utf-8")
        .body(body))
}
