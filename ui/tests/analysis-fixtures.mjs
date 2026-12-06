import { closeSync, mkdirSync, openSync, writeSync } from 'node:fs';
import { join } from 'node:path';

const directory = process.argv[2];
if (!directory) throw new Error('Choose a directory for the 100 MiB analysis fixtures.');
mkdirSync(directory, { recursive: true });
const size = 100 * 1024 * 1024;

function fixture(name, write) {
  const path = join(directory, 'muvuel-benchmark-100mib-' + name + '.json');
  const file = openSync(path, 'wx');
  let bytes = 0;
  try {
    write((text) => { bytes += writeSync(file, text); return bytes; });
  } finally {
    closeSync(file);
  }
  if (bytes !== size) throw new Error('Unexpected fixture size.');
  console.log(path);
}

function pad(write, length) {
  const block = 'x'.repeat(1024 * 1024);
  while (length > 0) {
    write(block.slice(0, Math.min(length, block.length)));
    length -= block.length;
  }
}

fixture('records', (write) => {
  write('{"records":[');
  const filler = 'a'.repeat(930);
  for (let n = 0; n < 100_000; n++) {
    write((n ? ',' : '') + '{"n":' + n + ',"status":' + (n % 2 ? 503 : 200) + ',"text":"'
      + filler + (n === 99_999 ? 'muvuel-bench-rare' : '') + '"}');
  }
  pad(write, size - write('],"tail":"') - 2);
  write('"}');
});

fixture('long', (write) => {
  const end = 'muvuel-bench-rare","tail":true}';
  pad(write, size - write('{"blob":"') - end.length);
  write(end);
});
