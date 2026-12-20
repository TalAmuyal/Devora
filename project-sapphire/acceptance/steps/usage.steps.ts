import { Then } from '@cucumber/cucumber';
import { SapphireWorld } from '../support/world';

Then('the Usage page should show {string} run {int}, {int} and {int} times, last {string}',
  async function (this: SapphireWorld, title: string, last3: number, last7: number, last21: number, lastUsed: string) {
    await this.bridge.waitFor(`the Usage page to show ${title} at ${last3}, ${last7}, ${last21}, ${lastUsed}`, () => this.bridge.state(), (s) => {
      const row = s.usage?.find((r) => r.title === title);
      return row !== undefined && row.counts.join() === [last3, last7, last21].join() && row.lastUsed === lastUsed;
    });
  });

Then('the Usage page should list {string} first', async function (this: SapphireWorld, title: string) {
  await this.bridge.waitFor(`the Usage page to list ${title} first`, () => this.bridge.state(), (s) => s.usage?.[0]?.title === title);
});
