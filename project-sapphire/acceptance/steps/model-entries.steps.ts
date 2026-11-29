import { DataTable, Then, When } from '@cucumber/cucumber';
import type { ModelEntryFieldName, SettingsState } from '../support/bridge.ts';
import type { SapphireWorld } from '../support/world.ts';

type Models = NonNullable<NonNullable<SettingsState['scope']>['models']>;

/** Waits for the focused scope's Models card to satisfy `predicate`. */
async function waitForModels(world: SapphireWorld, what: string, predicate: (models: Models) => boolean): Promise<Models> {
  const state = await world.bridge.waitFor(what, () => world.bridge.state(), (s) => {
    const models = s.settings?.scope?.models;
    return models !== undefined && predicate(models);
  });
  return state.settings!.scope!.models!;
}

const listed = (world: SapphireWorld) => waitForModels(world, 'the Models card to list its models', (models) => models.listing === 'entries');

async function type(world: SapphireWorld, field: ModelEntryFieldName, value: string) {
  await world.bridge.settings({ action: 'modelEntry', do: 'type', field, value });
}

Then('the Models card should list no models', async function (this: SapphireWorld) {
  await waitForModels(this, 'the Models card with no models', (models) => models.listing === 'entries' && models.entries!.length === 0);
});

Then('the Models card should list:', async function (this: SapphireWorld, table: DataTable) {
  const expected = JSON.stringify(table.hashes().map((row) =>
    [row.name, row.id, row.family, row.version, row['answers as'], row.from]));
  await waitForModels(this, `the Models card listing ${expected}`, (models) => models.listing === 'entries' && models.editor === null &&
    JSON.stringify(models.entries!.map((entry) =>
      [entry.name, entry.id, entry.family, entry.version, entry.answersAs.join(', '), entry.from])) === expected);
});

When('the user adds the model {string} named {string}, of the family {string} version {string}, answering as {string}',
  async function (this: SapphireWorld, id: string, name: string, family: string, version: string, answersAs: string) {
    await listed(this);
    await this.bridge.settings({ action: 'modelEntry', do: 'add' });
    await type(this, 'id', id);
    await type(this, 'name', name);
    await type(this, 'family', family);
    await type(this, 'version', version);
    await this.bridge.settings({ action: 'modelEntry', do: 'addAnswersAs', value: answersAs });
    await this.bridge.settings({ action: 'modelEntry', do: 'save' });
    await waitForModels(this, `the model ${id} listed and selected`, (models) => models.editor === null && models.selected === id);
  });

When('the user edits the model {string}, naming it {string}', async function (this: SapphireWorld, id: string, name: string) {
  await listed(this);
  await this.bridge.settings({ action: 'modelEntry', do: 'edit', id });
  await type(this, 'name', name);
  await this.bridge.settings({ action: 'modelEntry', do: 'save' });
  await waitForModels(this, `the model ${id} named ${name}`, (models) =>
    models.editor === null && models.entries!.some((entry) => entry.id === id && entry.name === name));
});

When('the user removes the model {string}', async function (this: SapphireWorld, id: string) {
  await listed(this);
  await this.bridge.settings({ action: 'modelEntry', do: 'select', id });
  await this.bridge.settings({ action: 'modelEntry', do: 'remove' });
});

Then('the Models card should not offer to remove the model {string}', async function (this: SapphireWorld, id: string) {
  await listed(this);
  await this.bridge.settings({ action: 'modelEntry', do: 'select', id });
  await waitForModels(this, `Remove disabled for ${id}`, (models) => models.selected === id && !models.canRemove);
});

When('the user starts adding a model', async function (this: SapphireWorld) {
  await listed(this);
  await this.bridge.settings({ action: 'modelEntry', do: 'add' });
});

When('the user types {string} as the model\'s {string}', async function (this: SapphireWorld, value: string, field: ModelEntryFieldName) {
  await type(this, field, value);
});

Then('the model\'s {string} field should say {string}', async function (this: SapphireWorld, field: ModelEntryFieldName, refusal: string) {
  await waitForModels(this, `the model's ${field} saying "${refusal}"`, (models) => models.editor?.refusals[field] === refusal);
});

Then('the model\'s sheet should not offer Save', async function (this: SapphireWorld) {
  await waitForModels(this, 'Save disabled in the model\'s sheet', (models) => models.editor?.canSave === false);
});

Then('the model\'s sheet should offer Save', async function (this: SapphireWorld) {
  await waitForModels(this, 'Save enabled in the model\'s sheet', (models) => models.editor?.canSave === true);
});

Then('the model\'s Model ID field should suggest only {string}', async function (this: SapphireWorld, id: string) {
  // Among the IDs that aren't Claude's own, which the recorded listing has many of.
  await waitForModels(this, `Model ID suggesting ${id}`, (models) =>
    JSON.stringify(models.editor?.suggestedIDs.filter((suggested) => !suggested.startsWith('claude-'))) === JSON.stringify([id]));
});

When('the user cancels the model\'s sheet', async function (this: SapphireWorld) {
  await this.bridge.settings({ action: 'modelEntry', do: 'cancel' });
});

Then('Claude {string} should suggest the model {string} as {string}', async function (this: SapphireWorld, key: string, id: string, name: string) {
  await this.bridge.waitFor(`Claude ${key} suggesting ${id} as ${name}`, () => this.bridge.state(), (s) =>
    s.settings?.scope?.claude?.fields.some((f) => f.key === key &&
      f.modelSuggestions.some((row) => row.completion === id && row.name === name)) === true);
});
