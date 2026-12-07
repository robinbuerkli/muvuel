import 'ol/ol.css';
import Map from 'ol/Map.js';
import View from 'ol/View.js';
import Feature from 'ol/Feature.js';
import GeometryCollection from 'ol/geom/GeometryCollection.js';
import LineString from 'ol/geom/LineString.js';
import MultiPoint from 'ol/geom/MultiPoint.js';
import Polygon from 'ol/geom/Polygon.js';
import VectorLayer from 'ol/layer/Vector.js';
import VectorTileLayer from 'ol/layer/VectorTile.js';
import VectorSource from 'ol/source/Vector.js';
import { fromLonLat, toLonLat, transformExtent } from 'ol/proj.js';
import type { Extent, Feature as MapFeature, Viewport } from './types';
import { geographicBounds } from './bounds';
import worldUrl from './world.pmtiles?url&no-inline';

const minZoom = 0;
const maxZoom = 18;
const mercatorLatitude = 85.0511287798066;
let worldArchive: File | undefined;

function usableViewport(value?: Viewport | null): value is Viewport {
  return Boolean(value && value.length === 3 && value.every(Number.isFinite) &&
    Math.abs(value[0]) <= 180 && Math.abs(value[1]) <= 90 && value[2] >= minZoom && value[2] <= maxZoom);
}

