import { Given, Then, When } from '@cucumber/cucumber';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import type { SapphireWorld } from '../support/world';

/** The folder a folder base is, made beside the scenario's profiles, by its canonical path (as the instructions list it). */
function folder(world: SapphireWorld, name: string): string {
  return fs.realpathSync(path.join(world.fixtureRoot!, name));
}

// eslint-disable-next-line @typescript-eslint/no-explicit-any
async function waitForBases(world: SapphireWorld, what: string, done: (bases: any) => boolean): Promise<any> {
  const state = await world.bridge.waitFor(what, () => world.bridge.state(), (s) => {
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    const bases = (s.settings as any)?.scope?.knowledgeBases;
    return bases !== undefined && done(bases);
  });
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  return (state.settings as any).scope.knowledgeBases;
}

async function addBase(world: SapphireWorld, kind: 'repo' | 'folder', value: string, purpose: string): Promise<void> {
  await waitForBases(world, 'the Knowledge Bases card', () => true);
  await world.bridge.settings({ action: 'knowledgeBase', do: 'add' });
  await world.bridge.settings({ action: 'knowledgeBase', do: 'kind', value: kind });
  await world.bridge.settings({ action: 'knowledgeBase', do: kind, value });
  await world.bridge.settings({ action: 'knowledgeBase', do: 'purpose', value: purpose });
  await waitForBases(world, 'Save to be enabled', (bases) => bases.editor?.canSave === true);
  await world.bridge.settings({ action: 'knowledgeBase', do: 'save' });
  await waitForBases(world, 'the sheet to close', (bases) => bases.editor === null);
}

Given('a folder {string} beside the profile', function (this: SapphireWorld, name: string) {
  fs.mkdirSync(path.join(this.fixtureRoot!, name), { recursive: true });
});

When('the user adds the repo {string} as a knowledge base for {string}', async function (this: SapphireWorld, repo: string, purpose: string) {
  await addBase(this, 'repo', repo, purpose);
});

When('the user adds the folder {string} as a knowledge base for {string}', async function (this: SapphireWorld, name: string, purpose: string) {
  await addBase(this, 'folder', folder(this, name), purpose);
});

Then('the Knowledge Bases card should list {string} with {string}', async function (this: SapphireWorld, base: string, contribute: string) {
  await waitForBases(this, `${base} to be listed`, (bases) =>
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    bases.rows.some((row: any) => row.base === base && row.contribute === contribute && row.missing === null));
});

Then('the Knowledge Bases card should list the folder {string} with {string}', async function (this: SapphireWorld, name: string, contribute: string) {
  const base = `${folder(this, name)} (folder)`;
  await waitForBases(this, `${base} to be listed`, (bases) =>
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    bases.rows.some((row: any) => row.base === base && row.contribute === contribute && row.missing === null));
});

Then("the new agent's repo {string} should be checked", async function (this: SapphireWorld, repo: string) {
  const state = await this.bridge.waitFor('the New Agent dialog', () => this.bridge.state(), (s) => s.newAgent !== null);
  assert.equal(state.newAgent!.repos.find((r) => r.name === repo)?.selected, true, JSON.stringify(state.newAgent!.repos));
});

Then('the New Agent preview should list the folder {string} at its path', async function (this: SapphireWorld, name: string) {
  const line = `- \`${folder(this, name)}\`, a folder.`;
  await this.bridge.waitFor(`the preview to list ${line}`, () => this.bridge.state(), (s) => s.newAgent?.preview?.text?.includes(line) === true);
});

Then('the New Agent preview should not contain {string}', async function (this: SapphireWorld, text: string) {
  await this.bridge.waitFor(`the preview not to contain ${text}`, () => this.bridge.state(), (s) =>
    s.newAgent?.preview?.text !== undefined && !s.newAgent.preview.text.includes(text));
});
