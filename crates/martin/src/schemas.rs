//! Experimental schema generation for the config file (JSON Schema, via `schemars`)
//! and the HTTP API (`OpenAPI`, via `utoipa`).

use schemars::schema_for;
use utoipa::OpenApi;
#[cfg(any(feature = "resources", feature = "rendering"))]
use utoipa::openapi::extensions::ExtensionsBuilder;

use crate::config::file::Config;

/// JSON Schema for the on-disk Martin config (`config.yaml`).
///
/// Returns the schema as a [`serde_json::Value`] for easy serialisation.
#[must_use]
pub fn config_json_schema() -> serde_json::Value {
    let schema = schema_for!(Config);
    serde_json::to_value(&schema).expect("JSON Schema is always serialisable")
}

/// `OpenAPI` 3.1 spec for Martin's HTTP surface.
///
/// Covers every primary route Martin serves.
#[derive(OpenApi)]
#[openapi(
    info(
        title = "Martin",
        description = "Blazing-fast tile server with PostGIS, MBTiles, and PMTiles support.",
        license(name = "MIT OR Apache-2.0"),
    ),
    paths(
        crate::srv::get_health,
        crate::srv::get_catalog,
        crate::srv::get_source_info,
        crate::srv::get_tile,
        crate::srv::purge_source,
    )
)]
pub struct MartinOpenApi;

/// Font, sprite and style routes.
#[cfg(feature = "resources")]
#[derive(OpenApi)]
#[openapi(paths(
    crate::srv::get_sprite_png,
    crate::srv::get_sprite_sdf_png,
    crate::srv::get_sprite_json,
    crate::srv::get_sprite_sdf_json,
    crate::srv::get_font,
    crate::srv::get_fontstacks,
    crate::srv::get_style_json,
))]
struct MartinResourcesOpenApi;

/// Style-rendering routes - in their own derive so the rest of the API can
/// generate schemas without pulling in the `rendering` feature's C++ build.
#[cfg(feature = "rendering")]
#[derive(OpenApi)]
#[openapi(paths(
    crate::srv::get_rendered_tile_style,
    crate::srv::get_rendered_static_style,
    crate::srv::post_rendered_static_style,
))]
struct MartinRenderingOpenApi;

/// The OGC API - Tiles routes.
#[cfg(feature = "ogcapi")]
#[derive(OpenApi)]
#[openapi(paths(
    crate::srv::ogcapi::get_landing_page,
    crate::srv::ogcapi::get_api,
    crate::srv::ogcapi::get_conformance,
    crate::srv::ogcapi::get_tile_matrix_sets,
    crate::srv::ogcapi::get_tile_matrix_set,
    crate::srv::ogcapi::get_collections,
    crate::srv::ogcapi::get_collection,
    crate::srv::ogcapi::get_tilesets,
    crate::srv::ogcapi::get_tileset,
    crate::srv::ogcapi::get_tile,
))]
struct MartinOgcApiOpenApi;

/// The OGC API - Styles routes.
#[cfg(all(feature = "ogcapi", feature = "resources"))]
#[derive(OpenApi)]
#[openapi(paths(crate::srv::ogcapi::get_styles))]
struct MartinOgcApiStylesOpenApi;

/// `openapi` with `/ogc/styles/{style_id}`, which `/style/{style_id}` also answers, listed under its OGC operationId.
#[cfg(all(feature = "ogcapi", feature = "resources"))]
fn with_ogc_style_alias(mut openapi: utoipa::openapi::OpenApi) -> utoipa::openapi::OpenApi {
    let mut alias = openapi
        .paths
        .paths
        .get("/style/{style_id}")
        .expect("/style/{style_id} is documented")
        .clone();
    let get = alias.get.as_mut().expect("/style/{style_id} is a GET route");
    get.operation_id = Some("ogc.dataset.getStyle".to_owned());
    get.description = Some("Alias of `/style/{style_id}`, as OGC API - Styles.".to_owned());
    openapi.paths.paths.insert("/ogc/styles/{style_id}".to_owned(), alias);
    openapi
}

