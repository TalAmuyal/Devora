import { spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, readFileSync, renameSync, rmSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const sapphire = fileURLToPath(new URL('..', import.meta.url));
// CI's pin (scripts/ci/tools/README.md).
const manifest = JSON.parse(readFileSync(path.join(sapphire, '../scripts/ci/tools/package.json'), 'utf8'));
const pin: string | undefined = manifest.dependencies?.['@anthropic-ai/claude-code'];
if (!pin || !/^[\d.]+$/.test(pin)) throw new Error('scripts/ci/tools/package.json must pin an exact @anthropic-ai/claude-code version');
const cacheRoot = path.join(sapphire, 'build/agent-cli');
const cache = path.join(cacheRoot, pin);
const executable = (directory: string) => path.join(directory, 'node_modules/.bin/claude');

function matchesPin(directory: string): boolean {
  const result = spawnSync(executable(directory), ['--version'], { encoding: 'utf8' });
  return result.status === 0 && result.stdout.trim().split(/\s+/)[0] === pin;
}

if (!matchesPin(cache)) {
  mkdirSync(cacheRoot, { recursive: true });
  const installing = mkdtempSync(path.join(cacheRoot, `.${pin}-`));
  try {
    const result = spawnSync('npm', [
      'install', '--prefix', installing, '--no-save', '--no-package-lock',
      '--no-audit', '--no-fund', `@anthropic-ai/claude-code@${pin}`,
    ], { stdio: 'inherit' });
    if (result.status !== 0) throw new Error('Installing the pinned Claude CLI failed');
    if (!matchesPin(installing)) throw new Error('Installed Claude CLI does not match the CI pin');
    // A concurrent runner may have published the same immutable cache already.
    try {
      renameSync(installing, cache);
    } catch (error) {
      if (!matchesPin(cache)) throw error;
    }
  } finally {
    rmSync(installing, { recursive: true, force: true });
  }
}

// Four at a time: each test has its own home, workspace and backend port, so they share nothing, and four at a time
// passed 10 runs of 10 with the Mac held at 85 to 100 % CPU, the in-band ones in about 55 s against 146 s one at a time.
const result = spawnSync('cargo', [
  'test', '--manifest-path', '../project-core/Cargo.toml', '-p', 'devora-agent',
  '--test', 'session_cli', '--', '--ignored', '--test-threads=4',
], {
  cwd: sapphire,
  env: { ...process.env, DEVORA_TEST_CLAUDE_PROGRAM: executable(cache) },
  stdio: 'inherit',
});
if (result.error) throw result.error;
process.exit(result.status ?? 1);
