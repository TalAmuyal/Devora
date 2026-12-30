import assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as path from 'node:path';
import { Given, When, Then } from '@cucumber/cucumber';
import { AppWorld } from '../support/world';
import { LAUNCH_TIMEOUT_MS, quit } from '../support/app';
import { toolAnswers } from '../support/fake-cli';
import type { UserInboxConversation, UserInboxView } from '../support/bridge';

// The fake CLI calls Devora's tools as an agent would (`fake_cli.py`'s `devora-tool:`), from the open agent chat.
async function callTool(world: AppWorld, tool: string, args: unknown) {
  await world.bridge.chatAction('draft', `devora-tool:${tool} ${JSON.stringify(args)}`);
  await world.bridge.waitFor('the agent ready to send', () => world.bridge.agentChat(), s => s.canSend);
  await world.bridge.chatAction('send');
}

async function conversation(world: AppWorld, subject: string): Promise<UserInboxConversation> {
  const found = await world.bridge.waitFor(`the conversation "${subject}" in the user inbox`,
    async () => (await world.bridge.userInbox()).find(c => c.subject === subject), c => c !== undefined);
  return found!;
}

type Tab = NonNullable<UserInboxView['tab']>;

/** Waits until the open inbox tab shows what `ready` wants. */
async function inboxTab(world: AppWorld, what: string, ready: (tab: Tab) => boolean): Promise<Tab> {
  const view = await world.bridge.waitFor(what, () => world.bridge.userInboxView(), view => view.tab !== null && ready(view.tab));
  return view.tab!;
}

async function row(world: AppWorld, subject: string) {
  const tab = await inboxTab(world, `"${subject}" in the inbox's list`, tab => tab.rows.some(row => row.subject === subject));
  return tab.rows.find(row => row.subject === subject)!;
}

When('the agent messages the user {string} asking {string}', async function (this: AppWorld, subject: string, body: string) {
  await callTool(this, 'message_user', { kind: 'question', subject, body });
});

When('the agent suggests {string} saying {string}', async function (this: AppWorld, subject: string, body: string) {
  await callTool(this, 'message_user', { kind: 'suggestion', subject, body });
});

When('the agent follows up on {string} with {string}', async function (this: AppWorld, subject: string, body: string) {
  const { thread } = await conversation(this, subject);
  await callTool(this, 'message_user', { kind: 'fyi', subject, body, thread });
});

// Enough of them that the conversation needs scrolling, so that a step can tell where its view is. Numbered on from the
// conversation's earlier ones, so that a body names one message.
When('the agent follows up on {string} with {int} more messages', async function (this: AppWorld, subject: string, count: number) {
  const { thread, messages } = await conversation(this, subject);
  const earlier = messages.filter(message => message.body.startsWith('More ')).length;
  for (let n = earlier + 1; n <= earlier + count; n++) {
    await callTool(this, 'message_user', { kind: 'fyi', subject, body: `More ${n}`, thread });
  }
});

Then('the user inbox has the question {string} from {string}', async function (this: AppWorld, subject: string, agent: string) {
  const found = await conversation(this, subject);
  assert.equal(found.kind, 'question');
  assert.equal(found.unread, true);
  assert.equal(found.messages[0].sender, agent);
});

When('the user replies {string} to {string}', async function (this: AppWorld, text: string, subject: string) {
  const { thread } = await conversation(this, subject);
  assert.equal(await this.bridge.replyInUserInbox(thread, text), null);
});

// After the user's reply, Devora tells the agent of it as a turn of its own once the agent is idle: a prompt sent as that
// turn starts waits for it to end, so the step races it on purpose.
When('the agent reads the conversation {string}', async function (this: AppWorld, subject: string) {
  const { thread } = await conversation(this, subject);
  await callTool(this, 'read_message', { thread });
});

Then('the agent read {string}', async function (this: AppWorld, text: string) {
  await this.bridge.waitFor(`the agent to read "${text}"`, async () => toolAnswers(this, 'read_message'),
    answers => answers.some(answer => answer.includes(text)));
});

