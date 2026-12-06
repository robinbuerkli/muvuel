export type Axis = string | number;
export type Crs = 'wgs84' | 'epsg3857' | number;
export type Mapping = { x: Axis; y: Axis; crs: Crs };
export type Viewport = [longitude: number, latitude: number, zoom: number];
export type MapSettings = { open: boolean; scope: number; path?: string | null; mapping?: Mapping | null; viewport?: Viewport | null };
export type Availability = { geojson: boolean; array: boolean };
export type Position = [longitude: number, latitude: number];
export type Extent = [west: number, south: number, east: number, north: number];
export type Part = { type: 'MultiPoint' | 'LineString'; coordinates: Position[] } |
  { type: 'Polygon'; coordinates: Position[][] };
export type Feature = { row: number; range: [number, number]; parts: Part[] };
export type IssueKind = 'null' | 'invalid' | 'ambiguous' | 'crossing' | 'omitted' | 'crs';
export type MapResult = {
  manual: boolean;
  features: Feature[];
  issues: { row: number; range: [number, number]; reason: IssueKind }[];
  counts: Record<Exclude<IssueKind, 'crs'>, number>;
  fields: Axis[];
  message: string | null;
  crs: Crs | null;
  unscanned: number;
};
