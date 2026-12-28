import assert from 'node:assert';
import * as path from 'node:path';
import { Given, When, Then } from '@cucumber/cucumber';
import { EmberWorld } from '../support/world';
import {
  createTestWorkspace,
  setupClaudeHook,
  readHookLog,
  runClaudePrompt,
  ClaudeHookType,
} from '../../../acceptance/support/claude-helper';
import { claudeTerminal } from '../support/claude-terminal';

const HOOK_LOG_TIMEOUT_MS = 20_000;

async function pollForHookLog(logPath: string, key: string, timeoutMs: number): Promise<Map<string, string>> {
  const start = Date.now();
  while (Date.now() - start < timeoutMs) {
    const entries = readHookLog(logPath);
    if (entries.has(key)) return entries;
    await new Promise((r) => setTimeout(r, 200));
  }
  throw new Error(`${key} not in the hook log within ${timeoutMs}ms at ${logPath}`);
}

Given(
  'a workspace session exists with a Claude Code hook',
  async function (this: EmberWorld) {
    const workspacePath = createTestWorkspace();
    const hookLogPath = path.join(workspacePath, '.claude', 'hook-log.txt');
    this.workspacePath = workspacePath;
    this.hookLogPath = hookLogPath;
    setupClaudeHook(workspacePath, hookLogPath, 'PostToolUse');

    await this.driver.eval(
      `await window.__test.sessionManager.createSession('claude-test', ${JSON.stringify({ kind: 'shell', cwd: workspacePath })})`,
    );
  },
);

When(
  'Claude Code runs and triggers a tool use',
  { timeout: 120_000 },
  async function (this: EmberWorld) {
    this.stopAutoApprove = await runClaudePrompt(claudeTerminal(this.driver), 'Write the word hello to test-output.txt');
  },
);

Then(
  'the hook should open a preview pane on the {word} session',
  { timeout: 120_000 },
  async function (this: EmberWorld, ordinal: string) {
    const lookup = ordinal === 'active' ? 'getActiveSession()' : `getSessions()[${ordinalToIndex(ordinal)}]`;
    await this.driver.pollFor(
      `return window.__test.sessionManager.${lookup}?.getPreviewCount() ?? 0`,
      1,
      90_000,
    );
  },
);

Then(
  'the hook script should have received DEVORA_PTY_ID',
  { timeout: 30_000 },
  async function (this: EmberWorld) {
    const ptyId = (await pollForHookLog(this.hookLogPath!, 'PTY_ID', HOOK_LOG_TIMEOUT_MS)).get('PTY_ID')!;
    assert.notStrictEqual(ptyId.trim(), '', 'PTY_ID is empty');
    assert.match(ptyId, /^\d+$/, 'PTY_ID is not a number');
  },
);

Then(
  'the hook script should have received DEVORA_IPC_PORT',
  { timeout: 30_000 },
  async function (this: EmberWorld) {
    const ipcPort = (await pollForHookLog(this.hookLogPath!, 'IPC_PORT', HOOK_LOG_TIMEOUT_MS)).get('IPC_PORT')!;
    assert.notStrictEqual(ipcPort.trim(), '', 'IPC_PORT is empty');
    assert.match(ipcPort, /^\d+$/, 'IPC_PORT is not a number');
  },
);

const ORDINALS: Record<string, number> = { first: 0, second: 1, third: 2 };

function ordinalToIndex(ordinal: string): number {
  const index = ORDINALS[ordinal];
  if (index === undefined) throw new Error(`Unknown ordinal: ${ordinal}`);
  return index;
}

Given(
  'the {word} session has a workspace with a {word} Claude Code hook',
  async function (this: EmberWorld, ordinal: string, hookType: string) {
    const targetIndex = ordinalToIndex(ordinal);

    const workspacePath = createTestWorkspace();
    const hookLogPath = path.join(workspacePath, '.claude', 'hook-log.txt');
    this.workspacePath = workspacePath;
    this.hookLogPath = hookLogPath;
    setupClaudeHook(workspacePath, hookLogPath, hookType as ClaudeHookType);

    const oldSessionId = await this.driver.eval(
      `return window.__test.sessionManager.getSessions()[${targetIndex}]?.id`,
    );
    if (oldSessionId === undefined) {
      throw new Error(`No session at index ${targetIndex} to replace`);
    }
    await this.driver.eval(
      `window.__test.sessionManager.closeSession(${oldSessionId})`,
    );

    await this.driver.eval(
      `await window.__test.sessionManager.createSession('claude-test', ${JSON.stringify({ kind: 'shell', cwd: workspacePath })})`,
    );

    const lastIndex: number = await this.driver.eval(
      'return window.__test.sessionManager.getSessionCount() - 1',
    );
    for (let i = lastIndex; i > targetIndex; i--) {
      await this.driver.eval(
        'window.__test.sessionManager.moveTabBackward()',
      );
    }
  },
);

When(
  'Claude Code triggers a tool use in the {word} session',
  { timeout: 120_000 },
  async function (this: EmberWorld, ordinal: string) {
    const index = ordinalToIndex(ordinal);

    const sessionId = await this.driver.eval(
      `return window.__test.sessionManager.getSessions()[${index}]?.id`,
    );
    if (sessionId === undefined) {
      throw new Error(`No session at index ${index}`);
    }

    const previousSessionId = await this.driver.eval(
      'return window.__test.sessionManager.getActiveSessionId()',
    );

    await this.driver.eval(
      `window.__test.sessionManager.activateSession(${sessionId})`,
    );

    this.stopAutoApprove = await runClaudePrompt(claudeTerminal(this.driver), 'Write the word hello to test-output.txt');

    // Wait for the PostToolUse hook to fire (confirmed by the hook log appearing) before switching back to the previous session.
    if (this.hookLogPath) {
      await pollForHookLog(this.hookLogPath, 'PTY_ID', HOOK_LOG_TIMEOUT_MS);
    }

    if (previousSessionId !== null && previousSessionId !== sessionId) {
      await this.driver.eval(
        `window.__test.sessionManager.activateSession(${previousSessionId})`,
      );
    }
  },
);