/// The OGC API - Maps routes.
#[cfg(all(feature = "ogcapi", feature = "rendering"))]
#[derive(OpenApi)]
#[openapi(paths(
    crate::srv::ogcapi::get_style_map,
    crate::srv::ogcapi::get_collection_map,
    crate::srv::ogcapi::get_dataset_map,
    crate::srv::ogcapi::get_dataset_map_tilesets,
    crate::srv::ogcapi::get_dataset_map_tileset,
    crate::srv::ogcapi::get_dataset_map_tile,
    crate::srv::ogcapi::get_style_map_tilesets,
    crate::srv::ogcapi::get_style_map_tileset,
    crate::srv::ogcapi::get_style_map_tile,
))]
struct MartinOgcApiMapsOpenApi;

/// `openapi` with each path marked, as `x-martin-feature`, as served only by a build with `feature`.
#[cfg(any(feature = "resources", feature = "rendering"))]
fn served_with(feature: &str, mut openapi: utoipa::openapi::OpenApi) -> utoipa::openapi::OpenApi {
    for item in openapi.paths.paths.values_mut() {
        item.extensions = Some(ExtensionsBuilder::new().add("x-martin-feature", feature).build());
    }
    openapi
}

/// `OpenAPI` document as JSON.
#[must_use]
pub fn openapi_spec() -> serde_json::Value {
    let openapi = MartinOpenApi::openapi();
    #[cfg(feature = "resources")]
    let openapi = openapi.merge_from(served_with("resources", MartinResourcesOpenApi::openapi()));
    #[cfg(feature = "rendering")]
    let openapi = openapi.merge_from(served_with("rendering", MartinRenderingOpenApi::openapi()));
    #[cfg(feature = "ogcapi")]
    let openapi = openapi.merge_from(MartinOgcApiOpenApi::openapi());
    #[cfg(all(feature = "ogcapi", feature = "resources"))]
    let openapi =
        with_ogc_style_alias(openapi.merge_from(served_with("resources", MartinOgcApiStylesOpenApi::openapi())));
    #[cfg(all(feature = "ogcapi", feature = "rendering"))]
    let openapi = openapi.merge_from(served_with("rendering", MartinOgcApiMapsOpenApi::openapi()));
    serde_json::to_value(&openapi).expect("OpenAPI doc is always serialisable")
}

/// Annotated markdown rendering of [`config_json_schema`] suitable for
/// shipping as `generated_config.md` in the docs.
///
/// Walks the JSON Schema, resolves `$ref`s into `$defs`, and wraps each
/// top-level property of the root config in a single fenced YAML block as
///
/// ```yaml
/// # <description from the schema, one line per `#`>
/// <key>: <example or sane placeholder>
/// ```
#[must_use]
pub fn config_doc_yaml() -> String {
    let schema = config_doc::sort_keys(config_json_schema());
    let mut out = String::new();
    out.push_str(
        "<!-- This file is auto-generated by `just gen-schemas`. \
         Don't edit it, edit the code's doc comments instead -->\n\n",
    );
    out.push_str(
        "[Schema: `schemas/config.json`](https://github.com/maplibre/martin/blob/main/schemas/config.json).\n\n",
    );
    out.push_str("!!! note\n");
    if cfg!(feature = "unstable-duckdb") {
        out.push_str("    The generated reference and its JSON Schema cover the features included during schema generation, including unstable sources such as `duckdb` (which still require building with `--features=unstable-duckdb`).\n\n");
    } else {
        out.push_str("    The generated reference and its JSON Schema cover the features included during schema generation.\n    Unstable sources such as duckdb are not included.\n\n");
    }
    out.push_str("```yaml title=\"config.yaml\"\n");
    // `# yaml-language-server: $schema=…` lets editors validate users' own
    // `config.yaml` against the schema.
    out.push_str(
        "# yaml-language-server: $schema=https://raw.githubusercontent.com/maplibre/martin/main/schemas/config.json\n\n",
    );
    let ctx = config_doc::Ctx::new(&schema);
    config_doc::render_object(&mut out, &schema, &ctx, 0);
    out.push_str("\n```\n");
    out
}

mod config_doc {
    use std::fmt::Write as _;

    use serde_json::Value;

