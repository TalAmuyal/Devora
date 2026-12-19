import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import { Given, When, Then } from '@cucumber/cucumber';
import { SapphireWorld } from '../support/world';
import { closeWindowSurfaces } from './workspace-hub.steps';
import { TEST_REPO_NAME } from './workspace.steps';

/** The scenario's folder, made in the Background. */
const folders = new WeakMap<SapphireWorld, string>();

function folder(world: SapphireWorld): string {
  const made = folders.get(world);
  if (!made) throw new Error('no folder: the Background makes one');
  return made;
}

Given('a folder holding {string} and the hidden {string}', function (this: SapphireWorld, file: string, hidden: string) {
  const made = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'quick-open-')));
  fs.writeFileSync(path.join(made, file), '# Notes\n');
  fs.writeFileSync(path.join(made, hidden), 'draft\n');
  folders.set(this, made);
});

When('the user runs {string} from the Command Palette', async function (this: SapphireWorld, title: string) {
  await closeWindowSurfaces(this);
  await this.bridge.palette('shiftShift');
  await this.bridge.waitFor('the palette to open', () => this.bridge.state(), (s) => s.palette !== null && s.palette.focused);
  await this.bridge.palette('filter', title);
  await this.bridge.waitFor(`${title} to be selected`, () => this.bridge.state(), (s) => s.palette?.selected === title);
  await this.bridge.press('Return');
  await this.bridge.waitFor('Quick Open to open', () => this.bridge.state(), (s) => s.quickOpen !== null);
});

When('the user types the folder\'s path in Quick Open', async function (this: SapphireWorld) {
  await this.bridge.quickOpenQuery(`${folder(this)}/`);
});

/** A workspace's worktree of the profile's test repo (`workspace.steps.ts`), as `<profile>/workspaces/<id>/<repo>`. */
function worktree(world: SapphireWorld, workspace: string): string {
  if (!world.profilePath) throw new Error('no profile was made');
  return path.join(world.profilePath, 'workspaces', workspace, TEST_REPO_NAME);
}

Given('a file {string} in the worktree of workspace {string}', function (this: SapphireWorld, file: string, workspace: string) {
  const at = path.join(worktree(this, workspace), file);
  fs.mkdirSync(path.dirname(at), { recursive: true });
  fs.writeFileSync(at, 'fn probe() {}\n');
});

When('the user types {string} in Quick Open', async function (this: SapphireWorld, query: string) {
  await this.bridge.quickOpenQuery(query);
});

Then('a Little Dev window should show the worktree\'s {string} of workspace {string}', async function (this: SapphireWorld, file: string, workspace: string) {
  const shown = path.join(fs.realpathSync(worktree(this, workspace)), file);
  await this.bridge.waitFor(`a Little Dev window on ${file}`, () => this.bridge.state(),
    (s) => s.littleDev.some((open) => fs.realpathSync(open) === shown));
});

When('the user presses Command+I in Quick Open', async function (this: SapphireWorld) {
  const before = (await this.bridge.state()).quickOpen?.showIgnored;
  await this.bridge.press('i', ['command']);
  await this.bridge.waitFor('the ignored files to toggle', () => this.bridge.state(), (s) => s.quickOpen?.showIgnored === !before);
});

Then('Quick Open should say {string}', async function (this: SapphireWorld, note: string) {
  await this.bridge.waitFor(`Quick Open to say "${note}"`, () => this.bridge.state(), (s) => s.quickOpen?.note === note);
});

const named = (hits: string[] | undefined, name: string) => (hits ?? []).some((hit) => path.basename(hit) === name);

Then('Quick Open should list {string} and not {string}', async function (this: SapphireWorld, shown: string, left: string) {
  await this.bridge.waitFor(`Quick Open to list ${shown} and not ${left}`, () => this.bridge.state(),
    (s) => s.quickOpen?.answered === true && named(s.quickOpen.hits, shown) && !named(s.quickOpen.hits, left));
});

Then('Quick Open should list {string} and {string}', async function (this: SapphireWorld, first: string, second: string) {
  await this.bridge.waitFor(`Quick Open to list ${first} and ${second}`, () => this.bridge.state(),
    (s) => s.quickOpen?.answered === true && named(s.quickOpen.hits, first) && named(s.quickOpen.hits, second));
});

Then('Quick Open should not be visible', async function (this: SapphireWorld) {
  await this.bridge.waitFor('Quick Open to close', () => this.bridge.state(), (s) => s.quickOpen === null);
});

Then('a Little Dev window should show {string}', async function (this: SapphireWorld, file: string) {
  const shown = path.join(folder(this), file);
  await this.bridge.waitFor(`a Little Dev window on ${file}`, () => this.bridge.state(), (s) => s.littleDev.includes(shown));
});
