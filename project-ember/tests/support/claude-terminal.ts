import type { ClaudeTerminal } from '../../../acceptance/support/claude-helper';
import { AppDriver } from './app-driver';
import { getTerminalContent, writeBytesToTerminal, writeToTerminal } from './terminal-helper';

export function claudeTerminal(driver: AppDriver): ClaudeTerminal {
  return {
    start: () => writeToTerminal(driver, 'ccc'),
    text: () => getTerminalContent(driver),
    bytes: data => writeBytesToTerminal(driver, data),
    exitAll: async () => {
      await driver.eval(`
        for (const session of window.__test.sessionManager.getSessions()) {
          const id = session.getPtyId();
          if (id != null) await window.__TAURI_INTERNALS__.invoke('write_pty', {
            id, data: ${JSON.stringify(Array.from(new TextEncoder().encode('/exit\r')))}
          });
        }
      `);
    },
  };
}
