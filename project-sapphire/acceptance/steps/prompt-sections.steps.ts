import assert from 'node:assert';
import fs from 'node:fs';
import path from 'node:path';
import { Given, When } from '@cucumber/cucumber';
import type { NewAgentState, PromptSectionsState } from '../support/bridge';
import { SapphireWorld } from '../support/world';

// Prompt sections and templates (ADR-012): the sections page, through the bridge's `prompt-sections` route, and the New
// Agent dialog's template picker, through `new-agent`.

type Scope = 'global' | 'profile';

function scopeOf(word: string): Scope {
  assert.ok(word === 'global' || word === 'profile', `"global" or "profile", not "${word}"`);
  return word;
}

async function waitForPage(world: SapphireWorld, what: string, done: (page: PromptSectionsState) => boolean): Promise<PromptSectionsState> {
  const state = await world.bridge.waitFor(what, () => world.bridge.state(), (s) => s.promptSections !== null && done(s.promptSections));
  return state.promptSections!;
}

async function waitForDialog(world: SapphireWorld, what: string, done: (dialog: NewAgentState) => boolean): Promise<NewAgentState> {
  const state = await world.bridge.waitFor(what, () => world.bridge.state(), (s) => s.newAgent != null && done(s.newAgent));
  return state.newAgent!;
}

When('the user writes the {word} prompt section {string} with {string}', async function (this: SapphireWorld, word: string, name: string, escaped: string) {
  const scope = scopeOf(word);
  const content = escaped.replace(/\\n/g, '\n');
  await this.bridge.promptSections({ action: 'open' });
  const page = await waitForPage(this, 'the inventories', (p) => p.global !== null && p.profile !== null);
  if ((page[scope] ?? []).some((entry) => entry.name === name)) {
    await this.bridge.promptSections({ action: 'select', scope, name });
    await waitForPage(this, `${name} in the editor`, (p) => p.draft?.name === name && p.selected?.name === name);
  } else {
    await this.bridge.promptSections({ action: 'write', scope });
    await waitForPage(this, 'a new section in the editor', (p) => p.draft !== null && p.selected === null);
    await this.bridge.promptSections({ action: 'setName', value: name });
  }
  await this.bridge.promptSections({ action: 'setContent', value: content });
  await this.bridge.promptSections({ action: 'save' });
  const bytes = Buffer.byteLength(content);
  await waitForPage(this, `${name} saved`, (p) => p.draft?.dirty === false && (p[scope] ?? []).some((e) => e.name === name && e.size === bytes));
  await this.bridge.promptSections({ action: 'close' });
  await this.bridge.waitFor('the page to close', () => this.bridge.state(), (s) => s.promptSections === null);
});

// A template is one section per line, its own scope's bare, after an optional `extends:` line (`templates`, in the core).
Given('the profile has the prompt template {string} with:', function (this: SapphireWorld, name: string, text: string) {
  const folder = path.join(this.profilePath!, 'templates');
  fs.mkdirSync(folder, { recursive: true });
  fs.writeFileSync(path.join(folder, `${name}.template`), `${text}\n`);
});

When('the user picks the {word} template {string} for the new agent', async function (this: SapphireWorld, word: string, name: string) {
  const scope = word === 'built-in' ? 'builtIn' : scopeOf(word);
  await waitForDialog(this, `${name} listed`, (dialog) => dialog.templates.some((t) => t.scope === scope && t.name === name));
  await this.bridge.newAgent({ action: 'setTemplate', scope, name });
  await waitForDialog(this, `${name} picked`, (dialog) => dialog.template?.name === name && dialog.templateSections.length > 0);
});

When('the user writes the new agent\'s own intro {string}', async function (this: SapphireWorld, text: string) {
  await this.bridge.newAgent({ action: 'setField', key: 'intro', value: text });
  await waitForDialog(this, 'the own intro', (dialog) => dialog.fields.some((field) => field.key === 'intro' && field.value === text));
});
