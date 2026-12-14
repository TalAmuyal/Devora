/** Exercise the signed distribution using the same launcher and bridge as acceptance. */
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import { launch, quit, stop, waitUntilReady } from '../acceptance/support/app';
import { writeTestConfig } from '../../project-ember/tests/support/fixture-helper';

const source = path.resolve(process.argv[2] ?? 'build/bundle/Devora Sapphire.app');
execFileSync('codesign', ['--verify', '--deep', '--strict', source]);
// Canonical, since the app reports its bundle's resolved path (macOS's temporary directory is under the /var symlink).
const scratch = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'Sapphire bundle smoke ')));
try {
  const app = path.join(scratch, 'Installed Sapphire.app');
  execFileSync('ditto', [source, app]);
  const resources = path.join(app, 'Contents/Resources');
  for (const item of ['bundled-apps/debi', 'bundled-apps/ccc', 'bundled-apps/debi-go', 'cc-plugins/judgess/judgess', 'cc-simple-statusline', 'git-shortcuts/gcl', 'themes/catppuccin-macchiato.conf', 'USER_GUIDE.md', 'VERSION', 'BUILD_FINGERPRINT']) {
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
  const launched = await launch(config, undefined, { binary: path.join(app, 'Contents/MacOS/Devora Sapphire'), home });
  try {
    await waitUntilReady(launched.bridge);
    const suffixFile = path.join(resources, 'INSTALL_SUFFIX');
    const suffix = fs.existsSync(suffixFile) ? fs.readFileSync(suffixFile, 'utf8').trim() : '';
    assert.ok(fs.existsSync(path.join(home, 'Library/Application Support', `Devora Sapphire${suffix ? ` ${suffix}` : ''}`, 'state.db')), 'Install suffix must reach the real state directory');
    const plistValue = (key: string) => execFileSync('/usr/libexec/PlistBuddy', ['-c', `Print :${key}`, path.join(app, 'Contents/Info.plist')], { encoding: 'utf8' }).trim();
    assert.equal(plistValue('CFBundleIdentifier'), 'dev.devora.sapphire', 'The distribution keeps the published bundle id, not the development build\'s');
    const displayName = plistValue('CFBundleDisplayName');
    assert.equal(displayName, `Devora Sapphire${suffix ? `-${suffix}` : version.includes('-dev.') ? `-${version}` : ''}`);
    // The same title as Ember's, from the bundle's VERSION and INSTALL_SUFFIX.
    assert.equal((await launched.bridge.state()).windowTitle, `Devora Sapphire ${version}${suffix ? ` [${suffix}]` : ''}`);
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
