import { once } from 'node:events';
import { createWriteStream } from 'node:fs';

const [, , output] = process.argv;
if (!output) throw new Error('Pass the path to the 100 MiB fixture to create.');
const stream = createWriteStream(output, { flags: 'wx' });
const target = 100 * 1024 * 1024;
const prefix = '{"type":"FeatureCollection","features":[';
const tail = '],"padding":"';
stream.write(prefix);
let bytes = prefix.length;
for (let index = 0; ; index++) {
  const x = index % 2 ? -179 + (index % 800) / 1000 : 179 - (index % 800) / 1000;
  const y = 45 + (index % 3200) / 1000;
  const geometry = index % 19 === 0
    ? { type: 'LineString', coordinates: Array.from({ length: 120 }, (_, vertex) => [Number((x + vertex / 5000).toFixed(5)), Number((y + (vertex % 5) / 1000).toFixed(5))]) }
    : { type: 'Point', coordinates: [x, y] };
  const row = (index ? ',' : '') + JSON.stringify({
    type: 'Feature', geometry, properties: { index, payload: 'x'.repeat(4200) },
  });
  if (bytes + row.length + tail.length + 2 > target) break;
  bytes += row.length;
  if (!stream.write(row)) await once(stream, 'drain');
}
stream.end(tail + ' '.repeat(target - bytes - tail.length - 2) + '"}');
await once(stream, 'finish');
