use super::{
    DiskJson, Index, Kind, PagedJson, decode_string,
    map_crs::{MapCrs, MapProjection, geographic},
};
use serde::{Deserialize, Serialize};
use std::{fs::File, ops::Range};

const MAX_FIELDS: usize = 256;
const MAX_ROWS: usize = 25_000;
const MAX_FEATURES: usize = 800;
const MAX_VERTICES: usize = 24_000;
const MAX_FEATURE_VERTICES: usize = 8_000;
const MAX_READS: usize = 600_000;
const MAX_TOKEN: usize = 1024;
#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(untagged)]
pub enum MapAxis {
    Index(u32),
    Field(String),
}

#[derive(Clone, Deserialize, Serialize)]
pub struct MapMapping {
    pub x: MapAxis,
    pub y: MapAxis,
    pub crs: MapCrs,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MapAvailability {
    pub geojson: bool,
    pub array: bool,
}

#[derive(Serialize)]
pub struct CoordinateMap {
    pub manual: bool,
    pub features: Vec<MapFeature>,
    pub issues: Vec<MapIssue>,
    pub counts: MapCounts,
    pub fields: Vec<MapAxis>,
    pub message: Option<&'static str>,
    pub crs: Option<MapCrs>,
    pub unscanned: usize,
}

#[derive(Serialize, Default)]
pub struct MapCounts {
    null: usize,
    invalid: usize,
    ambiguous: usize,
    crossing: usize,
    omitted: usize,
}

#[derive(Serialize)]
pub struct MapIssue {
    row: usize,
    range: [usize; 2],
    reason: Issue,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum Issue {
    Null,
    Invalid,
    Ambiguous,
    Crossing,
    Omitted,
    Crs,
}

#[derive(Serialize)]
pub struct MapFeature {
    row: usize,
    range: [usize; 2],
    parts: Vec<MapPart>,
}

type Position = [f64; 2];

#[derive(Serialize)]
#[serde(tag = "type", content = "coordinates")]
enum MapPart {
    MultiPoint(Vec<Position>),
    LineString(Vec<Position>),
    Polygon(Vec<Vec<Position>>),
}

#[derive(Clone, Copy)]
pub(super) struct MapNode {
    pub kind: Kind,
    pub start: usize,
    pub value: usize,
    pub end: usize,
    pub parent: Option<u32>,
    pub first: Option<u32>,
    pub next: Option<u32>,
    pub count: usize,
}

pub(super) trait MapRead {
    fn node(&mut self, id: u32) -> Option<MapNode>;
    fn raw(&mut self, range: Range<usize>) -> Option<Vec<u8>>;
}

struct Indexed<'a>(&'a Index, &'a str);

impl MapRead for Indexed<'_> {
    fn node(&mut self, id: u32) -> Option<MapNode> {
        let entry = self.0.entries.get(id as usize)?;
        let (first, count) = entry.children;
        let next = self
            .0
            .entries
            .get(entry.parent as usize)
            .and_then(|parent| {
                let (first, count) = parent.children;
                (entry.position + 1 < count)
                    .then(|| self.0.children[(first + entry.position + 1) as usize])
            });
        Some(MapNode {
            kind: entry.kind,
            start: entry.entry_start() as usize,
            value: entry.start as usize,
            end: entry.end as usize,
            parent: (entry.parent != u32::MAX).then_some(entry.parent),
            first: (count > 0).then(|| self.0.children[first as usize]),
            next,
            count: count as usize,
        })
    }

    fn raw(&mut self, range: Range<usize>) -> Option<Vec<u8>> {
        self.1.as_bytes().get(range).map(<[u8]>::to_vec)
    }
}

impl PagedJson {
    pub fn map_availability(&self, scope: u32) -> MapAvailability {
        self.index.as_ref().map_or_else(
            |_| MapAvailability::default(),
            |index| availability(Indexed(index, &self.source), scope),
        )
    }

