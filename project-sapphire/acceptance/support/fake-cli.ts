import * as fs from 'node:fs';
import * as path from 'node:path';
import type { SapphireWorld } from './world';

/**
 * The fake CLI's agent launches, in order, as it reports them (`app.ts` puts its report beside the config): each one's
 * arguments. Not the model list's probes (initialize-only launches that save no session), which the New Agent dialog and
 * the Claude card start whenever they open.
 */
export function agentLaunches(world: SapphireWorld): string[][] {
  const report = fs.readFileSync(path.join(path.dirname(world.testConfigPath), 'fake-claude.jsonl'), 'utf8');
  return report.split('\n').filter(Boolean).map((line) => JSON.parse(line))
    .filter((entry) => entry.kind === 'start' && !entry.args.includes('--no-session-persistence'))
    .map((entry) => entry.args);
}

/** The batches of notifications the fake CLI was sent, in order, as it reports them: each one's prompt. */
export function notificationBatches(world: SapphireWorld): string[] {
  const file = path.join(path.dirname(world.testConfigPath), 'fake-claude.jsonl');
  if (!fs.existsSync(file)) return [];
  return fs.readFileSync(file, 'utf8').split('\n').filter(Boolean).map((line) => JSON.parse(line))
    .filter((entry) => entry.kind === 'user' && typeof entry.message?.content === 'string')
    .map((entry) => entry.message.content as string)
    .filter((text) => /^\d+ notifications? for you\./.test(text));
}

/** What Devora's tool `tool` answered the fake CLI, in order, as it reports it: each answer's text. */
export function toolAnswers(world: SapphireWorld, tool: string): string[] {
  const file = path.join(path.dirname(world.testConfigPath), 'fake-claude.jsonl');
  if (!fs.existsSync(file)) return [];
  return fs.readFileSync(file, 'utf8').split('\n').filter(Boolean).map((line) => JSON.parse(line))
    .filter((entry) => entry.kind === 'tool_answered' && entry.tool === tool && !entry.is_error)
    .map((entry) => entry.text as string);
}
