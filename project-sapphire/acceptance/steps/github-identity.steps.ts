import { Given, Then, When } from '@cucumber/cucumber';
import fs from 'node:fs';
import path from 'node:path';
import type { GitHubIdentitySheetState } from '../support/bridge.js';
import type { SapphireWorld } from '../support/world.js';

// The GitHub identity sheet's steps. Its keychain is the core's memory one (the app runs with `DEVORA_TEST_MODE=1`),
// and its GitHub the fake `gh` first on the app's PATH (`app.ts`, `fake_gh.py`), so nothing reaches either for real.

const FAKE_GH = path.resolve(import.meta.dirname, '../../../project-core/crates/devora-agent-space/tests/support/fake_gh.py');

function secretFile(world: SapphireWorld, name: string): string {
  return path.join(world.scenarioDir, name);
}

async function sheet(world: SapphireWorld, what: string, done: (sheet: GitHubIdentitySheetState) => boolean): Promise<GitHubIdentitySheetState> {
  const state = await world.bridge.waitFor(what, () => world.bridge.state(), (s) => s.githubIdentitySheet !== null && done(s.githubIdentitySheet));
  return state.githubIdentitySheet!;
}

async function chooseToken(world: SapphireWorld, home: 'file' | 'keychain') {
  await world.bridge.githubIdentity({ action: 'setKind', value: 'token' });
  await world.bridge.githubIdentity({ action: 'setHome', value: home });
}

Given('a GitHub token file {string} readable only by the user', function (this: SapphireWorld, name: string) {
  fs.writeFileSync(secretFile(this, name), 'ghp_from_a_file\n', { mode: 0o600 });
});

Given('a GitHub token file {string} readable by others', function (this: SapphireWorld, name: string) {
  fs.writeFileSync(secretFile(this, name), 'ghp_from_an_open_file\n');
  fs.chmodSync(secretFile(this, name), 0o644);
});

Given('GitHub knows the token {string} as {string}', function (this: SapphireWorld, token: string, login: string) {
  const github = path.join(this.scenarioDir, 'github');
  fs.mkdirSync(github, { recursive: true });
  fs.copyFileSync(FAKE_GH, path.join(github, 'gh'));
  fs.chmodSync(path.join(github, 'gh'), 0o755);
  fs.writeFileSync(path.join(github, 'github.json'), JSON.stringify({
    user: 'the-user', tokens: { [token]: login }, pull: { state: 'open', merged: false, head: { sha: 'a1' } },
  }));
});

When('the user sets the new agent\'s GitHub identity to the token in {string}', async function (this: SapphireWorld, name: string) {
  await this.bridge.newAgent({ action: 'setGitHubIdentity' });
  await sheet(this, 'the GitHub identity sheet', () => true);
  await chooseToken(this, 'file');
  await this.bridge.githubIdentity({ action: 'setPath', value: secretFile(this, name) });
  const refused = await this.bridge.githubIdentity({ action: 'save' });
  if (refused) throw new Error(`the sheet refused the identity: ${refused}`);
  await this.bridge.waitFor('the sheet to close', () => this.bridge.state(), (s) => s.githubIdentitySheet === null);
});

Then('the New Agent dialog says the agent acts as a token from {string}', async function (this: SapphireWorld, name: string) {
  const expected = `A token, from ${secretFile(this, name)}`;
  await this.bridge.waitFor(`the dialog to say "${expected}"`, () => this.bridge.state(), (s) => s.newAgent?.githubIdentity === expected);
});

Then('the agent chat says the agent acts as a token from {string}', async function (this: SapphireWorld, name: string) {
  const expected = `A token, from ${secretFile(this, name)}`;
  await this.bridge.waitFor(`the chat to say "${expected}"`, () => this.bridge.agentChat(), (s) => s.githubIdentity === expected);
});

Then('the agent chat says the agent acts as {string}', async function (this: SapphireWorld, expected: string) {
  await this.bridge.waitFor(`the chat to say "${expected}"`, () => this.bridge.agentChat(), (s) => s.githubIdentity === expected);
});

When('the user opens the GitHub identity sheet from the agent chat', async function (this: SapphireWorld) {
  await this.bridge.chatAction('githubIdentity');
  await sheet(this, 'the GitHub identity sheet', () => true);
});

