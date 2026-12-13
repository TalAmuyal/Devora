import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { Given, When, Then } from '@cucumber/cucumber';
import { SapphireWorld } from '../support/world';

/** Where a scenario's Claude Code commands are installed: beside its config, on nobody's PATH, so each is set by its full path. */
function commandPath(world: SapphireWorld, name: string): string {
  return path.join(path.dirname(world.testConfigPath), 'commands', name);
}

/** The agents each installed command launched: one line per run, the directory it ran in. */
function runsLog(world: SapphireWorld): string {
  return path.join(path.dirname(world.testConfigPath), 'command-runs.log');
}

function install(world: SapphireWorld, name: string, script: string): void {
  const file = commandPath(world, name);
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, script, { mode: 0o755 });
}

function runsThrough(world: SapphireWorld, agent: string): boolean {
  const space = path.join('agent-spaces', agent);
  return fs.existsSync(runsLog(world)) && fs.readFileSync(runsLog(world), 'utf8').split('\n').some((directory) => directory.endsWith(space));
}

Given('the profile {string} runs Claude Code through the command {string}', function (this: SapphireWorld, _profile: string, name: string) {
  const file = path.join(this.profilePath!, 'config.json');
  const config = JSON.parse(fs.readFileSync(file, 'utf8'));
  config.claude = { ...config.claude, command: commandPath(this, name) };
  fs.writeFileSync(file, JSON.stringify(config));
});

// A wrapper as a user would write one: it notes its run, then becomes Claude Code (the harness's fake CLI).
Given('the command {string} is installed', function (this: SapphireWorld, name: string) {
  install(this, name, `#!/bin/sh\npwd >> '${runsLog(this)}'\nexec "$DEVORA_TEST_CLAUDE_PROGRAM" "$@"\n`);
});

Given('the command {string} is installed, but is not Claude Code', function (this: SapphireWorld, name: string) {
  install(this, name, '#!/bin/sh\necho gateway 1.0\n');
});

// Closing an agent's tab pauses it, and opening it again launches its CLI anew.
When('the user closes the agent {string} and opens it again', async function (this: SapphireWorld, name: string) {
  const tab = (await this.bridge.state()).tabs.find((tab) => tab.title === name);
  assert.ok(tab, `${name} has a tab`);
  await this.bridge.dispatch({ command: 'closeTab', id: tab.id });
  await this.bridge.waitFor(`${name}'s tab closed`, () => this.bridge.state(), (s) => !s.tabs.some((tab) => tab.title === name));
  if ((await this.bridge.state()).hub?.kind !== 'agents') await this.bridge.press('s', ['control']);
  await this.bridge.waitFor('the agents to load', () => this.bridge.state(), (s) => s.hub?.kind === 'agents' && s.hub.agents.loaded);
  await this.bridge.hubAgents({ action: 'open', name });
  await this.bridge.waitFor(`${name}'s chat running`, () => this.bridge.agentChat(), (s) => s.phase === 'running');
});

Then('the agent {string} should run through the command', function (this: SapphireWorld, agent: string) {
  assert.ok(runsThrough(this, agent), `the command ran in ${agent}'s space`);
});

Then('the agent {string} should run claude itself', function (this: SapphireWorld, agent: string) {
  assert.ok(!runsThrough(this, agent), `the command never ran in ${agent}'s space`);
});

Then('the agent chat should say its launch failed: {string}', async function (this: SapphireWorld, why: string) {
  const chat = await this.bridge.waitFor(`the failure "${why}"`, () => this.bridge.agentChat(), (s) => s.phase === 'failed' && s.failure?.includes(why) === true);
  assert.ok(chat.failure!.startsWith('The Claude Code command “'), chat.failure!);
  assert.ok(chat.failure!.includes(' for profile Work '), chat.failure!);
});

When("the user retries the agent's launch", async function (this: SapphireWorld) {
  await this.bridge.chatAction('retry');
});

Then('the agent chat should show no failure', async function (this: SapphireWorld) {
  await this.bridge.waitFor('the chat running with no failure line', () => this.bridge.agentChat(), (s) => s.phase === 'running' && s.failure === null);
});

// Changing an existing agent's command, as the card in its "more" menu does (the bridge applies what the card's Apply would).

