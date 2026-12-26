/** What a failed launch or quit leaves for whoever reads the run: the app's output, the end of its log and where it was stuck. */
import { spawnSync } from 'node:child_process';
import * as fs from 'node:fs';
import * as path from 'node:path';

/** Where failures leave their evidence; CI uploads this directory as an artifact when the job fails. */
export const FAILURE_CAPTURE_DIR = path.resolve(import.meta.dirname, '../../test-results/failures');

/** How much of the app's log the evidence keeps, from its end. */
const LOG_TAIL_BYTES = 64 * 1024;
/** How long `sample` may take (it samples for 3 s); past it, it's killed, so the evidence can't become the next hang. */
const SAMPLE_SECONDS = 10;

/** The log the app opened, from the line it prints on stderr (`AppLog.openSession`). */
function logPath(stderr: string): string | undefined {
  return stderr.match(/^Devora Sapphire log: (.+)$/m)?.[1];
}

/** The end of a file, at most `bytes` of it, read without reading the rest. */
function tail(file: string, bytes: number): string {
  const fd = fs.openSync(file, 'r');
  try {
    const size = fs.fstatSync(fd).size;
    const length = Math.min(size, bytes);
    const buffer = Buffer.alloc(length);
    fs.readSync(fd, buffer, 0, length, size - length);
    return (size > length ? `(its last ${length} of ${size} bytes)\n` : '') + buffer.toString('utf8');
  } finally {
    fs.closeSync(fd);
  }
}

/** The app's threads, sampled for 3 s, or why there's no sample. */
function sample(pid: number): string {
  const result = spawnSync('sample', [String(pid), '3'], { encoding: 'utf8', timeout: SAMPLE_SECONDS * 1000, killSignal: 'SIGKILL' });
  if (result.error) return `(sample failed: ${result.error.message})`;
  if (result.status !== 0) return `(sample exited ${result.status ?? result.signal}: ${result.stderr.trim()})`;
  return result.stdout.split('\nBinary Images:')[0];
}

/** Whether the app's main thread waited on WindowServer in every one of a sample's samples (the shared rule). */
function waitsOnWindowServer(sample: string): boolean {
  return spawnSync(path.resolve(import.meta.dirname, '../../scripts/waits-on-windowserver.sh'), { input: sample }).status === 0;
}

/**
 * Writes a failed launch's or quit's evidence to `FAILURE_CAPTURE_DIR`, says on stderr at once what failed and where its
 * evidence is (a whole line, so a CI log shows it as it happens), and returns the file, and whether the app waited on
 * WindowServer all along (a runner whose WindowServer stopped answering, `waits-on-windowserver.sh`). `pid` is the app's
 * while it still runs, to sample where it's stuck; `context` is a section on what only the caller knows.
 */
export function captureAppFailure(kind: 'launch' | 'quit', label: string, failure: Error, stderr: string, pid: number | undefined, context: { title: string; text: string }): { file: string; waitedOnWindowServer: boolean } {
  fs.mkdirSync(FAILURE_CAPTURE_DIR, { recursive: true });
  const file = path.join(FAILURE_CAPTURE_DIR, `${Date.now()}-${label.replace(/[^a-zA-Z0-9_-]+/g, '_').slice(0, 120)}.${kind}.txt`);
  const log = logPath(stderr);
  let logText: string;
  try {
    logText = log ? tail(log, LOG_TAIL_BYTES) : '(the app printed no log path on stderr)';
  } catch (error) {
    logText = `(${log} unreadable: ${error})`;
  }
  const threads = pid === undefined ? '(the app had exited)' : sample(pid);
  const waitedOnWindowServer = pid !== undefined && waitsOnWindowServer(threads);
  fs.writeFileSync(file, [
    `# ${failure.message.split('\n')[0]}`,
    `## ${context.title}\n${context.text}`,
    `## The app's stderr\n${stderr}`,
    `## ${log ?? 'The app\'s log'} (its end)\n${logText}`,
    `## The app's threads (sample, 3 s)${waitedOnWindowServer ? ': its main thread waited on WindowServer in every sample' : ''}\n${threads}`,
  ].join('\n\n') + '\n');
  fs.writeSync(2, `\nacceptance: ${label}: ${failure.message.split('\n')[0]}; its evidence: ${file}\n`);
  return { file, waitedOnWindowServer };
}
