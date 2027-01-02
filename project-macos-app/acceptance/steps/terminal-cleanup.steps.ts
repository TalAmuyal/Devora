import assert from 'node:assert';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { Then, When } from '@cucumber/cucumber';
import { quit, stop } from '../support/app';
import { AppWorld } from '../support/world';

// On macOS, libghostty runs each terminal's program under `login`, which stays as the program's parent and ends with it.

interface Process { pid: number; parent: number; command: string }

/** A shell misses its terminal's hangup only in its first 60 ms or so: with one opened this often until the end, some are always that young. */
const SHELLS_APART_MS = 15;
/** How many shells run before Devora is ended, so that it does start them as fast as they are asked for. */
const SHELLS_RUNNING = 3;

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

async function processes(): Promise<Process[]> {
  const { stdout } = await promisify(execFile)('ps', ['-axo', 'pid=,ppid=,comm='], { maxBuffer: 64 * 1024 * 1024 });
  return stdout.split('\n').flatMap((line) => {
    const match = line.match(/^\s*(\d+)\s+(\d+)\s+(.+)$/);
    return match ? [{ pid: Number(match[1]), parent: Number(match[2]), command: match[3] }] : [];
  });
}

async function loginsUnder(parent: number): Promise<number[]> {
  return (await processes()).filter((process) => process.parent === parent && process.command.endsWith('login')).map(({ pid }) => pid);
}

When(/^Devora (quits|is terminated|is killed) while shells are starting$/, async function (this: AppWorld, ending: string) {
  this.orphansBefore = await loginsUnder(1);
  let ended = false;
  const opening = (async () => {
    while (!ended) {
      // Not waited for: the app may end before it answers.
      this.bridge.dispatch({ command: 'openShell' }).catch(() => {});
      await sleep(SHELLS_APART_MS);
    }
  })();
  try {
    const deadline = Date.now() + 10_000;
    while ((await loginsUnder(this.app.pid!)).length < SHELLS_RUNNING) assert.ok(Date.now() < deadline, 'the shells did not start');
  } finally {
    ended = true;
  }
  if (ending === 'quits') await quit({ app: this.app, bridge: this.bridge });
  else await stop(this.app, ending === 'is killed' ? 'SIGKILL' : 'SIGTERM');
  await opening;
});

Then('none of its shells should still run', async function (this: AppWorld) {
  // An ended app's processes are launchd's (1).
  const left = async () => (await loginsUnder(1)).filter((pid) => !this.orphansBefore!.includes(pid));
  const deadline = Date.now() + 5000;
  let remaining = await left();
  while (remaining.length > 0 && Date.now() < deadline) {
    await sleep(50);
    remaining = await left();
  }
  // `login` runs as root, and ends once its shell does.
  for (const shell of (await processes()).filter(({ parent }) => remaining.includes(parent))) process.kill(shell.pid, 'SIGKILL');
  assert.equal(remaining.length, 0, `${remaining.length} shells outlived Devora`);
});
