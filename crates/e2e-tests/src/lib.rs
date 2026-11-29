//! Test harness that runs the `martin` and `mbtiles` binaries as subprocesses and lets tests
//! assert on their output.
//! Each [`Martin`] instance serves on its own port, so tests can run in parallel; [`MbtilesCli`]
//! runs the CLI once and hands back what it printed.

#![expect(clippy::panic, reason = "tests fail by panicking")]

#[forbid(unsafe_code)]
mod cassette;
#[forbid(unsafe_code)]
mod cog;
#[forbid(unsafe_code)]
mod images;
mod martin;
#[forbid(unsafe_code)]
mod martin_cp;
#[forbid(unsafe_code)]
mod martin_health;
#[forbid(unsafe_code)]
mod martin_test;
#[forbid(unsafe_code)]
mod martin_test_generate;
#[forbid(unsafe_code)]
mod mbtiles;
#[forbid(unsafe_code)]
mod pmtiles;
#[forbid(unsafe_code)]
mod rustfs;
#[forbid(unsafe_code)]
mod statics;
#[forbid(unsafe_code)]
mod team_engine;

use std::ffi::OsString;
use std::fs::{self, File};
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use std::{env, thread};

use tempfile::TempDir;
use tokio::process::Command;

pub use crate::cassette::Cassette;
pub use crate::cog::{CogFixture, PROJECTED_CRS_GEO_KEY, tag};
pub use crate::images::{assert_image_matches, assert_images_alike, assert_images_differ};
pub use crate::martin::{
    Martin, MartinBuilder, StartError, TestResponse, mlt_dump, mlt_layers, mvt_dump, rings_from_smallest_vertex,
};
pub use crate::martin_cp::MartinCp;
pub use crate::martin_health::martin_health;
pub use crate::martin_test::MartinTest;
pub use crate::martin_test_generate::{MartinTestReview, seed_postgres};
pub use crate::mbtiles::{
    GZIP_MAGIC, MbtilesCli, PatchTile, Tile, gunzip, mbtiles_from_sql, metadata, metadata_listing, open_read_only,
    open_read_write, patch_tiles, summary, summary_filters, tile_listing, tiles,
};
pub use crate::pmtiles::{LEAFY_ZOOM, assert_pmtiles_matches_mbtiles, leafy_pmtiles, leafy_tile, vector_pmtiles};
pub use crate::rustfs::RustFs;
pub use crate::statics::StaticFiles;
pub use crate::team_engine::TeamEngine;

/// A temporary directory for a test to build its fixtures and outputs in.
#[must_use]
pub fn temp_dir() -> TempDir {
    tempfile::tempdir().expect("failed to create a temp dir")
}

/// `image` only recognizes JPEG XL once this hook is registered; every other format this crate
/// decodes is supported out of the box. The hook is process-global, so anything decoding a
/// response body or a reference fixture through `image` should call this first.
pub(crate) fn ensure_jxl_decoding_hook() {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    REGISTERED.call_once(|| {
        jxl_oxide::integration::register_image_decoding_hook();
    });
}

/// Martin subprocesses run with this as their working directory,
/// so relative fixture paths and the paths in logs are stable.
#[must_use]
pub fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("e2e-tests crate must live in crates/ under the workspace root")
        .to_path_buf()
}

/// The client certificate flags for the test database, taken from the `PGSSL*` variables in the harness's environment.
fn pg_ssl_args() -> Vec<OsString> {
    [
        ("PGSSLROOTCERT", "--ca-root-file"),
        ("PGSSLCERT", "--ssl-cert"),
        ("PGSSLKEY", "--ssl-key"),
    ]
    .into_iter()
    .filter_map(|(var, flag)| env::var_os(var).map(|path| [OsString::from(flag), path]))
    .flatten()
    .collect()
}

/// A workspace binary, run from its debug build unless `env_var` names another one.
///
/// `env_var` may hold a program plus leading arguments (e.g. a `docker run ...` invocation).
fn binary_command(env_var: &str, name: &str) -> Command {
    let mut argv = binary_argv(env_var, name).into_iter();
    let mut cmd = Command::new(argv.next().expect("a program"));
    cmd.args(argv);
    cmd
}

/// The program and leading arguments of a workspace binary, as [`binary_command`] runs it.
fn binary_argv(env_var: &str, name: &str) -> Vec<OsString> {
    if let Ok(bin) = env::var(env_var) {
        let mut parts = bin.split_whitespace();
        let Some(program) = parts.next() else {
            panic!("{env_var} must not be empty");
        };
        // CI points this at a relative path, meaning it relative to the workspace root - not
        // relative to whatever directory cargo happens to run the test binary from, which is
        // unstable across platforms and even between local runs and CI. A bare name like
        // `docker` has no separator and is left for PATH lookup.
        let program = if program.contains(['/', '\\']) && Path::new(program).is_relative() {
            workspace_root().join(program).into_os_string()
        } else {
            OsString::from(program)
        };
        return std::iter::once(program).chain(parts.map(OsString::from)).collect();
    }
    let target_dir = env::var_os("CARGO_TARGET_DIR").map_or_else(|| workspace_root().join("target"), PathBuf::from);
    let bin = target_dir
        .join("debug")
        .join(format!("{name}{}", env::consts::EXE_SUFFIX));
    assert!(
        bin.is_file(),
        "{name} binary not found at `{}`; build it first with `cargo build -p {name}`, or point {env_var} at an existing binary",
        bin.display()
    );
    vec![bin.into_os_string()]
}