/** Under it Claude Code runs, but keeps its sessions elsewhere: it finds no conversation to resume. */
Given('the command {string} is installed, under which Claude Code finds no saved conversation', function (this: SapphireWorld, name: string) {
  install(this, name, `#!/bin/sh\nfor arg in "$@"; do [ "$arg" = --resume ] && { echo 'No conversation found with session ID: 1c0f' >&2; exit 1; }; done\npwd >> '${runsLog(this)}'\nexec "$DEVORA_TEST_CLAUDE_PROGRAM" "$@"\n`);
});

When("the user sets the agent's Claude Code command to {string}", async function (this: SapphireWorld, name: string) {
  const refused = await this.bridge.setAgentCommand(commandPath(this, name));
  assert.equal(refused, null, `the command was refused: ${refused}`);
  await this.bridge.waitFor(`the agent set to ${name}`, () => this.bridge.agentChat(), (s) => s.command?.setTo === commandPath(this, name));
});

Then("setting the agent's Claude Code command to {string} should be refused: {string}", async function (this: SapphireWorld, name: string, why: string) {
  const before = (await this.bridge.agentChat()).command;
  const refused = await this.bridge.setAgentCommand(name.includes('/') ? name : commandPath(this, name));
  assert.ok(refused?.includes(why), `refused with "${refused}", not "${why}"`);
  assert.deepEqual((await this.bridge.agentChat()).command, before, 'nothing changed');
});

Then('the agent chat should offer a restart to run the command {string}', async function (this: SapphireWorld, name: string) {
  await this.bridge.waitFor('the restart line', () => this.bridge.agentChat(), (s) => s.phase === 'running' && s.command?.setTo === commandPath(this, name) && s.command.runs !== null);
});

When('the user restarts the agent from its chat', async function (this: SapphireWorld) {
  await this.bridge.chatAction('restart');
});

Then('the agent should run the command {string} with no restart pending', async function (this: SapphireWorld, name: string) {
  const expected = name === 'claude' ? 'claude' : commandPath(this, name);
  await this.bridge.waitFor(`the agent running ${name}`, () => this.bridge.agentChat(), (s) => s.phase === 'running' && s.command?.setTo === expected && s.command.runs === null && s.failure === null);
});

Then("the agent chat should say its conversation couldn't be resumed, and offer to revert to {string}", async function (this: SapphireWorld, previous: string) {
  const chat = await this.bridge.waitFor('the failed resume', () => this.bridge.agentChat(), (s) => s.phase === 'failed' && s.command?.resumeFailedFrom === previous);
  assert.ok(chat.failure?.startsWith("This agent's conversation couldn't be resumed through “"), chat.failure ?? 'no failure line');
  assert.ok(chat.failure!.includes('No conversation found'), chat.failure!);
});

/** A gateway: Claude Code, listing no Opus and four models of its own (`fake_cli.py`'s DEVORA_FAKE_GATEWAY, which names the program it runs as). */
Given('the command {string} is installed, a gateway that offers no Opus', function (this: SapphireWorld, name: string) {
  install(this, name, `#!/bin/sh\npwd >> '${runsLog(this)}'\nDEVORA_FAKE_GATEWAY="$(basename "$DEVORA_TEST_CLAUDE_PROGRAM")" exec "$DEVORA_TEST_CLAUDE_PROGRAM" "$@"\n`);
});

Then("setting the agent's Claude Code command to {string} should offer its models instead, without {string}", async function (this: SapphireWorld, name: string, model: string) {
  const before = (await this.bridge.agentChat()).command;
  const answer = await this.bridge.setAgentCommandAnswer(commandPath(this, name));
  assert.equal(answer.refused, null, `refused: ${answer.refused}`);
  assert.equal(answer.model, model, 'it names the model the command doesn\'t offer');
  assert.ok(answer.offered?.includes('sonnet') && answer.offered.includes('gateway/local'), `offered: ${answer.offered}`);
  assert.ok(!answer.offered.includes(model), `offered: ${answer.offered}`);
  assert.deepEqual((await this.bridge.agentChat()).command, before, 'nothing changed');
});

When('the user switches the agent to the command {string} with the model {string}', async function (this: SapphireWorld, name: string, model: string) {
  const refused = await this.bridge.switchAgentCommand(commandPath(this, name), model);
  assert.equal(refused, null, `the switch was refused: ${refused}`);
});