    /// `value` with the keys of every object in it sorted.
    pub(super) fn sort_keys(value: Value) -> Value {
        match value {
            Value::Object(map) => {
                let mut entries: Vec<_> = map.into_iter().collect();
                entries.sort_by(|a, b| a.0.cmp(&b.0));
                Value::Object(
                    entries
                        .into_iter()
                        .map(|(key, value)| (key, sort_keys(value)))
                        .collect(),
                )
            }
            Value::Array(items) => Value::Array(items.into_iter().map(sort_keys).collect()),
            other @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) => other,
        }
    }

    /// Resolved schema + helpers.
    pub(super) struct Ctx<'a> {
        defs: Option<&'a serde_json::Map<String, Value>>,
    }

    impl<'a> Ctx<'a> {
        pub(super) fn new(root: &'a Value) -> Self {
            let defs = root.get("$defs").and_then(Value::as_object);
            Self { defs }
        }

        /// If `schema` is a `$ref`, follow it into `$defs` once and return the
        /// resolved schema; otherwise return the original.
        pub(super) fn resolve(&self, schema: &'a Value) -> &'a Value {
            let Some(reference) = schema.get("$ref").and_then(Value::as_str) else {
                return schema;
            };
            // Refs look like `#/$defs/Foo`. Pull the trailing segment.
            let Some(name) = reference.rsplit('/').next() else {
                return schema;
            };
            self.defs.and_then(|d| d.get(name)).map_or(schema, |v| v)
        }
    }

    pub(super) fn render_object(out: &mut String, schema: &Value, ctx: &Ctx, indent: usize) {
        let resolved = ctx.resolve(schema);
        let Some(properties) = resolved.get("properties").and_then(Value::as_object) else {
            return;
        };
        let mut first = true;
        for (key, prop) in properties {
            if !first {
                out.push('\n');
            }
            first = false;
            // Use the description from the property as it appears in the parent -
            // not the description on the resolved `$defs/<Type>` body. Schema-only
            // proxy types like `GlobalCacheConfigShape` carry rustdoc that is
            // about the proxy mechanism, not about the field, and it shouldn't
            // bleed into user-facing config docs.
            if let Some(desc) = prop.get("description").and_then(Value::as_str) {
                emit_comment(out, desc, indent);
            }
            push_indent(out, indent);
            out.push_str(key);
            out.push(':');
            render_value(out, prop, ctx, indent);
        }
    }

    fn emit_comment(out: &mut String, desc: &str, indent: usize) {
        // Rustdoc requires escaping `[` / `]` in prose to avoid intra-doc-link
        // ambiguity (`\[default: 512\]`). Those backslashes shouldn't bleed
        // into user-facing YAML, so strip them on the way out.
        for line in desc.lines() {
            push_indent(out, indent);
            if line.is_empty() {
                out.push('#');
            } else {
                out.push_str("# ");
                push_unescaped(out, line);
            }
            out.push('\n');
        }
    }

    fn push_unescaped(out: &mut String, line: &str) {
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\\'
                && let Some(&next) = chars.peek()
                && (next == '[' || next == ']')
            {
                out.push(next);
                chars.next();
            } else {
                out.push(c);
            }
        }
    }

    fn render_value(out: &mut String, schema: &Value, ctx: &Ctx, indent: usize) {
        let schema = ctx.resolve(schema);

        // 1. Prefer an explicit example.
        if let Some(example) = first_example(schema) {
            emit_inline_or_block(out, example, indent);
            return;
        }

        // 2. Fall back to a default if the schema declares one.
        if let Some(default) = schema.get("default")
            && !default.is_null()
        {
            emit_inline_or_block(out, default, indent);
            return;
        }

        // 3a. Inline enum form (`enum: [...]`, e.g. `PreferredEncoding`):
        //     emit the first allowed value.
        if let Some(values) = schema.get("enum").and_then(Value::as_array)
            && let Some(first) = values.first()
        {
            emit_inline_or_block(out, first, indent);
            return;
        }
        // 3b. `oneOf` of `const` variants (e.g. `OnInvalid`, `BoundsCalcType`):
        //     emit the first `const` so the example shows a concrete option
        //     rather than `""`.
        if let Some(variants) = schema.get("oneOf").and_then(Value::as_array)
            && let Some(constant) = variants.iter().find_map(|v| ctx.resolve(v).get("const").cloned())
        {
            emit_inline_or_block(out, &constant, indent);
            return;
        }

        // 4. Composite types - pick the most informative variant rather than
        //    the first one. An `anyOf` like `[null, string, array, object]`
        //    should render as the object shape.
        if let Some(variants) = schema.get("anyOf").or_else(|| schema.get("oneOf"))
            && let Some(variants) = variants.as_array()
        {
            let primary = pick_primary_variant(variants, ctx);
            render_value(out, primary, ctx, indent);
            return;
        }

        // 5. Type-driven placeholders. Optional scalars (`type: [..., "null"]`)
        //    render as `null` rather than `""`/`0`/`false` - matches "no
        //    value" semantics and won't accidentally validate as a real value.
        let nullable = is_nullable(schema);
        match primary_type(schema).as_deref() {
            Some("object") => {
                if schema.get("properties").is_some() {
                    out.push('\n');
                    render_object(out, schema, ctx, indent + 1);
                } else {
                    out.push_str(" {}");
                }
            }
            Some("array") => out.push_str(" []"),
            _ if nullable => out.push_str(" null"),
            Some("string") => out.push_str(" \"\""),
            Some("integer" | "number") => out.push_str(" 0"),
            Some("boolean") => out.push_str(" false"),
            _ => out.push_str(" null"),
        }
    }

    /// `true` if the schema's `type` array includes `"null"`.
    fn is_nullable(schema: &Value) -> bool {
        match schema.get("type") {
            Some(Value::Array(a)) => a.iter().any(|v| v.as_str() == Some("null")),
            _ => false,
        }
    }

    /// Rank `anyOf`/`oneOf` variants so the most informative shape wins.
    /// Composite-only types (a bare `anyOf`/`oneOf` with no `type`) are
    /// treated like objects so the renderer follows them through; bare
    /// `null` is the worst pick.
    fn pick_primary_variant<'a>(variants: &'a [Value], ctx: &'a Ctx) -> &'a Value {
        fn rank(schema: &Value) -> u8 {
            if schema.get("anyOf").is_some() || schema.get("oneOf").is_some() {
                return 6;
            }
            match primary_type(schema).as_deref() {
                Some("object") => 5,
                Some("array") => 4,
                Some("integer" | "number") => 3,
                Some("boolean") => 2,
                Some("string") => 1,
                _ => 0,
            }
        }
        variants
            .iter()
            .max_by_key(|v| rank(ctx.resolve(v)))
            .unwrap_or(&variants[0])
    }

    fn emit_inline_or_block(out: &mut String, value: &Value, indent: usize) {
        match value {
            Value::Object(_) | Value::Array(_) if !is_empty_collection(value) => {
                let yaml = serde_saphyr::to_string(value).unwrap_or_default();
                for line in yaml.lines() {
                    out.push('\n');
                    push_indent(out, indent + 1);
                    out.push_str(line);
                }
            }
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) | Value::Object(_) => {
                out.push(' ');
                let yaml = serde_saphyr::to_string(value).unwrap_or_default();
                out.push_str(yaml.trim_end());
            }
        }
    }

    fn is_empty_collection(v: &Value) -> bool {
        matches!(v, Value::Object(o) if o.is_empty()) || matches!(v, Value::Array(a) if a.is_empty())
    }

    fn first_example(schema: &Value) -> Option<&Value> {
        let a = schema.get("examples").and_then(Value::as_array)?;
        a.first()
    }

    /// Pick the first non-null type when `type` is an array (e.g. `["string", "null"]`).
    fn primary_type(schema: &Value) -> Option<String> {
        match schema.get("type")? {
            Value::String(s) => Some(s.clone()),
            Value::Array(a) => a
                .iter()
                .filter_map(Value::as_str)
                .find(|t| *t != "null")
                .or_else(|| a.iter().find_map(Value::as_str))
                .map(str::to_owned),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => None,
        }
    }

    fn push_indent(out: &mut String, indent: usize) {
        for _ in 0..indent {
            let _ = write!(out, "  ");
        }
    }
}
