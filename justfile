#!/usr/bin/env just --justfile

set shell := ['bash', '-c']

# Import demo sub-justfile as a module
mod demo 'demo/justfile'

# Import map-tile-toolkit sub-justfile as a module
mod toolkit 'crates/map-tile-toolkit/justfile'

# Import martin-ui sub-justfile as a module
mod ui 'crates/martin-ui/justfile'

# list of features we deem stable for release packaging (also the default feature set)
stable_features := 'cog,lambda,mbtiles,metrics,ogcapi,osm,passthrough,pmtiles,postgres,processing,resources,shapefile,tui,webui'
# stable_features plus features needing controlled native deps; ships in the `-full` image and tarballs
full_features := stable_features + ',rendering'

# Release binaries for x86_64 require at least x86-64-v3 (Intel Haswell / AMD Excavator, 2015+)
# Set LEGACY_CPU=1 to build for the baseline x86-64 instead (the `legacycpu` release artefacts)
x86_cpu_flag := if env('LEGACY_CPU', '') != '' { '' } else { '-C target-cpu=x86-64-v3' }
# Benchmarks build for the host, so they must use the same CPU level as the release binaries to measure what users get
bench_rustflags := if arch() == 'x86_64' { x86_cpu_flag } else { '' }
extra_features := if env('EXTRA_FEATURES', '') != '' { '--features ' + quote(env('EXTRA_FEATURES')) } else { '' }

# How to call the current just executable. Note that just_executable() may have `\` in Windows paths, so we need to quote it.
just := quote(just_executable())
# cargo-binstall needs a workaround due to caching when used in CI
binstall_args := if env('CI', '') != '' { '--no-confirm --no-track --disable-telemetry' } else { '' }
insta_test := 'cargo insta test --test-runner nextest --disable-nextest-doctest --accept --force-update-snapshots'

# if running in CI, treat warnings as errors by setting CARGO_BUILD_WARNINGS to 'deny' unless it is already set
# Use `CI=true just ci-test` to run the same tests as in GitHub CI.
# Use `just env-info` to see the current value of CARGO_BUILD_WARNINGS
ci_mode := if env('CI', '') != '' { '1' } else { '' }
export CARGO_BUILD_WARNINGS := env('CARGO_BUILD_WARNINGS', if ci_mode == '1' { 'deny' } else { 'warn' })
export RUST_BACKTRACE := env('RUST_BACKTRACE', if ci_mode == '1' { '1' } else { '0' })

# Build in release mode by default. Set RELEASE_MODE='' to build in debug mode (used for PRs in CI to reduce build time).
# Use `RELEASE_MODE= just build-release <target>` to build in debug mode locally.
release_mode := if env('RELEASE_MODE', '1') != '' { '1' } else { '' }

#export RUST_LOG := 'debug'
#export RUST_LOG := 'sqlx::query=info,trace'

#export DATABASE_URL='postgres://postgres:postgres@localhost:5411/db'

# Set additional database connection parameters, e.g.   just  PGPARAMS='keepalives=0&keepalives_idle=15'  psql
PGPARAMS := ''
PGPORT := '5411'

export DATABASE_URL := env('DATABASE_URL', 'postgres://postgres:postgres@localhost:' + PGPORT + '/db' + (if PGPARAMS != '' { '?' + PGPARAMS } else { '' }))
export CARGO_TERM_COLOR := 'always'

# Set the AWS region for testing pmtiles from S3
export AWS_REGION := 'eu-central-1'

@_default:
    {{ just }} --list

# Run benchmark tests
bench: fetch
    RUSTFLAGS="$RUSTFLAGS {{ bench_rustflags }}" cargo bench --bench sources
    RUSTFLAGS="$RUSTFLAGS {{ bench_rustflags }}" cargo bench -p martin-core --bench geojson_tiles
    open target/criterion/report/index.html

# Run HTTP requests benchmark using OHA tool. Use with `just bench-server`.
bench-http requests='10m' pg_requests='500k': (cargo-install 'oha')
    @echo "ATTENTION: Make sure Martin was started with    just bench-server"
    @echo "Warming up..."
    oha --latency-correction -n 200            --no-tui http://localhost:3000/feature_collection_1/0/0/0 > /dev/null
    oha --latency-correction -n {{ requests }}            http://localhost:3000/feature_collection_1/0/0/0
    oha --latency-correction -n 100            --no-tui http://localhost:3000/function_zxy_query/18/235085/122323 > /dev/null
    oha --latency-correction -n {{ pg_requests }}         http://localhost:3000/function_zxy_query/18/235085/122323
    oha --latency-correction -n 100            --no-tui -H 'Accept: application/vnd.maplibre-tile' http://localhost:3000/function_zxy_query/18/235085/122323 > /dev/null
    oha --latency-correction -n {{ pg_requests }}         -H 'Accept: application/vnd.maplibre-tile' http://localhost:3000/function_zxy_query/18/235085/122323
    oha --latency-correction -n 200            --no-tui http://localhost:3000/png/0/0/0 > /dev/null
    oha --latency-correction -n {{ requests }}            http://localhost:3000/png/0/0/0
    oha --latency-correction -n 200            --no-tui http://localhost:3000/stamen_toner__raster_CC-BY-ODbL_z3/0/0/0 > /dev/null
    oha --latency-correction -n {{ requests }}            http://localhost:3000/stamen_toner__raster_CC-BY-ODbL_z3/0/0/0

# Start release-compiled Martin server and a test database
bench-server: fetch start prepare-mbtiles
    RUSTFLAGS="$RUSTFLAGS {{ bench_rustflags }}" cargo run --release -- tests/fixtures/mbtiles tests/fixtures/pmtiles tests/fixtures/geojson {{ quote(DATABASE_URL) }}

# Build martin with hotpath profiling support (pass e.g. `--features hotpath-cloud`)
build-hotpath *args: fetch
    RUSTFLAGS="$RUSTFLAGS --cfg tokio_unstable {{ bench_rustflags }}" cargo build --release --features hotpath {{ args }}

# Run one hotpath benchmark, or all of them (see tests/bench/justfile). Extra args go to the build, e.g. `--features hotpath-cloud`. Used by the hotpath benchmark CI workflow.
bench-hotpath scenario='all' *args: start (build-hotpath args) prepare-mbtiles (cargo-install 'oha')
    {{ just }} --justfile tests/bench/justfile --working-directory . {{ scenario }}

# Regenerate configs' JSON Schema, HTTP OpenAPI spec, and TS types
gen-schemas: fetch
    #!/usr/bin/env bash
    set -euo pipefail
    mkdir -p schemas
    # With `rendering`, the spec covers the static-render routes a `-full` release build serves.
    cargo build --quiet --features unstable-schemas,rendering --bin gen-schemas
    gen="${CARGO_TARGET_DIR:-target}/debug/gen-schemas"
    "$gen" --target config      > schemas/config.json
    # The annotated config doc (markdown wrapping a fenced YAML block) is
    # derived from `schemas/config.json` and the `#[schemars(example = ...)]`
    # attributes - keep it generated and version-controlled so editors can lean
    # on it as a starting point.
    "$gen" --target config-doc  > docs/content/files/generated_config.md
    # Inside the crate, which embeds it to serve at `/ogc/api`.
    "$gen" --target openapi     > crates/martin/openapi.json
    # Regenerate `crates/martin-ui/src/lib/types.gen.ts` from the freshly
    # written `crates/martin/openapi.json`. Kept after the cargo runs so the spec
    # is up-to-date by the time `openapi-typescript` reads it.
    {{ just }} ui::gen-ui-types
    crates/martin-ui/node_modules/.bin/biome check --write schemas/config.json crates/martin/openapi.json