    pub fn coordinate_map(
        &self,
        scope: u32,
        mapping: Option<&MapMapping>,
        draft: bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<CoordinateMap, String> {
        let index = self.index.as_ref().map_err(|error| error.message.clone())?;
        let mut map = extract(Indexed(index, &self.source), scope, mapping, cancelled)?;
        if draft {
            let mut offsets: Vec<_> = map
                .features
                .iter_mut()
                .flat_map(|item| item.range.iter_mut())
                .chain(map.issues.iter_mut().flat_map(|item| item.range.iter_mut()))
                .collect();
            offsets.sort_unstable_by_key(|offset| **offset);
            let (mut byte, mut utf16) = (0, 0);
            for offset in offsets {
                utf16 += self.source[byte..*offset].encode_utf16().count();
                byte = *offset;
                *offset = utf16;
            }
        }
        Ok(map)
    }
}

impl DiskJson {
    pub fn map_availability(&self, file: File, scope: u32) -> MapAvailability {
        availability(self.map_reader(file), scope)
    }

    pub fn coordinate_map(
        &self,
        file: File,
        scope: u32,
        mapping: Option<&MapMapping>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<CoordinateMap, String> {
        extract(self.map_reader(file), scope, mapping, cancelled)
    }
}

struct Reader<'a, R> {
    source: R,
    cancelled: &'a dyn Fn() -> bool,
    reads: usize,
    vertices: usize,
}

type Checked<T> = Result<T, Issue>;

impl<R: MapRead> Reader<'_, R> {
    fn node(&mut self, id: u32) -> Checked<MapNode> {
        self.reads += 1;
        if self.reads > MAX_READS || (self.cancelled)() {
            return Err(Issue::Omitted);
        }
        self.source.node(id).ok_or(Issue::Invalid)
    }

    fn string(&mut self, node: MapNode) -> Checked<String> {
        if !matches!(node.kind, Kind::String) {
            return Err(Issue::Invalid);
        }
        let raw = self.token(node)?;
        decode_string(std::str::from_utf8(&raw).map_err(|_| Issue::Invalid)?)
            .map(std::borrow::Cow::into_owned)
            .ok_or(Issue::Invalid)
    }

    fn token(&mut self, node: MapNode) -> Checked<Vec<u8>> {
        if node.end - node.value > MAX_TOKEN {
            return Err(Issue::Omitted);
        }
        self.source.raw(node.value..node.end).ok_or(Issue::Invalid)
    }

    fn key(&mut self, node: MapNode) -> Option<String> {
        let raw = self
            .source
            .raw(node.start..node.value.min(node.start + MAX_TOKEN))?;
        let mut escaped = false;
        for (index, &byte) in raw.iter().enumerate().skip(1) {
            if !escaped && byte == b'"' {
                return decode_string(std::str::from_utf8(&raw[..=index]).ok()?)
                    .map(std::borrow::Cow::into_owned);
            }
            escaped = !escaped && byte == b'\\';
        }
        None
    }

    fn members<const N: usize>(
        &mut self,
        object: MapNode,
        names: [&str; N],
    ) -> Checked<[Option<MapNode>; N]> {
        if !matches!(object.kind, Kind::Object) {
            return Err(Issue::Invalid);
        }
        if object.count > MAX_FIELDS {
            return Err(Issue::Omitted);
        }
        let mut found = [None; N];
        let mut next = object.first;
        for _ in 0..object.count {
            let child = self.node(next.ok_or(Issue::Invalid)?)?;
            next = child.next;
            if let Some(key) = self.key(child)
                && let Some(index) = names.iter().position(|&name| name == key)
                && found[index].replace(child).is_some()
            {
                return Err(Issue::Ambiguous);
            }
        }
        Ok(found)
    }

    fn number(&mut self, node: MapNode) -> Checked<f64> {
        match node.kind {
            Kind::Null => return Err(Issue::Null),
            Kind::Number => {}
            _ => return Err(Issue::Invalid),
        }
        std::str::from_utf8(&self.token(node)?)
            .ok()
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite())
            .ok_or(Issue::Invalid)
    }

