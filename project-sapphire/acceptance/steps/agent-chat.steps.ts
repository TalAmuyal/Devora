import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { Given, When, Then } from '@cucumber/cucumber';
import { SapphireWorld } from '../support/world';
import { closeWindowSurfaces } from './workspace-hub.steps';
import { NOTIFICATION_QUIET_MS } from '../support/app';
import { notificationBatches } from '../support/fake-cli';

When('the user opens the chat for {string}', async function (this: SapphireWorld, name: string) {
  await this.bridge.hubAgents({ action: 'open', name });
  await this.bridge.waitFor('the chat renderer', () => this.bridge.agentChat(), s => s.phase === 'running');
});
When('the user drafts the agent prompt {string}', async function (this: SapphireWorld, text: string) {
  await this.bridge.chatAction('draft', text);
});
When('the user sends the agent prompt {string}', async function (this: SapphireWorld, text: string) {
  await this.bridge.chatAction('draft', text);
  await this.bridge.waitFor('the agent ready to send', () => this.bridge.agentChat(), s => s.canSend);
  await this.bridge.chatAction('send');
});
When("the user {word} the agent's system messages", async function (this: SapphireWorld, action: string) {
  assert.ok(action === 'shows' || action === 'hides', `"shows" or "hides", not "${action}"`);
  await this.bridge.showSystemMessages(action === 'shows');
  await this.bridge.waitFor(`system messages ${action === 'shows' ? 'shown' : 'hidden'}`, () => this.bridge.agentChat(), s => s.showsSystem === (action === 'shows'));
});
Then('the agent transcript does not contain {string}', async function (this: SapphireWorld, text: string) {
  const chat = await this.bridge.agentChat();
  assert.ok(!chat.dom.text.includes(text), `the transcript shows "${text}"`);
});
Then('the agent transcript contains {string}', async function (this: SapphireWorld, text: string) {
  await this.bridge.waitFor(`transcript containing ${text}`, () => this.bridge.agentChat(), s => s.dom.text.includes(text));
});
// The restart notice's row, whose text a resent one extends with "(resent)".
const restartNotice = 'Devora restarted: asked the agent to re-check its waits';
Then('the agent has been told once that Devora restarted', async function (this: SapphireWorld) {
  const chat = await this.bridge.waitFor('the restart notice, answered', () => this.bridge.agentChat(),
    s => s.dom.text.includes(restartNotice) && !s.running);
  assert.equal(chat.dom.text.split(restartNotice).length - 1, 1, 'exactly one restart notice');
});
Then('the agent has not been told that Devora restarted', async function (this: SapphireWorld) {
  const chat = await this.bridge.agentChat();
  assert.ok(!chat.dom.text.includes(restartNotice), 'no restart notice yet');
});
Then('the agent transcript has a {string} item', async function (this: SapphireWorld, kind: string) {
  await this.bridge.waitFor(`transcript kind ${kind}`, () => this.bridge.agentChat(), s => s.dom.rows.some(row => row.kind.includes(kind)));
});
// The native transcript runs nothing: markup an agent or a user writes is drawn as its text.
Then('the agent transcript shows {string} as text', async function (this: SapphireWorld, markup: string) {
  await this.bridge.waitFor(`transcript showing ${markup}`, () => this.bridge.agentChat(), s => s.dom.text.includes(markup));
});
Then('the agent prompt draft is {string}', async function (this: SapphireWorld, draft: string) {
  await this.bridge.waitFor('the saved draft', () => this.bridge.agentChat(), s => s.draft === draft);
});
When('the user closes and reopens the agent chat {string}', async function (this: SapphireWorld, name: string) {
  const state = await this.bridge.state();
  await this.bridge.dispatch({ command: 'closeTab', id: state.activeTab! });
  await this.bridge.waitFor('agent tab closed', () => this.bridge.state(), s => !s.tabs.some(t => t.title === name));
  await this.bridge.press('s', ['control']);
  await this.bridge.waitFor('the agents to load', () => this.bridge.state(), s => s.hub?.kind === 'agents' && s.hub.agents.loaded);
  await this.bridge.hubAgents({ action: 'open', name });
  await this.bridge.waitFor('reopened chat', () => this.bridge.agentChat(), s => s.phase === 'running');
});
Then('the agent chat shows a permission card', async function (this: SapphireWorld) {
  await this.bridge.waitFor('permission card rendered', () => this.bridge.agentChat(), s => s.questions === 1 && s.dom.cards === 1);
});
Then('the agent chat has no permission card', async function (this: SapphireWorld) {
  await this.bridge.waitFor('permission card removed', () => this.bridge.agentChat(), s => s.questions === 0 && s.dom.cards === 0);
});
Then("the agent chat's turn status is {string}", async function (this: SapphireWorld, step: string) {
  await this.bridge.waitFor(`the turn status "${step}"`, () => this.bridge.agentChat(), s => s.turnStatus?.step === step);
});
Then('the agent chat shows no turn status', async function (this: SapphireWorld) {
  await this.bridge.waitFor('no turn status', () => this.bridge.agentChat(), s => s.turnStatus === null);
});
// A row from today shows only its time, and one from an earlier day (sent before midnight, read after) its date too.
Then("every agent transcript row shows its time", async function (this: SapphireWorld) {
  const fromToday = (stamp: number) => new Date(stamp).toDateString() === new Date().toDateString();
  await this.bridge.waitFor('every row showing its time', () => this.bridge.agentChat(),
    s => s.dom.rows.length > 0 && s.dom.rows.every(row => {
      if (row.time === null || row.time === '' || row.createdAt === null) return false;
      const year = String(new Date(row.createdAt).getFullYear());
      return row.time.includes(year) !== fromToday(row.createdAt);
    }));
});
Then('the agent transcript has no {string} row', async function (this: SapphireWorld, text: string) {
  const chat = await this.bridge.agentChat();
  assert.ok(!chat.dom.rows.some(row => row.text === text), `a "${text}" row is shown: ${JSON.stringify(chat.dom.rows.map(row => row.text))}`);
});
When('the user allows the agent permission with Command+Y', async function (this: SapphireWorld) {
  assert.equal(await this.bridge.press('y', ['command']), true, "Command+Y must reach the agent chat's permission card");
});
When('the user requests Pause in the agent chat', async function (this: SapphireWorld) { await this.bridge.chatAction('pause'); });
When('the user resumes the agent chat', async function (this: SapphireWorld) { await this.bridge.chatAction('retry'); });
Then('the agent chat is paused', async function (this: SapphireWorld) {
  await this.bridge.waitFor('agent paused after its turn', () => this.bridge.agentChat(), s => s.phase === 'paused');
});