# Validate the generated config + OpenAPI schemas: that they are themselves
# well-formed (against the JSON Schema 2020-12 metaschema and the OpenAPI 3.1
# spec), and that the real config fixtures shipped with martin pass the
# generated config schema. Requires `uv` (provides `uvx`).
test-schemas:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ ! -f schemas/config.json || ! -f crates/martin/openapi.json ]]; then
        echo "schemas/config.json or crates/martin/openapi.json missing - run 'just gen-schemas' first" >&2
        exit 1
    fi

    echo "::group::Validate config JSON Schema is itself a valid JSON Schema"
    uvx --from check-jsonschema check-jsonschema \
        --check-metaschema schemas/config.json
    echo "::endgroup::"

    echo "::group::Validate OpenAPI document against the OpenAPI 3.1 spec"
    uvx --from openapi-spec-validator openapi-spec-validator \
        crates/martin/openapi.json
    echo "::endgroup::"

    echo "::group::Validate real config fixtures against the config schema"
    # The `save_config` snapshots are the post-resolved configs Martin writes via
    # `--save-config`, with no env-substitution placeholders, so they are clean
    # inputs for schema validation. If a real config doesn't validate, the schema
    # is wrong, not the config. Each snapshot carries an insta header ending in a
    # `---` line, which is dropped to leave the config itself.
    fixtures=(
        crates/e2e-tests/tests/snapshots/save_config__every_discovered_source_and_resource_is_spelled_out.snap
        crates/e2e-tests/tests/snapshots/save_config__every_documented_setting_survives_the_round_trip.snap
    )
    for f in "${fixtures[@]}"; do
        if [[ -f "$f" ]]; then
            tmp=$(mktemp --suffix=.yaml)
            awk 'body { print; next } NR > 1 && /^---$/ { body=1 }' "$f" > "$tmp"
            echo "  -> $f (YAML extracted to $tmp)"
            uvx --from check-jsonschema check-jsonschema \
                --schemafile schemas/config.json "$tmp"
            rm -f "$tmp"
        else
            echo "missing $f aborting"
            exit 1
        fi
    done
    echo "::endgroup::"

    # The auto-generated docs example is markdown wrapping a fenced YAML
    # block; extract the YAML and validate it so we catch drift between the
    # schemars derives and the codegen renderer.
    echo "::group::Validate the generated docs example against the config schema"
    doc='docs/content/files/generated_config.md'
    if [[ -f "$doc" ]]; then
        tmp=$(mktemp --suffix=.yaml)
        # Strip everything outside the first ```yaml ... ``` fence.
        awk '
            /^```yaml/  { in_block=1; next }
            /^```/      { if (in_block) { exit } }
            in_block    { print }
        ' "$doc" > "$tmp"
        echo "  -> $doc (YAML extracted to $tmp)"
        uvx --from check-jsonschema check-jsonschema \
            --schemafile schemas/config.json "$tmp"
        rm -f "$tmp"
    else
        echo "missing $doc aborting"
        exit 1
    fi
    echo "::endgroup::"

# Run all tests and save their output as the new expected output (ordering is important)
bless:
    #!/usr/bin/env bash
    set -euo pipefail

    echo "Blessing unit tests"
    for target in restart bless-insta toolkit::bless ui::bless bless-pg; do
      echo "::group::just $target"
      {{ just }} $target
      echo "::endgroup::"
    done

    echo "Blessing end-to-end tests"
    for target in bless-e2e bless-cog bless-duckdb {{ if os() == "linux" { "bless-rendering" } else { "" } }}; do
      echo "::group::just $target"
      {{ just }} $target
      echo "::endgroup::"
    done

# Run insta snapshot tests and save their output as the new expected output.
bless-insta *args: fetch (cargo-install 'cargo-nextest') (cargo-install 'cargo-insta')
    {{ insta_test }} --all-targets --workspace --exclude map-tile-toolkit --exclude martin-vendored-cql2 --features martin/unstable-mlt-v2,martin-e2e-tests/test-mlt-v2 {{ args }}

# Bless the end-to-end tests, including the ones that need the PostgreSQL database
bless-e2e *args: fetch start (cargo-install 'cargo-nextest') (cargo-install 'cargo-insta')
    cargo build --package martin --package mbtiles --features martin/unstable-mlt-v2
    {{ insta_test }} --package martin-e2e-tests --features test-pg,test-mlt-v2 {{ args }}

bless-pg: fetch start (cargo-install 'cargo-nextest') (cargo-install 'cargo-insta')
    {{ insta_test }} --features test-pg,unstable-mlt-v2 --no-default-features --test pg_function_source_test --test pg_reload_test --test pg_server_test --test pg_table_source_test --test pg_generate_test --test pg_where_pushdown_test --test pg_engine_serve_test --test pg_test_command_test
    {{ insta_test }} --features test-pg,unstable-mlt-v2 --no-default-features --package martin --lib
    {{ insta_test }} --features test-pg --package martin-core --no-default-features --lib

# Bless the COG/GeoTIFF tests, including the end-to-end ones
bless-cog: fetch (cargo-install 'cargo-nextest') (cargo-install 'cargo-insta')
    {{ insta_test }} -p cog-tiles --all-features
    {{ insta_test }} -p martin --features cog --no-default-features --lib
    {{ insta_test }} -p martin-core --features cog --no-default-features --lib
    cargo build --package martin --no-default-features --features cog
    {{ insta_test }} --package martin-e2e-tests --features test-cog --test cog

# Bless the DuckDB/GeoParquet tests, including the end-to-end ones
bless-duckdb: fetch (cargo-install 'cargo-nextest') (cargo-install 'cargo-insta')
    {{ insta_test }} -p martin -p martin-core --no-default-features --features martin/test-duckdb,martin-core/unstable-duckdb --lib --test duckdb_test
    cargo build -p martin -p martin-core --no-default-features --features martin/test-duckdb,martin-core/unstable-duckdb --bin martin --test duckdb_test
    {{ insta_test }} --package martin-e2e-tests --features test-duckdb --test duckdb

# Bless the style rendering and OGC API - Maps tests end-to-end
[linux]
bless-rendering: fetch (cargo-install 'cargo-nextest') (cargo-install 'cargo-insta')
    cargo build --package martin --no-default-features --features ogcapi,cog,mbtiles,pmtiles,rendering
    {{ insta_test }} --package martin-e2e-tests --features test-rendering,test-ogc-maps --test rendering --test ogc_maps

# Build binaries for a target. Always strips debug info and the symbol table.
# Set RELEASE_MODE='' to build in debug mode (used for PRs in CI to reduce build time).
# Pass true as the second argument for optimized native Linux Docker binaries.
build-release target pgo='false': fetch ui::build
    #!/usr/bin/env bash
    set -euo pipefail
    pgo={{ quote(pgo) }}
    # on debian we need to build a deb package
    if [[ "$pgo" == true ]]; then
        {{ just }} pgo-build {{ quote(target) }}
    elif [[ "{{ target }}" == "debian-x86_64" ]]; then
        {{ just }} build-deb target/debian/debian-x86_64.deb
    else
        rustup target add {{ target }}
        export CARGO_TARGET_{{ shoutysnakecase(target) }}_RUSTFLAGS='-C strip=symbols {{ if target =~ '^x86_64' { x86_cpu_flag } else { '' } }}'
        cargo build {{ if release_mode == '1' { '--release' } else { '' } }} --target {{ target }} --package mbtiles --locked
        cargo build {{ if release_mode == '1' { '--release' } else { '' } }} --target {{ target }} --package martin --locked {{ extra_features }}
    fi

# Install PGO tooling on native Ubuntu/Debian hosts. x86 BOLT matches Rust's LLVM.
[linux]
pgo-install target:
    #!/usr/bin/env bash
    set -euo pipefail
    target={{ quote(target) }}
    rustup component add llvm-tools-preview
    cargo install cargo-pgo --version 0.3.0 --locked
    {{ just }} apt-install sqlite3 postgresql-client
    if [[ "$target" == x86_64-unknown-linux-gnu ]]; then
        llvm_major=$(rustc -vV | sed -n 's/^LLVM version: \([0-9]*\).*/\1/p')
        source /etc/os-release
        curl -fsSL https://apt.llvm.org/llvm-snapshot.gpg.key | sudo tee /usr/share/keyrings/llvm.asc > /dev/null
        echo "deb [signed-by=/usr/share/keyrings/llvm.asc] https://apt.llvm.org/$VERSION_CODENAME/ llvm-toolchain-$VERSION_CODENAME-$llvm_major main" | sudo tee /etc/apt/sources.list.d/llvm.list
        sudo apt-get update
        sudo apt-get install -y "bolt-$llvm_major"
        sudo ln -sf "/usr/bin/llvm-bolt-$llvm_major" /usr/local/bin/llvm-bolt
        sudo ln -sf "/usr/bin/merge-fdata-$llvm_major" /usr/local/bin/merge-fdata
        sudo ln -sf "/usr/lib/llvm-$llvm_major/lib/libbolt_rt_instr.a" /usr/local/lib/libbolt_rt_instr.a
    fi

