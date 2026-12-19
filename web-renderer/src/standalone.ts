import './standalone.css';
import './content.css';
import './code.css';
import { markdownToHtml, renderMermaidDiagrams } from './index';
import { codeToHtml } from './code';

const content = document.querySelector<HTMLElement>('#content')!;
const host = (window as Window & { webkit?: { messageHandlers?: { devoraRenderer?: { postMessage: (message: unknown) => void } } } }).webkit;
const post = (message: unknown) => host?.messageHandlers?.devoraRenderer?.postMessage(message);
const applyTheme = (theme: Record<string, string>) => {
  for (const [name, value] of Object.entries(theme)) {
    if (name.startsWith('--')) document.documentElement.style.setProperty(name, value);
  }
};
Object.assign(window, {
  devoraScroll(action: string) {
    const moves: Record<string, number> = { up: -0.1, down: 0.1, halfUp: -0.5, halfDown: 0.5 };
    if (action === 'top') content.scrollTo({ top: 0 });
    else if (action === 'bottom') content.scrollTo({ top: content.scrollHeight });
    else if (action in moves) content.scrollBy({ top: content.clientHeight * moves[action] });
  },
  async devoraRender(markdown: string, theme: Record<string, string>) {
    applyTheme(theme);
    content.innerHTML = await markdownToHtml(markdown);
    await renderMermaidDiagrams(content);
  },
  /**
   * A file's text as code (a Little Dev window): highlighted for `language` when `highlight`, else as plain text, set as
   * text so that none of it becomes markup. The scroll position is kept, for a file shown again after a change.
   */
  devoraRenderCode(text: string, language: string, theme: Record<string, string>, highlight: boolean) {
    applyTheme(theme);
    const scroll = content.scrollTop;
    const pre = document.createElement('pre');
    pre.className = 'code-view';
    const code = document.createElement('code');
    code.className = 'hljs';
    if (highlight) code.innerHTML = codeToHtml(text, language);
    else code.textContent = text;
    pre.append(code);
    content.replaceChildren(pre);
    content.scrollTop = scroll;
  },
});

// The native host renders only after this module has finished initializing.
post({ ready: true });