Then('the agent {string} should be pausing', async function (this: SapphireWorld, name: string) {
  await this.bridge.waitFor('pending pause status', () => this.bridge.state(), s => s.tabs.some(tab => tab.title === name && tab.agentStatus === 'pausing'));
});

const topRows = new WeakMap<SapphireWorld, {sequence: string; offset: number}>();

// Ninety turns, one after another, take about 23 s under the stress runs' load: past the default 30 s budget now and
// then, which is a hang guard, not a measure of this step. Its own budget is the harness's longest.
Given('the agent chat has {int} completed test turns', { timeout: 120_000 }, async function (this: SapphireWorld, turns: number) {
  for (let index = 0; index < turns; index++) {
    await this.bridge.chatAction('draft', `History turn ${index}`);
    await this.bridge.waitFor('ready for history turn', () => this.bridge.agentChat(), s => s.canSend);
    await this.bridge.chatAction('send');
    await this.bridge.waitFor('history turn complete', () => this.bridge.agentChat(), s => !s.running && s.draft === '');
  }
  // The chat keeps its 200-item tail; the rows are fewer, since a turn's "Turn completed" isn't shown.
  const chat = await this.bridge.agentChat();
  assert.equal(chat.items, 200);
  assert.notEqual(chat.dom.rows[0].sequence, '1');
});
When('the user scrolls up for older agent history', async function (this: SapphireWorld) {
  await this.bridge.chatAction('scrollTop');
  const chat = await this.bridge.agentChat();
  topRows.set(this, chat.dom.rows.find(row => row.sequence === chat.dom.topSequence)!);
});
// The history's first shown row: its first prompt, since the session's notes before it are system messages, hidden.
const firstPrompt = 'History turn 0';
Then('earlier agent history loads without moving the visible row', async function (this: SapphireWorld) {
  const chat = await this.bridge.waitFor('first history page loaded', () => this.bridge.agentChat(), s => s.dom.rows[0]?.text === firstPrompt);
  const saved = topRows.get(this)!;
  const row = chat.dom.rows.find(row => row.sequence === saved.sequence)!;
  assert.ok(Math.abs(row.offset - saved.offset) <= 1, `anchor moved from ${saved.offset} to ${row.offset}`);
});
const firstRows = new WeakMap<SapphireWorld, string>();
When('the user scrolls to the first agent history item', async function (this: SapphireWorld) {
  await this.bridge.chatAction('scrollTop');
  const first = (await this.bridge.agentChat()).dom.rows.find(row => row.text === firstPrompt)!.sequence;
  firstRows.set(this, first);
  await this.bridge.waitFor('first row anchor persisted', () => this.bridge.agentChat(), s => s.anchor === first);
});
Then('the first agent history item is restored at the top', async function (this: SapphireWorld) {
  const first = firstRows.get(this)!;
  await this.bridge.waitFor('restored transcript scroll anchor', () => this.bridge.agentChat(), s => s.dom.topSequence === first && s.dom.rows[0]?.sequence === first);
});