# Build and stage native Linux Docker binaries with PGO and, on x86, BOLT.
# Run `just pgo-install <target>` first and provide an initialized DATABASE_URL.
[linux]
pgo-build target: fetch ui::build prepare-mbtiles
    #!/usr/bin/env bash
    set -euo pipefail
    target={{ quote(target) }}
    target_dir="${CARGO_TARGET_DIR:-target}"
    binary="$target_dir/$target/release/martin"
    export RUSTFLAGS="${RUSTFLAGS:-} -C strip=none"
    if [[ "$target" == x86_64-unknown-linux-gnu && -z "${LEGACY_CPU:-}" ]]; then
        export RUSTFLAGS="$RUSTFLAGS -C target-cpu=x86-64-v3"
    fi
    cargo build --release --target "$target" --package mbtiles --locked
    cargo pgo build -- --target "$target" --package martin --bin martin --locked {{ extra_features }}
    {{ just }} pgo-train "$binary"
    # BOLT rejects ARM Cortex-A53 linker veneers. Keep the ARM image on PGO.
    if [[ "$target" == x86_64-unknown-linux-gnu ]]; then
        cargo pgo bolt build --with-pgo -- --target "$target" --package martin --bin martin --locked {{ extra_features }}
        {{ just }} pgo-train "$binary-bolt-instrumented"
        cargo pgo bolt optimize --with-pgo -- --target "$target" --package martin --bin martin --locked {{ extra_features }}
        binary="$binary-bolt-optimized"
    else
        cargo pgo optimize -- --target "$target" --package martin --bin martin --locked {{ extra_features }}
    fi
    mkdir -p target_releases
    cp "$binary" target_releases/martin
    cp "$target_dir/$target/release/mbtiles" target_releases/mbtiles
    strip target_releases/martin target_releases/mbtiles

# Train an instrumented Martin binary using the existing HTTP benchmark fixtures.
[linux]
pgo-train binary:
    #!/usr/bin/env bash
    set -euo pipefail
    target_dir="${CARGO_TARGET_DIR:-target}"
    {{ quote(binary) }} --cache-size 0 --workers 2 --shutdown-timeout 5 tests/fixtures/mbtiles tests/fixtures/pmtiles tests/fixtures/geojson "$DATABASE_URL" > "$target_dir/pgo-training.log" 2>&1 &
    server=$!
    trap 'kill -TERM "$server" 2>/dev/null || true; wait "$server" || true' EXIT
    for _attempt in {1..60}; do
        kill -0 "$server"
        if curl -fsS http://localhost:3000/health > /dev/null; then break; fi
        sleep 1
    done
    curl -fsS http://localhost:3000/health > /dev/null
    {{ just }} bench-http 20000 20000
    kill -TERM "$server"
    wait "$server"
    trap - EXIT

# Build `-full` binaries (adds rendering). Linux gnu, macOS and Windows only.
build-release-full target: fetch ui::build
    #!/usr/bin/env bash
    set -euo pipefail
    rustup target add {{ target }}
    export CARGO_TARGET_{{ shoutysnakecase(target) }}_RUSTFLAGS='-C strip=symbols {{ if target =~ '^x86_64' { x86_cpu_flag } else { '' } }}'
    cargo build {{ if release_mode == '1' { '--release' } else { '' } }} --target {{ target }} --package mbtiles --locked
    cargo build {{ if release_mode == '1' { '--release' } else { '' } }} --target {{ target }} --package martin --locked --no-default-features --features {{ full_features }} {{ extra_features }}

# Build debian package
# Note: the rendering feature is not packaged yet.
build-deb output: fetch ui::build (cargo-install 'cargo-deb')
    {{ just }} apt-install dpkg dpkg-dev liblzma-dev
    RUSTFLAGS='-C strip=symbols {{ x86_cpu_flag }}' cargo deb -v -p martin {{ if release_mode == '1' { '' } else { '--profile dev' } }} --output {{ output }} -- --no-default-features --features {{ stable_features }} {{ extra_features }}

# Cross-compile for a musl or FreeBSD target using zigbuild
# Set RELEASE_MODE='' to build in debug mode (used for PRs in CI to reduce build time).
# Note: the rendering feature is excluded; it is untested on musl and FreeBSD.
# -A linker_messages: rustc passes -Wl,-O1 to cc-flavored linkers at opt-level 2+, and zig's linker has no -O levels so it always warns on it.
# Unfixed rustc bug, remove once closed: https://github.com/rust-lang/rust/issues/158192
build-release-zig target: fetch ui::build
    #!/usr/bin/env bash
    set -euo pipefail
    rustup target add {{ target }}
    export CARGO_TARGET_{{ shoutysnakecase(target) }}_RUSTFLAGS='-C strip=symbols -A linker_messages {{ if target =~ '^x86_64' { x86_cpu_flag } else { '' } }}'
    cargo zigbuild {{ if release_mode == '1' { '--release' } else { '' } }} --target {{ target }} --package mbtiles --locked
    cargo zigbuild {{ if release_mode == '1' { '--release' } else { '' } }} --target {{ target }} --package martin --locked --no-default-features --features {{ stable_features }} {{ extra_features }}

