#![expect(clippy::print_stderr, reason = "binary entrypoint reports startup errors to stderr")]
#![cfg_attr(
    target_os = "macos",
    allow(
        linker_messages,
        reason = "remove once closed: https://github.com/rust-lang/rust/issues/159105"
    )
)]

use std::env;
use std::process::ExitCode;
#[cfg(feature = "tui")]
use std::sync::Arc;

use clap::Parser as _;
use martin::StartupResult;
#[cfg(feature = "webui")]
use martin::config::args::WebUiMode;
use martin::config::args::{Args, Command};
#[cfg(any(
    feature = "mbtiles",
    feature = "cog",
    feature = "unstable-duckdb",
    feature = "processing",
    feature = "pmtiles",
    feature = "postgres"
))]
use martin::config::file::reload::TileReloaders;
use martin::config::file::{Config, read_config};
#[cfg(feature = "_tiles")]
use martin::config::primitives::IdResolver;
use martin::config::primitives::env::OsEnv;
#[cfg(feature = "postgres")]
use martin::generate::spec;
use martin::logging::{LogFormat, ensure_library_log_levels_match, init_tracing};
#[cfg(all(feature = "rendering", target_os = "linux"))]
use martin::mesa_shader_cache::{MESA_SHADER_CACHE_DIR, MesaShaderCache};
#[cfg(feature = "_tiles")]
use martin::srv::RESERVED_KEYWORDS;
use martin::srv::new_server;
#[cfg(feature = "tui")]
use martin::tui;
#[cfg(feature = "tui")]
use tokio::sync::oneshot;
use tracing::{error, info};

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[expect(clippy::too_many_lines, reason = "the startup steps in the order they run")]
async fn start(args: Args, #[cfg(feature = "tui")] dashboard: Option<Arc<tui::Dashboard>>) -> StartupResult<()> {
    info!(martin.version = %VERSION, "Starting Martin");

    let env = OsEnv;
    let save_config = args.meta.save_config.clone();
    let mut config = if let Some(ref cfg_filename) = args.meta.config {
        info!(config.path = %cfg_filename.display(), "Using config file");
        read_config(cfg_filename, &env)?
    } else {
        info!("Config file is not specified, auto-detecting sources");
        Config::default()
    };

    args.merge_into_config(&mut config)?;
    config.finalize().await?;
    config.warn_unrecognized_keys();

    #[cfg(feature = "_tiles")]
    let resolver = IdResolver::new(RESERVED_KEYWORDS);

    #[cfg(feature = "_catalog")]
    let sources = config
        .resolve(
            #[cfg(feature = "_tiles")]
            &resolver,
        )
        .await?;
    #[cfg(any(
        feature = "mbtiles",
        feature = "cog",
        feature = "unstable-duckdb",
        feature = "processing",
        feature = "pmtiles",
        feature = "postgres"
    ))]
    let reloaders = if save_config.is_some() {
        // The saved config lists every source, so they load before it is written.
        Some(TileReloaders::init(&config, &sources.tile_manager, &resolver).await?)
    } else {
        None
    };

    if let Some(file_name) = save_config {
        config.save_to_file(
            file_name.as_path(),
            #[cfg(feature = "_tiles")]
            &sources.tile_manager,
        )?;
    } else {
        info!("Use --save-config to save or print Martin configuration.");
    }

    // Otherwise the sources load while the server starts.
    #[cfg(any(
        feature = "mbtiles",
        feature = "cog",
        feature = "unstable-duckdb",
        feature = "processing",
        feature = "pmtiles",
        feature = "postgres"
    ))]
    let loading = match reloaders {
        Some(reloaders) => {
            reloaders.start();
            None
        }
        None => Some(TileReloaders::load(
            config.clone(),
            sources.tile_manager.clone(),
            resolver.clone(),
        )),
    };

    #[cfg(feature = "webui")]
    let web_ui_mode = config.srv.web_ui.unwrap_or_default();

    let route_prefix = config.srv.route_prefix.clone();
    let (server, listen_addresses) = new_server(
        config.srv,
        #[cfg(feature = "_catalog")]
        sources,
    )?;
    let base_url = if let Some(ref prefix) = route_prefix {
        format!("http://{listen_addresses}{prefix}/")
    } else {
        format!("http://{listen_addresses}/")
    };

    #[cfg(any(
        feature = "mbtiles",
        feature = "cog",
        feature = "unstable-duckdb",
        feature = "processing",
        feature = "pmtiles",
        feature = "postgres"
    ))]
    let Some(server) = serve_while_loading(server, loading).await? else {
        return Ok(());
    };
    #[cfg(feature = "webui")]
    match web_ui_mode {
        WebUiMode::EnableForAll => info!(server.url = %base_url, "Martin server is now active"),
        WebUiMode::Enable => {
            info!(server.url = %base_url, "Martin server is now active");
            info!(
                "Web UI is only served to localhost connections. Use `--webui enable-for-all` in CLI or a config value to enable it for all connections."
            );
        }
        WebUiMode::Disable => {
            info!(
                server.url = %base_url,
                "Martin server is now active. See /catalog for available services"
            );
            info!(
                "Web UI is disabled. Use `--webui enable` or `--webui enable-for-all` in CLI or a config value to enable it."
            );
        }
    }
    #[cfg(not(feature = "webui"))]
    info!(
        server.url = %base_url,
        "Martin server is now active. See /catalog for available services"
    );

    #[cfg(feature = "tui")]
    if let Some(dashboard) = dashboard {
        dashboard.set_address(base_url);
        let (quit, quit_rx) = oneshot::channel();
        tui::run(dashboard, quit);
        tokio::select! {
            result = server => return Ok(result?),
            _ = quit_rx => {
                info!("Dashboard closed, stopping");
                return Ok(());
            }
        }
    }

    Ok(server.await?)
}