    fn array<T>(
        &mut self,
        node: MapNode,
        minimum: usize,
        mut read: impl FnMut(&mut Self, MapNode) -> Checked<T>,
    ) -> Checked<Vec<T>> {
        if !matches!(node.kind, Kind::Array) || node.count < minimum {
            return Err(Issue::Invalid);
        }
        if node.count > MAX_FEATURE_VERTICES {
            return Err(Issue::Omitted);
        }
        let mut items = Vec::new();
        let mut next = node.first;
        for _ in 0..node.count {
            let child = self.node(next.ok_or(Issue::Invalid)?)?;
            items.push(read(self, child)?);
            next = child.next;
        }
        Ok(items)
    }

    fn position(&mut self, node: MapNode) -> Checked<(Position, Option<f64>)> {
        self.vertices += 1;
        if self.vertices > MAX_FEATURE_VERTICES {
            return Err(Issue::Omitted);
        }
        if node.count > 3 {
            return Err(Issue::Invalid);
        }
        let values = self.array(node, 2, |reader, item| {
            reader.number(item).map_err(|issue| match issue {
                Issue::Null => Issue::Invalid,
                _ => issue,
            })
        })?;
        let [x, y] = geographic(values[0], values[1]).ok_or(Issue::Invalid)?;
        Ok(([x, y], values.get(2).copied()))
    }

    fn path(&mut self, node: MapNode, ring: bool) -> Checked<Vec<Position>> {
        let points = self.array(node, if ring { 4 } else { 2 }, Self::position)?;
        if ring && points.first() != points.last() {
            return Err(Issue::Invalid);
        }
        if points
            .windows(2)
            .any(|pair| (pair[0].0[0] - pair[1].0[0]).abs() > 180.0)
        {
            return Err(Issue::Crossing);
        }
        Ok(points.into_iter().map(|point| point.0).collect())
    }

    fn polygon(&mut self, node: MapNode) -> Checked<Vec<Vec<Position>>> {
        self.array(node, 1, |reader, ring| reader.path(ring, true))
    }

    fn declared_crs(&mut self, node: MapNode) -> Checked<MapCrs> {
        let name = if matches!(node.kind, Kind::String) {
            self.string(node)?
        } else {
            let [Some(kind), Some(properties)] = self.members(node, ["type", "properties"])? else {
                return Err(Issue::Crs);
            };
            if self.string(kind)? != "name" {
                return Err(Issue::Crs);
            }
            let [name] = self.members(properties, ["name"])?;
            self.string(name.ok_or(Issue::Crs)?)?
        };
        MapCrs::declaration(&name).ok_or(Issue::Crs)
    }

    fn check_crs(
        &mut self,
        mut parent: Option<u32>,
        expected: MapCrs,
        manual: bool,
    ) -> Checked<()> {
        while let Some(id) = parent {
            let node = self.node(id)?;
            if matches!(node.kind, Kind::Object)
                && let [Some(crs)] = self.members(node, ["crs"])?
                && !self
                    .declared_crs(crs)
                    .map_err(|_| Issue::Crs)?
                    .agrees_with(expected, manual)
            {
                return Err(Issue::Crs);
            }
            parent = node.parent;
        }
        Ok(())
    }

    fn geo_header(&mut self, node: MapNode) -> Checked<(String, [Option<MapNode>; 5])> {
        let [
            kind,
            crs,
            coordinates,
            geometry,
            geometries,
            features,
            properties,
            _bbox,
            _id,
        ] = self.members(
            node,
            [
                "type",
                "crs",
                "coordinates",
                "geometry",
                "geometries",
                "features",
                "properties",
                "bbox",
                "id",
            ],
        )?;
        if let Some(crs) = crs
            && !self
                .declared_crs(crs)
                .map_err(|issue| match issue {
                    Issue::Ambiguous | Issue::Omitted => issue,
                    _ => Issue::Crs,
                })?
                .agrees_with(MapCrs::WGS84, false)
        {
            return Err(Issue::Crs);
        }
        Ok((
            self.string(kind.ok_or(Issue::Invalid)?)?,
            [coordinates, geometry, geometries, features, properties],
        ))
    }