# Move build artifacts to target_releases directory
move-artifacts target:
    #!/usr/bin/env bash
    set -euo pipefail
    mkdir -p target_releases
    build_dir={{ if release_mode == '1' { 'release' } else { 'debug' } }}

    if [[ "{{ target }}" == "debian-x86_64" ]]; then
        mv target/debian/*.deb target_releases/
    else
        if [[ "{{ target }}" == "x86_64-pc-windows-msvc" ]]; then
            mv target/{{ target }}/"$build_dir"/martin.exe target_releases/
            mv target/{{ target }}/"$build_dir"/mbtiles.exe target_releases/
        else
            mv target/{{ target }}/"$build_dir"/martin target_releases/
            mv target/{{ target }}/"$build_dir"/mbtiles target_releases/
        fi
    fi

# Quick compile without building a binary. Pass e.g. `--partition 1/4` to run only a subset of the feature matrix
check *args: fetch (cargo-install 'cargo-hack')
    cargo hack --exclude-features _tiles,_catalog,_file_kinds,_object_store,_process,_raster,_neighbourhood,hotpath,hotpath-alloc,hotpath-cloud,hotpath-callgrind,hotpath_tui,unstable-schemas,test-duckdb,test-s3,test-pg check --all-targets --each-feature --workspace --exclude martin-e2e-tests {{ args }}

# Verify cargo-binstall metadata resolves correctly
check-binstall: fetch (cargo-install 'cargo-binstall')
    cargo binstall martin --manifest-path crates/martin/Cargo.toml --dry-run --no-confirm

# Test documentation generation
check-doc: docs-build

# Run all tests as expected by CI
ci-test: env-info restart test-fmt clippy check-doc test check && assert-git-is-clean

# Perform  cargo clean  to delete all build files
clean: stop ui::clean
    cargo clean -p static-files
    cargo clean

# Run cargo clippy to lint the code
clippy *args: fetch
    cargo clippy --workspace --all-targets --features martin/unstable-duckdb,martin/rendering {{ args }}

# Validate markdown URLs with markdown-link-check
clippy-md:
    docker run --rm -v ${PWD}:/workdir --entrypoint sh ghcr.io/tcort/markdown-link-check -c \
      'echo -e "/workdir/README.md\n$(find /workdir/docs/content -name "*.md")" | tr "\n" "\0" | xargs -0 -P 5 -n1 -I{} markdown-link-check --config /workdir/.github/files/markdown.links.config.json {}'

# folders ignored from coverage
coverage_ignore_regex := '^crates/e2e-tests/src/'

# Generate code coverage report. Will install `cargo llvm-cov` if missing.
coverage *args='--no-clean --open': fetch (cargo-install 'cargo-llvm-cov') clean start
    #!/usr/bin/env bash
    set -euo pipefail
    if ! rustup component list | grep llvm-tools-preview > /dev/null; then \
        echo "llvm-tools-preview could not be found. Installing..." ;\
        rustup component add llvm-tools-preview ;\
    fi

    source <(cargo llvm-cov show-env --export-prefix)
    cargo llvm-cov clean --workspace

    echo "::group::Unit tests"
    {{ just }} test-cargo --all-targets
    {{ just }} toolkit::test
    {{ just }} test-pg
    echo "::endgroup::"

    # echo "::group::Documentation tests"
    # {{ just }} test-doc <- deliberately disabled until --doctest for cargo-llvm-cov does not hang indefinitely
    # echo "::endgroup::"

    {{ just }} test-e2e

    cargo llvm-cov report --ignore-filename-regex {{ quote(coverage_ignore_regex) }} {{ args }}

# Append the cargo-llvm-cov environment to `file` ($GITHUB_ENV), instrumenting every later CI step
coverage-env file: fetch (cargo-install 'cargo-llvm-cov')
    #!/usr/bin/env bash
    set -euo pipefail
    if ! rustup component list --installed | grep llvm-tools > /dev/null; then
        echo "llvm-tools-preview could not be found. Installing..."
        rustup component add llvm-tools-preview
    fi

    cargo llvm-cov clean --profraw-only
    cargo llvm-cov show-env | sed "s/'//g" >> {{ quote(file) }}

# Write the coverage recorded since `coverage-env` to `target/lcov-<suite>.info`
coverage-report suite:
    cargo llvm-cov report --lcov --ignore-filename-regex {{ quote(coverage_ignore_regex) }} --output-path target/lcov-{{ suite }}.info

# Merge the per-suite lcov reports in `dir` into one Cobertura report, unioning their hits
coverage-merge dir='target/coverage' out='target/cobertura.xml': (cargo-install 'grcov')
    grcov {{ quote(dir) }} --source-dir . --output-types cobertura --output-path {{ quote(out) }}

# Bulk copy tiles into an mbtiles file
cp *args: fetch
    cargo run --bin martin -- cp {{ args }}

# Start Martin server and open a test page (not the integrated UI)
debug-page *args: start
    open tests/debug.html  # run will not exit, so open debug page first
    {{ just }} run {{ args }}

# Build and run martin docker image
docker-run *args=quote(DATABASE_URL):
    docker run -it --rm --net host -e DATABASE_URL -v $PWD/tests:/tests ghcr.io/maplibre/martin:2.1.0 {{ args }}

# Build and run martin documentation
docs:
    uvx zensical serve --open

# Build martin documentation
docs-build:
    docker run --rm -v ${PWD}:/docs zensical/zensical:latest build --strict
# Print environment info
env-info:
    @echo "Running {{ if ci_mode == '1' { 'in CI mode' } else { 'in dev mode' } }} / {{ if release_mode == '1' { 'release mode' } else { 'debug mode' } }} on {{ os() }} / {{ arch() }}"
    @echo "PWD {{ justfile_directory() }}"
    {{ just }} --version
    rustc --version
    cargo --version
    @if [ "$(uname)" != "FreeBSD" ]; then rustup --version; fi
    @echo "CARGO_BUILD_WARNINGS='$CARGO_BUILD_WARNINGS'"
    @echo "RUST_BACKTRACE='$RUST_BACKTRACE'"
    npm --version
    node --version

# Reformat all code `cargo fmt`. If nightly is available, use it for better results
fmt:
    #!/usr/bin/env bash
    set -euo pipefail
    if (rustup toolchain list | grep nightly && rustup component list --toolchain nightly | grep rustfmt) &> /dev/null; then
        echo 'Reformatting Rust code using nightly Rust fmt to sort imports'
        cargo +nightly fmt --all -- --config imports_granularity=Module,group_imports=StdExternalCrate
    else
        echo 'Reformatting Rust with the stable cargo fmt.  Install nightly with `rustup install nightly` for better results'
        cargo fmt --all
    fi

# Spellcheck the docs using cspell
spellcheck *args:
    npx --yes cspell@10.1.1 lint --no-progress {{ args }}

# Reformat markdown files using markdownlint-cli2
fmt-md:
    docker run --rm -v $PWD:/workdir davidanson/markdownlint-cli2 --config /workdir/.github/files/config.markdownlint-cli2.jsonc --fix

# Reformat all SQL files using docker
fmt-sql:
    docker run -it --rm -v $PWD:/sql sqlfluff/sqlfluff:latest fix --dialect=postgres --exclude-rules=AL07,LT05,LT12 --exclude '^tests/fixtures/(mbtiles|files)/.*\.sql$'
    docker run -it --rm -v $PWD:/sql sqlfluff/sqlfluff:latest fix --dialect=sqlite --exclude-rules=LT01,LT05 --files '^tests/fixtures/(mbtiles|files)/.*\.sql$'

# Reformat all Cargo.toml files using cargo-sort
fmt-toml *args: (cargo-install 'cargo-sort')
    cargo sort --workspace --order package,lib,bin,bench,features,dependencies,build-dependencies,dev-dependencies {{ args }}

# Do any git command, ensuring that the testing environment is set up. Accepts the same arguments as git.
[no-exit-message]
git *args: start
    git {{ args }}

# Show help for new contributors
help:
    @echo "Common commands:"
    @echo "  just validate-tools    # Check required tools"
    @echo "  just start             # Start test database"
    @echo "  just run               # Start Martin server"
    @echo "  just test              # Run all tests"
    @echo "  just fmt               # Format code"
    @echo "  just docs              # Serve documentation preview"
    @echo ""
    @echo "Full list: just --list"

# Install what rendering needs at runtime (Ubuntu/Debian): EGL, OpenGL ES, and Mesa's drivers, whose llvmpipe renders without a GPU.
# Building needs nothing extra; mln-rs loads them when the first renderer starts.
[linux]
install-dependencies: (apt-install 'libegl1' 'libgles2' 'libegl-mesa0')

# Update apt and install Ubuntu/Debian packages; some GitHub runners boot without the Ubuntu archive source, so it is added first.
[linux]
apt-install +packages:
    #!/usr/bin/env bash
    set -euo pipefail
    source /etc/os-release
    if [[ "${GITHUB_ACTIONS:-}" == true && "$ID" == ubuntu ]] &&
        ! grep -qsE 'apt-mirrors\.txt|(archive|ports|security)\.ubuntu\.com' /etc/apt/sources.list /etc/apt/sources.list.d/*; then
        echo "::warning::apt has no Ubuntu archive source on this runner, adding one"
        if [[ "$(dpkg --print-architecture)" == amd64 ]]; then
            archive=http://archive.ubuntu.com/ubuntu
            security=http://security.ubuntu.com/ubuntu
        else
            archive=http://ports.ubuntu.com/ubuntu-ports
            security=$archive
        fi
        printf '%s\n' \
            'Types: deb' "URIs: $archive" "Suites: $VERSION_CODENAME $VERSION_CODENAME-updates $VERSION_CODENAME-backports" \
            'Components: main restricted universe multiverse' 'Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg' '' \
            'Types: deb' "URIs: $security" "Suites: $VERSION_CODENAME-security" \
            'Components: main restricted universe multiverse' 'Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg' \
            | sudo tee /etc/apt/sources.list.d/ubuntu-archive.sources > /dev/null
    fi
    sudo apt-get update
    sudo apt-get install -y {{ packages }}

[macos]
install-dependencies:
    @echo "rendering needs nothing extra on macOS: it draws through Metal"

[windows]
install-dependencies:
    @echo "rendering needs nothing extra on Windows: it draws through Vulkan or Direct3D 12"

# Run common lints
lint: fmt check clippy ui::biome ui::type-check clippy-md fmt-toml spellcheck check-commit-authors

# Check that no commit credits an AI tool as author, committer or co-author instead of `Assisted-by:` (default: commits not on main)
[positional-arguments]
check-commit-authors *args:
    #!/usr/bin/env bash
    # MapLibre's AI policy (https://github.com/maplibre/maplibre/blob/main/AI_POLICY.md)
    # keeps the human contributor the author; credit a tool with an `Assisted-by:` trailer
    # instead, which this leaves alone. A squash merge turns each commit's author into a
    # co-author, so the authors of a pull request's commits count as much as its trailers.
    # Other bots, and people's own bot accounts, pass.
    #
    #   just check-commit-authors [<revision-range>]   each commit in the range
    #   just check-commit-authors --message <file>     a message being committed, with the
    #                                                  commit's identities (prek's commit-msg hook)
    #   just check-commit-authors --author <identity>  a pull request's author, whom its squash
    #                                                  merge may credit ("<id+login@users.noreply.github.com>")
    #   just check-commit-authors --squash-message <file>
    #                                                  the message auto-merge saved for a squash merge
    set -euo pipefail

    # Commits as records of four fields: the commit, its author, its committer
    # and its message. \036 ends a record and \037 ends a field.
    if [[ $# -eq 2 && $1 == --message ]]; then
        message=$2
        # `git var` gives the identities this commit will have, `--author` and
        # the GIT_AUTHOR_* variables included; drop their timestamps.
        ident() { git var "$1" | sed -E 's/ [0-9]+ [-+][0-9]{4}$//'; }
        commits() {
            printf 'commit\037%s\037%s\037' \
                "$(ident GIT_AUTHOR_IDENT)" "$(ident GIT_COMMITTER_IDENT)"
            # What git strips from the message: comment lines, and everything
            # below `git commit --verbose`'s scissors line.
            sed -e '/^# -* >8 -*$/,$d' -e '/^#/d' "$message"
            printf '\036'
        }
    elif [[ $# -eq 2 && $1 == --author ]]; then
        author=$2
        commits() { printf 'pull request\037%s\037\037\036' "$author"; }
    elif [[ $# -eq 2 && $1 == --squash-message ]]; then
        message=$2
        commits() {
            printf 'squash message\037\037\037'
            cat "$message"
            printf '\036'
        }
    elif [[ $# -le 1 && ${1:-} != -* ]]; then
        range=${1:-}
        if [[ -z $range ]]; then
            # The commits not yet on maplibre/martin's main, whatever its remote is called.
            remote=$(git remote -v | awk '$2 ~ /maplibre\/martin(\.git)?$/ && $3 == "(fetch)" { print $1; exit }')
            range="${remote:+$remote/}main..HEAD"
        fi
        commits() {
            git log --format='%h%x1f%an <%ae>%x1f%cn <%ce>%x1f%B%x1e' "$range"
        }
    else
        echo "usage: just check-commit-authors [<revision-range>] | --message <file>" \
            "| --author <identity> | --squash-message <file>" >&2
        exit 2
    fi

    commits | awk '
    BEGIN {
        RS = "\036"
        FS = "\037"
        # The GitHub accounts of AI tools, and of the apps that commit for them.
        split("copilot copilot-swe-agent[bot] github-advanced-security[bot] " \
              "claude[bot] cursor[bot] devin-ai-integration[bot] " \
              "chatgpt-codex-connector[bot] google-labs-jules[bot] " \
              "gemini-code-assist[bot] greptile-apps[bot] factory-droid[bot] " \
              "coderabbitai[bot] amazon-q-developer[bot]", logins, " ")
        for (i in logins) ai_logins[logins[i]] = 1
        # The addresses AI tools commit as. Not whole domains: the staff of AI
        # companies commit from them too.
        split("noreply@anthropic.com noreply@openai.com copilot@github.com " \
              "cursoragent@cursor.com amp@ampcode.com agent@warp.dev " \
              "noreply@opencode.ai noreply@aider.chat", addresses, " ")
        for (i in addresses) ai_addresses[addresses[i]] = 1
        # Whole names, once normalized, of AI tools. Not ones that are also
        # given names, such as Claude, Devin or Jules.
        split("copilot|codex|chatgpt|openai|anthropic|cursor|cursor agent|" \
              "claude code|opencode|gemini|aider|windsurf|devin ai", names, "|")
        for (i in names) ai_names[names[i]] = 1
        failed = 0
    }

    # Why an identity ("Name <email>") is rejected, or "" when it is not.
    function rejection(identity,    name, email, login) {
        name = identity
        email = ""
        if (match(identity, /<[^>]*>/)) {
            name = substr(identity, 1, RSTART - 1)
            email = tolower(substr(identity, RSTART + 1, RLENGTH - 2))
        }
        # Lowercase, without parenthesized notes such as "(1m context)" or a
        # "[bot]" suffix, and with punctuation other than version dots as spaces.
        name = tolower(name)
        gsub(/\([^)]*\)|\[bot\]/, " ", name)
        gsub(/[^a-z0-9.]+/, " ", name)
        gsub(/^ +| +$/, "", name)

        # The GitHub account of a noreply address: [<id>+]<login>@users.noreply.github.com.
        login = ""
        if (email ~ /@users\.noreply\.github\.com$/) {
            login = email
            sub(/@.*/, "", login)
            sub(/^[0-9]+\+/, "", login)
        }

        if (login in ai_logins) return "an AI tool\047s account"
        if (email in ai_addresses) return "an AI tool\047s address"
        if (name in ai_names) return "an AI tool\047s name"
        # A tool and its model: "Claude Opus 5.5", "GitHub Copilot Autofix",
        # "GPT-5", "GLM 5.2".
        if (name ~ /^(anthropic )?claude (opus|sonnet|haiku|fable|code|instant)( |$)/ ||
            name ~ /^(github )?copilot( |$)/ ||
            name ~ /^(openai |google |xai )?(gpt|chatgpt|codex|gemini|grok|glm|qwen|deepseek|llama|mistral|claude) ?[0-9]/)
            return "an AI tool\047s name"
        return ""
    }

    function check(commit, role, identity,    why) {
        gsub(/^[ \t]+|[ \t\r]+$/, "", identity)
        why = rejection(identity)
        if (why != "") {
            printf "%s: %s %s is %s\n", commit, role, identity, why
            failed = 1
        }
    }

    NF >= 4 {
        commit = $1
        sub(/^\n+/, "", commit)
        check(commit, "author", $2)
        check(commit, "committer", $3)
        lines = split($4, line, "\n")
        for (i = 1; i <= lines; i++) {
            if (tolower(line[i]) ~ /^[ \t]*co-authored-by[ \t]*:/) {
                identity = line[i]
                sub(/^[^:]*:/, "", identity)
                check(commit, "co-author", identity)
            }
        }
    }

    END {
        if (failed) {
            print "\nCredit an AI tool with an `Assisted-by:` trailer, not as an author, committer" \
                  "\nor co-author (https://github.com/maplibre/maplibre/blob/main/AI_POLICY.md)."
            exit 1
        }
    }
    ' >&2

