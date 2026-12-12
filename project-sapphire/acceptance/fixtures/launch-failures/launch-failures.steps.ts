import { Before, When } from '@cucumber/cucumber';
import * as os from 'node:os';
import * as path from 'node:path';
import { launch, LAUNCH_TIMEOUT_MS } from '../../support/app';
// As support/hooks.ts does: a stopped run skips the scenarios left, and waits for the watchdog's evidence.
import '../../support/stopped-run';

let scenario = '';
let mode = '';
Before(function ({ pickle }) {
  scenario = pickle.name;
  // The scenario's tag is the stand-in's mode (`stand-in-app.sh`).
  mode = pickle.tags[0].name.slice(1);
});

// The launch fails, which is what `launch-failures.test.sh` checks: its error, its evidence, its app stopped.
When('the stand-in app is launched', { timeout: LAUNCH_TIMEOUT_MS }, async function () {
  await launch(path.join(os.tmpdir(), 'launch-failures-config.json'), undefined, {
    binary: path.join(import.meta.dirname, 'stand-in-app.sh'),
    environment: { STAND_IN_MODE: mode, STAND_IN_PIDS: process.env.STAND_IN_PIDS!, STAND_IN_LOG_DIR: process.env.STAND_IN_LOG_DIR! },
    settle: true,
    label: scenario,
  });
});
