//! The middleware that feeds requests to the dashboard.

use std::time::Instant;

use actix_web::body::MessageBody;
use actix_web::dev::{ServiceRequest, ServiceResponse};
use actix_web::middleware::Next;
use actix_web::{Error, HttpRequest};

use crate::tui::data::TileRequest;

/// Records every request on the installed dashboard, with the tile it asked for when it asked for one.
pub async fn observe(
    req: ServiceRequest,
    next: Next<impl MessageBody>,
) -> Result<ServiceResponse<impl MessageBody>, Error> {
    let started = Instant::now();
    let res = next.call(req).await?;
    if let Some(dashboard) = super::installed() {
        dashboard.record(tile_request(res.request()), res.status(), started.elapsed());
    }
    Ok(res)
}

/// The tile a matched request asked for.
pub(super) fn tile_request(req: &HttpRequest) -> Option<TileRequest> {
    let info = req.match_info();
    let ids = info.get("source_ids").or_else(|| info.get("ids"))?;
    let z = info.get("z")?.parse().ok()?;
    let x = info.get("x")?.parse().ok()?;
    let y = info.get("y")?.parse().ok()?;
    Some(TileRequest {
        sources: configured_sources(req, ids),
        z,
        x,
        y,
    })
}

/// Each source and alias `ids` names, once, or none when it names one that is not configured or more than a request may.
///
/// Only configured names get a row, so the table grows with the configuration and not with what clients send.
#[cfg(feature = "_tiles")]
fn configured_sources(req: &HttpRequest, ids: &str) -> Vec<String> {
    use actix_web::web::Data;

    use crate::TileSourceManager;
    use crate::source::MAX_SOURCE_IDS_PER_REQUEST;

    let Some(manager) = req.app_data::<Data<TileSourceManager>>() else {
        return Vec::new();
    };
    let configured = manager.tile_sources();
    let mut named: Vec<String> = Vec::new();
    for (index, id) in ids.split(',').enumerate() {
        if index == MAX_SOURCE_IDS_PER_REQUEST || !configured.contains(id) {
            return Vec::new();
        }
        if !named.iter().any(|seen| seen == id) {
            named.push(id.to_owned());
        }
    }
    named
}

/// Without tile sources no request names a configured one.
#[cfg(not(feature = "_tiles"))]
fn configured_sources(_req: &HttpRequest, _ids: &str) -> Vec<String> {
    Vec::new()
}
