import assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as path from 'node:path';
import { Given, When, Then } from '@cucumber/cucumber';
import { SapphireWorld } from '../support/world';
import { LAUNCH_TIMEOUT_MS, quit } from '../support/app';
import { toolAnswers } from '../support/fake-cli';
import type { UserInboxConversation, UserInboxView } from '../support/bridge';

// The fake CLI calls Devora's tools as an agent would (`fake_cli.py`'s `devora-tool:`), from the open agent chat.
async function callTool(world: SapphireWorld, tool: string, args: unknown) {
  await world.bridge.chatAction('draft', `devora-tool:${tool} ${JSON.stringify(args)}`);
  await world.bridge.waitFor('the agent ready to send', () => world.bridge.agentChat(), s => s.canSend);
  await world.bridge.chatAction('send');
}

async function conversation(world: SapphireWorld, subject: string): Promise<UserInboxConversation> {
  const found = await world.bridge.waitFor(`the conversation "${subject}" in the user inbox`,
    async () => (await world.bridge.userInbox()).find(c => c.subject === subject), c => c !== undefined);
  return found!;
}

type Tab = NonNullable<UserInboxView['tab']>;

/** Waits until the open inbox tab shows what `ready` wants. */
async function inboxTab(world: SapphireWorld, what: string, ready: (tab: Tab) => boolean): Promise<Tab> {
  const view = await world.bridge.waitFor(what, () => world.bridge.userInboxView(), view => view.tab !== null && ready(view.tab));
  return view.tab!;
}

async function row(world: SapphireWorld, subject: string) {
  const tab = await inboxTab(world, `"${subject}" in the inbox's list`, tab => tab.rows.some(row => row.subject === subject));
  return tab.rows.find(row => row.subject === subject)!;
}

When('the agent messages the user {string} asking {string}', async function (this: SapphireWorld, subject: string, body: string) {
  await callTool(this, 'message_user', { kind: 'question', subject, body });
});

When('the agent suggests {string} saying {string}', async function (this: SapphireWorld, subject: string, body: string) {
  await callTool(this, 'message_user', { kind: 'suggestion', subject, body });
});

When('the agent follows up on {string} with {string}', async function (this: SapphireWorld, subject: string, body: string) {
  const { thread } = await conversation(this, subject);
  await callTool(this, 'message_user', { kind: 'fyi', subject, body, thread });
});

// Enough of them that the conversation needs scrolling, so that a step can tell where its view is.
When('the agent follows up on {string} with {int} more messages', async function (this: SapphireWorld, subject: string, count: number) {
  const { thread } = await conversation(this, subject);
  for (let n = 1; n <= count; n++) {
    await callTool(this, 'message_user', { kind: 'fyi', subject, body: `More ${n}`, thread });
  }
});

Then('the user inbox has the question {string} from {string}', async function (this: SapphireWorld, subject: string, agent: string) {
  const found = await conversation(this, subject);
  assert.equal(found.kind, 'question');
  assert.equal(found.unread, true);
  assert.equal(found.messages[0].sender, agent);
});

When('the user replies {string} to {string}', async function (this: SapphireWorld, text: string, subject: string) {
  const { thread } = await conversation(this, subject);
  assert.equal(await this.bridge.replyInUserInbox(thread, text), null);
});

// After the user's reply: Devora tells the agent of it as a turn of its own once the agent is idle, and refuses a prompt
// sent while that turn runs. `canSend` alone can't wait for it, since it's true before the turn starts as well as after it
// ends; the transcript's row for that notification shows it has started (its turn is shown running before its row), so
// `canSend` after it means it has ended.
When('the agent reads the conversation {string}', async function (this: SapphireWorld, subject: string) {
  const { thread } = await conversation(this, subject);
  const told = `The user replied to “${subject}”`;
  await this.bridge.waitFor(`the agent told of the reply (${told})`, () => this.bridge.agentChat(), s => s.dom.text.includes(told));
  await callTool(this, 'read_message', { thread });
});

Then('the agent read {string}', async function (this: SapphireWorld, text: string) {
  await this.bridge.waitFor(`the agent to read "${text}"`, async () => toolAnswers(this, 'read_message'),
    answers => answers.some(answer => answer.includes(text)));
});

