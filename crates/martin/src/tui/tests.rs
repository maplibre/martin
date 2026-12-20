use std::io::Write as _;
use std::time::{Duration, Instant};

use actix_web::http::StatusCode;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use tracing::Level;

use super::data::{Dashboard, TileRequest};
use super::observer::{observe, tile_request};
use super::state::{LogSize, LogView};
use super::{Flow, press, render};
use crate::logging::LogFormat;

fn render(dashboard: &Dashboard, now: Instant, log: LogView) -> String {
    let view = dashboard.snapshot_at(now);
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).expect("a test terminal");
    terminal
        .draw(|frame| render::frame(frame, &view, log))
        .expect("a drawn frame");
    terminal.backend().to_string()
}

fn tile(source: &str, z: u8, x: u32, y: u32) -> TileRequest {
    TileRequest {
        sources: vec![source.to_owned()],
        z,
        x,
        y,
    }
}

/// A tile request that named a source that is not configured.
fn unknown_tile(z: u8, x: u32, y: u32) -> TileRequest {
    TileRequest {
        sources: Vec::new(),
        z,
        x,
        y,
    }
}

#[test]
fn a_fresh_dashboard_shows_the_address_and_an_empty_map() {
    let started = Instant::now();
    let dashboard = Dashboard::started_at(started, LogFormat::Pretty);
    dashboard.set_address("http://127.0.0.1:3000/".to_owned());

    let now = started + Duration::from_secs(5);
    insta::assert_snapshot!(render(&dashboard, now, LogView::default()));
}

#[test]
fn requests_fill_the_sources_the_map_and_the_rate() {
    let started = Instant::now();
    let dashboard = Dashboard::started_at(started, LogFormat::Pretty);
    dashboard.set_address("http://127.0.0.1:3000/".to_owned());
    writeln!(dashboard.log().writer(Level::INFO), "INFO Starting Martin").expect("a log line");
    writeln!(
        dashboard.log().writer(Level::WARN),
        "WARN Table public.points1 has no spatial index on column geom"
    )
    .expect("a log line");
    let ms = Duration::from_millis;
    let at = |seconds: u64| started + Duration::from_secs(seconds);

    // Berlin and Munich at street zooms, the whole world at zoom 2, one tile that was not there,
    // and a catalog request that is counted but has no place on the map.
    dashboard.record_at(Some(tile("berlin", 12, 2200, 1343)), StatusCode::OK, ms(12), at(1));
    dashboard.record_at(Some(tile("berlin", 13, 4401, 2686)), StatusCode::OK, ms(8), at(1));
    dashboard.record_at(Some(tile("munich", 12, 2180, 1409)), StatusCode::OK, ms(30), at(2));
    dashboard.record_at(Some(tile("world", 2, 0, 1)), StatusCode::OK, ms(3), at(2));
    dashboard.record_at(Some(tile("world", 5, 9, 12)), StatusCode::NOT_FOUND, ms(1), at(2));
    dashboard.record_at(None, StatusCode::OK, ms(1), at(3));
    dashboard.record_at(Some(tile("berlin", 14, 8802, 5373)), StatusCode::OK, ms(9), at(18));

    insta::assert_snapshot!(render(&dashboard, at(20), LogView::default()));
}

#[test]
fn requests_for_unknown_sources_are_counted_under_the_table() {
    let started = Instant::now();
    let dashboard = Dashboard::started_at(started, LogFormat::Pretty);
    dashboard.set_address("http://127.0.0.1:3000/".to_owned());
    let at = |seconds: u64| started + Duration::from_secs(seconds);

    dashboard.record_at(
        Some(tile("berlin", 12, 2200, 1343)),
        StatusCode::OK,
        Duration::ZERO,
        at(1),
    );
    for _ in 0..3 {
        dashboard.record_at(
            Some(unknown_tile(0, 0, 0)),
            StatusCode::NOT_FOUND,
            Duration::ZERO,
            at(2),
        );
    }

    let view = dashboard.snapshot_at(at(3));
    assert_eq!(view.unknown, 3);
    assert_eq!(view.sources.len(), 1, "unknown sources get no row");
    insta::assert_snapshot!(render(&dashboard, at(3), LogView::default()));
}