// What the app shows of the inbox.

Then('the inbox button says {string}', async function (this: AppWorld, label: string) {
  await this.bridge.waitFor(`the inbox button to say "${label}"`, () => this.bridge.userInboxView(),
    view => view.button.label === label && view.button.enabled);
});

When('the user opens the inbox', async function (this: AppWorld) {
  await this.bridge.userInboxAction({ action: 'open' });
  await inboxTab(this, 'the inbox tab active and listed', tab => tab.active);
  const state = await this.bridge.state();
  assert.equal(state.tabs.filter(tab => tab.kind === 'userInbox').length, 1, 'one inbox tab');
});

Then('the inbox lists {string} as {word}', async function (this: AppWorld, subject: string, flag: string) {
  const wanted = { unread: { unread: true }, read: { unread: false }, archived: { archived: true } }[flag];
  assert.ok(wanted, `unknown state ${flag}`);
  await inboxTab(this, `"${subject}" listed as ${flag}`, tab => tab.rows.some(row => row.subject === subject
    && Object.entries(wanted).every(([key, value]) => row[key as 'unread' | 'archived'] === value)));
});

Then('the inbox lists {string} tagged {string}', async function (this: AppWorld, subject: string, tag: string) {
  await inboxTab(this, `"${subject}" tagged ${tag}`, tab => tab.rows.some(row => row.subject === subject && row.tag === tag));
});

Then('the inbox lists no conversation', async function (this: AppWorld) {
  await inboxTab(this, 'an empty list', tab => tab.rows.length === 0);
});

When('the user opens the conversation {string}', async function (this: AppWorld, subject: string) {
  const { thread } = await row(this, subject);
  await this.bridge.userInboxAction({ action: 'select', thread });
  await inboxTab(this, `"${subject}" open`, tab => tab.selected === thread && tab.messages.length > 0);
});

Then('the open conversation shows {string} from {string} and {string} from the user', async function (this: AppWorld, theirs: string, sender: string, mine: string) {
  await inboxTab(this, 'both sides of the conversation', tab =>
    tab.messages.some(m => !m.fromUser && m.sender === sender && m.body === theirs)
    && tab.messages.some(m => m.fromUser && m.body === mine));
});

When('the user replies {string} in the inbox', async function (this: AppWorld, text: string) {
  await this.bridge.userInboxAction({ action: 'type', text });
  await this.bridge.userInboxAction({ action: 'send' });
  await inboxTab(this, 'the reply sent, its draft cleared', tab => tab.draft === '' && tab.replyRefusal === null
    && tab.messages.some(m => m.fromUser && m.body === text));
});

When('the user goes back to the chat for {string}', async function (this: AppWorld, name: string) {
  const state = await this.bridge.state();
  const tab = state.tabs.find(tab => tab.kind === 'agentSpace' && tab.title === name);
  assert.ok(tab, `no agent tab "${name}"`);
  await this.bridge.dispatch({ command: 'activateTab', id: tab.id });
  await this.bridge.waitFor(`the chat for "${name}" active`, () => this.bridge.state(), s => s.activeTab === tab.id);
});

Then('the open conversation shows {string} under the New divider', async function (this: AppWorld, body: string) {
  await inboxTab(this, `"${body}" under the New divider`, tab => tab.newDivider
    && tab.messages.some(m => m.body === body && m.new) && tab.messages.some(m => !m.new));
});

Then('the open conversation has no New divider', async function (this: AppWorld) {
  await inboxTab(this, 'no New divider', tab => tab.selected !== null && !tab.newDivider);
});

When('the user marks {string} from {string}', async function (this: AppWorld, _new: string, body: string) {
  const tab = await inboxTab(this, `"${body}" in the open conversation`, tab => tab.messages.some(m => m.body === body));
  await this.bridge.userInboxAction({ action: 'markNewFrom', message: tab.messages.findIndex(m => m.body === body) });
});

