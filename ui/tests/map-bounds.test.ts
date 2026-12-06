import { deepEqual } from 'node:assert/strict';
import { test } from 'node:test';
import { geographicBounds } from '../src/map/bounds.ts';
import type { Part } from '../src/map/types.ts';

function bounds(...parts: Part[]) {
  return geographicBounds([{ row: 0, range: [0, 0], parts }]);
}

test('fits points and split lines across the antimeridian', () => {
  deepEqual(bounds({ type: 'MultiPoint', coordinates: [[179, 10], [-179, 10]] }), [179, 10, 181, 10]);
  deepEqual(bounds(
    { type: 'LineString', coordinates: [[178, 10], [180, 10]] },
    { type: 'LineString', coordinates: [[-180, 10], [-178, 12]] },
  ), [178, 10, 182, 12]);
});

test('leaves covered longitudes intact and accepts polar extents', () => {
  deepEqual(bounds({ type: 'LineString', coordinates: [[-160, 90], [0, 89], [160, 88]] }), [-160, 88, 160, 90]);
  deepEqual(bounds(), undefined);
});