Then('the agent tool has a Judgess badge', async function (this: SapphireWorld) {
  await this.bridge.waitFor('Judgess verdict on the tool', () => this.bridge.agentChat(), s => s.dom.verdict.includes('Judgess'));
});
Then('the agent thinking and tool details are collapsed', async function (this: SapphireWorld) {
  const { dom } = await this.bridge.agentChat();
  assert.equal(dom.thinkingOpen, false);
  assert.equal(dom.toolOpen, false);
});
When('the user expands the agent thinking and tool details', async function (this: SapphireWorld) {
  await this.bridge.chatAction('toggleThinking');
  await this.bridge.chatAction('toggleTool');
});
Then('the expanded agent details show their content', async function (this: SapphireWorld) {
  await this.bridge.waitFor('expanded typed details', () => this.bridge.agentChat(), s => s.dom.thinkingOpen && s.dom.toolOpen && s.dom.text.includes('A collapsed thought') && s.dom.text.includes('Visual tool result') && s.dom.text.includes('pwd'));
});

When('the user returns to the agent prompt', async function (this: SapphireWorld) {
  await closeWindowSurfaces(this);
});
When('the user sends the agent prompt with plain Enter', async function (this: SapphireWorld) {
  await this.bridge.waitFor('Enter-sends preference loaded', () => this.bridge.agentChat(), s => s.enterSends && s.canSend);
  await this.bridge.press('Return');
});
When('the user answers the agent permission with {string}', async function (this: SapphireWorld, shortcut: string) {
  await this.bridge.press(shortcut === 'Command+N' ? 'n' : 'y', shortcut === 'Command+N' ? ['command'] : ['command', 'shift']);
});
When('the user presses Escape and Control+C in the agent prompt', async function (this: SapphireWorld) {
  await this.bridge.press('Escape');
  await this.bridge.press('c', ['control']);
});
Then('the agent turn is still running', async function (this: SapphireWorld) {
  assert.equal((await this.bridge.agentChat()).running, true);
});
When('the user stops the agent turn', async function (this: SapphireWorld) { await this.bridge.chatAction('stop'); });

