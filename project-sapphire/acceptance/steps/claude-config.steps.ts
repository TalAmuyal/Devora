import assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as path from 'node:path';
import { DataTable, Given, When, Then } from '@cucumber/cucumber';
import { SapphireWorld } from '../support/world';

function setClaude(world: SapphireWorld, key: string, value: string | null): void {
  const config = JSON.parse(fs.readFileSync(world.testConfigPath, 'utf8'));
  config.claude ??= {};
  config.claude[key] = value;
  fs.writeFileSync(world.testConfigPath, JSON.stringify(config));
}

Given('the global config sets the Claude {string} to {string}', function (this: SapphireWorld, key: string, value: string) {
  setClaude(this, key, value);
});
Given('the global config sets the Claude {string} to None', function (this: SapphireWorld, key: string) {
  setClaude(this, key, null);
});

/** Where a scenario's stand-in for Claude Code is, and its note of each run `ccc` started. */
function standIn(world: SapphireWorld): { dir: string; log: string } {
  const dir = path.join(path.dirname(world.testConfigPath), 'stand-in');
  return { dir, log: path.join(dir, 'launches.log') };
}

// A script standing in for Claude Code: it notes the name it was called by and its arguments, then exits.
// It is installed under the command Devora runs when none is configured, and under the one a scenario configures.
Given('a stand-in for Claude Code is installed', function (this: SapphireWorld) {
  const { dir, log } = standIn(this);
  fs.mkdirSync(dir, { recursive: true });
  const script = `#!/bin/sh\nprintf '%s\\n' "$(basename "$0") $*" >> '${log}'\n`;
  for (const name of ['claude', 'claude-gateway']) fs.writeFileSync(path.join(dir, name), script, { mode: 0o755 });
});

// The test bundle's `ccc`, run in the active session's terminal, where the stand-in is on the PATH.
When('ccc is run in the terminal', async function (this: SapphireWorld) {
  // The bridge answers 409 until the new tab has its terminal (as "is typed in the terminal" waits for).
  await this.bridge.waitFor('the active tab to have its terminal', () => this.bridge.terminalText(), () => true);
  const ccc = path.resolve(import.meta.dirname, '../../build/test-tools/ccc');
  await this.bridge.typeLine(`PATH='${standIn(this).dir}':$PATH '${ccc}'`);
});

/** The stand-in's notes so far, one per run: none until it has run once. */
function notes(log: string): string[] {
  return fs.existsSync(log) ? fs.readFileSync(log, 'utf8').split('\n').filter((line) => line !== '') : [];
}

/** The first run of the stand-in after the ones this scenario has read: the name it was called by, then its arguments. */
async function nextLaunch(world: SapphireWorld): Promise<string[]> {
  const { log } = standIn(world);
  const launches = await world.bridge.waitFor(`ccc launch ${world.cccLaunchesSeen + 1}`, () => (notes(log)), (lines) => lines.length > world.cccLaunchesSeen);
  const launch = (launches[world.cccLaunchesSeen] ?? '').split(' ');
  world.cccLaunchesSeen += 1;
  return launch;
}

const has = (args: string[], expected: string[]): boolean =>
  args.some((_, start) => JSON.stringify(args.slice(start, start + expected.length)) === JSON.stringify(expected));

Then('Claude Code was started with {string}', async function (this: SapphireWorld, flags: string) {
  const args = (await nextLaunch(this)).slice(1);
  assert.ok(has(args, flags.split(' ')), `Claude Code was started with ${JSON.stringify(args)}, not ${flags}`);
});
Then('Claude Code was started without {string}', async function (this: SapphireWorld, flag: string) {
  const args = (await nextLaunch(this)).slice(1);
  assert.equal(args.some((arg) => arg === flag || arg.startsWith(`${flag}=`)), false, `Claude Code was started with ${JSON.stringify(args)}`);
});
Then('Claude Code was started as {string}', async function (this: SapphireWorld, name: string) {
  const [started, ...args] = await nextLaunch(this);
  assert.equal(started, name, `Claude Code was started as ${started}, with ${JSON.stringify(args)}`);
});

export async function waitForClaude(world: SapphireWorld): Promise<void> {
  await world.bridge.waitFor('Claude settings to load', () => world.bridge.state(), (s) => s.settings?.scope?.claude?.loaded === true);
}

When('the user sets the effort level to {string}', async function (this: SapphireWorld, level: string) {
  await waitForClaude(this);
  await this.bridge.settings({ action: 'selectSegment', key: 'effort', label: level });
});
When('the user turns the default model off', async function (this: SapphireWorld) {
  await waitForClaude(this);
  await this.bridge.settings({ action: 'selectSegment', key: 'default-model', label: 'Off' });
});
When('the user sets the permission mode to {string}', async function (this: SapphireWorld, mode: string) {
  await waitForClaude(this);
  await this.bridge.settings({ action: 'selectSegment', key: 'permission-mode', label: 'Custom' });
  await this.bridge.settings({ action: 'type', key: 'permission-mode', value: mode });
  await this.bridge.settings({ action: 'commit', key: 'permission-mode' });
});