// What the app shows of the inbox.

Then('the inbox button says {string}', async function (this: SapphireWorld, label: string) {
  await this.bridge.waitFor(`the inbox button to say "${label}"`, () => this.bridge.userInboxView(),
    view => view.button.label === label && view.button.enabled);
});

When('the user opens the inbox', async function (this: SapphireWorld) {
  await this.bridge.userInboxAction({ action: 'open' });
  await inboxTab(this, 'the inbox tab active and listed', tab => tab.active);
  const state = await this.bridge.state();
  assert.equal(state.tabs.filter(tab => tab.kind === 'userInbox').length, 1, 'one inbox tab');
});

Then('the inbox lists {string} as {word}', async function (this: SapphireWorld, subject: string, flag: string) {
  const wanted = { unread: { unread: true }, read: { unread: false }, archived: { archived: true } }[flag];
  assert.ok(wanted, `unknown state ${flag}`);
  await inboxTab(this, `"${subject}" listed as ${flag}`, tab => tab.rows.some(row => row.subject === subject
    && Object.entries(wanted).every(([key, value]) => row[key as 'unread' | 'archived'] === value)));
});

Then('the inbox lists {string} tagged {string}', async function (this: SapphireWorld, subject: string, tag: string) {
  await inboxTab(this, `"${subject}" tagged ${tag}`, tab => tab.rows.some(row => row.subject === subject && row.tag === tag));
});

Then('the inbox lists no conversation', async function (this: SapphireWorld) {
  await inboxTab(this, 'an empty list', tab => tab.rows.length === 0);
});

When('the user opens the conversation {string}', async function (this: SapphireWorld, subject: string) {
  const { thread } = await row(this, subject);
  await this.bridge.userInboxAction({ action: 'select', thread });
  await inboxTab(this, `"${subject}" open`, tab => tab.selected === thread && tab.messages.length > 0);
});

Then('the open conversation shows {string} from {string} and {string} from the user', async function (this: SapphireWorld, theirs: string, sender: string, mine: string) {
  await inboxTab(this, 'both sides of the conversation', tab =>
    tab.messages.some(m => !m.fromUser && m.sender === sender && m.body === theirs)
    && tab.messages.some(m => m.fromUser && m.body === mine));
});

When('the user replies {string} in the inbox', async function (this: SapphireWorld, text: string) {
  await this.bridge.userInboxAction({ action: 'type', text });
  await this.bridge.userInboxAction({ action: 'send' });
  await inboxTab(this, 'the reply sent, its draft cleared', tab => tab.draft === '' && tab.replyRefusal === null
    && tab.messages.some(m => m.fromUser && m.body === text));
});

When('the user goes back to the chat for {string}', async function (this: SapphireWorld, name: string) {
  const state = await this.bridge.state();
  const tab = state.tabs.find(tab => tab.kind === 'agentSpace' && tab.title === name);
  assert.ok(tab, `no agent tab "${name}"`);
  await this.bridge.dispatch({ command: 'activateTab', id: tab.id });
  await this.bridge.waitFor(`the chat for "${name}" active`, () => this.bridge.state(), s => s.activeTab === tab.id);
});

Then('the open conversation shows {string} under the New divider', async function (this: SapphireWorld, body: string) {
  await inboxTab(this, `"${body}" under the New divider`, tab => tab.newDivider
    && tab.messages.some(m => m.body === body && m.new) && tab.messages.some(m => !m.new));
});

Then('the open conversation has no New divider', async function (this: SapphireWorld) {
  await inboxTab(this, 'no New divider', tab => tab.selected !== null && !tab.newDivider);
});

When('the user marks {string} from {string}', async function (this: SapphireWorld, _new: string, body: string) {
  const tab = await inboxTab(this, `"${body}" in the open conversation`, tab => tab.messages.some(m => m.body === body));
  await this.bridge.userInboxAction({ action: 'markNewFrom', message: tab.messages.findIndex(m => m.body === body) });
});