#[test]
fn an_expanded_log_takes_the_screen() {
    let started = Instant::now();
    let dashboard = Dashboard::started_at(started, LogFormat::Pretty);
    dashboard.set_address("http://127.0.0.1:3000/".to_owned());
    writeln!(dashboard.log().writer(Level::INFO), "INFO Starting Martin").expect("a log line");

    insta::assert_snapshot!(render(
        &dashboard,
        started + Duration::from_secs(5),
        LogView {
            size: LogSize::Expanded,
            scroll: 0,
        }
    ));
}

#[test]
fn scrolling_the_log_stops_short_of_the_newest_line() {
    let started = Instant::now();
    let dashboard = Dashboard::started_at(started, LogFormat::Pretty);
    dashboard.set_address("http://127.0.0.1:3000/".to_owned());
    for line in 1..=40 {
        writeln!(dashboard.log().writer(Level::INFO), "INFO log line {line}").expect("a log line");
    }

    let scrolled = render(
        &dashboard,
        started + Duration::from_secs(5),
        LogView {
            size: LogSize::Normal,
            scroll: 15,
        },
    );

    assert!(scrolled.contains("INFO log line 25"), "{scrolled}");
    assert!(!scrolled.contains("INFO log line 26"), "{scrolled}");
    assert!(scrolled.contains("view newer"), "{scrolled}");
}

#[test]
fn the_log_paints_the_parts_of_a_line_the_way_pretty_does() {
    let started = Instant::now();
    let dashboard = Dashboard::started_at(started, LogFormat::Pretty);
    dashboard.set_address("http://127.0.0.1:3000/".to_owned());
    writeln!(
        dashboard.log().writer(Level::INFO),
        "  2026-09-05T09:41:12.123456Z  INFO martin::srv::server: Starting Martin, port: 3000\n    at martin/src/srv/server.rs:120"
    )
    .expect("a log line");
    writeln!(
        dashboard.log().writer(Level::WARN),
        "  2026-09-05T09:41:13.654321Z  WARN martin::pg::table: Table public.points1 has no spatial index, column: \"geom\"\n    at martin/src/pg/table.rs:88\n    in martin::pg::configure with source: \"points1\""
    )
    .expect("a log line");

    let view = dashboard.snapshot_at(started + Duration::from_secs(1));
    let mut terminal = Terminal::new(TestBackend::new(110, 8)).expect("a test terminal");
    terminal
        .draw(|frame| {
            render::frame(
                frame,
                &view,
                LogView {
                    size: LogSize::Expanded,
                    scroll: 0,
                },
            );
        })
        .expect("a drawn frame");

    insta::assert_debug_snapshot!(terminal.backend().buffer());
}

#[test]
fn the_log_keeps_another_format_as_written() {
    let started = Instant::now();
    let dashboard = Dashboard::started_at(started, LogFormat::Json);
    dashboard.set_address("http://127.0.0.1:3000/".to_owned());
    writeln!(
        dashboard.log().writer(Level::INFO),
        r#"{{"timestamp":"2026-09-05T09:41:12.123456Z","level":"INFO","fields":{{"message":"Starting Martin","port":3000}},"target":"martin::srv::server"}}"#
    )
    .expect("a log line");
    writeln!(
        dashboard.log().writer(Level::WARN),
        "    at a line the pretty format would take for a note"
    )
    .expect("a log line");

    let view = dashboard.snapshot_at(started + Duration::from_secs(1));
    let mut terminal = Terminal::new(TestBackend::new(110, 6)).expect("a test terminal");
    terminal
        .draw(|frame| {
            render::frame(
                frame,
                &view,
                LogView {
                    size: LogSize::Expanded,
                    scroll: 0,
                },
            );
        })
        .expect("a drawn frame");

    insta::assert_debug_snapshot!(terminal.backend().buffer());
}

