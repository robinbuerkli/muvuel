import type { Extent, Feature, Position } from './types.ts';

export function geographicBounds(features: Feature[]): Extent | undefined {
  const intervals: [number, number][] = [];
  let south = 90;
  let north = -90;
  function add(positions: Position[]) {
    let west = 180;
    let east = -180;
    for (const [longitude, latitude] of positions) {
      west = Math.min(west, longitude);
      east = Math.max(east, longitude);
      south = Math.min(south, latitude);
      north = Math.max(north, latitude);
    }
    if (east >= west) intervals.push([west, east]);
  }
  for (const feature of features) {
    for (const part of feature.parts) {
      if (part.type === 'Polygon') {
        for (const ring of part.coordinates) add(ring);
      } else if (part.type === 'LineString') add(part.coordinates);
      else for (const point of part.coordinates) add([point]);
    }
  }
  if (!intervals.length) return;
  intervals.sort(([west], [other]) => west - other);
  let west = intervals[0][0];
  let east = intervals[0][1];
  let largestGap = -1;
  let covered = east;
  for (const [start, end] of intervals.slice(1)) {
    if (start - covered > largestGap) {
      largestGap = start - covered;
      west = start;
      east = covered + 360;
    }
    covered = Math.max(covered, end);
  }
  if (intervals[0][0] + 360 - covered >= largestGap) {
    west = intervals[0][0];
    east = covered;
  }
  return [west, south, east, north];
}