/// Path of a checked-in fixture, relative to `tests/fixtures`.
#[must_use]
pub fn fixture(relative: &str) -> PathBuf {
    // `relative` may itself hold several `/`-separated components (e.g. "styles/src2"); joining
    // it as one string leaves those embedded `/`s intact next to the native separators `.join`
    // inserts, so the result mixes separators on windows. Push each component individually.
    let mut path = workspace_root().join("tests").join("fixtures");
    path.extend(relative.split('/'));
    path
}

/// Build the `tests/fixtures/mbtiles/{name}.sql` fixture into `dir` and return the file's path.
pub async fn mbtiles_fixture(dir: impl AsRef<Path>, name: &str) -> PathBuf {
    let dest = dir.as_ref().join(format!("{name}.mbtiles"));
    mbtiles_from_sql(fixture(&format!("mbtiles/{name}.sql")), &dest).await;
    dest
}

/// Round every float in `value` to ten digits, which is as far as the coordinate arithmetic behind
/// bounds agrees across platforms.
/// Snapshot filters cannot do this: they truncate the decimal digits they match, so two values a
/// single ULP apart still end up different.
pub fn round_floats(value: &mut serde_json::Value) {
    use serde_json::{Number, Value};
    match value {
        Value::Number(number) if number.is_f64() => {
            let float = number.as_f64().expect("a f64 number");
            *number = Number::from_f64((float * 1e10).round() / 1e10).expect("rounding keeps a finite float finite");
        }
        Value::Array(items) => items.iter_mut().for_each(round_floats),
        Value::Object(entries) => entries.values_mut().for_each(round_floats),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

/// A command line rendered back for an assertion message.
fn display_args(args: &[OsString]) -> String {
    args.iter()
        .map(|arg| arg.to_string_lossy())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A temporary directory for martin to watch for hot reload.
///
/// The watched directory sits one level below the root, leaving a sibling directory
/// for [`WatchedDir::install`] to stage fixtures in.
#[derive(Debug)]
pub struct WatchedDir {
    root: TempDir,
}

impl Default for WatchedDir {
    fn default() -> Self {
        Self::new()
    }
}

impl WatchedDir {
    #[must_use]
    pub fn new() -> Self {
        let root = tempfile::tempdir().expect("failed to create a temp dir");
        fs::create_dir_all(root.path().join("watch")).expect("failed to create the watched directory");
        Self { root }
    }

    /// The directory to hand to martin.
    #[must_use]
    pub fn dir(&self) -> PathBuf {
        self.root.path().join("watch")
    }

    /// A path next to the watched directory, for files martin must not pick up.
    #[must_use]
    pub fn outside(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    /// Copy `src` into the watched directory as `name`, appearing in a single step.
    ///
    /// Copying straight into place lets the reload watcher read a half-written file.
    /// Staging inside the watched directory is not enough either: the watcher observes the staging
    /// file and warns when it is renamed away mid-scan.
    /// The staging path is therefore a sibling of the watched directory, which shares its
    /// filesystem, so the rename into it is atomic.
    pub fn install(&self, src: impl AsRef<Path>, name: &str) {
        let src = src.as_ref();
        let staging = self.outside(&format!("{name}.staging"));
        fs::copy(src, &staging)
            .unwrap_or_else(|e| panic!("failed to stage {} at {}: {e}", src.display(), staging.display()));
        let dest = self.dir().join(name);
        // Antivirus scanning the freshly staged file can briefly hold it locked on Windows,
        // so the rename can transiently fail with access denied; a short retry clears it.
        // This does not help when martin itself already has `dest` open (e.g. replacing a
        // source file it is actively serving): that lock does not clear on its own, so tests
        // doing that are `#[cfg(not(windows))]`.
        for attempt in 1.. {
            match fs::rename(&staging, &dest) {
                Ok(()) => break,
                Err(_) if attempt < 20 => thread::sleep(Duration::from_millis(100)),
                Err(e) => panic!("failed to move {} into {}: {e}", staging.display(), dest.display()),
            }
        }
    }

    /// Copy `src` into the watched directory as `name` before martin is started, so the file is
    /// picked up by config resolution rather than by a watcher event.
    pub fn seed(&self, src: impl AsRef<Path>, name: &str) {
        let (src, dest) = (src.as_ref(), self.dir().join(name));
        fs::copy(src, &dest)
            .unwrap_or_else(|e| panic!("failed to seed {} with {}: {e}", dest.display(), src.display()));
    }

    /// Bump the modification time of a watched file, as `touch` does.
    pub fn touch(&self, name: &str) {
        let path = self.dir().join(name);
        let mut options = File::options();
        options.write(true);
        // pmtiles keeps writers off an open archive on Windows, so ask only for FILE_WRITE_ATTRIBUTES
        #[cfg(windows)]
        options.access_mode(0x100);
        options
            .open(&path)
            .and_then(|file| file.set_modified(SystemTime::now()))
            .unwrap_or_else(|e| panic!("failed to touch {}: {e}", path.display()));
    }

    pub fn remove(&self, name: &str) {
        let path = self.dir().join(name);
        fs::remove_file(&path).unwrap_or_else(|e| panic!("failed to remove {}: {e}", path.display()));
    }
}