    fn geometry(
        &mut self,
        node: MapNode,
        allow_feature: bool,
        depth: usize,
        parts: &mut Vec<MapPart>,
    ) -> Checked<()> {
        if depth > 32 || parts.len() >= MAX_FEATURE_VERTICES {
            return Err(Issue::Omitted);
        }
        let (kind, [coordinates, geometry, geometries, _, properties]) = self.geo_header(node)?;
        if kind == "Feature" && allow_feature {
            if !properties.is_some_and(|value| matches!(value.kind, Kind::Object | Kind::Null)) {
                return Err(Issue::Invalid);
            }
            let geometry = geometry.ok_or(Issue::Invalid)?;
            if matches!(geometry.kind, Kind::Null) {
                return Err(Issue::Null);
            }
            return self.geometry(geometry, false, depth + 1, parts);
        }
        if kind == "GeometryCollection" {
            self.array(geometries.ok_or(Issue::Invalid)?, 0, |reader, item| {
                reader.geometry(item, false, depth + 1, parts)
            })?;
            return Ok(());
        }
        let coordinates = coordinates.ok_or(Issue::Invalid)?;
        match kind.as_str() {
            "Point" => parts.push(MapPart::MultiPoint(vec![self.position(coordinates)?.0])),
            "MultiPoint" => parts.push(MapPart::MultiPoint(self.array(
                coordinates,
                1,
                |reader, item| Ok(reader.position(item)?.0),
            )?)),
            "LineString" => parts.push(MapPart::LineString(self.path(coordinates, false)?)),
            "MultiLineString" => parts.extend(self.array(coordinates, 1, |reader, item| {
                Ok(MapPart::LineString(reader.path(item, false)?))
            })?),
            "Polygon" => parts.push(MapPart::Polygon(self.polygon(coordinates)?)),
            "MultiPolygon" => parts.extend(self.array(coordinates, 1, |reader, item| {
                Ok(MapPart::Polygon(reader.polygon(item)?))
            })?),
            _ => return Err(Issue::Invalid),
        }
        Ok(())
    }

    fn mapped(
        &mut self,
        node: MapNode,
        mapping: &MapMapping,
        projection: &MapProjection,
    ) -> Checked<Vec<MapPart>> {
        let [x, y] = match (&mapping.x, &mapping.y) {
            (MapAxis::Field(x), MapAxis::Field(y)) if x != y => {
                let [x, y, crs] = self.members(node, [x, y, "crs"])?;
                if let Some(crs) = crs
                    && !self
                        .declared_crs(crs)
                        .map_err(|_| Issue::Crs)?
                        .agrees_with(mapping.crs, true)
                {
                    return Err(Issue::Crs);
                }
                [x.ok_or(Issue::Invalid)?, y.ok_or(Issue::Invalid)?]
            }
            (&MapAxis::Index(x), &MapAxis::Index(y))
                if x != y && matches!(node.kind, Kind::Array) =>
            {
                let last = x.max(y) as usize;
                if last >= node.count || last >= MAX_FIELDS {
                    return Err(Issue::Invalid);
                }
                let (mut pair, mut next) = ([None; 2], node.first);
                for index in 0..=last {
                    let child = self.node(next.ok_or(Issue::Invalid)?)?;
                    next = child.next;
                    if index == x as usize {
                        pair[0] = Some(child);
                    }
                    if index == y as usize {
                        pair[1] = Some(child);
                    }
                }
                [
                    pair[0].ok_or(Issue::Invalid)?,
                    pair[1].ok_or(Issue::Invalid)?,
                ]
            }
            _ if matches!(node.kind, Kind::Null) => return Err(Issue::Null),
            _ => return Err(Issue::Invalid),
        };
        self.vertices = 1;
        Ok(vec![MapPart::MultiPoint(vec![
            projection
                .project(self.number(x)?, self.number(y)?)
                .ok_or(Issue::Invalid)?,
        ])])
    }

