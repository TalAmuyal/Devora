import * as path from 'node:path';
import { Worker } from 'node:worker_threads';

/**
 * Names a hang that Cucumber's step timeouts can't: one that blocks the main thread (a synchronous spawn that never
 * returns stops every timer, Cucumber's included), or one outside any step (a hook without a timeout, a process that
 * doesn't exit after the last scenario).
 * It watches from a worker thread, which a blocked main thread doesn't stop. When nothing has started or finished for
 * `ACCEPTANCE_HANG_LIMIT_SECONDS` (300 by default; the longest step timeout is 120 s), it writes what was running, the
 * processes around the run, the main thread's stack, a screenshot and the launched processes' output to
 * `ACCEPTANCE_HANG_REPORT` (test-results/failures/hang.txt, which CI uploads with the failure captures), then stops the
 * run and the processes it started. A harness can stop the run for a reason of its own (`stop`), with the same evidence.
 * `hang-watchdog-formatter.ts` reports the run's progress to it; a harness reports what its launched processes print.
 */
export interface HangWatchdog {
  /**
   * Something started or finished: the wait starts over, and a hang names the latest. `scenario`, when given, is the
   * scenario now running (null once it finished), by the flake report's identity, which a hang's verdict records.
   */
  activity(what: string, scenario?: { suite: string; name: string } | null): void;
  /** Output of a process the harness launched, such as the app's stderr: the report ends with the end of each. */
  output(label: string, chunk: string): void;
  /**
   * Names the run's stop now, for `reason` (lowercase, as it follows "acceptance: "), and writes the evidence of a hang:
   * for a run that still makes progress but can't succeed, such as one whose app no longer launches. `verdict`, when the
   * harness knows it, is recorded first, so no later evidence command can cost it; without one, the watchdog decides as for
   * a hang. The run isn't killed: the harness winds it down (skips what's left) and awaits `stopped` before it exits. Should
   * it make no progress meanwhile, it's stopped as a hang.
   */
  stop(reason: string, verdict?: 'runner' | 'test'): void;
  /** Resolves once the evidence of the harness's `stop` is written. */
  stopped(): Promise<void>;
}

// One for the formatter and the harness alike: package.json makes this directory ESM, so tsx loads this file once.
// (Without it, tsx loaded it as CommonJS too, a second copy with a watchdog of its own.)
let watchdog: HangWatchdog | undefined;

/** The run's one watchdog; it watches from the first activity (the formatter's start), so a run without the formatter is never stopped. */
export function hangWatchdog(): HangWatchdog {
  if (!watchdog) {
    const worker = new Worker(new URL('./hang-watchdog-worker.mjs', import.meta.url), {
      workerData: {
        limitSeconds: Number(process.env.ACCEPTANCE_HANG_LIMIT_SECONDS ?? 300),
        report: path.resolve(process.env.ACCEPTANCE_HANG_REPORT ?? 'test-results/failures/hang.txt'),
      },
    });
    // It never keeps a run that finished from exiting: one that doesn't exit on its own is what it reports.
    worker.unref();
    // Listened for only once a stop is asked, so that the listener never keeps a run alive that wasn't stopped.
    let stopped: Promise<void> | undefined;
    watchdog = {
      activity: (what, scenario) => worker.postMessage({ activity: what, scenario }),
      output: (label, chunk) => worker.postMessage({ label, chunk }),
      stop: (reason, verdict) => {
        stopped ??= new Promise((resolve) => {
          const onMessage = (message: { stopped?: boolean }) => {
            if (!message.stopped) return;
            worker.off('message', onMessage);
            resolve();
          };
          worker.on('message', onMessage);
        });
        worker.postMessage({ stop: reason, verdict });
      },
      stopped: () => stopped ?? Promise.resolve(),
    };
  }
  return watchdog;
}
