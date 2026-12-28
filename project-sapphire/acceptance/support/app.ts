/** Launching, quitting and killing the app under test. */

import { execFileSync, spawn, type ChildProcess } from 'node:child_process';
import * as fs from 'node:fs';
import * as path from 'node:path';
import { hangWatchdog } from '../../../acceptance/hang-watchdog';
import { Bridge, type AppState } from './bridge';
import { captureAppFailure } from './launch-evidence';

const PROJECT_DIR = path.resolve(import.meta.dirname, '../..');
export const APP_BINARY = path.join(path.resolve(PROJECT_DIR, process.env.SAPPHIRE_APP!), 'Contents/MacOS/Devora Sapphire');
export const BUNDLED_APP_BINARY = path.join(PROJECT_DIR, 'build/bundle/Devora Sapphire.app/Contents/MacOS/Devora Sapphire');
/** How long after its latest notification a batch waits for more, in the app the harness launches. */
export const NOTIFICATION_QUIET_MS = 300;
/** The core's deterministic fake Claude CLI, which agents run instead of Claude (`devora-core`'s `agents/launch.rs`). */
const FAKE_CLAUDE = path.resolve(PROJECT_DIR, '../project-core/crates/devora-agent/tests/support/fake_cli.py');
const FAKE_CLAUDE_FIXTURES = path.resolve(PROJECT_DIR, '../project-core/crates/devora-agent/tests/fixtures/claude-2.1.312');

/** The app's stderr, per process, for failure captures. */
export const stderrOf = new WeakMap<ChildProcess, string[]>();
/** What each process was launched for, its scenario's name, to name a failed quit's evidence. */
export const labelOf = new WeakMap<ChildProcess, string>();

/**
 * How long one launch may take in all, from spawning the app until it has settled (`settle`); a normal launch takes 1 to
 * 3 s, but a runner's first launch of a freshly signed build can take much longer. `ACCEPTANCE_LAUNCH_BUDGET_SECONDS`
 * shortens it for the harness's own check.
 */
export const LAUNCH_BUDGET_MS = Number(process.env.ACCEPTANCE_LAUNCH_BUDGET_SECONDS ?? 45) * 1000;
/** The Cucumber timeout of a hook or step that launches the app: above the launch's budget, so a stuck launch fails with its own error. */
export const LAUNCH_TIMEOUT_MS = LAUNCH_BUDGET_MS + 15_000;
/**
 * After this many failed launches in a row, the run stops: the app no longer comes up on this machine, and every
 * scenario left would fail the same way, one budget each, until the job's own time limit. A launch that waited on
 * WindowServer all along stops it at once: the runner's WindowServer stopped answering, and no later launch gets past it.
 */
const LAUNCH_FAILURES_TO_STOP = 3;
let launchFailuresInARow = 0;
let launches = 0;
let lastLaunchedAt: number | undefined;
let stoppedFor: string | undefined;

/** Why the run is being stopped, once it is: no app is launched any more, and `stopped-run.ts` skips the scenarios left. */
export function runStoppedFor(): string | undefined {
  return stoppedFor;
}

/** Stops the run for `reason` (`hangWatchdog().stop`), with the verdict when the harness knows it. */
function stopTheRun(reason: string, verdict?: 'runner' | 'test'): void {
  stoppedFor = reason;
  hangWatchdog().stop(reason, verdict);
}

export interface LaunchedApp {
  app: ChildProcess;
  bridge: Bridge;
}

/**
 * Launches the app on a scenario's config and state directory, and returns once its test bridge is up, or, with `settle`,
 * once the launch has settled (`waitUntilReady`), all within `LAUNCH_BUDGET_MS`.
 *
 * The bridge comes up once the launch is done, or early when the app state couldn't be opened, so that the scenario can answer the startup problem.
 *
 * A launch that fails, for its budget or anything else, leaves its evidence (`captureAppFailure`, under `label`) and
 * stops the app it started, so that no app outlives its scenario; `LAUNCH_FAILURES_TO_STOP` in a row stop the run, as
 * does one that waited on WindowServer all along.
 */
