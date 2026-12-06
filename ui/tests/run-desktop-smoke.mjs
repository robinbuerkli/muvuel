import { spawn } from 'node:child_process';
import { copyFile, mkdtemp, readdir, readFile, rm, truncate, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const folder = await mkdtemp(join(tmpdir(), 'muvuel-smoke-'));
const fixture = join(folder, 'records.json');
const packaged = process.argv[2];
const config = (restore) => JSON.stringify({
  identifier: 'org.muvuel.smoke',
  app: { windows: [{ label: 'main', title: 'Muvuel smoke test', width: restore ? 700 : 1240, height: restore ? 710 : 820,
    center: true, focus: true, backgroundThrottling: 'disabled' }] },
  build: {
    beforeDevCommand: 'npm exec -- vite ui --host localhost --port 1422 --strictPort',
    devUrl: 'http://localhost:1422',
  },
});

function run(restore) {
  return new Promise((resolve, reject) => {
    const args = packaged ? [] : ['run', 'desktop', '--', 'dev', '--no-watch', '--exit-on-panic', '--config', config(restore)];
    const app = spawn(packaged ?? 'npm', args, {
      detached: true,
      env: { ...process.env, MUVUEL_BENCH_FILE: fixture, MUVUEL_TEST_DATA_DIR: folder,
        MUVUEL_SMOKE: '1', ...(restore ? { MUVUEL_SMOKE_RESTORE: '1' } : {}) },
      stdio: ['ignore', 'pipe', 'inherit'],
    });
    let output = '';
    const timer = setTimeout(() => {
      if (app.pid) process.kill(-app.pid, 'SIGKILL');
      reject(new Error('Desktop smoke test timed out.'));
    }, 300_000);
    app.stdout.on('data', (data) => {
      process.stdout.write(data);
      output += data;
    });
    app.on('error', (error) => { clearTimeout(timer); reject(error); });
    app.on('close', (code) => {
      clearTimeout(timer);
      if (code !== 0 || !output.includes('DESKTOP_SMOKE true')) reject(new Error(`Desktop smoke phase failed (${code}).`));
      else resolve();
    });
  });
}

try {
  const records = Array.from({ length: 420 }, (_, n) => ({
    n, status: n === 0 ? 503 : 200, text: n === 419 ? 'muvuel-smoke-rare' : 'x'.repeat(2600),
  }));
  await writeFile(fixture, JSON.stringify({ records }));
  const diskXml = join(folder, 'disk-only.xml');
  await writeFile(diskXml, '<root>\n  <entry>muvuel-disk-xml</entry>\n</root>\n');
  await truncate(diskXml, 148 * 1024 * 1024);
  await writeFile(join(folder, 'disk-structure.json'), '[' + '0,'.repeat(4_199_999) + '42567]');
  await writeFile(join(folder, 'places.csv'), 'Postcode;Place\r\n00123;Zürich\r\n00890;Bern\r\n');
  await writeFile(join(folder, 'muvuel-private-smoke.csv'),
    'status,note\r\nmuvuel-private-smoke-filter,muvuel-private-smoke-payload\r\nother,example\r\n');
  await copyFile(new URL('./fixtures/places.xlsx', import.meta.url), join(folder, 'places.XLSX'));
  await run(false);
  const sessionFiles = (await readdir(folder)).filter(name => name.startsWith('session.sqlite3'));
  const snapshots = (await readdir(join(folder, 'pastes'))).map(name => join('pastes', name));
  for (const name of [...sessionFiles, ...snapshots]) {
    if ((await readFile(join(folder, name))).includes('muvuel-private-smoke')) {
      throw new Error('Private work was written to application storage.');
    }
  }
  const expected = records.filter(row => row.status === 200).map(row => JSON.stringify(row)).join(',');
  if ((await readFile(join(folder, 'matching-records.json'), 'utf8')) !== `[${expected}]\n`) {
    throw new Error('Records export did not preserve every sorted row and its original JSON tokens.');
  }
  const exportedCsv = (await readFile(join(folder, 'matching-records.csv'), 'utf8')).trimEnd().split('\r\n');
  if (exportedCsv.length !== 420 || !exportedCsv[1].startsWith('1,') || !exportedCsv.at(-1).startsWith('419,')) {
    throw new Error('CSV export did not preserve the complete sorted Records result.');
  }
  const exportedXlsx = await readFile(join(folder, 'matching-records.xlsx'));
  if (exportedXlsx.readUInt32LE(0) !== 0x04034b50) {
    throw new Error('XLSX export did not write a workbook.');
  }
  await run(true);
} finally {
  await rm(folder, { recursive: true, force: true });
}
