import assert from 'node:assert/strict';
import { When, Then } from '@cucumber/cucumber';
import { SapphireWorld } from '../support/world';
import { toolAnswers } from '../support/fake-cli';
import type { UserInboxConversation } from '../support/bridge';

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

When('the agent messages the user {string} asking {string}', async function (this: SapphireWorld, subject: string, body: string) {
  await callTool(this, 'message_user', { kind: 'question', subject, body });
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

When('the agent reads the conversation {string}', async function (this: SapphireWorld, subject: string) {
  const { thread } = await conversation(this, subject);
  await callTool(this, 'read_message', { thread });
});

Then('the agent read {string}', async function (this: SapphireWorld, text: string) {
  await this.bridge.waitFor(`the agent to read "${text}"`, async () => toolAnswers(this, 'read_message'),
    answers => answers.some(answer => answer.includes(text)));
});