    fn coordinate_like_rows(&mut self, array: MapNode) -> bool {
        let mut next = array.first;
        for _ in 0..array.count.min(12) {
            let Some(id) = next else { break };
            let Ok(row) = self.node(id) else { break };
            next = row.next;
            let mut child = row.first;
            let (mut x, mut y) = (false, false);
            if matches!(row.kind, Kind::Array) && (2..=3).contains(&row.count) {
                let mut numbers = 0;
                for _ in 0..row.count {
                    let Some(id) = child else { break };
                    let Ok(value) = self.node(id) else { break };
                    numbers += usize::from(matches!(value.kind, Kind::Number));
                    child = value.next;
                }
                if numbers >= 2 {
                    return true;
                }
            } else if matches!(row.kind, Kind::Object) {
                for _ in 0..row.count.min(MAX_FIELDS) {
                    let Some(id) = child else { break };
                    let Ok(value) = self.node(id) else { break };
                    child = value.next;
                    if matches!(value.kind, Kind::Number | Kind::String | Kind::Null)
                        && let Some(key) = self.key(value)
                    {
                        match key.to_ascii_lowercase().as_str() {
                            "lon" | "lng" | "long" | "longitude" | "x" | "e" | "east"
                            | "easting" | "e_lv95" => x = true,
                            "lat" | "latitude" | "y" | "n" | "north" | "northing" | "n_lv95" => {
                                y = true
                            }
                            _ => {}
                        }
                        if x && y {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    fn fields(&mut self, array: MapNode) -> Vec<MapAxis> {
        let mut fields = Vec::new();
        let mut next = array.first;
        for _ in 0..array.count.min(12) {
            let Ok(row) = self.node(next.unwrap_or(u32::MAX)) else {
                break;
            };
            next = row.next;
            match row.kind {
                Kind::Array => {
                    for index in 0..row.count.min(32) {
                        let axis = MapAxis::Index(index as u32);
                        if !fields.contains(&axis) {
                            fields.push(axis);
                        }
                    }
                }
                Kind::Object if row.count <= MAX_FIELDS => {
                    let mut member = row.first;
                    for _ in 0..row.count {
                        let Some(id) = member else { break };
                        let Ok(child) = self.node(id) else { break };
                        member = child.next;
                        if let Some(key) = self.key(child)
                            && key.len() <= 128
                            && matches!(child.kind, Kind::Number)
                        {
                            let axis = MapAxis::Field(key);
                            if !fields.contains(&axis) {
                                fields.push(axis);
                            }
                            if fields.len() >= 64 {
                                return fields;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        fields
    }
}

fn geojson_type(kind: &str) -> bool {
    matches!(
        kind,
        "Feature"
            | "FeatureCollection"
            | "Point"
            | "MultiPoint"
            | "LineString"
            | "MultiLineString"
            | "Polygon"
            | "MultiPolygon"
            | "GeometryCollection"
    )
}

fn availability(source: impl MapRead, scope: u32) -> MapAvailability {
    let mut reader = Reader {
        source,
        cancelled: &|| false,
        reads: 0,
        vertices: 0,
    };
    let Ok(node) = reader.node(scope) else {
        return MapAvailability::default();
    };
    let array = matches!(node.kind, Kind::Array) && reader.coordinate_like_rows(node);
    let mut geojson = false;
    let mut next = node.first;
    if matches!(node.kind, Kind::Object) {
        for _ in 0..node.count.min(MAX_FIELDS) {
            let Some(id) = next else { break };
            let Ok(child) = reader.node(id) else { break };
            next = child.next;
            if reader.key(child).as_deref() == Some("type")
                && reader.string(child).is_ok_and(|kind| geojson_type(&kind))
            {
                geojson = true;
                break;
            }
        }
    }
    MapAvailability { geojson, array }
}

fn extract(
    source: impl MapRead,
    scope: u32,
    mapping: Option<&MapMapping>,
    cancelled: &dyn Fn() -> bool,
) -> Result<CoordinateMap, String> {
    let mut reader = Reader {
        source,
        cancelled,
        reads: 0,
        vertices: 0,
    };
    let root = reader
        .node(scope)
        .map_err(|_| "The selected JSON value is unavailable.")?;
    let manual = matches!(root.kind, Kind::Array);
    let mut result = CoordinateMap {
        manual,
        features: Vec::new(),
        issues: Vec::new(),
        counts: MapCounts::default(),
        fields: Vec::new(),
        message: None,
        crs: None,
        unscanned: 0,
    };
    if manual {
        result.fields = reader.fields(root);
    }
    if let Some(crs) = if manual {
        mapping.map(|mapping| mapping.crs)
    } else {
        Some(MapCrs::WGS84)
    } && let Err(issue) = reader.check_crs(root.parent, crs, manual)
    {
        result.crs = Some(crs);
        result.report(0, root, issue);
        return Ok(result);
    }
    let (mut next, count) = if manual {
        let Some(mapping) = mapping else {
            return Ok(result);
        };
        result.crs = Some(mapping.crs);
        (root.first, root.count)
    } else {
        result.crs = Some(MapCrs::WGS84);
        match reader.geo_header(root) {
            Ok((kind, [_, _, _, Some(features), _]))
                if kind == "FeatureCollection" && matches!(features.kind, Kind::Array) =>
            {
                (features.first, features.count)
            }
            Ok((kind, _)) if kind == "FeatureCollection" => {
                result.report(0, root, Issue::Invalid);
                return Ok(result);
            }
            Err(issue) => {
                result.report(0, root, issue);
                return Ok(result);
            }
            _ => (Some(scope), 1),
        }
    };
    let manual_projection = if let Some(mapping) = mapping.filter(|_| manual) {
        let Some(projection) = MapProjection::new(mapping.crs) else {
            result.report(0, root, Issue::Crs);
            return Ok(result);
        };
        Some((mapping, projection))
    } else {
        None
    };
    let collection = !manual && next != Some(scope);
    let mut vertices = 0;
    let mut scanned = 0;
    while let Some(id) = next {
        if scanned >= count.min(MAX_ROWS) || reader.reads >= MAX_READS || cancelled() {
            break;
        }
        let node = reader
            .node(id)
            .map_err(|_| "Could not read the selected geometry.")?;
        reader.vertices = 0;
        let parts = if let Some((mapping, projection)) = &manual_projection {
            reader.mapped(node, mapping, projection)
        } else {
            let mut parts = Vec::new();
            let checked = if collection
                && !reader
                    .members(node, ["type"])
                    .and_then(|[kind]| reader.string(kind.ok_or(Issue::Invalid)?))
                    .is_ok_and(|kind| kind == "Feature")
            {
                // The full header also distinguishes duplicate structural members.
                reader.geo_header(node).and(Err(Issue::Invalid))
            } else {
                reader.geometry(node, true, 0, &mut parts)
            };
            checked.map(|()| parts)
        };
        match parts {
            Ok(parts)
                if !parts.is_empty()
                    && result.features.len() < MAX_FEATURES
                    && vertices + reader.vertices <= MAX_VERTICES =>
            {
                vertices += reader.vertices;
                result.features.push(MapFeature {
                    row: scanned,
                    range: [node.start, node.end],
                    parts,
                });
            }
            Ok(parts) if parts.is_empty() => result.report(scanned, node, Issue::Null),
            Ok(_) => result.report(scanned, node, Issue::Omitted),
            Err(Issue::Null) if !manual && !matches!(node.kind, Kind::Object) => {
                result.report(scanned, node, Issue::Invalid)
            }
            Err(issue) => result.report(scanned, node, issue),
        }
        scanned += 1;
        next = node.next;
    }
    if cancelled() {
        return Err("Map extraction cancelled.".into());
    }
    result.unscanned = count.saturating_sub(scanned);
    Ok(result)
}

impl CoordinateMap {
    fn report(&mut self, row: usize, node: MapNode, reason: Issue) {
        match reason {
            Issue::Null => self.counts.null += 1,
            Issue::Invalid => self.counts.invalid += 1,
            Issue::Ambiguous => self.counts.ambiguous += 1,
            Issue::Crossing => self.counts.crossing += 1,
            Issue::Omitted => self.counts.omitted += 1,
            Issue::Crs => {
                self.counts.ambiguous += 1;
                self.message = Some(
                    "A CRS declaration is unknown, unsupported, or conflicts with the selected interpretation.",
                );
            }
        }
        if self.issues.len() < 50 {
            self.issues.push(MapIssue {
                row,
                range: [node.start, node.end],
                reason,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, io::Write};

    fn indexed(source: &str) -> PagedJson {
        PagedJson::new(source.into())
    }

    fn geo(source: &str) -> CoordinateMap {
        indexed(source)
            .coordinate_map(0, None, false, &|| false)
            .unwrap()
    }

    #[test]
    fn supports_all_geometry_types_and_preserves_poles_elevation_and_source() {
        for (kind, coordinates, parts) in [
            ("Point", "[8.55,47.37,4]", 1),
            ("MultiPoint", "[[179,90],[-179,-90]]", 1),
            ("LineString", "[[179,10],[180,10]]", 1),
            (
                "MultiLineString",
                "[[[179,10],[180,10]],[[-180,10],[-179,10]]]",
                2,
            ),
            ("Polygon", "[[[8,47],[9,47],[9,48],[8,47]]]", 1),
            (
                "MultiPolygon",
                "[[[[8,47],[9,47],[9,48],[8,47]]],[[[0,0],[1,1],[0,1],[0,0]]]]",
                2,
            ),
        ] {
            let source = format!(
                r#"{{"type":"Feature","properties":{{"title":"🐾"}},"geometry":{{"type":"{kind}","coordinates":{coordinates}}}}}"#
            );
            let map = geo(&source);
            assert_eq!(map.features[0].parts.len(), parts, "{kind}");
            let [start, end] = map.features[0].range;
            assert_eq!(&source[start..end], source);
        }
        let source = r#"{"title":"🐾","geometry":{"type":"GeometryCollection","geometries":[{"type":"GeometryCollection","geometries":[]},{"type":"Point","coordinates":[180,90,4]}]}}"#;
        let doc = indexed(source);
        assert!(doc.map_availability(2).geojson);
        let map = doc.coordinate_map(2, None, true, &|| false).unwrap();
        let [start, end] = map.features[0].range;
        let selected =
            String::from_utf16(&source.encode_utf16().collect::<Vec<_>>()[start..end]).unwrap();
        assert!(selected.ends_with(r#""coordinates":[180,90,4]}]}"#));
        let MapPart::MultiPoint(points) = &map.features[0].parts[0] else {
            panic!("Expected a point")
        };
        assert_eq!(points, &[[180.0, 90.0]]);
    }

    #[test]
    fn excludes_malformed_features_as_units_and_reports_why() {
        let map = geo(r#"{"type":"FeatureCollection","features":[
            {"type":"Feature","properties":null,"geometry":null},
            {"type":"Feature","properties":null},
            {"type":"Feature","properties":null,"geometry":{"type":"Point","coordinates":[181,0]}},
            {"type":"Feature","properties":null,"geometry":{"type":"Point","coordinates":[null,0]}},
            {"type":"Feature","properties":null,"geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1]]]}},
            {"type":"Feature","properties":null,"geometry":{"type":"LineString","coordinates":[[179,0],[-179,0]]}},
            {"type":"Feature","properties":null,"geometry":{"type":"Point","coordinates":[0,0],"coord\u0069nates":[1,1]}},
            {"type":"Feature","properties":null,"geometry":{"type":"GeometryCollection","geometries":[{"type":"Point","coordinates":[1,2]},{"type":"Point","coordinates":[1]}]}},
            {"type":"Feature","properties":null,"geometry":{"type":"Point","coordinates":[1,2]}},
            {"type":"Point","coordinates":[0,0]}
        ]}"#);
        assert_eq!(
            map.features.iter().map(|item| item.row).collect::<Vec<_>>(),
            [8]
        );
        assert_eq!(map.counts.null, 1);
        assert_eq!(map.counts.invalid, 6);
        assert_eq!(map.counts.ambiguous, 1);
        assert_eq!(map.counts.crossing, 1);
    }

    #[test]
    fn distinguishes_crs_conflicts_and_uses_only_explicit_array_mappings() {
        let legacy = r#"{"type":"FeatureCollection","crs":{"type":"name","properties":{"name":"EPSG:3857"}},"features":[]}"#;
        assert!(geo(legacy).message.is_some());
        assert!(
            geo(r#"{"type":"Point","crs":"unknown","coordinates":[0,0]}"#)
                .message
                .is_some()
        );
        let doc = indexed(
            r#"{"crs":"EPSG:3857","rows":[[5621521.486192066,951781.646282489],["0",0],null,[0]]}"#,
        );
        assert!(doc.map_availability(2).array);
        let preview = doc.coordinate_map(2, None, true, &|| false).unwrap();
        assert!(preview.features.is_empty());
        let mut mapping = MapMapping {
            x: MapAxis::Index(1),
            y: MapAxis::Index(0),
            crs: MapCrs::Epsg(3857),
        };
        let mapped = doc
            .coordinate_map(2, Some(&mapping), true, &|| false)
            .unwrap();
        assert_eq!(mapped.features.len(), 1);
        let MapPart::MultiPoint(points) = &mapped.features[0].parts[0] else {
            panic!("Expected a point")
        };
        let [longitude, latitude] = points[0];
        assert!((longitude - 8.55).abs() < 1e-7);
        assert!((latitude - 45.0).abs() < 1e-7);
        assert_eq!(mapped.counts.invalid, 2);
        assert_eq!(mapped.counts.null, 1);
        mapping.crs = MapCrs::WGS84;
        assert!(
            doc.coordinate_map(2, Some(&mapping), true, &|| false)
                .unwrap()
                .message
                .is_some()
        );
    }

    #[test]
    fn availability_requires_coordinate_like_structure() {
        assert!(
            !indexed(r#"[{"id":10,"price":37},{"id":11,"price":40}]"#)
                .map_availability(0)
                .array
        );
        assert!(!indexed(r#"[1,2,3]"#).map_availability(0).array);
        assert!(
            indexed(r#"[{"E":2600000,"N":1200000}]"#)
                .map_availability(0)
                .array
        );
        assert!(indexed(r#"[[2600000,1200000]]"#).map_availability(0).array);
        assert!(
            indexed(r#"[{"longitude":null,"latitude":47.37}]"#)
                .map_availability(0)
                .array
        );
    }

    #[test]
    fn disk_and_memory_agree_on_source_links_and_bounds() {
        let source = format!(
            "[{}{{\"lat\":91,\"lon\":1}}]",
            r#"{"lat":74,"lon":12},"#.repeat(MAX_FEATURES + 1)
        );
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(source.as_bytes()).unwrap();
        let (disk, _) = DiskJson::build(
            source.as_bytes(),
            tempfile::tempfile().unwrap(),
            tempfile::tempfile().unwrap(),
            || false,
        )
        .unwrap();
        let mapping = MapMapping {
            x: MapAxis::Field("lon".into()),
            y: MapAxis::Field("lat".into()),
            crs: MapCrs::WGS84,
        };
        let from_disk = disk
            .coordinate_map(file, 0, Some(&mapping), &|| false)
            .unwrap();
        let memory = indexed(&source)
            .coordinate_map(0, Some(&mapping), false, &|| false)
            .unwrap();
        assert_eq!(
            serde_json::to_value(&from_disk).unwrap(),
            serde_json::to_value(memory).unwrap()
        );
        assert_eq!(from_disk.features.len(), MAX_FEATURES);
        assert_eq!(from_disk.counts.omitted, 1);
        assert_eq!(from_disk.counts.invalid, 1);
        let reads = Cell::new(0);
        assert!(
            indexed(&source)
                .coordinate_map(0, Some(&mapping), false, &|| {
                    reads.set(reads.get() + 1);
                    reads.get() > 20
                })
                .is_err()
        );
    }
}
