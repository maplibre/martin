//! Evaluates a [`Plan`] for each feature: which layers take it, and as what.

use std::borrow::Cow;
use std::fmt::{self, Debug, Formatter};
use std::ops::RangeInclusive;
use std::sync::atomic::Ordering;

use tracing::warn;

use super::cut::Cut;
use super::{
    AttributesDef, Case, IdOrder, Plan, PlannedAttr, PlannedAttrs, PlannedId, PlannedLayer, PlannedOutput,
    PlannedTable, PlannedValue, PlannedZoom,
};
use crate::expr::{Areas, ExprKeys, ExprRef, FeatureView, PropSlots, Role};
use crate::phase2::Rounded;
use crate::props::{KeyId, KeyInterner, KeyNames, LayerKinds, Prop, SourceStr};
use crate::sort::record::EncodedProps;
use crate::source::SourceFeature;
use crate::{Feature, FeatureGeom, MixedKinds, RenderLayer, RoundedValues, TileGenError, TileGenResult};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExprErrors {
    pub layer: String,
    pub expr: String,
    pub errors: u64,
}

/// Failed evaluations of each expression of a plan.
#[derive(Clone, Debug, Default)]
pub struct ExprTallies(Vec<u64>);

impl ExprTallies {
    /// Adds failed evaluations counted by plan expression index.
    pub(crate) fn add(&mut self, errors: &[u64]) {
        if self.0.len() < errors.len() {
            self.0.resize(errors.len(), 0);
        }
        for (total, errors) in self.0.iter_mut().zip(errors) {
            *total += errors;
        }
    }

    pub fn merge(&mut self, other: Self) {
        if self.0.len() < other.0.len() {
            self.0.resize(other.0.len(), 0);
        }
        for (total, errors) in self.0.iter_mut().zip(other.0) {
            *total += errors;
        }
    }
}

/// Property keys as sources intern them, per table, and as tiles hold them, per output layer.
#[derive(Debug)]
pub(super) struct Keys {
    tables: Vec<KeyInterner>,
    /// What expressions know of each table's keys before any feature is read.
    names: Vec<(ExprKeys, u32)>,
    outputs: Vec<KeyInterner>,
}

impl Keys {
    pub(super) fn new(tables: &[PlannedTable], outputs: &[PlannedOutput]) -> Self {
        let keys: Vec<_> = tables
            .iter()
            .map(|table| {
                let keys = KeyInterner::new(&table.columns);
                for name in &table.reads {
                    keys.intern(name);
                }
                keys
            })
            .collect();
        Self {
            names: tables
                .iter()
                .zip(&keys)
                .map(|(table, keys)| {
                    let names = ExprKeys::columns(&table.columns);
                    let mut names = (names, key_count(table.columns.len()));
                    learn_all(&mut names, keys);
                    names
                })
                .collect(),
            tables: keys,
            outputs: outputs.iter().map(|output| KeyInterner::new(&output.keys)).collect(),
        }
    }
}

