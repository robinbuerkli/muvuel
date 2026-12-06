import { spawn } from 'node:child_process';
import { mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const folder = await mkdtemp(join(tmpdir(), 'muvuel-smoke-'));
const fixture = join(folder, 'records.json');
const config = JSON.stringify({
  identifier: 'org.muvuel.smoke',
  app: { windows: [{ label: 'main', title: 'Muvuel smoke test', width: 1240, height: 820,
    center: true, focus: true, backgroundThrottling: 'disabled' }] },
  build: {
    beforeDevCommand: 'npm exec -- vite ui --host localhost --port 1422 --strictPort',
    devUrl: 'http://localhost:1422',
  },
});

function run(restore) {
  return new Promise((resolve, reject) => {
    const app = spawn('npm', ['run', 'desktop', '--', 'dev', '--no-watch', '--exit-on-panic', '--config', config], {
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
  await run(false);
  const sessionFiles = (await readdir(folder)).filter(name => name.startsWith('session.sqlite3'));
  const snapshots = (await readdir(join(folder, 'pastes'), { withFileTypes: true })
    .catch(error => { if (error.code === 'ENOENT') return []; throw error; }))
    .filter(file => file.isFile()).map(file => join('pastes', file.name));
  for (const name of [...sessionFiles, ...snapshots]) {
    if ((await readFile(join(folder, name))).includes('muvuel-private-smoke')) {
      throw new Error('Private work was written to application storage.');
    }
  }
  await run(true);
} finally {
  await rm(folder, { recursive: true, force: true });
}
