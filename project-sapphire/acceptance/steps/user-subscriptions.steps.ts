import assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as path from 'node:path';
import { Given, When, Then } from '@cucumber/cucumber';
import { SapphireWorld } from '../support/world';
import type { SubscribeForm, UserInboxView, UserSubscriptionsView } from '../support/bridge';

type Tab = NonNullable<UserInboxView['tab']>;

/** Waits until the inbox tab's subscriptions show what `ready` wants. */
async function subscriptions(world: SapphireWorld, what: string, ready: (view: UserSubscriptionsView, tab: Tab) => boolean): Promise<UserSubscriptionsView> {
  const view = await world.bridge.waitFor(what, () => world.bridge.userInboxView(),
    view => view.tab !== null && ready(view.tab.subscriptions, view.tab));
  return view.tab!.subscriptions;
}

/** Opens the Manage sheet's form, fills it in and subscribes, as the card's button, Subscribe… and the form do. */
async function subscribe(world: SapphireWorld, form: SubscribeForm) {
  await world.bridge.userInboxAction({ action: 'manage' });
  const shown = await subscriptions(world, 'the Manage sheet', view => view.managing);
  if (!shown.subscribing) await world.bridge.userInboxAction({ action: 'startSubscribing' });
  await subscriptions(world, 'the subscribe form', view => view.subscribing);
  await world.bridge.userInboxAction({ action: 'subscribeForm', ...form });
  await subscriptions(world, 'Subscribe enabled', view => view.form.canSubscribe);
  await world.bridge.userInboxAction({ action: 'subscribe' });
}

/** Closes the sheet once the form went back to the list. */
async function done(world: SapphireWorld) {
  await subscriptions(world, 'the list in the sheet', view => !view.subscribing);
  await world.bridge.userInboxAction({ action: 'doneManaging' });
  await subscriptions(world, 'the sheet closed', view => !view.managing);
}

Given('a script that prints {string} and {string}', function (this: SapphireWorld, first: string, second: string) {
  fs.writeFileSync(path.join(this.scenarioDir, 'report.sh'), `#!/bin/sh\necho '${first}'\necho '${second}'\n`, { mode: 0o755 });
});

When('the user subscribes to the script as {string}', async function (this: SapphireWorld, subject: string) {
  await subscribe(this, { kind: 'command', subject, command: path.join(this.scenarioDir, 'report.sh'), everySeconds: 3600 });
  await done(this);
});

When('the user subscribes to the command {string} as {string}', async function (this: SapphireWorld, command: string, subject: string) {
  await subscribe(this, { kind: 'command', subject, command });
});

When('the user subscribes to a timer due in {int} seconds as {string}', async function (this: SapphireWorld, seconds: number, subject: string) {
  await subscribe(this, { kind: 'timer', subject, inSeconds: seconds });
  await done(this);
});

Then('the subscribe form says {string}', async function (this: SapphireWorld, text: string) {
  const view = await subscriptions(this, `the refusal "${text}"`, view => view.refusal !== null);
  assert.ok(view.subscribing, 'the form stays up');
  assert.ok(view.refusal!.includes(text), `the refusal: ${view.refusal}`);
});

Then('the user\'s subscriptions list {string}', async function (this: SapphireWorld, subject: string) {
  await this.bridge.userInboxAction({ action: 'manage' });
  await subscriptions(this, `"${subject}" in the sheet`, view => view.managing && view.rows.some(row => row.subject === subject));
  await this.bridge.userInboxAction({ action: 'doneManaging' });
  await subscriptions(this, 'the sheet closed', view => !view.managing);
});

Then('the inbox\'s card counts {int} subscription(s)', async function (this: SapphireWorld, count: number) {
  await subscriptions(this, `the card counting ${count}`, view => view.count === count);
});

Then('the open conversation shows {string} and {string} from {string}', async function (this: SapphireWorld, first: string, second: string, sender: string) {
  await subscriptions(this, 'both lines from the subscription', (_, tab) =>
    [first, second].every(body => tab.messages.some(m => m.body === body && m.sender === sender)));
});

When('the user removes the open conversation\'s subscription', async function (this: SapphireWorld) {
  const view = await subscriptions(this, 'the footer', view => view.footer !== null);
  await this.bridge.userInboxAction({ action: 'removeSubscription', id: view.footer! });
  await subscriptions(this, 'the removal alert', view => view.removing !== null);
  await this.bridge.userInboxAction({ action: 'confirmRemoval' });
  await subscriptions(this, 'the footer gone', view => view.footer === null && view.removing === null);
});

Given('a script that prints structured lines for {string} titled {string}, for {string} untitled, and a plain line', function (this: SapphireWorld, titled: string, title: string, untitled: string) {
  const lines = [
    JSON.stringify({ key: titled, title, body: 'First mention.' }),
    JSON.stringify({ key: untitled, body: 'Another task.' }),
    'not a structured line',
    JSON.stringify({ key: titled, title: 'Ignored', body: 'Second mention.' }),
  ];
  fs.writeFileSync(path.join(this.scenarioDir, 'report.sh'), `#!/bin/sh\n${lines.map(line => `echo '${line}'`).join('\n')}\n`, { mode: 0o755 });
});

When('the user subscribes to the script as {string}, structured', async function (this: SapphireWorld, subject: string) {
  await subscribe(this, { kind: 'command', subject, command: path.join(this.scenarioDir, 'report.sh'), everySeconds: 3600, structured: true });
  await done(this);
});

Then('the open conversation\'s footer says {string}', async function (this: SapphireWorld, note: string) {
  await subscriptions(this, `the footer saying "${note}"`, view => view.footer !== null && view.footerNote === note);
});

Then('the open conversation shows {string} from {string}', async function (this: SapphireWorld, body: string, sender: string) {
  const unescaped = body.replace(/\\n/g, '\n');
  await subscriptions(this, 'the line from the subscription', (_, tab) =>
    tab.messages.some(m => m.body === unescaped && m.sender === sender));
});