/// Serves until the sources have loaded, then hands the server back, or `None` if it stopped first.
#[cfg(any(
    feature = "mbtiles",
    feature = "cog",
    feature = "unstable-duckdb",
    feature = "processing",
    feature = "pmtiles",
    feature = "postgres"
))]
async fn serve_while_loading<S, E>(
    mut server: S,
    loading: Option<tokio::task::JoinHandle<StartupResult<()>>>,
) -> StartupResult<Option<S>>
where
    S: Future<Output = Result<(), E>> + Unpin,
    martin::StartupError: From<E>,
{
    let Some(loading) = loading else {
        return Ok(Some(server));
    };
    tokio::select! {
        result = &mut server => {
            result?;
            Ok(None)
        }
        loaded = loading => {
            loaded.expect("loading the sources panicked")?;
            Ok(Some(server))
        }
    }
}

fn main() -> ExitCode {
    // Parsed first: clap exits on `--help` or a bad argument without dropping a private shader cache directory.
    let args = Args::parse();
    if let Some(Command::Health(health)) = &args.command {
        return match martin::health::check(health) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                let mut msg = e.to_string();
                let mut source = std::error::Error::source(&e);
                while let Some(cause) = source {
                    msg = format!("{msg}: {cause}");
                    source = cause.source();
                }
                eprintln!("{msg}");
                ExitCode::FAILURE
            }
        };
    }
    #[cfg(all(feature = "rendering", target_os = "linux"))]
    let mesa_shader_cache = MesaShaderCache::detect();
    #[cfg(all(feature = "rendering", target_os = "linux"))]
    #[expect(unsafe_code, reason = "Mesa reads its shader cache dir from the environment")]
    if let Some(dir) = mesa_shader_cache.private_dir() {
        // SAFETY: the tokio runtime is not built yet, so no other thread can read the environment while it changes.
        unsafe { env::set_var(MESA_SHADER_CACHE_DIR, dir) };
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("failed to build the tokio runtime");
    let code = runtime.block_on(run(
        args,
        #[cfg(all(feature = "rendering", target_os = "linux"))]
        &mesa_shader_cache,
    ));
    if code != ExitCode::SUCCESS {
        // Exit right away, as `process::exit` did, instead of waiting for blocking tasks still running.
        runtime.shutdown_background();
    }
    code
}

#[hotpath::main]
async fn run(
    args: Args,
    #[cfg(all(feature = "rendering", target_os = "linux"))] mesa_shader_cache: &MesaShaderCache,
) -> ExitCode {
    let filter = ensure_library_log_levels_match(env::var("RUST_LOG").ok(), "martin=");

    #[cfg(feature = "mbtiles")]
    if let Some(Command::Cp(copy_args)) = args.command {
        let log_format = LogFormat::from_env();
        init_tracing(&filter, log_format, true);
        if let Err(e) = Box::pin(martin::cp::start(copy_args)).await {
            let rendered = e.render_diagnostic_with(log_format);
            if tracing::event_enabled!(tracing::Level::ERROR) {
                error!("{rendered}");
            } else {
                eprintln!("{rendered}");
            }
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    #[cfg(feature = "postgres")]
    if let Some(Command::Test(test_args)) = args.command {
        let log_format = LogFormat::from_env();
        let rust_log = env::var("RUST_LOG").unwrap_or_else(|_| "martin=error".to_owned());
        init_tracing(
            &ensure_library_log_levels_match(Some(rust_log), "martin="),
            log_format,
            false,
        );
        match Box::pin(spec::start(test_args)).await {
            Ok(true) => return ExitCode::SUCCESS,
            Ok(false) => return ExitCode::FAILURE,
            Err(e) => {
                eprintln!("{}", e.render_diagnostic_with(log_format));
                return ExitCode::from(2);
            }
        }
    }

    #[cfg(feature = "tui")]
    let use_dashboard = !args.meta.no_tui && tui::is_available();
    #[cfg(not(feature = "tui"))]
    let use_dashboard = false;
    let log_format = if use_dashboard {
        LogFormat::from_env_or(LogFormat::Pretty)
    } else {
        LogFormat::from_env()
    };
    #[cfg(feature = "tui")]
    let dashboard = if use_dashboard {
        Some(tui::install(&filter, log_format))
    } else {
        init_tracing(&filter, log_format, false);
        None
    };
    #[cfg(not(feature = "tui"))]
    init_tracing(&filter, log_format, false);
    #[cfg(all(feature = "rendering", target_os = "linux"))]
    mesa_shader_cache.log();

    let started = start(
        args,
        #[cfg(feature = "tui")]
        dashboard,
    );
    if let Err(e) = Box::pin(started).await {
        let rendered = e.render_diagnostic_with(log_format);
        #[cfg(feature = "tui")]
        let swallowed_by_dashboard = tui::is_installed();
        #[cfg(not(feature = "tui"))]
        let swallowed_by_dashboard = false;
        #[cfg(feature = "tui")]
        tui::restore_terminal();
        if tracing::event_enabled!(tracing::Level::ERROR) && !swallowed_by_dashboard {
            error!("{rendered}");
        } else {
            eprintln!("{rendered}");
        }
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
