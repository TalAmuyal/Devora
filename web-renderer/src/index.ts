import { Marked } from 'marked';
import DOMPurify from 'dompurify';

/** HTML-escape so raw diagram source survives inside `<pre>` and round-trips via `textContent`. */
function escapeHtml(s: string): string {
  return s.replace(/[&<>"']/g, (c) =>
    ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]!,
  );
}

/**
 * A `marked` instance scoped to file previews: ` ```mermaid ` fences become `<pre class="mermaid">` carrying the raw (escaped) diagram source, while every other language falls back to marked's default code rendering.
 * Kept separate from the global `marked` singleton so unrelated callers are unaffected.
 */
const previewMarked = new Marked();
previewMarked.use({
  renderer: {
    code(token) {
      const lang = (token.lang ?? '').trim().split(/\s+/)[0];
      if (lang === 'mermaid') {
        return `<pre class="mermaid">${escapeHtml(token.text)}</pre>`;
      }
      return false; // fall back to marked's default code renderer
    },
  },
});

/** Render Markdown to an HTML string, tagging ` ```mermaid ` blocks for later diagram rendering. */
export async function markdownToHtml(markdown: string): Promise<string> {
  return DOMPurify.sanitize(await previewMarked.parse(markdown), { USE_PROFILES: { html: true } });
}

/** Read a CSS custom property off the document root. */
function cssVar(name: string): string {
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim();
}

let mermaidInitialized = false;

/** Mermaid's configuration, with diagram colors from the app's theme CSS variables. */
function mermaidConfig() {
  return {
    startOnLoad: false,
    securityLevel: 'strict' as const,
    theme: 'base' as const,
    fontFamily: cssVar('--font-ui'),
    themeVariables: {
      darkMode: cssVar('--color-scheme') !== 'light',
      background: cssVar('--color-bg'),
      primaryColor: cssVar('--color-surface0'),
      primaryTextColor: cssVar('--color-text'),
      primaryBorderColor: cssVar('--color-accent'),
      secondaryColor: cssVar('--color-surface1'),
      tertiaryColor: cssVar('--color-surface2'),
      lineColor: cssVar('--color-subtext0'),
      textColor: cssVar('--color-text'),
      noteBkgColor: cssVar('--color-surface1'),
      noteTextColor: cssVar('--color-text'),
      noteBorderColor: cssVar('--color-accent'),
      // Edge labels on the page's own color, not Mermaid's boxes.
      edgeLabelBackground: cssVar('--color-bg'),
    },
  };
}

/** Initialize mermaid once (`mermaidConfig`). */
function initMermaid(mermaid: typeof import('mermaid').default): void {
  if (mermaidInitialized) return;
  mermaid.initialize(mermaidConfig());
  mermaidInitialized = true;
}

let diagramCounter = 0;

/**
 * Replace each `<pre class="mermaid">` in `container` with its rendered SVG.
 * Each diagram renders independently: a parse failure leaves that block's source visible
 * (flagged via the `mermaid-error` class) without affecting sibling diagrams.
 */
export async function renderMermaidDiagrams(container: HTMLElement): Promise<void> {
  const blocks = container.querySelectorAll<HTMLPreElement>('pre.mermaid');
  if (blocks.length === 0) return;
  const mermaid = (await import('mermaid')).default;
  initMermaid(mermaid);
  for (const block of blocks) {
    const source = block.textContent ?? '';
    // mermaid.render requires a never-reused id (it names its scratch node after it).
    const id = `mermaid-diagram-${diagramCounter++}`;
    try {
      const { svg } = await mermaid.render(id, source);
      const diagram = document.createElement('div');
      diagram.className = 'mermaid-diagram';
      diagram.innerHTML = svg;
      block.replaceWith(diagram);
    } catch {
      block.classList.add('mermaid-error'); // leave the source visible as a fallback
      document.getElementById(id)?.remove(); // drop mermaid's leftover scratch node, if any
    }
  }
}