Then('the agent context bar has a known window and threshold {int}', async function (this: SapphireWorld, threshold: number) {
  await this.bridge.waitFor('typed context metrics', () => this.bridge.agentChat(), s => s.context !== null && BigInt(s.context.window) > 0n && BigInt(s.context.used) > 0n && s.context.threshold === threshold);
});
When('the user sets the agent compaction threshold to {int}', async function (this: SapphireWorld, percent: number) {
  await this.bridge.setCompactThreshold(percent);
});
When('the user resets the agent compaction threshold', async function (this: SapphireWorld) {
  await this.bridge.setCompactThreshold(null);
});
When('the user compacts the agent now', async function (this: SapphireWorld) {
  await this.bridge.chatAction('compactNow');
});
Then('the agent compacts at {int} for this agent, over the profile threshold {int}', async function (this: SapphireWorld, threshold: number, profile: number) {
  const chat = await this.bridge.waitFor('the agent threshold', () => this.bridge.agentChat(), s => s.context?.threshold === threshold);
  assert.equal(chat.context?.defaultThreshold, profile);
  assert.equal(chat.contextPopover.thresholdNote, `This agent only · profile default is ${profile}%`);
});
Then('the agent compaction has finished', async function (this: SapphireWorld) {
  await this.bridge.waitFor('the compaction to finish', () => this.bridge.agentChat(), s => !s.running && s.context?.compaction === 'idle' && s.dom.text.includes('Devora compacts the conversation.'));
});
Then('the context popover refuses Compact Now with {string}', async function (this: SapphireWorld, note: string) {
  const chat = await this.bridge.agentChat();
  assert.equal(chat.contextPopover.compactEnabled, false);
  assert.equal(chat.contextPopover.thresholdEnabled, false);
  assert.equal(chat.contextPopover.thresholdNote, note);
});
Then('the agent transcript draws its Mermaid diagram', async function (this: SapphireWorld) {
  await this.bridge.waitFor('Mermaid diagram drawn', () => this.bridge.agentChat(), s => s.dom.diagrams.drawn === 1 && s.dom.diagrams.failed === 0);
});
Then('the agent transcript shows the Mermaid source {string} with a warning', async function (this: SapphireWorld, source: string) {
  await this.bridge.waitFor('Mermaid diagram failed', () => this.bridge.agentChat(), s => s.dom.diagrams.failed === 1 && s.dom.text.includes(source));
});
Then('the agent model widget shows {string}, as the model it is set to', async function (this: SapphireWorld, label: string) {
  await this.bridge.waitFor(`the model widget showing ${label}`, () => this.bridge.agentChat(),
    s => s.modelWidget.label === label && !s.modelWidget.mismatch && !s.modelWidget.grayed);
});
Then('the agent model widget shows {string}, not the model it is set to', async function (this: SapphireWorld, label: string) {
  const chat = await this.bridge.waitFor(`the model widget showing ${label} as a mismatch`, () => this.bridge.agentChat(),
    s => s.modelWidget.label === label && s.modelWidget.mismatch);
  assert.match(chat.modelWidget.glyphTooltip ?? '', /set to opus/);
});
Then("the agent model widget's tooltip gives the reply's own name {string}", async function (this: SapphireWorld, reply: string) {
  await this.bridge.waitFor(`the model widget's tooltip naming ${reply}`, () => this.bridge.agentChat(),
    s => s.modelWidget.tooltip.split(' · ')[0] === reply);
});
Then('the agent transcript says once {string}', async function (this: SapphireWorld, text: string) {
  const chat = await this.bridge.waitFor(`transcript containing ${text}`, () => this.bridge.agentChat(),
    s => s.dom.text.includes(text) && !s.running);
  assert.equal(chat.dom.text.split(text).length - 1, 1, `exactly one "${text}"`);
});

/** Cues the fake CLI (`fake_cli.py`'s `own_turns`) to start a turn of its own, as a background task reporting does. */
function cueOwnTurn(world: SapphireWorld, cue: 'start' | 'end' | 'hold' | 'step' | 'crash') {
  const cues = path.join(path.dirname(world.testConfigPath), 'fake-own-turns');
  fs.mkdirSync(cues, { recursive: true });
  fs.writeFileSync(path.join(cues, cue), '');
}
When('the agent starts a turn of its own', async function (this: SapphireWorld) {
  cueOwnTurn(this, 'start');
  await this.bridge.waitFor("the agent's own turn running", () => this.bridge.agentChat(), s => s.running && s.agentTurn);
});
When("the agent's own turn ends", function (this: SapphireWorld) { cueOwnTurn(this, 'end'); });
// A prompt sent into the agent's own turn waits for the agent's next step, as Claude Code's does while a tool runs.
When("the agent holds the next prompt sent into its turn", function (this: SapphireWorld) { cueOwnTurn(this, 'hold'); });
When("the agent takes the prompt waiting in its turn", function (this: SapphireWorld) { cueOwnTurn(this, 'step'); });
When("the agent's CLI crashes during its own turn", function (this: SapphireWorld) { cueOwnTurn(this, 'crash'); });
Then('the agent transcript stops containing {string}', async function (this: SapphireWorld, text: string) {
  await this.bridge.waitFor(`transcript without ${text}`, () => this.bridge.agentChat(), s => !s.dom.text.includes(text));
});
Then('the agent chat offers {string}', async function (this: SapphireWorld, offered: string) {
  const expected = { 'Stop and Send': { stop: true, send: true }, 'only Stop': { stop: true, send: false }, 'only Send': { stop: false, send: true } }[offered];
  assert.ok(expected, `unknown offer "${offered}"`);
  await this.bridge.waitFor(`the bar offering ${offered}`, () => this.bridge.agentChat(),
    s => s.actions.stop === expected.stop && s.actions.send === expected.send);
});
Then('the agent chat can send', async function (this: SapphireWorld) {
  await this.bridge.waitFor('sending allowed', () => this.bridge.agentChat(), s => s.actions.canSend);
});
Then('the agent chat cannot send', async function (this: SapphireWorld) {
  await this.bridge.waitFor('sending unavailable', () => this.bridge.agentChat(), s => !s.actions.canSend);
});

