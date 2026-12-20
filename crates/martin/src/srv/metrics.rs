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
        let requests_duration_seconds = HistogramVec::new(
            HistogramOpts::new(
                "http_requests_duration_seconds",
                "HTTP request duration in seconds for all requests",
            )
            .namespace("martin")
            .const_labels(const_labels),
            &LABELS,
        )?;
        registry.register(Box::new(requests_total.clone()))?;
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
        _ => "OTHER",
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

#[cfg(test)]
mod tests {
    use actix_web::test::{TestRequest, call_service, init_service, read_body};
    use actix_web::{App, HttpResponse, middleware, web};

    use super::*;

    async fn scrape(requests: impl IntoIterator<Item = (Method, &str)>) -> String {
        let metrics = HttpMetrics::new(Registry::new(), HashMap::from([("env".to_owned(), "test".to_owned())]))
            .expect("metrics register");
        let app = init_service(
            App::new()
                .app_data(Data::new(metrics))
                .wrap(middleware::from_fn(record))
                .service(get_metrics)
                .route("/{source_ids}/{z}/{x}/{y}", web::get().to(HttpResponse::Ok))
                .route("/style/{id}/{y:[0-9]+}.{format}", web::get().to(HttpResponse::Ok)),
        )
        .await;
        for (method, uri) in requests {
            call_service(&app, TestRequest::default().method(method).uri(uri).to_request()).await;
        }
        let res = call_service(&app, TestRequest::get().uri("/_/metrics").to_request()).await;
        assert_eq!(res.status(), 200);
        String::from_utf8(read_body(res).await.to_vec()).expect("metrics are utf-8")
    }

    fn requests_total(scrape: &str) -> Vec<&str> {
        scrape
            .lines()
            .filter(|line| line.starts_with("martin_http_requests_total{"))
            .collect()
    }

    #[actix_web::test]
    async fn extension_methods_share_one_method_label() {
        let long = format!("M{}", "X".repeat(10_000));
        let methods = ["FOO", "BAR", "get", long.as_str()];
        let scrape =
            scrape(methods.map(|m| (Method::from_bytes(m.as_bytes()).expect("valid token"), "/a/0/0/0"))).await;
        assert_eq!(
            requests_total(&scrape),
            [
                r#"martin_http_requests_total{endpoint="/{source_ids}/{z}/{x}/{y}",env="test",method="OTHER",status="405"} 4"#
            ]
        );
    }

    #[actix_web::test]
    async fn requests_are_labeled_by_route_pattern() {
        let scrape = scrape([
            (Method::GET, "/a/0/0/0"),
            (Method::GET, "/b/1/2/3"),
            (Method::HEAD, "/b/1/2/3"),
            (Method::GET, "/style/s/7.png"),
            (Method::GET, "/no/such/route"),
            (Method::GET, "/another/path/that/is/no/route"),
            (Method::GET, "/_/metrics"),
        ])
        .await;
        assert_eq!(
            requests_total(&scrape),
            [
                r#"martin_http_requests_total{endpoint="/_/metrics",env="test",method="GET",status="200"} 1"#,
                r#"martin_http_requests_total{endpoint="/style/{id}/{y:[0-9]+}.{format}",env="test",method="GET",status="200"} 1"#,
                r#"martin_http_requests_total{endpoint="/{source_ids}/{z}/{x}/{y}",env="test",method="GET",status="200"} 2"#,
                r#"martin_http_requests_total{endpoint="/{source_ids}/{z}/{x}/{y}",env="test",method="HEAD",status="405"} 1"#,
                r#"martin_http_requests_total{endpoint="UNKNOWN",env="test",method="GET",status="404"} 2"#,
            ]
        );
        assert!(scrape.contains(
            r#"martin_http_requests_duration_seconds_bucket{endpoint="/_/metrics",env="test",method="GET",status="200",le="+Inf"} 1"#
        ));
        assert!(scrape.contains(
            r#"martin_http_requests_duration_seconds_count{endpoint="UNKNOWN",env="test",method="GET",status="404"} 2"#
        ));
    }

    #[actix_web::test]
    async fn metrics_route_without_app_data_serves_the_default_registry() {
        let app = init_service(App::new().service(get_metrics)).await;
        let res = call_service(&app, TestRequest::get().uri("/_/metrics").to_request()).await;
        assert_eq!(res.status(), 200);
    }
}
