import { invoke } from '@tauri-apps/api/core';

type Command = 'find_in_document' | 'query_records' | 'copy_records' | 'export_records';
type Lane = 'find' | 'records';
type Job = { lane: Lane; run: () => Promise<void>; cancel: () => void };
let running: Job | undefined;
const waiting: Job[] = [];
let nextJob = Date.now() * 1024;

function startNext() {
  if (running) return;
  running = waiting.shift();
  if (!running) return;
  void running.run().finally(() => {
    running = undefined;
    startNext();
  });
}

export function analyze<T>(command: Command, args: Record<string, unknown>) {
  const job = nextJob += 2;
  const lane = command === 'find_in_document' ? 'find' : 'records';
  let cancelled = false;
  let task: Job;
  const promise = new Promise<T | undefined>((resolve, reject) => { task = {
    lane,
    async run() {
      try {
        const result = await invoke<T>(command, { ...args, job });
        if (!cancelled) resolve(result);
      } catch (error) {
        if (!cancelled) reject(error);
      }
    },
    cancel() {
      if (cancelled) return;
      cancelled = true;
      const pending = waiting.indexOf(task);
      if (pending !== -1) waiting.splice(pending, 1);
      if (running === task) void invoke('cancel_analysis', { job }).catch(() => {});
      resolve(undefined);
    },
  }; });
  waiting.find((queued) => queued.lane === lane)?.cancel();
  if (running?.lane === lane) running.cancel();
  waiting.push(task!);
  startNext();
  return { job, promise, cancel: task!.cancel };
}