#[test]
fn clearing_forgets_the_requests_and_keeps_the_address() {
    let started = Instant::now();
    let dashboard = Dashboard::started_at(started, LogFormat::Pretty);
    dashboard.set_address("http://127.0.0.1:3000/".to_owned());
    dashboard.record_at(
        Some(tile("berlin", 12, 2200, 1343)),
        StatusCode::OK,
        Duration::ZERO,
        started,
    );
    dashboard.record_at(
        Some(unknown_tile(0, 0, 0)),
        StatusCode::NOT_FOUND,
        Duration::ZERO,
        started,
    );

    dashboard.clear();

    let view = dashboard.snapshot_at(started + Duration::from_secs(1));
    assert_eq!(view.address, "http://127.0.0.1:3000/");
    assert_eq!(view.requests, 0);
    assert_eq!(view.unknown, 0);
    assert_eq!(view.sources, [] as [super::data::SourceRow; 0]);
    assert_eq!(view.tiles, [] as [super::data::TileDot; 0]);
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

#[test]
fn quit_keys_stop_the_dashboard() {
    let dashboard = Dashboard::new(LogFormat::Pretty);
    let mut log = LogView::default();
    for code in [KeyCode::Char('q'), KeyCode::Esc] {
        assert_eq!(press(key(code), &dashboard, &mut log, 0), Flow::Quit);
    }
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(press(ctrl_c, &dashboard, &mut log, 0), Flow::Quit);
    assert_eq!(press(key(KeyCode::Char('x')), &dashboard, &mut log, 0), Flow::Continue);
}

#[test]
fn c_clears_and_l_toggles_the_log_size() {
    let dashboard = Dashboard::new(LogFormat::Pretty);
    dashboard.record(Some(tile("berlin", 1, 0, 0)), StatusCode::OK, Duration::ZERO);
    let mut log = LogView::default();

    assert_eq!(press(key(KeyCode::Char('c')), &dashboard, &mut log, 0), Flow::Continue);
    assert_eq!(dashboard.snapshot().requests, 0);

    press(key(KeyCode::Char('l')), &dashboard, &mut log, 0);
    assert_eq!(log.size, LogSize::Expanded);
    press(key(KeyCode::Char('l')), &dashboard, &mut log, 0);
    assert_eq!(log.size, LogSize::Normal);
}

#[test]
fn the_arrow_and_page_keys_scroll_within_the_log() {
    let dashboard = Dashboard::new(LogFormat::Pretty);
    let mut log = LogView::default();
    let lines = 25;

    press(key(KeyCode::Up), &dashboard, &mut log, lines);
    assert_eq!(log.scroll, 1);
    press(key(KeyCode::Char('k')), &dashboard, &mut log, lines);
    assert_eq!(log.scroll, 2);
    press(key(KeyCode::PageUp), &dashboard, &mut log, lines);
    assert_eq!(log.scroll, 12);
    press(key(KeyCode::PageUp), &dashboard, &mut log, lines);
    assert_eq!(log.scroll, 22);
    press(key(KeyCode::PageUp), &dashboard, &mut log, lines);
    assert_eq!(log.scroll, 24, "stops at the oldest line");
    press(key(KeyCode::Down), &dashboard, &mut log, lines);
    assert_eq!(log.scroll, 23);
    press(key(KeyCode::Char('j')), &dashboard, &mut log, lines);
    assert_eq!(log.scroll, 22);
    press(key(KeyCode::PageDown), &dashboard, &mut log, lines);
    assert_eq!(log.scroll, 12);
    press(key(KeyCode::End), &dashboard, &mut log, lines);
    assert_eq!(log.scroll, 0);
    press(key(KeyCode::Home), &dashboard, &mut log, lines);
    assert_eq!(log.scroll, 24);
    press(key(KeyCode::PageDown), &dashboard, &mut log, lines);
    press(key(KeyCode::PageDown), &dashboard, &mut log, lines);
    press(key(KeyCode::PageDown), &dashboard, &mut log, lines);
    assert_eq!(log.scroll, 0, "stops at the newest line");
}

#[test]
fn a_shrinking_log_pulls_the_view_back_into_range() {
    let mut log = LogView {
        size: LogSize::Normal,
        scroll: 100,
    };
    log.scroll_back(1, 10);
    assert_eq!(log.scroll, 9);
    log.scroll = 100;
    log.scroll_forward(1, 10);
    assert_eq!(log.scroll, 8);
    log.scroll_to_oldest(0);
    assert_eq!(log.scroll, 0);
    log.follow();
    assert_eq!(log.scroll, 0);
}

/// A manager serving `berlin`, `munich` and `vienna`, with `cities` combining the first two.
#[cfg(feature = "_tiles")]
fn manager() -> actix_web::web::Data<crate::TileSourceManager> {
    use martin_core::tiles::testing::TestSource;

    use crate::config::file::{OnInvalid, ResolvedProcess};

    let sources = ["berlin", "munich", "vienna"]
        .map(|id| (TestSource::empty(id).boxed(), ResolvedProcess::default()))
        .into();
    let manager = crate::TileSourceManager::from_sources(None, OnInvalid::Abort, vec![sources]);
    manager
        .tile_sources()
        .add_alias("cities".to_owned(), vec!["berlin".to_owned(), "munich".to_owned()])
        .expect("an alias of configured sources");
    actix_web::web::Data::new(manager)
}

/// What the observer makes of a request for `/{ids}/{z}/{x}/{y}` on [`manager`].
#[cfg(feature = "_tiles")]
fn observed(param: &'static str, ids: &str, z: &str) -> Option<TileRequest> {
    let req = actix_web::test::TestRequest::default()
        .app_data(manager())
        .param(param, ids.to_owned())
        .param("z", z.to_owned())
        .param("x", "4")
        .param("y", "5")
        .to_http_request();
    tile_request(&req)
}

#[actix_web::test]
async fn the_observer_reads_the_tile_from_the_matched_route() {
    use actix_web::test::TestRequest;

    let request = |z: &'static str| {
        TestRequest::default()
            .param("source_ids", "berlin")
            .param("z", z)
            .param("x", "4")
            .param("y", "5")
            .to_http_request()
    };
    let coords = tile_request(&request("3")).map(|tile| (tile.z, tile.x, tile.y));
    assert_eq!(coords, Some((3, 4, 5)));
    assert_eq!(tile_request(&request("300")), None);
    assert_eq!(tile_request(&TestRequest::default().to_http_request()), None);
}