export function renderMap(target: HTMLElement, features: MapFeature[], viewport: Viewport | null | undefined,
  onSelect: (row: number) => void, onMove: (viewport: Viewport) => void) {
  const data = new VectorSource();
  const selection = new VectorSource();
  const bounds = geographicBounds(features);
  const polar = Boolean(bounds && (bounds[1] < -mercatorLatitude || bounds[3] > mercatorLatitude));
  const projection = polar ? 'EPSG:4326' : 'EPSG:3857';
  target.dataset.projection = projection;
  const maxLatitude = fromLonLat([0, polar ? 90 : mercatorLatitude], projection)[1];
  const view = new View({
    projection, center: [0, 0], zoom: 1, minZoom, maxZoom,
    extent: [-Infinity, -maxLatitude, Infinity, maxLatitude], constrainOnlyCenter: true, enableRotation: false,
  });
  const featureLayer = new VectorLayer({
    source: data,
    style: {
      'circle-radius': 5, 'circle-fill-color': '#006b64', 'circle-stroke-color': '#f5fffa', 'circle-stroke-width': 1.2,
      'fill-color': '#00877d40', 'stroke-color': '#006b64', 'stroke-width': 2,
    },
  });
  const map = new Map({
    target,
    view,
    controls: [],
    layers: [
      featureLayer,
      new VectorLayer({
        source: selection,
        style: {
          'circle-radius': 7, 'circle-fill-color': '#8e370d', 'circle-stroke-color': '#fff8ed', 'circle-stroke-width': 2,
          'fill-color': '#e18d563b', 'stroke-color': '#8e370d', 'stroke-width': 3,
        },
      }),
    ],
  });
  type Basemap = Awaited<ReturnType<typeof import('./street-basemap').streetBasemap>>;
  const overviewController = new AbortController();
  let overview: Basemap | undefined;
  let streets: Basemap | undefined;
  let archiveController: AbortController | undefined;
  let onlineLayer: VectorTileLayer | undefined;

  function removeLayer(basemap?: Basemap) {
    if (!basemap) return;
    map.removeLayer(basemap.layer);
    basemap.layer.dispose();
    basemap.source.dispose();
  }

  function removeBasemap() {
    archiveController?.abort();
    archiveController = undefined;
    removeLayer(streets);
    streets = undefined;
  }

  function removeStreetMap() {
    if (!onlineLayer) return;
    map.removeLayer(onlineLayer);
    onlineLayer.getSource()?.dispose();
    onlineLayer.dispose();
    onlineLayer = undefined;
  }

  map.on('singleclick', event => {
    const row = map.forEachFeatureAtPixel(event.pixel, feature => feature.getId(), {
      hitTolerance: 5,
      layerFilter: layer => layer === featureLayer,
    });
    if (typeof row === 'number') onSelect(row);
  });
  map.on('moveend', () => {
    const center = view.getCenter();
    const zoom = view.getZoom();
    if (center && zoom !== undefined) {
      const [longitude, latitude] = toLonLat(center, projection);
      onMove([longitude, latitude, zoom]);
    }
  });

  function fitBounds(bounds: Extent) {
    const [west, south, east, north] = bounds;
    const limit = polar ? 90 : mercatorLatitude;
    const clamp = (latitude: number) => Math.max(-limit, Math.min(limit, latitude));
    view.fit(transformExtent([west, clamp(south), east, clamp(north)], 'EPSG:4326', projection), {
      padding: [32, 32, 32, 32], maxZoom: 15,
    });
  }
  function fit() { if (bounds) fitBounds(bounds); }

  data.addFeatures(features.map(item => {
    const geometry = new GeometryCollection(item.parts.map(part => {
      if (part.type === 'Polygon') return new Polygon(part.coordinates);
      if (part.type === 'LineString') return new LineString(part.coordinates);
      return new MultiPoint(part.coordinates);
    }));
    geometry.transform('EPSG:4326', projection);
    const feature = new Feature(geometry);
    feature.setId(item.row);
    return feature;
  }));
  if (usableViewport(viewport)) {
    view.setCenter(fromLonLat(viewport.slice(0, 2), projection));
    view.setZoom(viewport[2]);
  } else fit();

  const localZoom = (zoom: number) => view.getResolutionForZoom(zoom);
  return {
    select(row: number | undefined) {
      selection.clear(true);
      const feature = row === undefined ? null : data.getFeatureById(row);
      if (feature && !Array.isArray(feature)) selection.addFeature(feature);
    },
    fit,
    async openOverview(onTile: () => void, onError: () => void) {
      const { signal } = overviewController;
      const { streetBasemap } = await import('./street-basemap');
      if (!worldArchive) {
        const response = await fetch(worldUrl, { signal });
        if (!response.ok) throw new Error('Could not read the bundled map archive.');
        worldArchive = new File([await response.blob()], 'world.pmtiles');
      }
      const result = await streetBasemap(worldArchive, signal, localZoom, onTile, onError);
      signal.throwIfAborted();
      overview = result;
      map.getLayers().insertAt(0, overview.layer);
    },
    async openStreetMap(signal: AbortSignal, onTile: () => void, onError: () => void) {
      const { applyStyle } = await import('ol-mapbox-style');
      signal.throwIfAborted();
      const layer = new VectorTileLayer({ declutter: true, cacheSize: 96, renderMode: 'vector' });
      try {
        await applyStyle(layer, 'https://tiles.openfreemap.org/styles/positron', 'openmaptiles', {
          // Style zooms use 512 px world tiles. The basemap source itself uses Web Mercator.
          resolutions: polar ? Array.from({ length: 25 }, (_, zoom) => 360 / (512 * 2 ** zoom)) : undefined,
          webfonts: false,
          async transformRequest(url, kind) {
            const request = new Request(url, { signal, credentials: 'omit', referrerPolicy: 'no-referrer' });
            if (kind !== 'Tiles') return request;
            const response = await fetch(request);
            if (!response.ok) throw new Error('Could not read a street map tile.');
            return new Response(await response.arrayBuffer());
          },
        });
        signal.throwIfAborted();
        const source = layer.getSource();
        if (!source) throw new Error('No street map tiles were configured.');
        source.once('tileloadend', () => layer.setBackground('#f2f3f0'));
        source.on('tileloadend', onTile);
        source.on('tileloaderror', onError);
        map.getLayers().insertAt(overview ? 1 : 0, layer);
        onlineLayer = layer;
      } catch (error) {
        layer.getSource()?.dispose();
        layer.dispose();
        throw error;
      }
    },
    async openBasemap(file: File, onTile: () => void, onError: () => void) {
      removeBasemap();
      const controller = new AbortController();
      archiveController = controller;
      const { streetBasemap } = await import('./street-basemap');
      const result = await streetBasemap(file, controller.signal, localZoom, onTile, onError);
      controller.signal.throwIfAborted();
      map.getLayers().insertAt(overview ? 1 : 0, result.layer);
      streets = result;
    },
    fitBasemap() {
      if (streets) fitBounds(streets.bounds);
    },
    removeBasemap,
    removeStreetMap,
    zoom(delta: number) { view.setZoom((view.getZoom() ?? 0) + delta); },
    dispose() {
      overviewController.abort();
      removeBasemap();
      removeStreetMap();
      removeLayer(overview);
      map.setTarget(undefined);
      map.dispose();
    },
  };
}