Then('the open conversation shows {string} and what follows under the New divider', async function (this: SapphireWorld, body: string) {
  await inboxTab(this, `the New divider above "${body}"`, tab => {
    const from = tab.messages.findIndex(m => m.body === body);
    return tab.newDivider && from >= 0 && tab.messages.every((m, index) => m.new === (index >= from));
  });
});

// Each check wants a scroll the view made since the last one checked: one equal to the last isn't a new scroll. And the
// divider on screen: a scroll made isn't one that took effect.
Then('the open conversation scrolls to the divider above {string}', async function (this: SapphireWorld, body: string) {
  const seen = this.inboxScrolls;
  const tab = await inboxTab(this, `a scroll to the divider above "${body}", with the divider on screen`, tab => {
    const scrolled = tab.scrolled;
    return scrolled !== null && scrolled.count > seen && scrolled.top
      && scrolled.message !== null && tab.messages[scrolled.message]?.body === body && tab.dividerVisible === true;
  });
  this.inboxScrolls = tab.scrolled!.count;
});

When('the user closes the open conversation', async function (this: SapphireWorld) {
  await this.bridge.userInboxAction({ action: 'select', thread: null });
  await inboxTab(this, 'nothing selected', tab => tab.selected === null);
});

When('the user presses Escape in the inbox', async function (this: SapphireWorld) {
  await this.bridge.press('Escape');
});

Then('no conversation is open in the inbox', async function (this: SapphireWorld) {
  await inboxTab(this, 'nothing selected', tab => tab.selected === null);
});

When('the user archives the open conversation', async function (this: SapphireWorld) {
  await this.bridge.userInboxAction({ action: 'archive' });
});

When('the user moves the open conversation to the inbox', async function (this: SapphireWorld) {
  await this.bridge.userInboxAction({ action: 'unarchive' });
});

When('the user shows {word} conversations in the inbox', async function (this: SapphireWorld, filter: string) {
  assert.ok(filter === 'inbox' || filter === 'all' || filter === 'archived', `unknown filter ${filter}`);
  await this.bridge.userInboxAction({ action: 'filter', filter });
  await inboxTab(this, `the ${filter} filter`, tab => tab.filter === filter);
});

When('the user deletes all archived conversations, confirming {string}', async function (this: SapphireWorld, title: string) {
  await inboxTab(this, 'Delete All Archived shown', tab => tab.deleteArchived);
  await this.bridge.userInboxAction({ action: 'deleteArchived' });
  await inboxTab(this, `the alert "${title}"`, tab => tab.alert === title);
  await this.bridge.userInboxAction({ action: 'confirm' });
  await inboxTab(this, 'the alert closed', tab => tab.alert === null);
});

When('the user deletes the open conversation, confirming {string}', async function (this: SapphireWorld, title: string) {
  await this.bridge.userInboxAction({ action: 'delete' });
  await inboxTab(this, `the alert "${title}"`, tab => tab.alert === title);
  await this.bridge.userInboxAction({ action: 'confirm' });
  await inboxTab(this, 'the alert closed', tab => tab.alert === null);
});

// An inbox that can't be opened.

Given('the user inbox\'s file can\'t be opened', { timeout: LAUNCH_TIMEOUT_MS }, async function (this: SapphireWorld) {
  await quit({ app: this.app, bridge: this.bridge });
  fs.mkdirSync(this.stateDir, { recursive: true });
  // The WAL too: the app exits without checkpointing it, so SQLite would read the inbox's pages from there.
  const inbox = path.join(this.stateDir, 'user-inbox.db');
  for (const file of [inbox, `${inbox}-wal`]) fs.writeFileSync(file, Buffer.alloc(8192, 0x5a));
  await this.launch(true);
});

Then('the inbox button is disabled, saying {string}', async function (this: SapphireWorld, reason: string) {
  const view = await this.bridge.waitFor('the inbox button disabled', () => this.bridge.userInboxView(), view => !view.button.enabled);
  assert.ok(view.button.tooltip.includes(reason), `the tooltip: ${view.button.tooltip}`);
  assert.ok(view.unavailable?.includes(reason), `the reason: ${view.unavailable}`);
});