# Rerun the failed jobs of CI run `run_id` once if only infrastructure steps failed (used by ci-retry.yml; based on maplibre/mln-rs's tools/ci/retry.py)
[positional-arguments]
ci-retry run_id:
    #!/usr/bin/env python3
    import json
    import os
    import re
    import subprocess
    import sys

    # The required check, and its only step that fails because another job failed.
    # Its other steps, such as the check of auto-merge's squash message, are real checks.
    GATE = "CI Finished"
    GATE_STEP = "CI Result"

    # Steps that provision the runner, check out code, install tools, pull images or
    # artifacts, or boot a VM. A failure here says nothing about the code under test,
    # so a single rerun is worth its cost. Every other step fails the run for good.
    INFRASTRUCTURE_STEPS = {
        "Set up job",
        "Complete job",
        "Initialize containers",
        "Stop containers",
        "Checkout sources",
        "Checkout repository",
        "Check out the author check",
        "Setup Node.js",
        "Login to GitHub Docker registry",
        "Run npm clean-install --no-fund",
        "Run npx playwright install --with-deps chromium",
        "Run docker pull ghcr.io/maplibre/martin:nightly",
        "Upload to GitHub code coverage",
    }
    INFRASTRUCTURE_PREFIXES = (
        "Set up ",
        "Install ",
        "Download ",
        "Restore ",
        "Start FreeBSD ",
        "Post ",
        "Run actions/checkout@",
        "Run dorny/paths-filter@",
        "Run taiki-e/install-action@",
    )
    # Steps the prefixes match that test what this repository builds.
    NOT_INFRASTRUCTURE_STEPS = {
        "Install the Debian package",
    }
    # GitHub reports unnamed `$/` composite action steps as
    # `Run <owner>/<repo>/.github/actions/<name>@<sha>`, while `./` stays local.
    INFRASTRUCTURE_LOCAL_ACTION_RE = re.compile(
        r"^Run (?:[.$]|[^/\s]+/[^/\s]+)/\.github/actions/setup-rust(?:@|$)"
    )


    def infrastructure_step(name: str) -> bool:
        if name in NOT_INFRASTRUCTURE_STEPS:
            return False
        return (
            name in INFRASTRUCTURE_STEPS
            or name.startswith(INFRASTRUCTURE_PREFIXES)
            or bool(INFRASTRUCTURE_LOCAL_ACTION_RE.match(name))
        )


    def failed_steps(job: dict) -> list[str]:
        return [
            step["name"]
            for step in job.get("steps", [])
            if step.get("conclusion") == "failure"
        ]


    def failed_in_infrastructure(job: dict) -> bool:
        failed = failed_steps(job)
        # A job with no failed step timed out or lost its runner. A timeout can be
        # a hung test, so it does not count as infrastructure.
        return bool(failed) and all(infrastructure_step(name) for name in failed)


    def retryable(jobs: list[dict]) -> bool:
        if any(job["conclusion"] not in {"success", "failure", "skipped"} for job in jobs):
            return False
        failed = [job for job in jobs if job["conclusion"] == "failure"]
        gates = [job for job in failed if job["name"] == GATE]
        primary = [job for job in failed if job["name"] != GATE]
        return (
            len(gates) == 1
            and failed_steps(gates[0]) == [GATE_STEP]
            and bool(primary)
            and all(failed_in_infrastructure(job) for job in primary)
        )


    def gh_api(*args: str) -> str:
        return subprocess.check_output(["gh", "api", *args], text=True)  # noqa: S603, S607


    def retry_failed_run(repository: str, run_id: str) -> None:
        path = f"repos/{repository}/actions/runs/{run_id}"
        run = json.loads(gh_api(path))
        if run["run_attempt"] != 1:
            print("This run already has a retry.")
            return
        # A rerun joins the concurrency group of its branch, where it would cancel
        # the newer run of a pull request that was pushed to since. Forks can share a
        # branch name, so only a run from the same repository counts as newer.
        recent = json.loads(
            gh_api(
                "--method",
                "GET",
                f"repos/{repository}/actions/workflows/{run['workflow_id']}/runs",
                "-f",
                f"branch={run['head_branch']}",
                "-f",
                f"event={run['event']}",
                "-f",
                "per_page=20",
            )
        )["workflow_runs"]
        source = run["head_repository"]["id"]
        if any(
            other["id"] > run["id"] and other["head_repository"]["id"] == source
            for other in recent
        ):
            print("A newer run of this branch exists.")
            return
        pages = json.loads(
            gh_api("--paginate", "--slurp", f"{path}/attempts/1/jobs?per_page=100")
        )
        if not retryable([job for page in pages for job in page["jobs"]]):
            print("This run failed outside the infrastructure steps.")
            return
        gh_api("--method", "POST", f"{path}/rerun-failed-jobs")
        print("Rerunning the failed jobs.")


    # A retry is an optimization; an API failure leaves the run for a person.
    retry_failed_run(os.environ["GITHUB_REPOSITORY"], sys.argv[1])