impl Plan {
    /// One per worker.
    #[must_use]
    pub fn evaluator(&self) -> Evaluator<'_> {
        Evaluator {
            plan: self,
            props: EncodedProps::default(),
            bands: Vec::new(),
            sort: Vec::new(),
            dynamic: vec![Vec::new(); self.layers.len()],
            slots: PropSlots::default(),
            member_slots: PropSlots::default(),
            names: self.keys.names.clone(),
            errors: vec![0; self.exprs.len()],
            kinds: LayerKinds::default(),
        }
    }

    /// The keys of each table, which its source interns the keys it finds into.
    #[must_use]
    pub fn table_keys(&self) -> &[KeyInterner] {
        &self.keys.tables
    }

    /// The expressions that failed on some features, which then took them as `null`, in plan order.
    #[must_use]
    pub fn expr_errors(&self, tallies: &ExprTallies) -> Vec<ExprErrors> {
        self.exprs
            .iter()
            .zip(&tallies.0)
            .filter(|(_, errors)| **errors > 0)
            .map(|(expr, &errors)| ExprErrors {
                layer: self.layers[expr.layer].name.clone(),
                expr: expr.source.clone(),
                errors,
            })
            .collect()
    }

    /// The keys whose values had kinds no single column holds, in output layer order, then by key.
    pub(crate) fn mixed_kinds(&self, kinds: &LayerKinds) -> Vec<MixedKinds> {
        let mut mixed = Vec::new();
        for (index, output) in self.outputs.iter().enumerate() {
            let keys = &self.keys.outputs[index];
            for (key, kind) in kinds.layer(index).iter().enumerate() {
                if kind.mixed {
                    let key = KeyId::new(u32::try_from(key).expect("fewer than 2^32 property keys"));
                    mixed.push(MixedKinds {
                        layer: output.info.name.clone(),
                        key: keys.name(key).unwrap_or_default(),
                    });
                }
            }
        }
        mixed
    }

    /// The keys whose integers a float column rounded, with `rounded` by output layer index.
    pub(crate) fn rounded_values(&self, rounded: &[Rounded]) -> Vec<RoundedValues> {
        let mut values = Vec::new();
        for (index, output) in self.outputs.iter().enumerate() {
            let Some(layer_rounded) = rounded.get(index) else {
                continue;
            };
            let mut keys: Vec<_> = layer_rounded.iter().collect();
            keys.sort_unstable_by_key(|&(key, _)| key.index());
            values.extend(keys.into_iter().map(|(key, count)| RoundedValues {
                layer: output.info.name.clone(),
                key: self.keys.outputs[index].name(key).unwrap_or_default(),
                values: count,
            }));
        }
        values
    }

    /// The keys of each output layer. Call once no more keys can appear, i.e. after rendering.
    pub(crate) fn key_names(&self) -> Vec<KeyNames> {
        self.keys.outputs.iter().map(KeyInterner::names).collect()
    }

    /// A failed evaluation or conversion is counted, logged the first time, and counts as `null`.
    pub(crate) fn eval<R: Role, S: AsRef<str> + Debug + Send + Sync>(
        &self,
        expr: &ExprRef<R>,
        view: &FeatureView<'_, S>,
        errors: &mut [u64],
    ) -> R::Out {
        let index = expr.index;
        let planned = &self.exprs[index];
        match planned.expr.eval(view).and_then(|v| expr.role.coerce(v)) {
            Ok(value) => value,
            Err(err) => {
                errors[index] += 1;
                if !self.warned[index].swap(true, Ordering::Relaxed) {
                    warn!(
                        "layer `{}`: `{}` failed and counts as null: {err}",
                        self.layers[planned.layer].name, planned.source
                    );
                }
                R::Out::default()
            }
        }
    }

    /// The first case the feature matches, the layer's own settings when it matches none, or `None` when the layer
    /// filters the feature out.
    pub(super) fn matched_case<'p>(
        &self,
        layer: &'p PlannedLayer,
        view: &FeatureView<'_, SourceStr>,
        errors: &mut [u64],
    ) -> Option<&'p Case> {
        if let Some(filter) = &layer.filter
            && !self.eval(filter, view, errors)
        {
            return None;
        }
        Some(
            layer
                .cases
                .iter()
                .find(|case| case.when.as_ref().is_none_or(|when| self.eval(when, view, errors)))
                .unwrap_or(&layer.fallback),
        )
    }

    /// Passes `f` the view expressions of table `table` have of `feature`, measuring `geom`, its projected geometry,
    /// for `area()` if given.
    pub(super) fn with_view<T>(
        &self,
        table: usize,
        feature: &SourceFeature,
        geom: Option<FeatureGeom<'_>>,
        f: impl FnOnce(&FeatureView<'_, SourceStr>) -> T,
    ) -> T {
        let mut names = self.keys.names[table].clone();
        if self.tables[table].dynamic_props {
            learn_keys(&mut names, &feature.props, &self.keys.tables[table]);
        }
        let mut slots = PropSlots::default();
        let view = slots
            .bind(&names.0, &feature.props)
            .with_relations(&self.tables[table].relation_sets, &feature.relations)
            .with_inside(&self.tables[table].inside_sets, &feature.inside);
        match geom.map(|geom| Areas::of(&feature.geometry, geom)) {
            Some(areas) => f(&view.with_areas(&areas)),
            None => f(&view),
        }
    }

    /// The feature's zooms and the first case it matches, or `None` when the layer filters the feature
    /// out.
    fn feature_case<'p>(
        &self,
        layer: &'p PlannedLayer,
        view: &FeatureView<'_, SourceStr>,
        errors: &mut [u64],
    ) -> Option<(RangeInclusive<u8>, &'p Case)> {
        let case = self.matched_case(layer, view, errors)?;
        let (lo, hi) = (*layer.zooms.start(), *layer.zooms.end());
        let min = self.zoom(case.minzoom, view, errors).map_or(lo, |z| z.max(lo));
        let max = self.zoom(case.maxzoom, view, errors).map_or(hi, |z| z.min(hi));
        (min <= max).then_some((min..=max, case))
    }

    fn zoom(&self, zoom: PlannedZoom, view: &FeatureView<'_, SourceStr>, errors: &mut [u64]) -> Option<u8> {
        match zoom {
            PlannedZoom::Fixed(zoom) => Some(zoom),
            PlannedZoom::Expr(expr, fallback) => self
                .eval(&expr, view, errors)
                .or_else(|| self.eval(&fallback?, view, errors)),
        }
    }

    /// Adds the computed attributes to `props`, and fills `bands` if they have zoom bands.
    #[expect(clippy::too_many_arguments, reason = "the evaluator's scratch, borrowed apart")]
    fn computed(
        &self,
        output: usize,
        attrs: &PlannedAttrs,
        feature: &[(KeyId, Prop<SourceStr>)],
        view: Option<&FeatureView<'_, SourceStr>>,
        errors: &mut [u64],
        props: &mut EncodedProps,
        bands: &mut Vec<(u8, EncodedProps)>,
        kinds: &mut LayerKinds,
    ) {
        for attr in &attrs.computed {
            if let Some(value) = self.attr(attr, feature, view, errors) {
                props.push_prop(attr.key, &value);
                kinds.add_prop(output, attr.key, &value);
            }
        }
        if attrs.bands.is_empty() {
            return;
        }
        bands.resize_with(attrs.bands.len(), Default::default);
        for (band, &from) in bands.iter_mut().zip(&attrs.bands) {
            band.0 = from;
            band.1.copy_from(props);
        }
        for attr in &attrs.banded {
            let Some(value) = self.attr(attr, feature, view, errors) else {
                continue;
            };
            kinds.add_prop(output, attr.key, &value);
            for (from, band) in bands.iter_mut() {
                if attr.zooms.contains(from) {
                    band.push_prop(attr.key, &value);
                }
            }
        }
    }

    /// The layer's `sort_by` keys, then its `id_order` key of `id`, concatenated; a failed `sort_by` key
    /// sorts as `null`. `None` when the layer has neither.
    fn sort_key<'o>(
        &self,
        layer: &PlannedLayer,
        view: Option<&FeatureView<'_, SourceStr>>,
        id: Option<i64>,
        errors: &mut [u64],
        out: &'o mut Vec<u8>,
    ) -> Option<&'o [u8]> {
        out.clear();
        for expr in &layer.sort_by {
            let value = view.map_or_else(Default::default, |view| self.eval(expr, view, errors));
            value.encode(expr.role.descending, out);
        }
        if let Some(order) = layer.id_order {
            let ascending = id.map(|id| (id.cast_unsigned() ^ (1 << 63)).to_be_bytes());
            match (ascending, order) {
                (Some(id), IdOrder::Ascending) => out.extend(std::iter::once(0).chain(id)),
                (Some(id), IdOrder::Descending) => out.extend(std::iter::once(0).chain(id.map(|byte| !byte))),
                (None, _) => out.push(1),
            }
        }
        (!layer.sort_by.is_empty() || layer.id_order.is_some()).then_some(out.as_slice())
    }

    fn attr<'v>(
        &self,
        attr: &'v PlannedAttr,
        feature: &'v [(KeyId, Prop<SourceStr>)],
        view: Option<&'v FeatureView<'_, SourceStr>>,
        errors: &mut [u64],
    ) -> Option<Prop<Cow<'v, str>>> {
        match &attr.value {
            PlannedValue::Literal(value) => Some(value.as_cow()),
            PlannedValue::Column(key) => feature.iter().find(|(k, _)| k == key).map(|(_, value)| value.as_cow()),
            PlannedValue::Expr(expr) => self.eval(expr, view?, errors),
        }
    }
}

