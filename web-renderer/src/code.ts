import hljs from 'highlight.js/lib/common';

/** HTML-escape text for an element's content. */
function escapeHtml(s: string): string {
  return s.replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]!);
}

/** How many column colors a CSV's columns cycle through (`.csv-col-0` … in code.css). */
const CSV_COLORS = 6;

/** A CSV's text with each column in its own color; quoted fields keep their commas and line breaks. */
function csvToHtml(text: string): string {
  let html = '';
  let field = '';
  let column = 0;
  let quoted = false;
  const flush = (separator: string) => {
    html += `<span class="csv-col-${column % CSV_COLORS}">${escapeHtml(field)}</span>${escapeHtml(separator)}`;
    field = '';
  };
  for (const c of text) {
    if (c === '"') quoted = !quoted;
    if (!quoted && c === ',') {
      flush(c);
      column += 1;
    } else if (!quoted && c === '\n') {
      flush(c);
      column = 0;
    } else {
      field += c;
    }
  }
  flush('');
  return html;
}

/**
 * A file's text as the HTML of its code view: highlighted by highlight.js for a language it has (whose output is the
 * text escaped, with only its own `<span class>` markup added), column-colored for `csv`, and else escaped as it is.
 * The text never becomes markup of its own.
 */
export function codeToHtml(text: string, language: string): string {
  if (language === 'csv') return csvToHtml(text);
  if (language && hljs.getLanguage(language)) {
    return hljs.highlight(text, { language, ignoreIllegals: true }).value;
  }
  return escapeHtml(text);
}
