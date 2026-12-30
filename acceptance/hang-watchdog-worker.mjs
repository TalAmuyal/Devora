// The hang watchdog's thread (hang-watchdog.ts): it runs while the main thread is blocked, so it reports and stops a run
// that can't report or stop itself. Plain JavaScript, so it doesn't depend on the main thread's TypeScript loader.
import { spawn } from 'node:child_process';
import * as fs from 'node:fs';
import * as path from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { parentPort, workerData } from 'node:worker_threads';

const { limitSeconds, report } = workerData;
const verdictFile = report.replace(/\.txt$/, '') + '.json';
const OUTPUT_TAIL = 64 * 1024;
const RECENT = 20;
const GRACE_MS = 10_000;
// How long each piece of evidence may take: a command past it is killed (SIGKILL, which it can't ignore) and left behind,
// so that no evidence command, however stuck, keeps the run from being stopped. ACCEPTANCE_HANG_EVIDENCE_SECONDS replaces
// them all, for hang-watchdog.test.sh, whose stand-ins never answer and would otherwise wait them out.
const deadline = (seconds) => Number(process.env.ACCEPTANCE_HANG_EVIDENCE_SECONDS || seconds);
const PS_SECONDS = deadline(10);
const SAMPLE_SECONDS = deadline(20);
const SCREENSHOT_SECONDS = deadline(10);
const LOG_SECONDS = deadline(20);
const STAT_SECONDS = deadline(10);
// The window server's own log before the stop, whatever it said: whether something of the run's preceded its freeze.
const WINDOWSERVER_LOG_MINUTES = 5;

/** The latest activities, oldest first, each `{ at, what }`. */
const recent = [];
const outputs = new Map();
/** The scenario running, as the flake report knows it (`{ suite, name }`, cucumber.sh's identity), or null between scenarios. */
let scenario = null;
const startedAt = new Date();
/** The evidence of the harness's stop, once asked (it gathers once); a hang after it waits for it before stopping the run. */
let harnessStop = null;

parentPort.on('message', (message) => {
  if (message.stop !== undefined) {
    harnessStop ??= gather(message.stop, recent.at(-1)?.what ?? message.stop, message.verdict ?? null)
      .catch((error) => fs.writeSync(2, `\nacceptance: the stop's evidence failed: ${error?.stack ?? error}\n`))
      .then(() => parentPort.postMessage({ stopped: true }));
  } else if (message.activity !== undefined) {
    recent.push({ at: Date.now(), what: message.activity });
    if (recent.length > RECENT) recent.shift();
    if (message.scenario !== undefined) scenario = message.scenario;
  } else {
    outputs.set(message.label, ((outputs.get(message.label) ?? '') + message.chunk).slice(-OUTPUT_TAIL));
  }
});

// Once, so that a log without it shows the watchdog never started (rather than started and stayed silent).
// Straight to the file descriptor: the worker's process.stderr goes through the main thread, which may be blocked.
fs.writeSync(2, `acceptance: the hang watchdog is watching (it stops the run after ${limitSeconds} s without progress)\n`);

const timer = setInterval(() => {
  const latest = recent.at(-1);
  if (!latest || Date.now() - latest.at < limitSeconds * 1000) return;
  clearInterval(timer);
  const reason = `no progress for ${Math.round((Date.now() - latest.at) / 1000)} s since ${latest.what}`;
  // After the harness's stop, its report and verdict stand, and the hang is added to them.
  const evidence = harnessStop
    ? harnessStop.then(() => {
      fs.appendFileSync(report, `\n## Then ${reason}\n`);
      fs.writeSync(2, `\nacceptance: then ${reason}; stopping the run\n`);
    })
    : gather(reason, latest.what, null);
  void evidence.then(stopTheRun);
}, 1000);

/**
 * Runs a command for its output, for at most `seconds`: past that it's killed with SIGKILL and not waited for, since a
 * process stuck in a call to WindowServer may never exit. Resolves to `{ stdout, finished }`.
 */
function bounded(command, args, seconds) {
  return new Promise((resolve) => {
    let stdout = '';
    let child;
    try {
      child = spawn(command, args, { stdio: ['ignore', 'pipe', 'ignore'] });
    } catch (error) {
      resolve({ stdout: '', finished: false, error: error.message });
      return;
    }
    child.stdout.on('data', (chunk) => { stdout += chunk; });
    const deadline = setTimeout(() => {
      child.kill('SIGKILL');
      child.stdout.destroy();
      resolve({ stdout, finished: false });
    }, seconds * 1000);
    child.on('error', (error) => {
      clearTimeout(deadline);
      resolve({ stdout, finished: false, error: error.message });
    });
    child.on('close', (code) => {
      clearTimeout(deadline);
      resolve({ stdout, finished: code === 0, error: code === 0 ? undefined : `exit ${code}` });
    });
  });
}