export async function launch(configPath: string, stateDir: string | undefined, options: { binary?: string; home?: string; environment?: Record<string, string>; settle?: boolean; label?: string } = {}): Promise<LaunchedApp> {
  if (stoppedFor !== undefined) {
    // An app launched meanwhile would only fail too, and could outlive the run.
    throw new Error(`Not launched: the run is being stopped: ${stoppedFor}`);
  }
  launches += 1;
  // Only what a login session would provide, so the developer's environment (and a Devora app around the test run) doesn't leak into the app's terminals.
  const env: Record<string, string> = {};
  for (const key of ['HOME', 'SHELL', 'TMPDIR', 'USER', 'LANG']) {
    if (process.env[key]) env[key] = process.env[key]!;
  }
  env.PATH = (process.env.PATH ?? '')
    .split(':')
    .filter((p) => !p.includes('.app/Contents') && !p.includes('/Devora/'))
    .join(':');
  if (options.home) env.HOME = options.home;
  // First on the agents' PATH, where a pull request scenario puts its fake `gh` (`agent-chat.steps.ts`), which the core
  // polls through and an agent's own `gh` finds past its shim; no other scenario has the directory.
  env.PATH = `${path.join(path.dirname(configPath), 'github')}:${env.PATH}`;

  // Launched directly rather than through `open`, so the harness owns the process and its stderr; Sapphire takes no bare arguments, so a window opens.
  const app = spawn(options.binary ?? APP_BINARY, [], {
    env: {
      ...env,
      DEVORA_TEST_CLAUDE_PROGRAM: FAKE_CLAUDE,
      DEVORA_FAKE_FIXTURES: FAKE_CLAUDE_FIXTURES,
      DEVORA_FAKE_REPORT: path.join(path.dirname(configPath), 'fake-claude.jsonl'),
      // Where a step cues the fake CLI to start a turn of its own, or end it (`fake_cli.py`'s `own_turns`).
      DEVORA_FAKE_OWN_TURNS: path.join(path.dirname(configPath), 'fake-own-turns'),
      // Notifications reach an idle agent this long after the latest, not half a minute (`NOTIFICATION_QUIET_MS`).
      DEVORA_TEST_NOTIFICATION_QUIET_MS: String(NOTIFICATION_QUIET_MS),
      // A subscribed pull request is polled this often, not every two minutes (`devora-agent-space`'s `github.rs`).
      DEVORA_TEST_GITHUB_POLL_MS: '300',
      // A subscription failing while online asks for the user after this long, not ten minutes (`devora-agent-space`'s `inbox.rs`).
      DEVORA_TEST_WARN_AFTER_MS: '1000',
      // Models a step has the fake CLI list beside its recording's, once the file exists (`fake_cli.py`).
      DEVORA_FAKE_MODELS: path.join(path.dirname(configPath), 'fake-models.json'),
      // While this file exists, what the agents launch with isn't read, as with a slow login shell (`devora-core`'s `launch.rs`).
      DEVORA_TEST_LOGIN_SHELL_HOLD: path.join(path.dirname(configPath), 'login-shell-hold'),
      ...options.environment,
      DEVORA_TEST_MODE: '1', DEVORA_TEST_HEALTH_FIXTURE: path.join(path.dirname(configPath), 'health-report.json'), DEVORA_CONFIG_PATH: configPath, ...(stateDir ? { DEVORA_STATE_DIR: stateDir } : {}) },
    stdio: ['ignore', 'ignore', 'pipe'],
  });
  const stderr: string[] = [];
  stderrOf.set(app, stderr);
  labelOf.set(app, options.label ?? 'launch');

  const deadline = Date.now() + LAUNCH_BUDGET_MS;
  let waitingFor = "its test bridge's port on stderr";
  let launched = false;
  try {
    const port = await new Promise<number>((resolve, reject) => {
      const timeout = setTimeout(() => reject(new Error(`Timed out after ${LAUNCH_BUDGET_MS / 1000} s`)), LAUNCH_BUDGET_MS);
      app.stderr!.on('data', (chunk: Buffer) => {
        const text = chunk.toString();
        stderr.push(text);
        hangWatchdog().output(`The app's stderr (pid ${app.pid})`, text);
        const match = text.match(/Devora test harness on port (\d+)/);
        if (match) {
          clearTimeout(timeout);
          resolve(parseInt(match[1], 10));
        }
      });
      app.on('error', (error) => {
        clearTimeout(timeout);
        reject(error);
      });
      app.on('exit', (code, signal) => {
        clearTimeout(timeout);
        reject(new Error(`The app exited (${code ?? signal}) before its test bridge started`));
      });
    });
    const bridge = new Bridge(port);
    if (options.settle) {
      waitingFor = 'the launch to settle';
      await waitUntilReady(bridge, Math.max(deadline - Date.now(), 0));
    }
    launched = true;
    launchFailuresInARow = 0;
    lastLaunchedAt = Date.now();
    return { app, bridge };
  } catch (error) {
    const failure = new Error(
      `The app's launch failed waiting for ${waitingFor}, within its ${LAUNCH_BUDGET_MS / 1000} s budget: ${error instanceof Error ? error.message : String(error)}`,
    );
    const label = options.label ?? 'launch';
    const history = `This was the run's launch ${launches}; ${lastLaunchedAt === undefined ? 'none before it succeeded' : `the last that succeeded did ${Math.round((Date.now() - lastLaunchedAt) / 1000)} s ago`}.`;
    const evidence = captureAppFailure('launch', label, failure, stderr.join(''), hasExited(app) ? undefined : app.pid, { title: "The run's launches", text: history });
    failure.message += `\nIts stderr, log and threads: ${evidence.file}\nIts stderr's end:\n${stderr.join('').slice(-2000)}`;
    launchFailuresInARow += 1;
    if (evidence.waitedOnWindowServer) {
      stopTheRun(`runner problem, not the test: WindowServer stopped answering (the app's launch for ${label} waited on it in every sample)`, 'runner');
    } else if (launchFailuresInARow >= LAUNCH_FAILURES_TO_STOP) {
      stopTheRun(`${launchFailuresInARow} launches of the app failed in a row, the latest for ${label}: ${failure.message.split('\n')[0]}`);
    }
    throw failure;
  } finally {
    // Whatever ended the launch, an app the scenario won't drive mustn't outlive it; failing to stop it is said, not
    // thrown, so that it doesn't replace why the launch failed.
    if (!launched) {
      await abandon(app).catch((error) => fs.writeSync(2, `\nacceptance: the app of a failed launch didn't stop: ${error}\n`));
    }
  }
}

