//! The style a render loads: a style file, adjusted to reach Martin's own tiles.

use std::path::PathBuf;

use actix_web::HttpRequest;
use martin_core::styles::RenderStyle;

use crate::config::file::srv::SrvConfig;
use crate::maplibre_style::Style;
#[cfg(feature = "_tiles")]
use crate::tile_source_manager::TileSourceManager;

/// The URL Martin serves tiles under, over the connection `req` came in on, for the renderer to fetch them from.
pub(crate) fn own_tiles_url(req: &HttpRequest, srv_config: &SrvConfig) -> String {
    format!("http://{}{}", req.app_config().local_addr(), route_prefix(srv_config))
}

fn route_prefix(srv_config: &SrvConfig) -> &str {
    srv_config
        .route_prefix
        .as_deref()
        .unwrap_or_default()
        .trim_end_matches('/')
}

/// The style file at `path` as Martin's own renderer loads it.
///
/// The renderer fetches everything over HTTP and resolves no relative URL, so relative URLs,
/// which only `/style` expands for browsers, point at the address `req` came in on.
///
/// A source on this Martin that declares an MLT `encoding` while Martin serves its tiles as MVT
/// declares MVT instead. The renderer draws either, and asking for MLT would make Martin convert
/// every tile it fetches rather than serve the stored one.
///
/// A style that needs neither change loads from its file, as it did before.
pub(crate) async fn render_style(
    path: PathBuf,
    req: &HttpRequest,
    srv_config: &SrvConfig,
    #[cfg(feature = "_tiles")] tiles: &TileSourceManager,
) -> RenderStyle {
    // An unreadable or malformed style loads from its file, so the renderer reports why it fails.
    let Ok(content) = tokio::fs::read_to_string(&path).await else {
        return path.into();
    };
    let Ok(mut style) = serde_json::from_str::<Style>(&content) else {
        return path.into();
    };
    let expanded = style.expand_relative_urls(&own_tiles_url(req, srv_config));
    #[cfg(feature = "_tiles")]
    let declared = own::declare_mvt(&mut style, req.app_config().local_addr(), srv_config, tiles);
    #[cfg(not(feature = "_tiles"))]
    let declared = false;
    if !expanded && !declared {
        return path.into();
    }
    match serde_json::to_string(&style) {
        Ok(json) => RenderStyle::Json(json.into()),
        Err(_) => path.into(),
    }
}

#[cfg(feature = "_tiles")]
mod own {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

    use martin_tile_utils::Format;
    use url::{Host, Url};

    use super::route_prefix;
    use crate::config::file::srv::{DEFAULT_LISTEN_ADDRESSES, SrvConfig};
    use crate::maplibre_style::Style;
    use crate::tile_source_manager::TileSourceManager;

    /// Makes each source of `style` that asks this Martin for MVT tiles in another encoding ask for MVT.
    /// `local` is the address the render request came in on. Returns whether a source changed.
    pub(super) fn declare_mvt(
        style: &mut Style,
        local: SocketAddr,
        srv_config: &SrvConfig,
        tiles: &TileSourceManager,
    ) -> bool {
        let own = OwnAddress::new(local, srv_config);
        let sources = tiles.tile_sources();
        style.declare_mvt(|url| {
            own.source_ids(url).is_some_and(|ids| {
                sources
                    .get_sources(&ids, None)
                    .is_ok_and(|resolved| resolved.info.format == Format::Mvt)
            })
        })
    }

