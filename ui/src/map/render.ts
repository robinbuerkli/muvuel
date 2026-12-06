import 'ol/ol.css';
import Map from 'ol/Map.js';
import View from 'ol/View.js';
import Feature from 'ol/Feature.js';
import GeometryCollection from 'ol/geom/GeometryCollection.js';
import LineString from 'ol/geom/LineString.js';
import MultiPoint from 'ol/geom/MultiPoint.js';
import Polygon from 'ol/geom/Polygon.js';
import VectorLayer from 'ol/layer/Vector.js';
import VectorSource from 'ol/source/Vector.js';
import type { Feature as MapFeature, Viewport } from './types';
import { geographicBounds } from './bounds';
import worldUrl from './world.pmtiles?url&no-inline';

const minZoom = 0;
const maxZoom = 18;
let worldArchive: File | undefined;

function usableViewport(value?: Viewport | null): value is Viewport {
  return Boolean(value && value.length === 3 && value.every(Number.isFinite) &&
    Math.abs(value[0]) <= 180 && Math.abs(value[1]) <= 90 && value[2] >= minZoom && value[2] <= maxZoom);
}

export function renderMap(target: HTMLElement, onSelect: (row: number) => void, onMove: (viewport: Viewport) => void) {
  const data = new VectorSource();
  const selection = new VectorSource();
  const view = new View({
    projection: 'EPSG:4326', center: [0, 0], zoom: 1, minZoom, maxZoom,
    extent: [-Infinity, -90, Infinity, 90], constrainOnlyCenter: true, enableRotation: false,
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

  let bounds: ReturnType<typeof geographicBounds>;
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
      const longitude = ((center[0] + 180) % 360 + 360) % 360 - 180;
      onMove([longitude, center[1], zoom]);
    }
  });

  function fit() {
    if (!bounds) return;
    view.fit(bounds, { padding: [32, 32, 32, 32], maxZoom: 11 });
  }
  return {
    update(features: MapFeature[], viewport?: Viewport | null) {
      data.clear(true);
      selection.clear(true);
      bounds = geographicBounds(features);
      data.addFeatures(features.map(item => {
        const geometry = new GeometryCollection(item.parts.map(part => {
          if (part.type === 'Polygon') return new Polygon(part.coordinates);
          if (part.type === 'LineString') return new LineString(part.coordinates);
          return new MultiPoint(part.coordinates);
        }));
        const feature = new Feature(geometry);
        feature.setId(item.row);
        return feature;
      }));
      if (usableViewport(viewport)) {
        view.setCenter(viewport.slice(0, 2));
        view.setZoom(viewport[2]);
      } else fit();
    },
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
      const result = await streetBasemap(worldArchive, signal, onTile, onError);
      signal.throwIfAborted();
      overview = result;
      map.getLayers().insertAt(0, overview.layer);
    },
    async openBasemap(file: File, onTile: () => void, onError: () => void) {
      removeBasemap();
      const controller = new AbortController();
      archiveController = controller;
      const { streetBasemap } = await import('./street-basemap');
      const result = await streetBasemap(file, controller.signal, onTile, onError);
      controller.signal.throwIfAborted();
      map.getLayers().insertAt(overview ? 1 : 0, result.layer);
      streets = result;
    },
    fitBasemap() {
      if (streets) view.fit(streets.bounds, { padding: [32, 32, 32, 32], maxZoom: 15 });
    },
    removeBasemap,
    zoom(delta: number) { view.setZoom((view.getZoom() ?? 0) + delta); },
    dispose() {
      overviewController.abort();
      removeBasemap();
      removeLayer(overview);
      map.setTarget(undefined);
      map.dispose();
    },
  };
}
