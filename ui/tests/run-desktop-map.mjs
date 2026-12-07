import { execFile, spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { mkdtemp, realpath, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const [, , binary, ...fixtures] = process.argv;
if (!binary) throw new Error('Usage: node ui/tests/run-desktop-map.mjs /path/to/muvuel [geojson benchmarks...]');
const executable = await realpath(binary);
const root = await mkdtemp(join(tmpdir(), 'muvuel-map-'));
const smokeFixture = join(root, 'dateline.geojson');

function run(mode, file, folder) {
  return new Promise((resolve, reject) => {
    const benchmark = mode === 'benchmark';
    const app = spawn(executable, [], {
      env: { ...process.env, MUVUEL_MAP_TEST: mode, MUVUEL_BENCH_EXIT: '1',
        MUVUEL_BENCH_FILE: file, MUVUEL_TEST_DATA_DIR: folder },
      stdio: ['ignore', 'pipe', 'inherit'],
    });
    let output = '';
    let phase = 'startup';
    const resources = [];
    const timer = setTimeout(() => app.kill('SIGKILL'), 180_000);
    const monitor = !benchmark || process.platform === 'win32' ? undefined : setInterval(() => {
      execFile('ps', ['-o', 'rss=,%cpu=', '-p', String(app.pid)], (error, result) => {
        if (error) return;
        const [rssKiB, cpuPercent] = result.trim().split(/\s+/).map(Number);
        resources.push({ phase, rssKiB, cpuPercent });
      });
    }, 120);
    app.stdout.on('data', data => {
      output += data;
      const current = [...output.matchAll(/^MAP_BENCHMARK_PHASE "([^"]+)"/gm)].at(-1);
      if (current) phase = current[1];
      process.stdout.write(data);
    });
    app.on('error', error => { clearInterval(monitor); clearTimeout(timer); reject(error); });
    app.on('close', code => {
      clearInterval(monitor);
      clearTimeout(timer);
      const passed = benchmark ? /^NAVIGATION_BENCHMARK {/m.test(output) : output.includes('DESKTOP_SMOKE true');
      if (code !== 0 || !passed) reject(new Error(`Map ${mode} failed (${code}).`));
      else {
        if (resources.length) {
          console.log('MAP_PROCESS_RESOURCES', JSON.stringify({
            baseline: resources.findLast(sample => sample.phase === 'baseline'),
            mapIdle: resources.findLast(sample => sample.phase === 'map idle'),
            released: resources.findLast(sample => sample.phase === 'released'),
            peakRssKiB: Math.max(...resources.filter(sample => sample.phase !== 'startup').map(sample => sample.rssKiB)),
          }));
        }
        resolve();
      }
    });
  });
}

try {
  if (fixtures.length) {
    for (const [index, name] of fixtures.entries()) {
      const file = await realpath(name);
      const hash = createHash('sha256');
      for await (const data of createReadStream(file)) hash.update(data);
      console.log('MAP_FIXTURE', hash.digest('hex'), file);
      await run('benchmark', file, join(root, String(index)));
    }
  } else {
    await writeFile(smokeFixture, '{"type":"FeatureCollection","features":[' +
      '{"type":"Feature","properties":null,"geometry":{"type":"Point","coordinates":[179,10,4]}},' +
      '{"type":"Feature","properties":null,"geometry":{"type":"Point","coordinates":[-179,10,4]}},' +
      '{"type":"Feature","properties":null,"geometry":null}],"padding":"' + ' '.repeat(1024 * 1024) + '"}');
    await run('smoke', smokeFixture, root);
    await run('restore', smokeFixture, root);
    if (process.env.MUVUEL_TEST_ONLINE_MAP === '1') {
      const streetFixture = join(root, 'zurich.geojson');
      await writeFile(streetFixture, '{"type":"Point","coordinates":[8.5403,47.3782]}');
      await run('street', streetFixture, join(root, 'street'));
    }
  }
} finally {
  await rm(root, { recursive: true, force: true });
}