Then('the global config should have the Claude {string} set to {string}', async function (this: SapphireWorld, key: string, value: string) {
  const config = await this.bridge.waitFor(`claude.${key} to be written`, async () => JSON.parse(fs.readFileSync(this.testConfigPath, 'utf8')), (c) => c.claude?.[key] === value);
  assert.equal(config.claude[key], value);
});
Then('the global config should have the Claude {string} set to None', async function (this: SapphireWorld, key: string) {
  const config = await this.bridge.waitFor(`claude.${key} to be None`, async () => JSON.parse(fs.readFileSync(this.testConfigPath, 'utf8')), (c) => c.claude?.[key] === null);
  assert.equal(config.claude[key], null);
});

When('the user switches Claude {string} to {string}', async function (this: SapphireWorld, key: string, label: string) {
  await waitForClaude(this);
  await this.bridge.settings({ action: 'selectSegment', key, label });
});
When('the user selects the Claude {string} suggestion {string}', async function (this: SapphireWorld, key: string, label: string) {
  await this.bridge.waitFor(`Claude ${key} suggestion ${label}`, () => this.bridge.state(), (s) =>
    s.settings?.scope?.claude?.fields.some((f) => f.key === key && f.suggestions.includes(label)) === true);
  await this.bridge.settings({ action: 'suggest', key, label });
});
When('the user types Claude {string} draft {string}', async function (this: SapphireWorld, key: string, value: string) {
  await this.bridge.settings({ action: 'type', key, value });
});
When('the user sets Claude {string} to custom {string}', async function (this: SapphireWorld, key: string, value: string) {
  await waitForClaude(this);
  await this.bridge.settings({ action: 'selectSegment', key, label: 'Custom' });
  await this.bridge.settings({ action: 'type', key, value });
  await this.bridge.settings({ action: 'commit', key });
});

Then('Claude {string} should show {string} with hint {string}', async function (this: SapphireWorld, key: string, segment: string, hint: string) {
  await this.bridge.waitFor(`Claude ${key} to show ${segment} / ${hint}`, () => this.bridge.state(), (s) =>
    s.settings?.scope?.claude?.fields.some((f) => f.key === key && f.segment === segment && f.hint === hint) === true);
});
Then('Claude {string} should offer no suggestions', async function (this: SapphireWorld, key: string) {
  const state = await this.bridge.waitFor(`Claude ${key} in Custom`, () => this.bridge.state(), (s) =>
    s.settings?.scope?.claude?.fields.some((f) => f.key === key && f.segment === 'Custom') === true);
  const field = state.settings!.scope!.claude!.fields.find((f) => f.key === key)!;
  assert.deepEqual(field.suggestions, []);
});
Then('Claude {string} should have draft {string}', async function (this: SapphireWorld, key: string, value: string) {
  await this.bridge.waitFor(`Claude ${key} draft`, () => this.bridge.state(), (s) =>
    s.settings?.scope?.claude?.fields.some((f) => f.key === key && f.segment === 'Custom' && f.input === value && f.showsSave) === true);
});
Then('the user config should not store Claude {string}', function (this: SapphireWorld, key: string) {
  const config = JSON.parse(fs.readFileSync(this.testConfigPath, 'utf8'));
  assert.equal(Object.hasOwn(config.claude ?? {}, key), false);
});
Then('the profile {string} Claude {string} should be None on disk', async function (this: SapphireWorld, profile: string, key: string) {
  await this.bridge.waitFor(`profile ${key} to be null`, async () => JSON.parse(fs.readFileSync(path.join(this.fixtureRoot!, profile, 'config.json'), 'utf8')), (c) => c.claude?.[key] === null);
});

const FIXTURE_TOKEN = 'fixture-token-only';
When('the user saves the fixture Asana token', async function (this: SapphireWorld) {
  await this.bridge.settings({ action: 'type', key: 'asana-token', value: FIXTURE_TOKEN });
  await this.bridge.settings({ action: 'save', key: 'asana-token' });
});
When('the user clears the Asana token', async function (this: SapphireWorld) {
  await this.bridge.settings({ action: 'clear', key: 'asana-token' });
});
Then('the Asana token should be {string}', async function (this: SapphireWorld, label: string) {
  assert.ok(['Set', 'Not set'].includes(label));
  await this.bridge.waitFor(`Asana token ${label}`, () => this.bridge.state(), (s) => s.settings?.scope?.asana?.isSet === (label === 'Set'));
});
Then('the Asana token draft should be empty', async function (this: SapphireWorld) {
  await this.bridge.waitFor('empty token draft', () => this.bridge.state(), (s) => s.settings?.scope?.asana?.hasDraft === false);
});
Then('the Asana token row should be hidden', async function (this: SapphireWorld) {
  await this.bridge.waitFor('no token row', () => this.bridge.state(), (s) => s.settings?.scope?.loaded === true && s.settings.scope.asana === undefined);
});
Then('neither scope should store the fixture token on disk', function (this: SapphireWorld) {
  for (const file of [this.testConfigPath, path.join(this.fixtureRoot!, 'Work', 'config.json')]) {
    assert.equal(fs.readFileSync(file, 'utf8').includes(FIXTURE_TOKEN), false, 'tokens belong to the credential store');
  }
});

Then('Claude {string} should suggest the model IDs, in order:', async function (this: SapphireWorld, key: string, table: DataTable) {
  const expected = table.raw().map(([id]) => id);
  await this.bridge.waitFor(`Claude ${key} suggesting ${JSON.stringify(expected)}`, () => this.bridge.state(), (s) =>
    s.settings?.scope?.claude?.fields.some((f) => f.key === key && f.segment === 'Custom' &&
      JSON.stringify(f.modelSuggestions.map((row) => row.completion)) === JSON.stringify(expected)) === true);
});