#[cfg(feature = "_tiles")]
#[actix_web::test]
async fn the_observer_credits_only_configured_sources_and_aliases() {
    let sources = |ids: &str| observed("source_ids", ids, "3").expect("a tile request").sources;

    assert_eq!(observed("source_ids", "berlin", "3"), Some(tile("berlin", 3, 4, 5)));
    assert_eq!(observed("ids", "munich", "3"), Some(tile("munich", 3, 4, 5)));
    assert_eq!(sources("cities"), ["cities"]);
    assert_eq!(sources("munich,berlin,munich"), ["munich", "berlin"]);
    assert_eq!(sources("berlin,cities"), ["berlin", "cities"]);
    assert_eq!(sources("nowhere"), [] as [&str; 0]);
    assert_eq!(
        sources("berlin,nowhere"),
        [] as [&str; 0],
        "a composite with an unknown member"
    );
    assert_eq!(sources(&"x".repeat(30_000)), [] as [&str; 0]);
    let too_many = vec!["berlin"; crate::source::MAX_SOURCE_IDS_PER_REQUEST + 1].join(",");
    assert_eq!(sources(&too_many), [] as [&str; 0], "more ids than a request may name");
}

#[cfg(feature = "_tiles")]
#[actix_web::test]
async fn composites_and_unknown_ids_keep_the_table_to_the_configured_sources() {
    let dashboard = Dashboard::new(LogFormat::Pretty);
    let members = ["berlin", "munich", "vienna"];
    // Every ordering of every non-empty subset, as a client could combine them.
    let mut composites = Vec::new();
    for a in members {
        composites.push(a.to_owned());
        for b in members.iter().filter(|b| **b != a) {
            composites.push(format!("{a},{b}"));
            for c in members.iter().filter(|c| **c != a && *c != b) {
                composites.push(format!("{a},{b},{c}"));
            }
        }
    }
    for ids in &composites {
        dashboard.record(observed("source_ids", ids, "3"), StatusCode::OK, Duration::ZERO);
    }
    for i in 0..100 {
        dashboard.record(
            observed("source_ids", &format!("random-{i}"), "3"),
            StatusCode::NOT_FOUND,
            Duration::ZERO,
        );
    }

    let view = dashboard.snapshot();
    let rows: Vec<(&str, u64)> = view.sources.iter().map(|row| (row.id.as_str(), row.requests)).collect();
    assert_eq!(rows, [("berlin", 11), ("munich", 11), ("vienna", 11)]);
    assert_eq!(view.unknown, 100);
    assert_eq!(view.requests, 115);
}

#[actix_web::test]
async fn the_observer_passes_the_response_through() {
    use actix_web::middleware::from_fn;
    use actix_web::test::{TestRequest, call_service, init_service};
    use actix_web::{App, HttpResponse, web};

    let app = init_service(
        App::new()
            .wrap(from_fn(observe))
            .route("/{source_ids}/{z}/{x}/{y}", web::get().to(HttpResponse::Ok)),
    )
    .await;
    let res = call_service(&app, TestRequest::get().uri("/berlin/1/2/3").to_request()).await;
    assert_eq!(res.status(), StatusCode::OK);
}