Then('the open conversation shows {string} and what follows under the New divider', async function (this: AppWorld, body: string) {
  await inboxTab(this, `the New divider above "${body}"`, tab => {
    const from = tab.messages.findIndex(m => m.body === body);
    return tab.newDivider && from >= 0 && tab.messages.every((m, index) => m.new === (index >= from));
  });
});

// Each check wants a scroll the view made since the last one checked: one equal to the last isn't a new scroll. And where
// the view ended up, as it measured: a scroll made isn't one that took effect.
async function opened(world: AppWorld, what: string, landed: (tab: Tab, message: number | null) => boolean) {
  const seen = world.inboxScrolls;
  const tab = await inboxTab(world, what, tab => {
    const scrolled = tab.scrolled;
    return scrolled !== null && scrolled.count > seen && !scrolled.toEnd && landed(tab, scrolled.message);
  });
  world.inboxScrolls = tab.scrolled!.count;
}

// The message's top at the view's top, give or take a point; or as near as the view goes, when what follows the message
// is shorter than the view and it stops at its end.
function atTop(tab: Tab, message: number | null, body: string): boolean {
  return message !== null && tab.messages[message]?.body === body && tab.scrolledMessageTop !== null
    && (Math.abs(tab.scrolledMessageTop) <= 1 || (tab.atEnd === true && tab.scrolledMessageTop > 0));
}

Then('the open conversation opens with {string} at the top', async function (this: AppWorld, body: string) {
  await opened(this, `the conversation opened with "${body}" at the top of the view`, (tab, message) => atTop(tab, message, body));
});

Then('the open conversation opens with {string} at the top and the New divider under it', async function (this: AppWorld, body: string) {
  await opened(this, `the conversation opened with "${body}" at the top of the view and the divider on screen`,
    (tab, message) => atTop(tab, message, body) && tab.dividerVisible === true);
});

Then('the open conversation opens at its end, on {string}', async function (this: AppWorld, body: string) {
  await opened(this, `the conversation opened on "${body}", at its end`, (tab, message) =>
    message !== null && tab.messages[message]?.body === body && tab.atEnd === true);
});

Then('the open conversation follows to its end, on {string}', async function (this: AppWorld, body: string) {
  const seen = this.inboxScrolls;
  const tab = await inboxTab(this, `the conversation followed to its end, on "${body}"`, tab =>
    tab.scrolled !== null && tab.scrolled.count > seen && tab.scrolled.toEnd && tab.messages.at(-1)?.body === body && tab.atEnd === true);
  this.inboxScrolls = tab.scrolled!.count;
});

// Checked once the divider that came with the message is drawn: before, the view hasn't had anything to move for.
Then('the open conversation still has {string} at the top', async function (this: AppWorld, body: string) {
  const tab = await inboxTab(this, 'the New divider drawn', tab => tab.dividerVisible !== null);
  assert.equal(tab.scrolled!.count, this.inboxScrolls, 'the conversation scrolled');
  assert.equal(tab.messages[tab.scrolled!.message!]?.body, body);
  assert.ok(Math.abs(tab.scrolledMessageTop!) <= 1, `"${body}" is ${tab.scrolledMessageTop} pt from the top`);
});

// Many times, each from the conversation closed: a scroll that races the layout lands only now and then.
Then('the conversation {string} opens at its end {int} times in a row', { timeout: 60_000 }, async function (this: AppWorld, subject: string, times: number) {
  const { thread } = await conversation(this, subject);
  for (let n = 1; n <= times; n++) {
    await this.bridge.userInboxAction({ action: 'select', thread: null });
    await this.bridge.userInboxAction({ action: 'select', thread });
    await opened(this, `opening ${n} of ${times} at the end of "${subject}"`, (tab, message) =>
      message === tab.messages.length - 1 && tab.atStart === false
      && (tab.atEnd === true || (tab.scrolledMessageTop !== null && Math.abs(tab.scrolledMessageTop) <= 1)));
  }
});

Then('the open conversation opens at its start', async function (this: AppWorld) {
  await opened(this, 'the conversation opened at its start', (tab, message) => message === null && tab.atStart === true);
});

