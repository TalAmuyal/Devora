import assert from 'node:assert';
import { When } from '@cucumber/cucumber';
import type { NewAgentState, PromptSectionsState } from '../support/bridge';
import { SapphireWorld } from '../support/world';

// Prompt sections (ADR-012): the page, through the bridge's `prompt-sections` route, and the New Agent dialog's picker,
// whose Move Up and Move Down are its rows' actions, through `new-agent`.

type Scope = 'global' | 'profile';

function scopeOf(word: string): Scope {
  assert.ok(word === 'global' || word === 'profile', `"global" or "profile", not "${word}"`);
  return word;
}

async function waitForPage(world: SapphireWorld, what: string, done: (page: PromptSectionsState) => boolean): Promise<PromptSectionsState> {
  const state = await world.bridge.waitFor(what, () => world.bridge.state(), (s) => s.promptSections !== null && done(s.promptSections));
  return state.promptSections!;
}

async function waitForPicker(world: SapphireWorld, what: string, done: (picker: NonNullable<NewAgentState['sections']>) => boolean) {
  await world.bridge.waitFor(what, () => world.bridge.state(), (s) => s.newAgent?.sections != null && done(s.newAgent.sections));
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

When('the user adds the {word} section {string} to the new agent', async function (this: SapphireWorld, word: string, name: string) {
  const scope = scopeOf(word);
  await waitForPicker(this, 'the picker\'s menus', (picker) => picker.loaded);
  await this.bridge.newAgent({ action: 'addSection', scope, name });
  await waitForPicker(this, `${name} picked`, (picker) => picker.sections.some((s) => s.scope === scope && s.name === name));
});

When('the user moves the new agent\'s section {string} {word}', async function (this: SapphireWorld, name: string, direction: string) {
  assert.ok(direction === 'up' || direction === 'down', `"up" or "down", not "${direction}"`);
  const before = (await this.bridge.state()).newAgent!.sections!.sections.findIndex((s) => s.name === name);
  const by = direction === 'up' ? -1 : 1;
  await this.bridge.newAgent({ action: 'moveSection', name, by });
  await waitForPicker(this, `${name} moved ${direction}`, (picker) => picker.sections.findIndex((s) => s.name === name) === before + by);
});

When('the user writes the new agent\'s own intro {string}', async function (this: SapphireWorld, text: string) {
  await this.bridge.newAgent({ action: 'ownIntro', value: text });
  await waitForPicker(this, 'the own intro', (picker) => picker.intro !== null && 'own' in picker.intro && picker.intro.own === text);
});