/// Evaluates features for one worker, reusing its buffers from feature to feature.
pub struct Evaluator<'p> {
    plan: &'p Plan,
    props: EncodedProps,
    /// The props of each zoom band of the current layer, if it has bands.
    bands: Vec<(u8, EncodedProps)>,
    /// The `sort_by` key of the current feature in the current layer.
    sort: Vec<u8>,
    /// Output key of each table key interned after the declared columns, by layer; filled lazily.
    dynamic: Vec<Vec<DynamicKey>>,
    slots: PropSlots,
    /// The slots of the inside members a `cut` evaluates its width for.
    member_slots: PropSlots,
    /// Key names expressions read, by table, and how many of the table's keys they hold.
    names: Vec<(ExprKeys, u32)>,
    /// Failed evaluations by expression of the plan.
    errors: Vec<u64>,
    /// The kinds of the values each output layer's keys took.
    kinds: LayerKinds,
}

impl Evaluator<'_> {
    /// Passes `emit` the feature as each layer of table `table` takes it, in layer order. `geom` is the
    /// feature's geometry, projected.
    ///
    /// # Errors
    ///
    /// If the plan has no table `table`, or `emit` fails.
    pub fn evaluate(
        &mut self,
        table: u16,
        feature: &SourceFeature,
        geom: FeatureGeom<'_>,
        mut emit: impl FnMut(&LayerFeature<'_>) -> TileGenResult<()>,
    ) -> TileGenResult<()> {
        let Self {
            plan,
            props,
            bands,
            sort,
            dynamic,
            slots,
            member_slots,
            names,
            errors,
            kinds,
        } = self;
        let plan: &Plan = plan;
        let index = usize::from(table);
        let planned = plan.tables.get(index).ok_or(TileGenError::UnknownTable(table))?;
        if planned.evaluates && planned.dynamic_props {
            learn_keys(&mut names[index], &feature.props, &plan.keys.tables[index]);
        }
        let areas = Areas::of(&feature.geometry, geom);
        let view = planned.evaluates.then(|| {
            slots
                .bind(&names[index].0, &feature.props)
                .with_areas(&areas)
                .with_relations(&planned.relation_sets, &feature.relations)
                .with_inside(&planned.inside_sets, &feature.inside)
        });
        let view = view.as_ref();
        for layer_index in planned.layers.clone() {
            let layer = &plan.layers[layer_index];
            let Some(entry) = layer.entry(&feature.geometry, geom) else {
                continue;
            };
            let derived;
            let geom = match entry.point {
                Some(point) => {
                    let Some(coord) = point.of(&feature.geometry, geom) else {
                        continue;
                    };
                    derived = coord;
                    FeatureGeom::Points(std::slice::from_ref(&derived))
                }
                None => geom,
            };
            let (zooms, case) = match view {
                Some(view) => match plan.feature_case(layer, view, errors) {
                    Some(matched) => matched,
                    None => continue,
                },
                None => (layer.zooms.clone(), &layer.fallback),
            };
            let cut = match (&layer.cut, geom) {
                (Some(cut), FeatureGeom::Polygons(polygons)) => {
                    plan.cut(cut, polygons, &feature.inside, member_slots, errors)
                }
                _ => Cut::Unchanged,
            };
            let geom = match &cut {
                Cut::Unchanged => geom,
                Cut::Dropped => continue,
                Cut::Polygons(polygons) => FeatureGeom::Polygons(polygons),
            };
            let attrs = &case.attrs;
            props.clear();
            for (key, value) in &feature.props {
                let output = (&plan.keys.tables[index], &plan.keys.outputs[layer.output]);
                if let Some(key) = output_key(&mut dynamic[layer_index], layer, output, *key)
                    && (attrs.overrides.is_empty() || attrs.overrides.binary_search(&key).is_err())
                {
                    props.push_prop(key, value);
                    kinds.add_prop(layer.output, key, value);
                }
            }
            plan.computed(layer.output, attrs, &feature.props, view, errors, props, bands, kinds);
            let id = match layer.id {
                PlannedId::Keep => feature.id.and_then(|id| u64::try_from(id).ok()),
                PlannedId::Drop => None,
                PlannedId::Expr(expr) => view.and_then(|view| plan.eval(&expr, view, errors)),
            };
            let sort_key = plan.sort_key(layer, view, feature.id, errors, sort);
            let (props, bands): (&EncodedProps, &[(u8, EncodedProps)]) = match bands.split_first() {
                Some((first, rest)) if !attrs.bands.is_empty() => (&first.1, rest),
                _ => (props, &[]),
            };
            emit(&LayerFeature {
                plan,
                layer,
                feature: Feature {
                    id,
                    geom,
                    props,
                    bands,
                    sort: sort_key,
                    zooms,
                    simplify: case.simplify,
                    min_size: case.min_size,
                    thinning_grid: &case.thinning_grid,
                },
            })?;
        }
        Ok(())
    }

    #[must_use]
    pub fn finish(self) -> ExprTallies {
        ExprTallies(self.errors)
    }

    /// The kinds of the values each layer's keys took so far, leaving none.
    pub(crate) fn take_kinds(&mut self) -> LayerKinds {
        std::mem::take(&mut self.kinds)
    }
}

