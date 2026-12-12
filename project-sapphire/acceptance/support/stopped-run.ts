/**
 * What a run does once the harness stopped it (`app.ts`'s `runStoppedFor`): it skips the scenarios left, and waits for the
 * watchdog's evidence before it exits. Kept out of `app.ts`, which `scripts/bundle-smoke.ts` imports outside Cucumber,
 * where registering a hook throws.
 */

import { AfterAll, Before } from '@cucumber/cucumber';
import * as fs from 'node:fs';
import { hangWatchdog } from '../../../acceptance/hang-watchdog';
import { runStoppedFor } from './app';

/** How long the watchdog's evidence of a stop may take (its commands' deadlines, with room), before the run exits without it. */
const STOP_EVIDENCE_MS = 120_000;

// Imported first by every hook file that launches (support/hooks.ts), so that this Before is registered before theirs and
// a stopped run launches nothing: once a hook skips, Cucumber skips the Before hooks after it.
Before(function () {
  return runStoppedFor() === undefined ? undefined : 'skipped';
});

// Without it, the run would exit before the watchdog's evidence and verdict are written (its worker doesn't keep the run alive).
AfterAll({ timeout: STOP_EVIDENCE_MS + 10_000 }, async function () {
  if (runStoppedFor() === undefined) return;
  let timer: NodeJS.Timeout | undefined;
  const timedOut = new Promise<boolean>((resolve) => { timer = setTimeout(() => resolve(true), STOP_EVIDENCE_MS); });
  if (await Promise.race([hangWatchdog().stopped().then(() => false), timedOut])) {
    fs.writeSync(2, `\nacceptance: the run's stop gathered no complete evidence within ${STOP_EVIDENCE_MS / 1000} s; exiting without it\n`);
  }
  clearTimeout(timer);
});