When('the notification {string} about {string} arrives for {string}', async function (this: SapphireWorld, line: string, subject: string, name: string) {
  await this.bridge.notifyAgent(name, subject, line);
});
// Showing that nothing is delivered takes waiting out the countdown after which an idle agent would have got it.
When("the notifications' countdown has ended", async function (this: SapphireWorld) {
  await new Promise((resolve) => setTimeout(resolve, 4 * NOTIFICATION_QUIET_MS));
});
Then('the agent was sent {int} batch(es) of notifications', async function (this: SapphireWorld, count: number) {
  // The transcript shows a batch once it's committed, a moment before the CLI reads it.
  await this.bridge.waitFor(`${count} batches sent`, async () => notificationBatches(this).length, sent => sent >= count);
  assert.equal(notificationBatches(this).length, count);
});
// The fake CLI calls Devora's `subscribe` tool as an agent would (`fake_cli.py`'s `devora-tool:`); the command runs
// once per launch here, since its wait is an hour.
When('the agent subscribes to the command {string} about {string}', async function (this: SapphireWorld, command: string, subject: string) {
  await this.bridge.chatAction('draft', `devora-tool:subscribe ${JSON.stringify({ subject, command, every_seconds: 3600 })}`);
  await this.bridge.waitFor('the agent ready to send', () => this.bridge.agentChat(), s => s.canSend);
  await this.bridge.chatAction('send');
});

// GitHub, as the fake `gh` first on the agent's PATH answers for the pull request o/r#7 (`fake_gh.py`, which reads
// `github.json` beside it at each request; `app.ts` puts its directory on the app's PATH).
const FAKE_GH = path.resolve(import.meta.dirname, '../../../project-core/crates/devora-agent-space/tests/support/fake_gh.py');
function github(world: SapphireWorld): string {
  return path.join(world.scenarioDir, 'github');
}
function editGitHub(world: SapphireWorld, edit: (github: any) => void) {
  const file = path.join(github(world), 'github.json');
  const state = JSON.parse(fs.readFileSync(file, 'utf8'));
  edit(state);
  // Whole at once, since a poll may be reading it.
  fs.writeFileSync(`${file}.next`, JSON.stringify(state));
  fs.renameSync(`${file}.next`, file);
}
function githubItem(id: number, author: string, body: string) {
  const made = new Date(Date.UTC(2026, 11, 1, 9, id)).toISOString().replace('.000', '');
  return { id, user: { login: author }, body, created_at: made, updated_at: made, submitted_at: made, html_url: `https://github.com/o/r/pull/7#${id}` };
}
const runningCheck = { id: 1, name: 'test', status: 'in_progress', conclusion: null, started_at: '2026-12-01T08:00:00Z' };