# Run mbtiles command
mbtiles *args: fetch
    cargo run -p mbtiles -- {{ args }}

# Run the fast-mvt `mvt` CLI, e.g. `just mvt dump tile.pbf` to dump a vector tile as readable text
mvt *args: install-mvt
    mvt {{ args }}

# Create assets package
package-assets target:
    #!/usr/bin/env bash
    set -euo pipefail
    mkdir -p target/files
    cd target/{{ target }}
    if [[ '{{ target }}' == 'debian-x86_64' ]]; then
        mv *.deb ../files/
        exit 0
    fi
    # `-full` only changes martin, its mbtiles is the one packaged for the plain target
    bins=(martin)
    if [[ '{{ target }}' != *-full ]]; then
        bins+=(mbtiles)
    fi
    cp ../../martin.spdx.json martin.spdx.json
    for bin in "${bins[@]}"; do
        if [[ "$bin" == mbtiles ]]; then
            {{ just }} sbom-mbtiles '{{ target }}'
            mv ../mbtiles-{{ target }}.spdx.json mbtiles.spdx.json
        fi
        if [[ '{{ target }}' == x86_64-pc-windows-msvc* ]]; then
            7z a "../files/$bin-{{ target }}.zip" "$bin.exe" "$bin.spdx.json"
        else
            chmod +x "$bin"
            tar czvf "../files/$bin-{{ target }}.tar.gz" "$bin" "$bin.spdx.json"
        fi
    done

# Write the SPDX SBOM of the mbtiles binary of a release target to target/mbtiles-<target>.spdx.json. Needs `syft`.
sbom-mbtiles target: (cargo-install 'cargo-cyclonedx')
    #!/usr/bin/env bash
    set -euo pipefail
    name=mbtiles-{{ target }}
    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT
    # cargo-cyclonedx writes one file into every workspace member, only the mbtiles one is kept
    cargo cyclonedx --manifest-path crates/mbtiles/Cargo.toml --format json --target {{ quote(trim_end_match(target, '-legacycpu')) }} --no-build-deps --override-filename "$name" --quiet
    mv "crates/mbtiles/$name.json" "$tmp/sbom.cdx.json"
    rm -f */"$name.json"
    syft convert "$tmp/sbom.cdx.json" --output "spdx-json=$tmp/sbom.spdx.json"
    jq --compact-output --arg name "$name" '.name = $name' "$tmp/sbom.spdx.json" > "target/$name.spdx.json"

# Run pg_dump utility against the test database
pg_dump *args:
    pg_dump {{ args }} {{ quote(DATABASE_URL) }}