/** Why a command gave no evidence, in the report's words. */
function missing(what, seconds, result) {
  return result.error ? `(${what} failed: ${result.error})` : `(${what} didn't finish within ${seconds} s, and was killed)`;
}

const PS = ['-axo', 'pid=,ppid=,etime=,command='];

/** Every process but the `ps` listing them, or null when `ps` didn't answer. */
async function processes() {
  const result = await bounded('ps', PS, PS_SECONDS);
  if (!result.finished) return null;
  return result.stdout.split('\n').filter(Boolean).map((row) => {
    const [, pid, ppid, etime, command] = row.match(/^\s*(\d+)\s+(\d+)\s+(\S+)\s(.*)$/);
    return { pid: Number(pid), ppid: Number(ppid), etime, command };
  }).filter((p) => p.command !== `ps ${PS.join(' ')}`);
}

function descendantsOf(pid, all) {
  const children = all.filter((p) => p.ppid === pid);
  return children.flatMap((child) => [child, ...descendantsOf(child.pid, all)]);
}

/** The nearest few, which show what started the run (in CI: mise, through with-ui-lock.sh). */
function ancestorsOf(pid, all, levels = 3) {
  const parent = all.find((p) => p.pid === all.find((q) => q.pid === pid)?.ppid);
  return parent && parent.pid > 1 && levels > 0 ? [...ancestorsOf(parent.pid, all, levels - 1), parent] : [];
}

function describe(rows) {
  return rows.map((p) => `${String(p.pid).padStart(6)} ${String(p.ppid).padStart(6)} ${p.etime.padStart(11)}  ${p.command}`).join('\n') || '(none)';
}