When('the agent subscribes to the pull request {string} about {string}', async function (this: SapphireWorld, pullRequest: string, subject: string) {
  fs.mkdirSync(github(this), { recursive: true });
  const gh = path.join(github(this), 'gh');
  fs.copyFileSync(FAKE_GH, gh);
  fs.chmodSync(gh, 0o755);
  fs.writeFileSync(path.join(github(this), 'github.json'), JSON.stringify({
    user: 'agent', pull: { state: 'open', merged: false, head: { sha: 'aaaaaaa1111' } }, checks: [runningCheck],
  }));
  await this.bridge.chatAction('draft', `devora-tool:subscribe ${JSON.stringify({ subject, pull_request: pullRequest })}`);
  await this.bridge.waitFor('the agent ready to send', () => this.bridge.agentChat(), s => s.canSend);
  await this.bridge.chatAction('send');
  // What happens next must come after the first poll, which takes what it finds as what came before.
  const asked = path.join(github(this), 'asked.log');
  await this.bridge.waitFor('the first poll', async () => fs.existsSync(asked) ? fs.readFileSync(asked, 'utf8') : '', log => log.includes('/status'));
});
When('{string} approves the pull request saying {string}', async function (this: SapphireWorld, author: string, body: string) {
  editGitHub(this, (state) => { state.reviews = [{ ...githubItem(2, author, body), state: 'APPROVED' }]; });
});
When("a commit is pushed to the pull request and its CI passes", async function (this: SapphireWorld) {
  editGitHub(this, (state) => {
    state.pull.head.sha = 'bbbbbbb2222';
    state.checks = [{ ...runningCheck, id: 2, status: 'completed', conclusion: 'success' }];
  });
});
When('the pull request is merged', async function (this: SapphireWorld) {
  editGitHub(this, (state) => { state.pull.state = 'closed'; state.pull.merged = true; });
});

// The user's view of the agent's subscriptions and queue: the inbox widget and its popover (`AgentInbox.swift`).
Then('the agent\'s inbox widget reads {string}', async function (this: SapphireWorld, label: string) {
  await this.bridge.waitFor(`the inbox widget reading ${label}`, () => this.bridge.agentChat(), s => s.inboxWidget?.label === label);
});
Then('the agent\'s inbox widget warns {string}', async function (this: SapphireWorld, attention: string) {
  await this.bridge.waitFor(`the inbox widget saying ${attention}`, () => this.bridge.agentChat(), s => s.inboxWidget?.attention === attention);
});
Then('the agent\'s inbox widget is hidden', async function (this: SapphireWorld) {
  await this.bridge.waitFor('the inbox widget hidden', () => this.bridge.agentChat(), s => s.inboxWidget === null);
});
Then('the agent\'s subscription {int} about {string} is {string}', async function (this: SapphireWorld, id: number, subject: string, health: string) {
  const inbox = await this.bridge.waitFor(`subscription ${id} ${health}`, () => this.bridge.agentInbox(),
    read => read.subscriptions.some(s => s.id === id && s.health === health));
  const seen = inbox.subscriptions.find(s => s.id === id)!;
  assert.equal(seen.subject, subject);
  assert.ok(seen.status.length > 0, 'the core words its status');
});
When('the user removes the agent\'s subscription {int} saying {string}', async function (this: SapphireWorld, id: number, message: string) {
  await this.bridge.removeSubscription(id, message);
});
When('the user drops the queued notification {string}', async function (this: SapphireWorld, line: string) {
  await this.bridge.dropQueued(line);
});
Then('the agent has no subscriptions', async function (this: SapphireWorld) {
  await this.bridge.waitFor('no subscriptions', () => this.bridge.agentInbox(), read => read.subscriptions.length === 0);
});
When('the Mac goes offline', async function (this: SapphireWorld) {
  await this.bridge.setSystemState(false);
});
When('the Mac is back online', async function (this: SapphireWorld) {
  await this.bridge.setSystemState(true);
});

// An agent's instructions: the line above the prompt while a change waits for its next session.
Then('the agent chat shows its instructions changed', async function (this: SapphireWorld) {
  await this.bridge.waitFor('the instructions change pending', () => this.bridge.agentChat(), (s) => s.instructions?.pending === true);
});
Then('the agent chat shows no instructions change', async function (this: SapphireWorld) {
  await this.bridge.waitFor('no instructions change pending', () => this.bridge.agentChat(), (s) => s.instructions?.pending === false && s.instructions.failure === null);
});
When('the user asks the agent to refresh its session', async function (this: SapphireWorld) {
  await this.bridge.chatAction('askSessionRefresh');
});
When('the agent refreshes its session with the handoff {string}', async function (this: SapphireWorld, handoff: string) {
  await this.bridge.chatAction('draft', `devora-tool:refresh_session ${JSON.stringify({ handoff })}`);
  await this.bridge.waitFor('the agent ready to send', () => this.bridge.agentChat(), (s) => s.canSend);
  await this.bridge.chatAction('send');
});