/// A feature as one layer takes it.
pub struct LayerFeature<'a> {
    plan: &'a Plan,
    layer: &'a PlannedLayer,
    feature: Feature<'a>,
}

impl<'a> LayerFeature<'a> {
    #[must_use]
    pub fn layer(&self) -> &RenderLayer {
        &self.layer.render
    }

    #[must_use]
    pub fn feature(&self) -> &Feature<'a> {
        &self.feature
    }
}

impl Debug for LayerFeature<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let names = &self.plan.keys.outputs[self.layer.output];
        let Feature {
            id,
            geom: _,
            props,
            bands,
            sort,
            zooms,
            simplify,
            min_size,
            thinning_grid: _,
        } = &self.feature;
        let bands: Vec<_> = bands
            .iter()
            .map(|(zoom, props)| (zoom, NamedProps { props, names }))
            .collect();
        f.debug_struct("LayerFeature")
            .field("layer", &self.layer.name)
            .field("id", id)
            .field("zooms", zooms)
            .field("simplify", simplify)
            .field("min_size", min_size)
            .field("props", &NamedProps { props, names })
            .field("bands", &bands)
            .field("sort", &sort.map(Hex))
            .finish()
    }
}

struct NamedProps<'a> {
    props: &'a EncodedProps,
    names: &'a KeyInterner,
}