async function paste(world: SapphireWorld, token: string) {
  const before = (await sheet(world, 'the GitHub identity sheet', () => true)).account;
  await world.bridge.githubIdentity({ action: 'paste', value: token });
  const stored = await sheet(world, 'the pasted secret\'s keychain item', (s) => s.account !== before || s.pasteRefused !== null);
  if (stored.pasteRefused !== null) throw new Error(`the paste was refused: ${stored.pasteRefused}`);
  world.pastedAccounts.push(stored.account);
}

When('the user chooses a token in the keychain and pastes {string}', async function (this: SapphireWorld, token: string) {
  await chooseToken(this, 'keychain');
  await paste(this, token);
});

When('the user names the keychain item the given-up paste went into', async function (this: SapphireWorld) {
  const account = this.pastedAccounts.at(-1)!;
  await chooseToken(this, 'keychain');
  await this.bridge.githubIdentity({ action: 'setKeychain', service: 'devora-github', account });
});

When('the user chooses a token in the file {string}', async function (this: SapphireWorld, name: string) {
  await chooseToken(this, 'file');
  await this.bridge.githubIdentity({ action: 'setPath', value: secretFile(this, name) });
});

When('the user chooses to act as themselves on GitHub', async function (this: SapphireWorld) {
  await this.bridge.githubIdentity({ action: 'setKind', value: 'you' });
});

Then('the GitHub identity sheet holds nothing pasted and names a new keychain item {string} for {string}', async function (this: SapphireWorld, service: string, agent: string) {
  const shown = await sheet(this, `a keychain item ${service} (${agent}-…)`, (s) => !s.pasting && s.pasteRefused === null && s.service === service);
  // The account is the agent's name and a short suffix of its own, so a paste never replaces another item.
  if (!new RegExp(`^${agent}-[0-9a-f]{4}$`).test(shown.account)) throw new Error(`the item's account is "${shown.account}"`);
});

Then('the agent chat says the agent acts as the token pasted {word}', async function (this: SapphireWorld, which: string) {
  const account = which === 'first' ? this.pastedAccounts[0] : this.pastedAccounts.at(-1);
  const expected = `A token, from the keychain (devora-github, ${account})`;
  await this.bridge.waitFor(`the chat to say "${expected}"`, () => this.bridge.agentChat(), (s) => s.githubIdentity === expected);
});

Then('the GitHub identity sheet says pushes use it from the agent\'s next launch', async function (this: SapphireWorld) {
  await sheet(this, 'the next-launch note', (s) => s.nextLaunch);
});

Then('the GitHub identity sheet says Devora\'s keychain item stays', async function (this: SapphireWorld) {
  await sheet(this, 'the note that the keychain item stays', (s) => s.kind === 'you' && s.itemStays);
});

When('the user checks the GitHub identity', async function (this: SapphireWorld) {
  await this.bridge.githubIdentity({ action: 'check' });
});

Then('the GitHub identity check says it acts as {string}', async function (this: SapphireWorld, login: string) {
  const shown = await sheet(this, 'the check to finish', (s) => s.checked !== null && s.checked !== 'checking');
  if (JSON.stringify(shown.checked) !== JSON.stringify({ actsAs: login })) throw new Error(`the check said ${JSON.stringify(shown.checked)}`);
});

When('the user saves the GitHub identity', async function (this: SapphireWorld) {
  const refused = await this.bridge.githubIdentity({ action: 'save' });
  if (refused === null) {
    await this.bridge.waitFor('the sheet to close', () => this.bridge.state(), (s) => s.githubIdentitySheet === null);
  }
});

Then('the GitHub identity sheet refuses it, saying {string}', async function (this: SapphireWorld, text: string) {
  await sheet(this, `a refusal saying "${text}"`, (s) => s.refused?.includes(text) === true);
});

When('the user cancels the GitHub identity sheet', async function (this: SapphireWorld) {
  await this.bridge.githubIdentity({ action: 'cancel' });
  await this.bridge.waitFor('the sheet to close', () => this.bridge.state(), (s) => s.githubIdentitySheet === null);
});