    /// Where the renderer reaches this Martin.
    struct OwnAddress<'a> {
        /// The address the render request came in on.
        local: SocketAddr,
        /// The loopback addresses Martin listens on. `localhost` reaches Martin when one of them does.
        loopback: Vec<IpAddr>,
        /// The route prefix, without a trailing `/`.
        prefix: &'a str,
    }

    impl<'a> OwnAddress<'a> {
        fn new(local: SocketAddr, srv_config: &'a SrvConfig) -> Self {
            let listen = srv_config
                .listen_addresses
                .as_deref()
                .unwrap_or(DEFAULT_LISTEN_ADDRESSES);
            let v4 = IpAddr::V4(Ipv4Addr::LOCALHOST);
            let v6 = IpAddr::V6(Ipv6Addr::LOCALHOST);
            let loopback = match listen.parse::<SocketAddr>().map(|addr| addr.ip()) {
                Ok(IpAddr::V4(ip)) if ip.is_unspecified() => vec![v4],
                Ok(IpAddr::V6(ip)) if ip.is_unspecified() => vec![v6],
                Ok(ip) if ip.is_loopback() => vec![ip],
                Ok(_) => Vec::new(),
                Err(_) => {
                    let localhost = listen
                        .rsplit_once(':')
                        .is_some_and(|(host, _)| host.eq_ignore_ascii_case("localhost"));
                    if localhost { vec![v4, v6] } else { Vec::new() }
                }
            };
            Self {
                local,
                loopback,
                prefix: route_prefix(srv_config),
            }
        }

        /// The comma-separated tile source ids `url` asks this Martin for, or `None` if it points elsewhere.
        ///
        /// Only an address that certainly reaches this Martin counts: its port, and either the address
        /// the render request came in on or loopback. A public hostname may front this Martin or another
        /// server, so it never counts.
        fn source_ids(&self, url: &str) -> Option<String> {
            let url = Url::parse(url).ok()?;
            if url.scheme() != "http" || url.port_or_known_default() != Some(self.local.port()) {
                return None;
            }
            let own_host = match url.host()? {
                Host::Domain(domain) => !self.loopback.is_empty() && domain.eq_ignore_ascii_case("localhost"),
                Host::Ipv4(ip) => self.is_own_ip(IpAddr::V4(ip)),
                Host::Ipv6(ip) => self.is_own_ip(IpAddr::V6(ip)),
            };
            if !own_host {
                return None;
            }
            let ids = url
                .path()
                .strip_prefix(self.prefix)?
                .strip_prefix('/')?
                .split('/')
                .next()?;
            (!ids.is_empty()).then(|| ids.to_owned())
        }

        fn is_own_ip(&self, ip: IpAddr) -> bool {
            ip == self.local.ip() || self.loopback.contains(&ip)
        }
    }

    #[cfg(test)]
    mod tests {
        use rstest::rstest;

        use super::*;

        fn config(listen: &str, route_prefix: Option<&str>) -> SrvConfig {
            SrvConfig {
                listen_addresses: Some(listen.to_owned()),
                route_prefix: route_prefix.map(ToOwned::to_owned),
                ..SrvConfig::default()
            }
        }

        #[rstest]
        #[case::loopback_ip("http://127.0.0.1:3000/points/{z}/{x}/{y}", Some("points"))]
        #[case::localhost("http://localhost:3000/points", Some("points"))]
        #[case::other_loopback_ip("http://127.0.0.2:3000/points", None)]
        #[case::ipv6_loopback("http://[::1]:3000/points", None)]
        #[case::request_address("http://10.0.0.5:3000/a,b/{z}/{x}/{y}", Some("a,b"))]
        #[case::other_port("http://127.0.0.1:8080/points", None)]
        #[case::https("https://127.0.0.1:3000/points", None)]
        #[case::public_host("http://tiles.example.com:3000/points", None)]
        #[case::other_ip("http://10.0.0.6:3000/points", None)]
        #[case::no_source("http://127.0.0.1:3000/", None)]
        fn an_address_reaching_this_martin_names_its_sources(#[case] url: &str, #[case] ids: Option<&str>) {
            let config = config("0.0.0.0:3000", None);
            let own = OwnAddress::new("10.0.0.5:3000".parse().unwrap(), &config);
            assert_eq!(own.source_ids(url).as_deref(), ids);
        }

        #[rstest]
        #[case::under_the_prefix("http://127.0.0.1:3000/tiles/points", Some("points"))]
        #[case::outside_the_prefix("http://127.0.0.1:3000/points", None)]
        #[case::prefix_as_part_of_a_name("http://127.0.0.1:3000/tilespoints", None)]
        fn the_route_prefix_comes_before_the_sources(#[case] url: &str, #[case] ids: Option<&str>) {
            let config = config("0.0.0.0:3000", Some("/tiles/"));
            let own = OwnAddress::new("127.0.0.1:3000".parse().unwrap(), &config);
            assert_eq!(own.source_ids(url).as_deref(), ids);
        }

        #[test]
        fn loopback_is_not_this_martin_when_it_listens_elsewhere() {
            let config = config("10.0.0.5:3000", None);
            let own = OwnAddress::new("10.0.0.5:3000".parse().unwrap(), &config);
            assert_eq!(own.source_ids("http://127.0.0.1:3000/points"), None);
            assert_eq!(own.source_ids("http://localhost:3000/points"), None);
            assert_eq!(own.source_ids("http://10.0.0.5:3000/points").as_deref(), Some("points"));
        }

        #[rstest]
        #[case::ipv4_all_interfaces("0.0.0.0:3000", &["127.0.0.1", "localhost"])]
        #[case::ipv6_all_interfaces("[::]:3000", &["[::1]", "localhost"])]
        #[case::ipv4_loopback("127.0.0.1:3000", &["127.0.0.1", "localhost"])]
        #[case::ipv6_loopback("[::1]:3000", &["[::1]", "localhost"])]
        #[case::other_ipv4_loopback("127.0.0.2:3000", &["127.0.0.2", "localhost"])]
        #[case::localhost("localhost:3000", &["127.0.0.1", "[::1]", "localhost"])]
        fn only_the_loopback_addresses_martin_listens_on_reach_it(#[case] listen: &str, #[case] own_hosts: &[&str]) {
            let config = config(listen, None);
            let own = OwnAddress::new("10.0.0.5:3000".parse().unwrap(), &config);
            for host in ["127.0.0.1", "127.0.0.2", "[::1]", "localhost"] {
                let ids = own.source_ids(&format!("http://{host}:3000/points"));
                let expected = own_hosts.contains(&host).then_some("points");
                assert_eq!(ids.as_deref(), expected, "{host} with listen_addresses {listen}");
            }
        }
    }
}