/** Waits until the app state is open and either every restored tab that runs a terminal runs it, or, when none was restored, the Workspace Hub the launch opens has loaded. */
export function waitUntilReady(bridge: Bridge, timeoutMs?: number): Promise<AppState> {
  // The bridge starts once the launch is done, but restored tabs reach the store's state on a later frame; steps that read the state before acting need it settled.
  return bridge.waitFor(
    'the launch to settle',
    () => bridge.state(),
    (s) =>
      s.startupProblem === null &&
      (s.tabs.length > 0 || (s.hub !== null && !s.hub.loading)) &&
      s.tabs.every((tab) => tab.terminal === 'running' || !runsTerminal(tab.kind)),
    timeoutMs,
  );
}

function runsTerminal(kind: string): boolean {
  return kind === 'shell' || kind === 'workspace';
}

export function hasExited(app: ChildProcess): boolean {
  return app.exitCode !== null || app.signalCode !== null;
}

/** Resolves with the exit code (or signal) once the app has exited. */
export function exited(app: ChildProcess, timeoutMs = 10_000): Promise<number | NodeJS.Signals> {
  if (hasExited(app)) return Promise.resolve(app.exitCode ?? app.signalCode!);
  return new Promise((resolve, reject) => {
    const onExit = (code: number | null, signal: NodeJS.Signals | null) => {
      clearTimeout(timer);
      resolve(code ?? signal!);
    };
    const timer = setTimeout(() => {
      app.off('exit', onExit);
      reject(new Error(`The app did not exit within ${timeoutMs}ms`));
    }, timeoutMs);
    app.once('exit', onExit);
  });
}

/** The processes the app started that still run, as `ps` lists them: what a quit may be waiting for. */
function childrenOf(pid: number): string {
  const [header, ...rows] = execFileSync('ps', ['-wwaxo', 'ppid,pid,stat,etime,command'], { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 }).split('\n');
  const children = rows.filter(row => Number(row.trim().split(/\s+/)[0]) === pid);
  return children.length > 0 ? [header, ...children].join('\n') : '(none)';
}

/**
 * Quits the app as the app menu's Quit does (or "Interrupt and quit", with `interrupt`), and waits for it to exit. One
 * that doesn't leaves its evidence (`captureAppFailure`): the teardown kills it next, and no step's capture covers that.
 */