When('the agent follows up on {string} with {int} long messages', async function (this: AppWorld, subject: string, count: number) {
  const { thread } = await conversation(this, subject);
  const paragraph = 'A sentence long enough to wrap in the conversation, with `code` in it. '.repeat(6);
  for (let n = 1; n <= count; n++) {
    const body = `## Update ${n}\n\n${Array(5).fill(paragraph).join('\n\n')}\n\n\`\`\`\none\ntwo\n\`\`\``;
    await callTool(this, 'message_user', { kind: 'fyi', subject, body, thread });
  }
});

When('the window fills the screen', async function (this: AppWorld) {
  await this.bridge.userInboxAction({ action: 'fillScreen' });
});

When('the user closes the open conversation', async function (this: AppWorld) {
  await this.bridge.userInboxAction({ action: 'select', thread: null });
  await inboxTab(this, 'nothing selected', tab => tab.selected === null);
});

When('the user presses Escape in the inbox', async function (this: AppWorld) {
  await this.bridge.press('Escape');
});

When('the user presses n in the inbox', async function (this: AppWorld) {
  await this.bridge.press('n');
});

Then('the inbox has a new message open', async function (this: AppWorld) {
  await inboxTab(this, 'a new message', tab => tab.composing);
});

Then('no conversation is open in the inbox', async function (this: AppWorld) {
  await inboxTab(this, 'nothing selected', tab => tab.selected === null);
});

When('the user archives the open conversation', async function (this: AppWorld) {
  await this.bridge.userInboxAction({ action: 'archive' });
});

When('the user moves the open conversation to the inbox', async function (this: AppWorld) {
  await this.bridge.userInboxAction({ action: 'unarchive' });
});

When('the user shows {word} conversations in the inbox', async function (this: AppWorld, filter: string) {
  assert.ok(filter === 'inbox' || filter === 'all' || filter === 'archived', `unknown filter ${filter}`);
  await this.bridge.userInboxAction({ action: 'filter', filter });
  await inboxTab(this, `the ${filter} filter`, tab => tab.filter === filter);
});

When('the user deletes all archived conversations, confirming {string}', async function (this: AppWorld, title: string) {
  await inboxTab(this, 'Delete All Archived shown', tab => tab.deleteArchived);
  await this.bridge.userInboxAction({ action: 'deleteArchived' });
  await inboxTab(this, `the alert "${title}"`, tab => tab.alert === title);
  await this.bridge.userInboxAction({ action: 'confirm' });
  await inboxTab(this, 'the alert closed', tab => tab.alert === null);
});

When('the user deletes the open conversation, confirming {string}', async function (this: AppWorld, title: string) {
  await this.bridge.userInboxAction({ action: 'delete' });
  await inboxTab(this, `the alert "${title}"`, tab => tab.alert === title);
  await this.bridge.userInboxAction({ action: 'confirm' });
  await inboxTab(this, 'the alert closed', tab => tab.alert === null);
});

// An inbox that can't be opened.

Given('the user inbox\'s file can\'t be opened', { timeout: LAUNCH_TIMEOUT_MS }, async function (this: AppWorld) {
  await quit({ app: this.app, bridge: this.bridge });
  fs.mkdirSync(this.stateDir, { recursive: true });
  // The WAL too: the app exits without checkpointing it, so SQLite would read the inbox's pages from there.
  const inbox = path.join(this.stateDir, 'user-inbox.db');
  for (const file of [inbox, `${inbox}-wal`]) fs.writeFileSync(file, Buffer.alloc(8192, 0x5a));
  await this.launch(true);
});

Then('the inbox button is disabled, saying {string}', async function (this: AppWorld, reason: string) {
  const view = await this.bridge.waitFor('the inbox button disabled', () => this.bridge.userInboxView(), view => !view.button.enabled);
  assert.ok(view.button.tooltip.includes(reason), `the tooltip: ${view.button.tooltip}`);
  assert.ok(view.unavailable?.includes(reason), `the reason: ${view.unavailable}`);
});