# Update the offline `.sqlx` query cache for the mbtiles crate.
# Build the .mbtiles fixtures from their .sql sources. The tests build their own copies in
# temp directories; this is for serving `tests/fixtures/mbtiles` by hand.
prepare-mbtiles:
    #!/usr/bin/env bash
    set -euo pipefail
    for folder in tests/fixtures/files tests/fixtures/mbtiles; do
        for sql_file in "$folder"/*.sql; do
            mbtiles_file="${sql_file%.sql}.mbtiles"
            echo "Creating $mbtiles_file from $sql_file"
            rm -f "$mbtiles_file"
            sqlite3 "$mbtiles_file" < "$sql_file"
        done
    done

prepare-sqlite: fetch install-sqlx
    #!/usr/bin/env bash
    set -euo pipefail
    db="$(mktemp -t martin-sqlx-verify.XXXXXX)"
    trap 'rm -f "$db"' EXIT
    # add every possible schema to a dummy temp file so that most queries would compile.
    # `init-flat` is listed before the view-defining layouts so `tiles` is a table.
    for f in init-metadata init-flat init-flat-with-hash init-normalized init-normalized-dedup-id init-cache; do
        # it is safer to handle NULLs than to expect it to never be there
        sed -E -e 's/[[:space:]]+NOT[[:space:]]+NULL//g' \
               -e 's/CREATE (TABLE|VIEW) /CREATE \1 IF NOT EXISTS /' \
            "crates/mbtiles/sql/$f.sql" | sqlite3 -bail "$db"
    done
    cd crates/mbtiles
    mkdir -p .sqlx
    cargo sqlx prepare --database-url "sqlite://$db" -- --lib --tests --benches --features transcode
    find .sqlx -name '*.json' -type f -exec sh -c \
      'jq --sort-keys . "$1" > "$1.tmp" && mv "$1.tmp" "$1"' _ {} \;

# Print the connection string for the test database
print-conn-str:
    @echo {{ quote(DATABASE_URL) }}

# Run PSQL utility against the test database
psql *args:
    psql {{ args }} {{ quote(DATABASE_URL) }}

# Restart the test database
restart:
    # sometimes Just optimizes targets, so here we force stop & start by using external just executable
    {{ just }} stop
    {{ just }} start

# Start Martin server
run *args=('--webui enable-for-all ' + quote(DATABASE_URL)): fetch ui::build
    cargo run -p martin -- {{ args }}

# Start release-compiled Martin server and a test database
run-release *args=('--webui enable-for-all ' + quote(DATABASE_URL)): fetch ui::build start
    cargo run -p martin --release -- {{ args }}

# Check semver compatibility with prior published version. Install it with `cargo install cargo-semver-checks`
semver *args: fetch (cargo-install 'cargo-semver-checks')
    cargo semver-checks {{ args }}

# Start a test database
start: (docker-up 'db') docker-is-ready

# Start a legacy test database
start-legacy: (docker-up 'db-legacy') docker-is-ready

# Start an ssl-enabled test database
start-ssl: (docker-up 'db-ssl') docker-is-ready

# Start an ssl-enabled test database that requires a client certificate
start-ssl-cert: (docker-up 'db-ssl-cert') docker-is-ready

# Stop the test database
stop:
    docker compose down --remove-orphans

# runs cargo-shear to lint Rust dependencies
shear *args: fetch
    cargo shear {{ args }}
    # in the future: add --deny-warnings
    # https://github.com/Boshen/cargo-shear/pull/386

# Run all tests using a test database
test: fetch start
    {{ just }} test-cargo --all-targets
    {{ just }} test-pg
    {{ just }} test-doc
    {{ just }} toolkit::test
    {{ just }} ui::test
    {{ just }} test-e2e

# Run PostgreSQL-requiring tests only
test-pg: fetch start (cargo-install 'cargo-nextest')
    cargo nextest run --features test-pg,unstable-mlt-v2 --no-default-features --package martin --lib --test pg_function_source_test --test pg_reload_test --test pg_server_test --test pg_table_source_test --test pg_generate_test --test pg_where_pushdown_test --test pg_engine_serve_test --test pg_test_command_test
    cargo nextest run --features test-pg --package martin-core --no-default-features --lib
    {{ just }} test-e2e-pg

# Run MinIO/S3-requiring tests only (Docker required)
test-s3: fetch (cargo-install 'cargo-nextest')
    cargo nextest run --features test-s3 --no-default-features --test pmt_s3_test

# Run COG/GeoTIFF tests only, including the end-to-end ones
test-cog: fetch (cargo-install 'cargo-nextest')
    cargo nextest run -p cog-tiles --all-features
    cargo test -p cog-tiles --all-features --doc
    cargo nextest run -p martin --features cog --no-default-features --lib
    cargo nextest run -p martin-core --features cog --no-default-features --lib
    cargo build --package martin --no-default-features --features cog
    cargo nextest run --package martin-e2e-tests --features test-cog --test cog

# Run the COG tests against a STAC API replayed from a cassette, its files in a RustFS container (needs Docker)
test-cog-stac: fetch (cargo-install 'cargo-nextest')
    cargo build --package martin --no-default-features --features cog
    cargo nextest run --package martin-e2e-tests --features test-stac --test cog_stac

# Regenerate crates/cog-tiles-py/cog_tiles.pyi from the Python bindings
sync-cog-py-stubs:
    LD_LIBRARY_PATH="$(python3 -c 'import sysconfig; print(sysconfig.get_config_var("LIBDIR"))')${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" \
        cargo run --package cog-tiles-py --bin stub-gen --features stub-gen

# Build the cog-tiles Python bindings and run their tests
test-cog-py:
    cd crates/cog-tiles-py && uv sync --group dev --no-install-project
    cd crates/cog-tiles-py && uv run --no-sync maturin develop
    cd crates/cog-tiles-py && uv run --no-sync pytest

# Run DuckDB/GeoParquet tests only, including the end-to-end ones
test-duckdb: fetch (cargo-install 'cargo-nextest')
    cargo nextest run -p martin -p martin-core --no-default-features --features martin/test-duckdb,martin-core/unstable-duckdb --lib --test duckdb_test
    cargo build -p martin -p martin-core --no-default-features --features martin/test-duckdb,martin-core/unstable-duckdb --bin martin --test duckdb_test
    cargo nextest run --package martin-e2e-tests --features test-duckdb --test duckdb

# Run the style rendering tests end-to-end, replaying tests/fixtures/render_cassette
test-rendering *args: fetch (cargo-install 'cargo-nextest')
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build --package martin --no-default-features --features rendering
    cargo nextest run --package martin-e2e-tests --features test-rendering --test rendering {{ args }}

# Run the OGC API - Tiles conformance suite (Docker) against the world_cities fixture
[linux]
test-ogc: fetch (cargo-install 'cargo-nextest') (docker-up 'ogc-ets')
    cargo build --package martin --no-default-features --features ogcapi,mbtiles
    cargo nextest run --package martin-e2e-tests --features test-ogc --test ogc_conformance

# Run the OGC API - Maps conformance suite (Docker, built from source) against a rendered style
[linux]
test-ogc-maps: fetch (cargo-install 'cargo-nextest') (docker-up 'ogc-ets-maps')
    cargo build --package martin --no-default-features --features ogcapi,cog,mbtiles,pmtiles,rendering
    cargo nextest run --package martin-e2e-tests --features test-ogc-maps --test ogc_maps --test ogc_maps_conformance

# Run Rust unit tests, except map-tile-toolkit (see `just toolkit::test`)
test-cargo *args: fetch (cargo-install 'cargo-nextest')
    cargo nextest run --workspace --exclude map-tile-toolkit --features martin/unstable-mlt-v2,martin-e2e-tests/test-mlt-v2 {{ args }}

# Run unit tests for each package in dependency order
test-packages-ci: fetch (cargo-install 'cargo-nextest')
    #!/usr/bin/env bash
    set -euo pipefail
    cargo nextest run --package martin-tile-utils
    {{ just }} toolkit::test
    cargo nextest run --package mbtiles --no-default-features
    cargo nextest run --package mbtiles
    cargo nextest run --package martin-core
    cargo nextest run --package martin-tilegen
    cargo nextest run --package martin --features unstable-mlt-v2
    {{ just }} test-e2e

# Run the OpenMapTiles examples test, which debug builds skip as too slow
test-omt: fetch (cargo-install 'cargo-nextest')
    cargo nextest run --cargo-profile release-test --package martin --test osm_openmaptiles_test

# Run the end-to-end tests that drive the compiled martin and mbtiles binaries
test-e2e *args: fetch (cargo-install 'cargo-nextest')
    cargo build --package martin --package mbtiles --features martin/unstable-mlt-v2
    cargo nextest run --package martin-e2e-tests --features test-mlt-v2 {{ args }}

# Run the end-to-end tests that need the PostgreSQL database
test-e2e-pg *args: fetch start (cargo-install 'cargo-nextest')
    cargo build --package martin --package mbtiles --features martin/unstable-mlt-v2
    cargo nextest run --package martin-e2e-tests --features test-pg,test-mlt-v2 --test config_file --test engine_serve --test martin_cp --test martin_cp_bulk --test martin_test_generate --test postgres --test process {{ args }}

# Run Rust doc tests, except map-tile-toolkit (see `just toolkit::test`) and the vendored crates (their doctests need upstream files)
test-doc *args: fetch
    cargo test --doc --workspace --exclude map-tile-toolkit --exclude cog-tiles-py --exclude martin-vendored-cql2 {{ args }}

# Test code formatting
test-fmt: fetch (cargo-install 'cargo-sort') && (fmt-toml '--check' '--check-format')
    cargo fmt --all -- --check

# Run AWS Lambda smoke test against SAM local
test-lambda martin_bin='target/debug/martin':
    #!/usr/bin/env bash
    set -euo pipefail

    echo "::group::Build Lambda Function"
    if ! command -v sam >/dev/null 2>&1; then
      echo "The AWS Serverless Application Model Command Line Interface (AWS SAM CLI) is missing."
      echo "  https://docs.aws.amazon.com/serverless-application-model/latest/developerguide/install-sam-cli.html"
      exit 1
    fi
    # `sam build` will copy the _entire_ context to a temporary directory, so just give it the files we need
    mkdir -p .github/files/lambda-layer/bin/
    if ! install {{ quote(martin_bin) }} .github/files/lambda-layer/bin/; then
      echo "Specify the binary, e.g. 'just test-lambda target/x86_64-linux-unknown-musl/release/martin'"
      echo "Alternatively, build the binary with 'cargo build -p martin' and it will be used by default"
      exit 1
    fi
    cp ./tests/fixtures/pmtiles2/webp2.pmtiles .github/files/lambda-function/

    # build without touching real credentials
    export AWS_PROFILE=dummy
    export AWS_CONFIG_FILE=.github/files/dummy-aws-config
    sam build --template-file .github/files/lambda.yaml
    echo "::endgroup::"

    # Just send a single request using `sam local invoke` to verify that
    # the server boots, finds a source to serve, and can handle a request.
    # TODO Run the fuller integration suite against this.
    # In doing so, switch from `sam local invoke`, which starts and stops the
    # server, to `sam local start-api`, which keeps it running.
    echo "::group::Generate Event"
    event=$(
      sam local generate-event apigateway http-api-proxy \
        | jq '.rawPath = "/" | .requestContext.http.method = "GET"'
    )
    echo "event:"
    echo "$event" | jq .
    echo "::endgroup::"

    echo "::group::Invoke Lambda Function"
    response=$(sam local invoke -e <(echo "$event"))
    echo "::endgroup::"

    jq -ne 'input.statusCode == 200' <<<"$response"

# Smoke-test prebuilt FreeBSD binaries on a FreeBSD machine reachable as `ssh <host>`, which needs nothing installed
test-freebsd-binaries host='freebsd' bin_dir='target_releases':
    #!/usr/bin/env bash
    set -euo pipefail
    host={{ quote(host) }}
    dir=$(ssh "$host" mktemp -d)
    trap 'ssh "$host" rm -rf "$dir" || true' EXIT
    tar cf - -C {{ quote(bin_dir) }} martin mbtiles -C {{ quote(justfile_directory()) }} \
        tests/fixtures/pmtiles/png.pmtiles tests/fixtures/cog tests/fixtures/fonts tests/fixtures/sprites/src1 \
        | ssh "$host" tar xf - -C "$dir"
    # FreeBSD has no bash, and its `fetch` stands in for curl. martin is killed on any failure so that ssh can return.
    ssh "$host" "cd $dir && sh -eux" <<'EOF'
    freebsd-version
    uname -m
    ./martin --version
    ./mbtiles --version
    ./martin --listen-addresses 127.0.0.1:3000 \
        --font tests/fixtures/fonts --sprite tests/fixtures/sprites/src1 \
        tests/fixtures/pmtiles/png.pmtiles tests/fixtures/cog &
    martin=$!
    trap 'kill "$martin" 2>/dev/null || true' EXIT
    tries=0
    until fetch -q -o /dev/null http://127.0.0.1:3000/health; do
        tries=$((tries + 1))
        [ "$tries" -lt 120 ]
        sleep 1
    done
    fetch -o - http://127.0.0.1:3000/catalog
    fetch -o /dev/null http://127.0.0.1:3000/png/0/0/0
    fetch -o /dev/null http://127.0.0.1:3000/usda_naip_128_none_z2/18/42712/97343
    fetch -o /dev/null 'http://127.0.0.1:3000/font/Overpass%20Mono%20Regular/0-255'
    fetch -o /dev/null http://127.0.0.1:3000/sprite/src1.json
    kill -TERM "$martin"
    wait "$martin"
    ./martin cp tests/fixtures/pmtiles/png.pmtiles --output-file png.mbtiles --min-zoom 0 --max-zoom 1
    ./mbtiles validate png.mbtiles
    ./mbtiles summary png.mbtiles
    EOF

# Run all tests using the oldest supported version of the database
test-legacy: start-legacy (test-cargo "--all-targets") test-pg test-doc

# Run all tests using an SSL connection to a test database
test-ssl: start-ssl (cargo-install 'cargo-nextest') (test-cargo "--all-targets") test-pg test-doc
    cargo build --package martin --package mbtiles --features martin/unstable-mlt-v2

# Install the nextest test runner if not already installed.
[private]
install-nextest: (cargo-install 'cargo-nextest')
    cargo nextest run --package martin-e2e-tests --features test-pg

# Run all tests using an SSL connection with client cert to a test database
test-ssl-cert: start-ssl-cert (cargo-install 'cargo-nextest')
    #!/usr/bin/env bash
    set -euxo pipefail
    # copy client cert to the tests folder from the docker container
    KEY_DIR=target/certs
    mkdir -p $KEY_DIR
    docker cp martin-db-ssl-cert-1:/etc/ssl/certs/ssl-cert-snakeoil.pem $KEY_DIR/ssl-cert-snakeoil.pem
    docker cp martin-db-ssl-cert-1:/etc/ssl/private/ssl-cert-snakeoil.key $KEY_DIR/ssl-cert-snakeoil.key
    #    export DATABASE_URL="$DATABASE_URL?sslmode=verify-full&sslrootcert=$KEY_DIR/ssl-cert-snakeoil.pem&sslcert=$KEY_DIR/ssl-cert-snakeoil.pem&sslkey=$KEY_DIR/ssl-cert-snakeoil.key"
    export PGSSLROOTCERT="$KEY_DIR/ssl-cert-snakeoil.pem"
    export PGSSLCERT="$KEY_DIR/ssl-cert-snakeoil.pem"
    export PGSSLKEY="$KEY_DIR/ssl-cert-snakeoil.key"
    {{ just }} test-cargo --all-targets
    {{ just }} test-doc
    cargo build --package martin --package mbtiles --features martin/unstable-mlt-v2
    cargo nextest run --package martin-e2e-tests --features test-pg

# Update all dependencies, including breaking changes. Requires nightly toolchain (install with `rustup install nightly`)
update: fetch
    cargo +nightly -Z unstable-options update --breaking
    # static-files is a direct dep, so reset its manifest cap after --breaking (synced with deny.toml)
    sed 's/^static-files = .*/static-files = "0.2"/' Cargo.toml > Cargo.toml.tmp && mv Cargo.toml.tmp Cargo.toml
    {{ just }} update-lockfile