export async function quit(app: LaunchedApp, interrupt = false): Promise<void> {
  let result: number | NodeJS.Signals;
  try {
    [, result] = await Promise.all([app.bridge.quit(interrupt), exited(app.app)]);
  } catch (error) {
    const pid = app.app.pid;
    if (error instanceof Error && pid !== undefined && !hasExited(app.app)) {
      const children = { title: 'The processes it started that still run', text: childrenOf(pid) };
      const evidence = captureAppFailure('quit', labelOf.get(app.app) ?? 'quit', error, (stderrOf.get(app.app) ?? []).join(''), pid, children);
      error.message += `\nIts stderr, log and threads: ${evidence.file}`;
    }
    throw error;
  }
  if (result !== 0) throw new Error(`The app exited with ${result} on quit:\n${(stderrOf.get(app.app) ?? []).join('')}`);
}

/** Sends `signal` and waits for the app to exit; does nothing if it already has. */
export async function stop(app: ChildProcess, signal: NodeJS.Signals, timeoutMs = 10_000): Promise<void> {
  if (hasExited(app)) return;
  const done = exited(app, timeoutMs);
  app.kill(signal);
  await done;
}

interface AgentChild {
  pid: number;
  parent: number;
  command: string;
}

/** The full command includes the CLI session ID, guarding against PID reuse. */
function agentProcesses(): AgentChild[] {
  const rows = execFileSync('ps', ['-axo', 'pid=,ppid=,command='], { encoding: 'utf8' });
  return rows.split('\n').flatMap(line => {
    const match = line.trim().match(/^(\d+)\s+(\d+)\s+(.+)$/);
    return match && match[3].includes(FAKE_CLAUDE)
      ? [{ pid: Number(match[1]), parent: Number(match[2]), command: match[3] }] : [];
  });
}

async function waitForAgentChildren(children: AgentChild[]): Promise<void> {
  const deadline = Date.now() + 3000;
  let remaining = children;
  while (remaining.length > 0) {
    const current = agentProcesses();
    remaining = remaining.filter(child => current.some(process => process.pid === child.pid && process.command === child.command));
    if (remaining.length === 0) return;
    if (Date.now() >= deadline) {
      throw new Error(`Agent children survived app shutdown: ${remaining.map(child => child.pid).join(', ')}`);
    }
    await new Promise(resolve => setTimeout(resolve, 50));
  }
}

/** Normal Quit reaps agents before fixtures disappear. A forced fallback still
 * waits for the owned fake CLI children, and preserves the shutdown failure. */
export async function shutdown(app: LaunchedApp): Promise<void> {
  const children = agentProcesses().filter(child => child.parent === app.app.pid);
  try {
    // A scenario may end with an agent mid-turn, whose quit would otherwise wait for it.
    if (!hasExited(app.app)) await quit(app, true);
  } finally {
    await abandon(app.app, children);
  }
}

/** Stops the app with signals, SIGKILL for what SIGTERM leaves, and waits for its fake CLI children too. */
async function abandon(app: ChildProcess, children: AgentChild[] = []): Promise<void> {
  if (!hasExited(app)) {
    children.push(...agentProcesses().filter(child => child.parent === app.pid));
    try { await stop(app, 'SIGTERM', 3000); }
    catch { await stop(app, 'SIGKILL', 3000); }
  }
  await waitForAgentChildren(children);
}

/** The processes whose command or environment names `dir` (`ps -E` shows the environment), as `pid command` lines. */
function processesIn(dir: string): string[] {
  const rows = execFileSync('ps', ['-wwEaxo', 'pid=,command='], { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 });
  return rows.split('\n').filter(line => line.includes(dir)).map(line => line.trim().slice(0, 300));
}

/** What's left under `dir`: each file's path, size and last change. */
function contents(dir: string): string[] {
  if (!fs.existsSync(dir)) return [];
  return fs.readdirSync(dir, { recursive: true, encoding: 'utf8' }).map(entry => {
    const stat = fs.lstatSync(path.join(dir, entry));
    return `${entry} (${stat.size} bytes, changed ${stat.mtime.toISOString()})`;
  });
}

/** Removes a scenario's directory once no fake CLI working in it is left: a model lookup the app started can outlive its
 * quit, no longer the app's child, and its report would land in the directory as it's deleted. If the delete still
 * fails, the error says what was left and what was still running there. */
export async function removeScenarioDir(dir: string): Promise<void> {
  const deadline = Date.now() + 3000;
  while (processesIn(dir).some(line => line.includes(FAKE_CLAUDE)) && Date.now() < deadline) {
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  try {
    fs.rmSync(dir, { recursive: true, force: true });
  } catch (error) {
    throw new Error([
      (error as Error).message,
      'Left in it:', ...contents(dir).map(line => `  ${line}`),
      'Still running there:', ...processesIn(dir).map(line => `  ${line}`),
    ].join('\n'));
  }
}