impl Debug for NamedProps<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let mut map = f.debug_map();
        for prop in self.props.decode() {
            match prop {
                Ok((key, value)) => map.entry(&self.names.name(key).unwrap_or_default(), &value),
                Err(err) => map.entry(&"error", &err),
            };
        }
        map.finish()
    }
}

struct Hex<'a>(&'a [u8]);

impl Debug for Hex<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

#[derive(Clone, Copy)]
enum DynamicKey {
    Unresolved,
    Resolved(Option<KeyId>),
}

fn key_count(columns: usize) -> u32 {
    u32::try_from(columns).expect("fewer than 2^32 columns")
}

fn output_key(
    cache: &mut Vec<DynamicKey>,
    layer: &PlannedLayer,
    keys: (&KeyInterner, &KeyInterner),
    key: KeyId,
) -> Option<KeyId> {
    let pos = key.index();
    if let Some(&copied) = layer.copy.get(pos) {
        return copied;
    }
    let slot = pos - layer.copy.len();
    if slot >= cache.len() {
        cache.resize(slot + 1, DynamicKey::Unresolved);
    }
    if let DynamicKey::Resolved(resolved) = cache[slot] {
        return resolved;
    }
    let (table, output) = keys;
    let resolved = table.name(key).and_then(|name| match &layer.attributes {
        AttributesDef::All => Some(output.intern(&name)),
        AttributesDef::None | AttributesDef::Computed { .. } => None,
        AttributesDef::Columns(selected) => selected.contains(&name).then(|| output.get(&name)).flatten(),
    });
    cache[slot] = DynamicKey::Resolved(resolved);
    resolved
}

fn learn_all(names: &mut (ExprKeys, u32), table: &KeyInterner) {
    let (names, known) = names;
    while let Some(name) = table.name(KeyId::new(*known)) {
        names.insert(&name, KeyId::new(*known));
        *known += 1;
    }
}

/// Makes the table's keys interned since the last feature known to expressions.
fn learn_keys(names: &mut (ExprKeys, u32), props: &[(KeyId, Prop<SourceStr>)], table: &KeyInterner) {
    let (names, known) = names;
    for (key, _) in props {
        while *known <= key.get() {
            let id = KeyId::new(*known);
            if let Some(name) = table.name(id) {
                names.insert(&name, id);
            }
            *known += 1;
        }
    }
}