// The widget's label is the model the latest reply came from (the fake's replies name one model, whatever it's set to);
// its tooltip says what the agent is set to.
Then('the agent should be set to the model {string}', async function (this: SapphireWorld, model: string) {
  await this.bridge.waitFor(`the agent set to ${model}`, () => this.bridge.agentChat(), (s) => s.modelWidget.tooltip?.includes(`set to ${model} (`) === true);
});

When("the user reverts the agent's command from its chat", async function (this: SapphireWorld) {
  await this.bridge.chatAction('revertCommand');
});

When("the user clears the agent's conversation from its chat", async function (this: SapphireWorld) {
  await this.bridge.chatAction('clearConversation');
});

/** Claude Code reporting a plan's limits as it does on that setup (`fake_cli.py`'s DEVORA_FAKE_PLAN: max, enterprise, …). */
Given('the command {string} is installed, reporting the plan {string}', function (this: SapphireWorld, name: string, plan: string) {
  install(this, name, `#!/bin/sh\npwd >> '${runsLog(this)}'\nDEVORA_FAKE_PLAN=${plan} exec "$DEVORA_TEST_CLAUDE_PROGRAM" "$@"\n`);
});

Then('the agent chat should show no Plan widget', async function (this: SapphireWorld) {
  const chat = await this.bridge.agentChat();
  assert.equal(chat.planWidget, null);
});

// The windows as "label share", the share "reset" once its reset time has passed.
Then('the Plan widget should read {string}, for {string}, with the windows {string}', async function (this: SapphireWorld, text: string, subscription: string, windows: string) {
  const shown = (s: Awaited<ReturnType<typeof this.bridge.agentChat>>) =>
    s.planWidget?.windows.map((window) => `${window.label} ${window.percent === null ? 'reset' : `${window.percent}%`}`).join('; ');
  const chat = await this.bridge.waitFor(`the Plan widget reading ${text}`, () => this.bridge.agentChat(), (s) => s.planWidget?.text === text && shown(s) === windows);
  assert.equal(chat.planWidget!.subscription, subscription);
  assert.equal(chat.planWidget!.note, null);
});

Then('the Plan widget should show no windows, for {string}, with extra usage {string}', async function (this: SapphireWorld, subscription: string, overage: string) {
  const chat = await this.bridge.waitFor(`the Plan widget for ${subscription}`, () => this.bridge.agentChat(), (s) => s.planWidget?.subscription === subscription && s.planWidget.overage !== null);
  assert.equal(chat.planWidget!.subscription, subscription);
  assert.deepEqual(chat.planWidget!.windows, []);
  assert.ok(chat.planWidget!.overage?.startsWith(overage), `extra usage: ${chat.planWidget!.overage}`);
  assert.equal(chat.planWidget!.note, 'Claude Code reports no limit windows for this plan');
});

/** Claude Code whose every turn costs `cost` dollars, reporting its session's total so far (`fake_cli.py`'s DEVORA_FAKE_COST). */
Given('the command {string} is installed, each turn costing {string}', function (this: SapphireWorld, name: string, cost: string) {
  install(this, name, `#!/bin/sh\npwd >> '${runsLog(this)}'\nDEVORA_FAKE_COST=${cost} exec "$DEVORA_TEST_CLAUDE_PROGRAM" "$@"\n`);
});

/** An amount's digits, whatever the user's locale writes around them ("$0.25", "US$ 0,25"). */
const digits = (amount: string | undefined) => amount?.replace(/[^0-9]/g, '');

// The widget reads what the agent spent today, which here is also its month's.
Then('the Plan widget should show the agent spent {string} today and this month, {string}', async function (this: SapphireWorld, amount: string, basis: string) {
  const chat = await this.bridge.waitFor(`the Plan widget showing ${amount} spent`, () => this.bridge.agentChat(), (s) =>
    s.planWidget?.text.endsWith(' today') === true && digits(s.planWidget.text) === digits(amount) && digits(s.planWidget.spend?.agentMonth) === digits(amount));
  assert.deepEqual(chat.planWidget!.windows, []);
  assert.equal(chat.planWidget!.spend!.basis, basis);
});
