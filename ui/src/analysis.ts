import { invoke } from '@tauri-apps/api/core';

type Job = { run: () => Promise<void>; cancel: () => void };
let running: Job | undefined;
let waiting: Job | undefined;
let nextJob = Date.now() * 1024;

function startNext() {
  if (running || !waiting) return;
  running = waiting;
  waiting = undefined;
  void running.run().finally(() => {
    running = undefined;
    startNext();
  });
}

export function analyze<T>(command: string, args: Record<string, unknown>) {
  const job = nextJob += 2;
  let cancelled = false;
  let task: Job;
  const promise = new Promise<T | undefined>((resolve, reject) => { task = {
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
      if (waiting === task) waiting = undefined;
      if (running === task) void invoke('cancel_analysis', { job }).catch(() => {});
      resolve(undefined);
    },
  }; });
  waiting?.cancel();
  running?.cancel();
  waiting = task!;
  startNext();
  return { job, promise, cancel: task!.cancel };
}