# Update Cargo.lock to the latest compatible versions, keeping the crates banned in deny.toml pinned
update-lockfile: fetch
    cargo update
    # Make sure that 'evil' dependencies are at the last compatible version
    # below needs to be synced with deny.toml
    cargo update --precise 1.0.2 sdf_glyph_renderer
    cargo update --precise 1.26.1 libdeflater
    cargo update --precise 1.26.1 libdeflate-sys
    # keeps bindgen's syn and prettyplease on the same major, remove once closed: https://github.com/rust-lang/rust-bindgen/issues/3448
    cargo update -p bindgen

# Re-vendor developmentseed/cql2-rs main as martin-vendored-cql2, with geo's default `earcut` off (geo 0.33.1 pins it to =0.4.5, mlt-core needs ^0.4.10)
vendor-cql2:
    #!/usr/bin/env bash
    set -euo pipefail
    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT
    git clone --quiet --depth 1 https://github.com/developmentseed/cql2-rs "$tmp/repo"
    sha="$(git -C "$tmp/repo" rev-parse HEAD)"
    (cd "$tmp/repo" && cargo package --package cql2 --no-verify --allow-dirty --quiet)
    mkdir "$tmp/pkg"
    tar -xzf "$tmp"/repo/target/package/cql2-*.crate -C "$tmp/pkg" --strip-components=1
    python3 -I .github/files/vendor-crate.py "$tmp/pkg" martin-vendored-cql2 martin-vendored-cql2 \
        "developmentseed/cql2-rs@$sha" src,README.md,LICENSE,NOTICE,rustfmt.toml geo
    cargo update --workspace

# Validate that all required development tools are installed
validate-tools:
    #!/usr/bin/env bash
    set -euo pipefail
    echo "Validating development tools..."

    # Check essential tools
    missing_tools=()
    if ! command -v jq >/dev/null 2>&1; then
        missing_tools+=("jq")
    fi
    if ! command -v sqlite3 >/dev/null 2>&1; then
        missing_tools+=("sqlite3")
    fi
    # `mvt` dumps a vector tile to a readable form by hand, as `just mvt`. Install it with
    # `just install-mvt` (or `cargo install fast-mvt --features=cli`).
    if ! command -v mvt >/dev/null 2>&1; then
        missing_tools+=("mvt")
    fi

    # Check FreeBSD-specific tools
    if [[ "$OSTYPE" == "freebsd"* ]]; then
        # This should eventually go away if the upstream pbf_glyph_tools can vendor the source artifacts
        # (no more need for protoc). Other platforms automatically install a vendored binary.
        if ! command -v protoc >/dev/null 2>&1; then
            missing_tools+=("protoc")
        fi
    fi

    # Report results
    if [[ ${#missing_tools[@]} -eq 0 ]]; then
        echo "✓ All required tools are installed"
    else
        echo "✗ Missing tools: ${missing_tools[*]}"
        echo "  Ubuntu/Debian: sudo apt install -y jq sqlite3-tools"
        echo "  macOS: brew install jq sqlite"
        echo "  FreeBSD: pkg install jq sqlite3 protobuf"
        echo "  mvt: cargo install fast-mvt --features=cli   (or 'just install-mvt')"
        echo ""
        exit 1
    fi

# Make sure the git repo has no uncommitted changes
[private]
assert-git-is-clean:
    @if [ -n "$(git status --untracked-files --porcelain)" ]; then \
        >&2 echo "ERROR: git repo is no longer clean. Make sure compilation and tests artifacts are in the .gitignore, and no repo files are modified." ;\
        >&2 echo "######### git status ##########" ;\
        git status ;\
        git --no-pager diff ;\
        exit 1 ;\
    fi

# Check if a certain Cargo command is installed, and install it if needed
[private]
cargo-install $COMMAND $INSTALL_CMD='' *args='':
    #!/usr/bin/env bash
    set -euo pipefail
    unset CARGO_BUILD_WARNINGS
    if ! command -v $COMMAND > /dev/null; then
        echo "$COMMAND could not be found. Installing..."
        if ! command -v cargo-binstall > /dev/null; then
            set -x
            cargo install ${INSTALL_CMD:-$COMMAND} --locked {{ args }}
            { set +x; } 2>/dev/null
        else
            set -x
            cargo binstall ${INSTALL_CMD:-$COMMAND} {{ binstall_args }} --locked
            { set +x; } 2>/dev/null
        fi
    fi

# Fetch all workspace dependencies up front, retrying with exponential backoff to tolerate flaky networks
[private]
fetch:
    #!/usr/bin/env bash
    set -euo pipefail
    delay=5
    for attempt in $(seq 1 5); do
        if cargo fetch --locked; then
            exit 0
        fi
        if [[ "$attempt" -lt 5 ]]; then
            echo "cargo fetch failed (attempt ${attempt}/5); retrying in ${delay}s..." >&2
            sleep "$delay"
            delay=$(( delay * 2 ))
        fi
    done
    echo "cargo fetch failed after 5 attempts" >&2
    exit 1

# Wait for the test database to be ready
[private]
docker-is-ready:
    docker compose run -T --rm db-is-ready

# Start a specific test database, e.g. db or db-legacy; CI builds only missing images, as its runners start with no build cache
[private]
docker-up name:
    docker compose up -d {{ if ci_mode == '1' { '' } else { '--build' } }} {{ name }}

# Install SQLX cli if not already installed.
[private]
install-sqlx: (cargo-install 'cargo-sqlx' 'sqlx-cli' '--no-default-features' '--features' 'sqlite,native-tls')

# Install mvt cli if not already installed.
[private]
install-mvt: (cargo-install 'mvt' 'fast-mvt' '--features=cli') (cargo-install 'cargo-nextest')
