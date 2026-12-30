/** Exercise the signed distribution using the same launcher and bridge as acceptance. */
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import { launch, quit, stop, waitUntilReady } from '../acceptance/support/app';
import { writeTestConfig } from '../../acceptance/support/fixture-helper';

const source = path.resolve(process.argv[2] ?? 'build/bundle/Devora.app');
execFileSync('codesign', ['--verify', '--deep', '--strict', source]);
// Canonical, since the app reports its bundle's resolved path (macOS's temporary directory is under the /var symlink).
const scratch = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'Sapphire bundle smoke ')));
try {
  const app = path.join(scratch, 'Installed Sapphire.app');
  execFileSync('ditto', [source, app]);
  const resources = path.join(app, 'Contents/Resources');
  for (const item of ['bundled-apps/debi', 'bundled-apps/ccc', 'bundled-apps/debi-go', 'cc-plugins/judgess/judgess', 'cc-simple-statusline', 'git-shortcuts/gcl', 'USER_GUIDE.md', 'VERSION']) {
    assert.ok(fs.existsSync(path.join(resources, item)), `Missing bundle resource: ${item}`);
  }
  assert.equal(fs.readlinkSync(path.join(resources, 'bundled-apps/ccc')), 'debi');
  // The bundled Neovim, as the bundle script signed it: it starts, finds its own runtime and parsers, and runs Lua. Its
  // JIT may be off under the hardened runtime, which is acceptable; a refused launch or a crash isn't.
  for (const item of ['bundled-apps/nvim/LICENSE.txt', 'bundled-apps/nvim/THIRD_PARTY_NOTICES.txt']) {
    assert.ok(fs.existsSync(path.join(resources, item)), `Missing bundle resource: ${item}`);
  }
  const { VIM: _vim, VIMRUNTIME: _vimruntime, ...nvimEnvironment } = process.env;
  const nvim = JSON.parse(execFileSync(path.join(resources, 'bundled-apps/nvim/bin/nvim'), [
    '--clean', '--headless',
    '-c', 'lua io.stdout:write(vim.json.encode({ lua = 1 + 1, jit = { jit.status() }, runtime = vim.env.VIMRUNTIME, markdown = pcall(vim.treesitter.language.add, "markdown") }))',
    '-c', 'qall!',
  ], { encoding: 'utf8', env: nvimEnvironment, timeout: 30_000 }));
  console.log(`Bundled Neovim: JIT ${nvim.jit[0] ? 'on' : 'off'}`);
  assert.equal(nvim.lua, 2, 'The bundled Neovim runs Lua');
  assert.equal(nvim.runtime, path.join(resources, 'bundled-apps/nvim/share/nvim/runtime'), 'The bundled Neovim uses its own runtime');
  assert.equal(nvim.markdown, true, 'The bundled Neovim loads its Markdown parser');
  const version = fs.readFileSync(path.join(resources, 'VERSION'), 'utf8').trim();
  assert.ok(version.length > 0);
  // A unique document in the copy proves F1 reads Resources, not the checkout fallback.
  const marker = `Bundled guide smoke ${Date.now()}`;
  fs.writeFileSync(path.join(resources, 'USER_GUIDE.md'), `# ${marker}\n`);
  execFileSync('codesign', ['--force', '--sign', '-', '--options', 'runtime', app]);
  execFileSync('codesign', ['--verify', '--deep', '--strict', app]);
  const home = path.join(scratch, 'home');
  fs.mkdirSync(home);
  const config = path.join(scratch, 'config.json');
  writeTestConfig(config, []);
  const binary = path.join(app, 'Contents/MacOS/Devora');
  const suffixFile = path.join(resources, 'INSTALL_SUFFIX');
  const suffix = fs.existsSync(suffixFile) ? fs.readFileSync(suffixFile, 'utf8').trim() : '';
  const dataDir = (home: string, name: string) => path.join(home, 'Library/Application Support', `${name}${suffix ? ` ${suffix}` : ''}`);
  /** With a directory already in the new place but no state in it, the app stops and says so, and starting fresh leaves the old data. */
  async function checkDataInTheWay(): Promise<void> {
    const home = path.join(scratch, 'home in the way');
    const [old, taken] = [dataDir(home, 'Devora Sapphire'), dataDir(home, 'Devora')];
    for (const dir of [old, taken]) {
      fs.mkdirSync(dir, { recursive: true });
      fs.writeFileSync(path.join(dir, 'marker'), dir);
    }
    const launched = await launch(config, undefined, { binary, home });
    try {
      const { startupProblem } = await launched.bridge.waitFor('the startup problem', () => launched.bridge.state(), (state) => state.startupProblem !== null);
      assert.deepEqual(startupProblem, { kind: 'sapphireDataInTheWay', old, new: taken });
      assert.deepEqual(fs.readdirSync(taken), ['marker'], 'Nothing is created before the user decides');
      await launched.bridge.dispatch({ command: 'startFresh' });
      await waitUntilReady(launched.bridge);
      assert.ok(fs.existsSync(path.join(taken, 'state.db')));
      for (const dir of [old, taken]) assert.equal(fs.readFileSync(path.join(dir, 'marker'), 'utf8'), dir);
      await quit(launched);
    } finally { await stop(launched.app, 'SIGTERM'); }
  }
  // The old name's data, which the first launch moves; the marker stands for everything beside the state.
  const oldData = dataDir(home, 'Devora Sapphire');
  fs.mkdirSync(oldData, { recursive: true });
  fs.writeFileSync(path.join(oldData, 'marker'), 'kept');
  await checkDataInTheWay();
  const launched = await launch(config, undefined, { binary, home });
  try {
    await waitUntilReady(launched.bridge);
    assert.ok(fs.existsSync(path.join(dataDir(home, 'Devora'), 'state.db')), 'Install suffix must reach the real state directory');
    assert.equal(fs.readFileSync(path.join(dataDir(home, 'Devora'), 'marker'), 'utf8'), 'kept', "Devora Sapphire's data moves at the first launch");
    assert.ok(!fs.existsSync(oldData), "Devora Sapphire's directory moves as a whole");
    const plistValue = (key: string) => execFileSync('/usr/libexec/PlistBuddy', ['-c', `Print :${key}`, path.join(app, 'Contents/Info.plist')], { encoding: 'utf8' }).trim();
    assert.equal(plistValue('CFBundleIdentifier'), 'dev.devora.app', 'The distribution keeps the published bundle id, not the development build\'s');
    const displayName = plistValue('CFBundleDisplayName');
    assert.equal(displayName, `Devora${suffix ? `-${suffix}` : version.includes('-dev.') ? `-${version}` : ''}`);
    // The title comes from the bundle's VERSION and INSTALL_SUFFIX.
    assert.equal((await launched.bridge.state()).windowTitle, `Devora ${version}${suffix ? ` [${suffix}]` : ''}`);
    await launched.bridge.clearWindowSurfaces();
    await launched.bridge.dispatch({ command: 'openShell' });
    const state = await launched.bridge.waitFor('the bundled shell', () => launched.bridge.state(), state => state.tabs.length === 1 && state.tabs[0].terminal === 'running');
    const report = path.join(scratch, 'shell-paths.txt');
    const quote = (s: string) => "'" + s.replaceAll("'", "'\"'\"'") + "'";
    await launched.bridge.typeLine(`{ command -v debi; command -v ccc; command -v debi-go; command -v gcl; } > ${quote(report)}`);
    const lines = await launched.bridge.waitFor('bundled command resolution', async () => fs.existsSync(report) ? fs.readFileSync(report, 'utf8').trimEnd().split('\n') : [], value => value.length === 4);
    // Login shells' path_helper may put system directories first, which is accepted
    // (#277). Check core launch-spec prefixes and real-shell command resolution,
    // without asserting the login shell's PATH order.
    const prefixes = (state.tabs[0].launchPath ?? '').split(':');
    assert.deepEqual(lines, [...['debi', 'ccc', 'debi-go'].map(tool => path.join(resources, 'bundled-apps', tool)), path.join(resources, 'git-shortcuts/gcl')]);
    await launched.bridge.press('F1');
    await launched.bridge.waitFor('the bundled guide via F1', () => launched.bridge.guide(), guide => guide.error === null && guide.text.includes(marker), 30_000);
    assert.deepEqual(await launched.bridge.scrapeErrors(), []);
    assert.deepEqual(prefixes.slice(0, 2), [path.join(resources, 'git-shortcuts'), path.join(resources, 'bundled-apps')]);
    const pluginBins = fs.readdirSync(path.join(resources, 'cc-plugins')).map(plugin => path.join(resources, 'cc-plugins', plugin, 'bin')).filter(bin => fs.existsSync(bin));
    assert.deepEqual(new Set(prefixes.slice(2, 2 + pluginBins.length)), new Set(pluginBins));
    await quit(launched);
    console.log(`Bundle smoke passed: ${displayName}; tools, PATH, state, F1 and signatures`);
  } finally { await stop(launched.app, 'SIGTERM'); }
} finally { fs.rmSync(scratch, { recursive: true, force: true }); }
