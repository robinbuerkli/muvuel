import MVT from 'ol/format/MVT.js';
import VectorTileLayer from 'ol/layer/VectorTile.js';
import type RenderFeature from 'ol/render/Feature.js';
import VectorTileSource from 'ol/source/VectorTile.js';
import { createXYZ } from 'ol/tilegrid.js';
import type VectorTile from 'ol/VectorTile.js';
import type { FlatStyleLike } from 'ol/style/flat.js';
import { Compression, FileSource, PMTiles, SharedPromiseCache, TileType } from 'pmtiles';
import type { Extent } from './types';

const rangeLimit = 8 * 1024 * 1024;
const decodedLimit = 24 * 1024 * 1024;
const archiveLayers = ['earth', 'landuse', 'water', 'boundaries', 'buildings', 'roads', 'places'];
const label = ['to-string', ['coalesce', ['get', 'name:en'], ['get', 'name'], '']];
const layerIs = (id: string) => ['==', ['get', 'layer'], id];

const styleFor = (resolutionAtZoom: (zoom: number) => number): FlatStyleLike => {
  const atZoom = (zoom: number) => ['<=', ['resolution'], resolutionAtZoom(zoom)];
  return [
    { filter: layerIs('earth'), style: { 'fill-color': '#edf0e6', 'z-index': 0 } },
    { filter: layerIs('landuse'), style: { 'fill-color': '#d4e2c9', 'z-index': 1 } },
    { filter: layerIs('water'), style: { 'fill-color': '#c4dee7', 'stroke-color': '#c4dee7', 'stroke-width': 1, 'z-index': 2 } },
    { filter: layerIs('buildings'), style: { 'fill-color': '#d8d2c8', 'stroke-color': '#c9c0b6', 'stroke-width': 0.5, 'z-index': 3 } },
    { filter: layerIs('boundaries'), style: { 'stroke-color': '#7c8295', 'stroke-width': 1, 'stroke-line-dash': [4, 3], 'z-index': 4 } },
    { filter: ['all', layerIs('roads'), ['in', ['get', 'kind'], ['literal', ['highway', 'major_road']]]],
      style: { 'stroke-color': '#bf8b5a', 'stroke-width': 1.7, 'z-index': 6 } },
    { filter: ['all', layerIs('roads'), atZoom(10)], style: { 'stroke-color': '#ab9e8d', 'stroke-width': 0.9, 'z-index': 5 } },
    { filter: ['all', layerIs('roads'), atZoom(13), ['has', 'name']], style: {
      'text-value': label, 'text-placement': 'line', 'text-font': '11px system-ui',
      'text-fill-color': '#554637', 'text-stroke-color': '#fcf8ef', 'text-stroke-width': 2, 'z-index': 7,
    } },
    { filter: ['all', layerIs('places'), ['has', 'name'], ['any',
      ['==', ['get', 'kind'], 'country'], ['==', ['get', 'kind_detail'], 'city'], atZoom(7)]], style: {
      'circle-radius': 2.5, 'circle-fill-color': '#455853',
      'text-value': label, 'text-font': '600 12px system-ui', 'text-offset-y': -10,
      'text-fill-color': '#263a33', 'text-stroke-color': '#fcfff8', 'text-stroke-width': 3, 'z-index': 8,
    } },
  ];
};

async function decompress(bytes: ArrayBuffer, compression: Compression, signal: AbortSignal): Promise<ArrayBuffer> {
  signal.throwIfAborted();
  if (compression === Compression.None) return bytes;
  if (compression !== Compression.Gzip) throw new Error('This archive uses an unsupported compression method.');
  const reader = new Blob([bytes]).stream().pipeThrough(new DecompressionStream('gzip')).getReader();
  const chunks: Uint8Array<ArrayBuffer>[] = [];
  let length = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      signal.throwIfAborted();
      if (done) break;
      length += value.byteLength;
      if (length > decodedLimit) throw new Error('A basemap tile or directory exceeds the decoded size limit.');
      chunks.push(value);
    }
    return new Blob(chunks).arrayBuffer();
  } finally {
    await reader.cancel();
  }
}

export async function streetBasemap(file: File, signal: AbortSignal, resolutionAtZoom: (zoom: number) => number,
  onTile: () => void, onError: () => void) {
  class LocalSource extends FileSource {
    async getBytes(offset: number, length: number) {
      signal.throwIfAborted();
      if (!Number.isSafeInteger(offset) || !Number.isSafeInteger(length) ||
        offset < 0 || length < 0 || length > rangeLimit || offset >= file.size) {
        throw new Error('The archive references an invalid or oversized tile range.');
      }
      return super.getBytes(offset, length);
    }
  }
  const decode = (bytes: ArrayBuffer, compression: Compression) => decompress(bytes, compression, signal);
  const archive = new PMTiles(new LocalSource(file), new SharedPromiseCache(64, true, decode), decode);
  const header = await archive.getHeader();
  if (header.tileType !== TileType.Mvt || header.minZoom > header.maxZoom || header.maxZoom > 24) {
    throw new Error('Choose a Protomaps basemap with Mapbox vector tiles.');
  }
  const metadata = await archive.getMetadata() as { vector_layers?: { id?: string }[] } | null;
  if (!Array.isArray(metadata?.vector_layers) ||
    !['roads', 'places', 'boundaries'].every(id => metadata.vector_layers?.some(layer => layer?.id === id))) {
    throw new Error('Choose a Protomaps archive with roads, places, and boundaries.');
  }
  signal.throwIfAborted();
  const bounds: Extent = [header.minLon, header.minLat, header.maxLon, header.maxLat];
  if (!bounds.every(Number.isFinite) || Math.abs(bounds[0]) > 180 || Math.abs(bounds[2]) > 180 ||
    Math.abs(bounds[1]) > 90 || Math.abs(bounds[3]) > 90 || bounds[0] >= bounds[2] || bounds[1] >= bounds[3]) {
    throw new Error('The archive has invalid coverage bounds.');
  }
  const format = new MVT({ layers: archiveLayers });
  const source = new VectorTileSource<RenderFeature>({
    projection: 'EPSG:3857',
    tileGrid: createXYZ({ minZoom: header.minZoom, maxZoom: header.maxZoom, tileSize: 512 }),
    tileUrlFunction: coordinate => coordinate.join('/'),
    format,
    tileLoadFunction: (baseTile) => {
      const tile = baseTile as VectorTile<RenderFeature>;
      const [z, x, y] = tile.tileCoord;
      tile.setLoader((extent, _resolution, projection) => {
        void archive.getZxy(z, x, y, signal).then(result => {
          if (signal.aborted) return;
          const features = result ? format.readFeatures(result.data, { extent, featureProjection: projection }) : [];
          tile.setFeatures(features);
          if (features.length) onTile();
        }).catch(() => {
          if (signal.aborted) return;
          tile.onError();
          onError();
        });
      });
    },
  });
  const layer = new VectorTileLayer({ source, style: styleFor(resolutionAtZoom), declutter: true, cacheSize: 96, renderMode: 'vector' });
  return { layer, source, bounds };
}