/** The local time `log show --start` takes. */
function logTime(date) {
  const pad = (n) => String(n).padStart(2, '0');
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

/** The stop's record for the test outcomes (scripts/ci/test-outcomes/acceptance-watchdog.sh). */
function writeVerdict(stopped, activity, verdict, evidence) {
  fs.writeFileSync(verdictFile, JSON.stringify({
    suite: stopped?.suite ?? null,
    name: stopped?.name ?? null,
    activity,
    verdict,
    fences_from: evidence?.fencesFrom ?? null,
    windowserver_unanswered: evidence?.unanswered || null,
  }) + '\n');
}

/** A runner verdict on the CI run's summary page, where whoever looks at the failure sees it before the log. */
function annotate(message) {
  if (process.env.GITHUB_ACTIONS !== 'true') return;
  const escaped = message.replaceAll('%', '%25').replaceAll('\r', '%0D').replaceAll('\n', '%0A');
  fs.writeSync(1, `\n::warning title=Runner problem::acceptance: ${escaped}\n`);
}

/**
 * Names the reason first (a hang, or what the harness gave to `stop`), and the harness's verdict when it gave one, then
 * gathers what it can, each piece appended to the report as it comes: a stuck evidence command can cost the evidence,
 * never the name or the verdict.
 */
async function gather(reason, activity, harnessVerdict) {
  // The scenario stopped at: a run the harness stops goes on to skip the rest meanwhile.
  const stopped = scenario;
  fs.mkdirSync(path.dirname(report), { recursive: true });
  const append = (section) => fs.appendFileSync(report, `\n${section}\n`);
  fs.writeFileSync(report, [
    `# ${reason[0].toUpperCase()}${reason.slice(1)}`,
    `## The latest activity, oldest first\n${recent.map((a) => `${new Date(a.at).toISOString()}  ${a.what}`).join('\n')}`,
  ].join('\n\n') + '\n');
  fs.writeSync(2, `\nacceptance: ${reason}; stopping the run. What was running, and the main thread's stack: ${report}\n`);
  if (harnessVerdict) {
    writeVerdict(stopped, activity, harnessVerdict, null);
    if (harnessVerdict === 'runner') annotate(reason);
  }

  const all = await processes();
  if (all) {
    const run = all.find((p) => p.pid === process.pid);
    append(`## The run, under its ancestors (pid, ppid, elapsed, command)\n${describe([...ancestorsOf(process.pid, all), ...(run ? [run] : [])])}`);
    append(`## What the run started, still running\n${describe(descendantsOf(process.pid, all))}`);
  } else {
    append(`## Processes\n(ps didn't answer within ${PS_SECONDS} s)`);
  }

  // The main thread's native stack shows whether it's blocked in a synchronous spawn (node::SyncProcessRunner).
  // Before the screenshot: `sample` doesn't need WindowServer, while a screenshot waits for it.
  const sampleFile = `${report}.sample`;
  const sample = await bounded('sample', [String(process.pid), '3', '-file', sampleFile], SAMPLE_SECONDS);
  append(`## The run's threads (sample, 3 s)\n${sample.finished ? fs.readFileSync(sampleFile, 'utf8').split('\nBinary Images:')[0] : missing('sample', SAMPLE_SECONDS, sample)}`);
  fs.rmSync(sampleFile, { force: true });

  const screenshot = report.replace(/\.txt$/, '') + '.png';
  const capture = await bounded('screencapture', ['-x', screenshot], SCREENSHOT_SECONDS);
  // As the UI test watchdog says it (project-macos-app/scripts/ui-test-watchdog.sh).
  const unanswered = !capture.finished && !capture.error ? `WindowServer didn't answer within ${SCREENSHOT_SECONDS}s` : '';
  append(`## Screenshot\n${capture.finished ? screenshot : unanswered ? `no screenshot: ${unanswered}` : missing('screencapture', SCREENSHOT_SECONDS, capture)}`);

  // Beside the fences' query, so it adds no deadline of its own to the stop.
  const windowServerLog = bounded('log', ['show', '--last', `${WINDOWSERVER_LOG_MINUTES}m`, '--style', 'compact',
    '--predicate', 'process == "WindowServer"'], LOG_SECONDS);
  // The UI test watchdog's rule (`project-macos-app/scripts/ui-test-watchdog.sh`): the runner, not the test, when WindowServer logged
  // GPU fence timeouts since the run started and didn't answer when the watchdog fired.
  const fences = await bounded('log', ['show', '--start', logTime(startedAt), '--style', 'compact',
    '--predicate', 'process == "WindowServer" AND eventMessage CONTAINS "timed out fence"'], LOG_SECONDS);
  const fenceLines = fences.stdout.split('\n').filter((line) => line.includes('timed out fence'));
  const firstFence = fenceLines[0]?.match(/^\S+ \S+/)?.[0] ?? null;
  const frozen = unanswered && fenceLines.length > 0;
  const verdict = harnessVerdict ?? (frozen ? 'runner' : 'test');
  const seen = frozen
    ? `WindowServer stopped answering (${fenceLines.length} "timed out fence" lines from ${firstFence}; ${unanswered})`
    : `WindowServer ${unanswered ? `didn't answer (${unanswered}), but logged no GPU fence timeouts` : 'answered'}${fences.finished ? '' : ` (${missing('log show', LOG_SECONDS, fences)})`}`;
  append(`## Verdict: ${verdict}\n${harnessVerdict ? `The harness's (above). The watchdog saw: ${seen}` : frozen ? `Runner problem, not the test: ${seen}` : seen}`);
  writeVerdict(stopped, activity, verdict, { fencesFrom: firstFence, unanswered });
  if (verdict === 'runner' && !harnessVerdict) annotate(`runner problem, not the test: ${seen}`);

  // Whether the machine was short of memory, and what the window server said before the stop.
  for (const [command, args] of [['memory_pressure', ['-Q']], ['vm_stat', []]]) {
    const result = await bounded(command, args, STAT_SECONDS);
    append(`## ${command} ${args.join(' ')}\n${result.finished ? result.stdout.trim() : missing(command, STAT_SECONDS, result)}`);
  }
  const windowServer = await windowServerLog;
  const windowServerFile = report.replace(/\.txt$/, '') + '.windowserver.txt';
  fs.writeFileSync(windowServerFile, windowServer.stdout);
  append(`## WindowServer's log, its last ${WINDOWSERVER_LOG_MINUTES} minutes\n${windowServerFile}${windowServer.finished ? '' : ` (${missing('log show', LOG_SECONDS, windowServer)}; what it printed until then)`}`);

  for (const [label, text] of outputs) append(`## ${label} (its end)\n${text}`);
}

/** Stops the processes the run started, first, since the run may be blocked waiting for one and they mustn't outlive it, then the run. */
async function stopTheRun() {
  const all = await processes();
  await terminate(all ? descendantsOf(process.pid, all).map((p) => p.pid) : []);
  await terminate([process.pid]);
}

function alive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

/** SIGTERM, then SIGKILL for those still there after the grace: a blocked main thread can't run a SIGTERM handler. */
async function terminate(pids) {
  for (const pid of pids) {
    try { process.kill(pid, 'SIGTERM'); } catch { /* already gone */ }
  }
  const deadline = Date.now() + GRACE_MS;
  while (pids.some(alive) && Date.now() < deadline) await sleep(100);
  for (const pid of pids.filter(alive)) {
    try { process.kill(pid, 'SIGKILL'); } catch { /* already gone */ }
  }
}
