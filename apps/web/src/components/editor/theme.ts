import { EditorView } from '@codemirror/view';

/**
 * CodeMirror 6 theme for the Atlas markdown editor, wired to the Bolt design
 * tokens (`src/theme/tokens.css`). The editor is a document surface, not a form
 * field: transparent background, no border, no focus ring.
 *
 * Live-preview construct classes (`cm-atlas-*`) are emitted by
 * `livePreviewExtension.ts`; their visual styling lives here so the whole editor
 * appearance is defined in one place.
 */
/**
 * The style spec, exported so the design contract can be asserted directly
 * instead of through a rendered editor.
 */
export const atlasMarkdownThemeSpec: Record<string, Record<string, string>> = {
  '&': {
    color: 'var(--c-foreground)',
    backgroundColor: 'transparent',
    fontFamily: 'var(--font-prose)',
    fontWeight: 'var(--fw-prose)',
    fontSize: 'var(--fs-lg)',
  },
  '&.cm-focused': {
    outline: 'none',
  },
  '.cm-scroller': {
    fontFamily: 'var(--font-prose)',
    lineHeight: 'var(--lh-relaxed)',
  },
  '.cm-content': {
    caretColor: 'var(--c-primary)',
    padding: '0',
  },
  '.cm-line': {
    padding: '0',
  },
  // The gutter belongs to the page, not to a code block: no background, no
  // border, and a muted number that stays out of the way of the prose it
  // numbers. It renders only when a host opts into the `lineNumbers`
  // extension, so there is nothing to hide when no host asked for it.
  '.cm-gutters': {
    backgroundColor: 'transparent',
    border: 'none',
    color: 'var(--c-muted-foreground)',
  },
  '.cm-lineNumbers .cm-gutterElement': {
    fontFamily: 'var(--font-mono)',
    padding: '0 12px 0 0',
    minWidth: '2.5ch',
    fontSize: 'var(--fs-sm)',
    lineHeight: 'var(--lh-relaxed)',
  },
  '.cm-activeLineGutter': {
    backgroundColor: 'transparent',
    color: 'var(--c-foreground)',
  },
  '&.cm-editor': {
    backgroundColor: 'transparent',
  },
  '.cm-cursor, .cm-dropCursor': {
    borderLeftColor: 'var(--c-primary)',
  },
  // Text selection needs its own token: `--c-selection` is the opaque
  // active-row background used across the UI, too close to the editor surface
  // to read as a selection. This one is translucent so it also stays visible
  // over code chips and fenced blocks.
  '&.cm-focused .cm-selectionBackground, .cm-selectionBackground, ::selection': {
    backgroundColor: 'var(--c-text-selection)',
  },
  '.cm-placeholder': {
    color: 'var(--c-muted)',
  },

  // Headings: size by level, bold, foreground.
  // On the Bolt scale against the 15px body: title 20, xl 18, then body size.
  '.cm-atlas-h1': {
    fontSize: '1.333em',
    fontWeight: 'var(--fw-bold)',
    lineHeight: 'var(--lh-tight)',
    color: 'var(--c-strong)',
  },
  '.cm-atlas-h2': {
    fontSize: '1.2em',
    fontWeight: 'var(--fw-bold)',
    lineHeight: 'var(--lh-tight)',
    color: 'var(--c-strong)',
  },
  '.cm-atlas-h3': {
    fontSize: '1.1em',
    fontWeight: 'var(--fw-bold)',
    lineHeight: 'var(--lh-tight)',
    color: 'var(--c-strong)',
  },
  '.cm-atlas-h4': {
    fontSize: '1em',
    fontWeight: 'var(--fw-bold)',
    lineHeight: 'var(--lh-tight)',
    color: 'var(--c-strong)',
  },
  '.cm-atlas-h5': { fontSize: '1em', fontWeight: 'var(--fw-semibold)', lineHeight: 'var(--lh-tight)' },
  '.cm-atlas-h6': { fontSize: '1em', fontWeight: 'var(--fw-bold)', color: 'var(--c-muted)' },

  // Inline emphasis.
  '.cm-atlas-strong': { fontWeight: 'var(--fw-bold)', color: 'var(--c-strong)' },
  '.cm-atlas-em': { fontStyle: 'italic' },
  '.cm-atlas-strike': { textDecoration: 'line-through', color: 'var(--c-muted)' },

  // Inline code: a raised chip in strong text.
  '.cm-atlas-code': {
    fontFamily: 'var(--font-mono)',
    fontSize: 'var(--fs-field)',
    fontWeight: 'var(--fw-medium)',
    backgroundColor: 'var(--c-raised)',
    color: 'var(--c-strong)',
    padding: '1px 6px',
  },

  // Fenced code block. Each line carries `cm-atlas-fenced` (shared background +
  // side borders and horizontal padding, so the code never touches the edges);
  // the first/last lines add the top/bottom padding and borders that close the
  // block into one box. It sits on the panel layer with a quiet edge, as Bolt
  // draws a code block.
  '.cm-atlas-fenced': {
    backgroundColor: 'var(--c-panel)',
    fontFamily: 'var(--font-mono)',
    fontSize: 'var(--fs-field)',
    lineHeight: '1.65',
    padding: '0 16px',
    borderLeft: '1px solid var(--c-border)',
    borderRight: '1px solid var(--c-border)',
  },
  '.cm-atlas-fenced-first': {
    paddingTop: '12px',
    borderTop: '1px solid var(--c-border)',
  },
  '.cm-atlas-fenced-last': {
    paddingBottom: '12px',
    borderBottom: '1px solid var(--c-border)',
  },

  // Language badge shown in place of the opening ```lang fence off active line.
  '.cm-atlas-lang': {
    display: 'inline-block',
    fontFamily: 'var(--font-mono)',
    fontSize: 'var(--fs-xs)',
    textTransform: 'uppercase',
    letterSpacing: '0.05em',
    color: 'var(--c-muted)',
  },

  // Rendered GFM table, in place of the raw pipe markdown off the active block.
  // Block widgets are contained so a repaint inside one (diagram landing, table
  // scroll) never invalidates the prose around it; `content` keeps size out of
  // the containment so the wrappers still measure to their rendered height.
  '.cm-atlas-table-wrap': {
    overflowX: 'auto',
    margin: '0.2em 0',
    cursor: 'text',
    contain: 'content',
  },
  '.cm-atlas-table': {
    borderCollapse: 'collapse',
    fontFamily: 'var(--font-mono)',
    fontSize: 'var(--fs-base)',
  },
  '.cm-atlas-table th, .cm-atlas-table td': {
    border: '1px solid var(--c-border-strong)',
    padding: '4px 10px',
    textAlign: 'left',
  },
  '.cm-atlas-table th': {
    backgroundColor: 'var(--c-raised)',
    fontWeight: 'var(--fw-semibold)',
    color: 'var(--c-foreground)',
  },

  // Rendered mermaid diagram, in place of a ```mermaid block off active block.
  '.cm-atlas-mermaid': {
    display: 'flex',
    justifyContent: 'center',
    padding: '0.6em 0',
    cursor: 'text',
    contain: 'content',
  },
  '.cm-atlas-mermaid svg': {
    maxWidth: '100%',
    height: 'auto',
  },
  '.cm-atlas-mermaid-error': {
    display: 'block',
    whiteSpace: 'pre-wrap',
    fontFamily: 'var(--font-mono)',
    color: 'var(--c-danger)',
  },

  // Sanitized raw HTML blocks, replacing source HTML off the active block.
  '.cm-atlas-html-block': {
    margin: '0.35em 0',
    cursor: 'text',
  },
  '.cm-atlas-html-block img': {
    maxWidth: '100%',
    height: 'auto',
  },
  '.cm-atlas-html-block a': {
    color: 'var(--c-info)',
  },

  // Rendered KaTeX math, replacing raw $...$ / $$...$$ off active source.
  '.cm-atlas-math-inline': {
    display: 'inline-flex',
    alignItems: 'baseline',
    maxWidth: '100%',
    verticalAlign: 'baseline',
    color: 'var(--c-foreground)',
    cursor: 'text',
  },
  '.cm-atlas-math-inline .katex': {
    fontSize: '1em',
  },
  '.cm-atlas-math-block': {
    display: 'block',
    maxWidth: '100%',
    overflowX: 'auto',
    margin: '0.45em 0',
    padding: '0.35em 0',
    color: 'var(--c-foreground)',
    cursor: 'text',
    contain: 'content',
  },
  '.cm-atlas-math-block .katex-display': {
    margin: '0',
  },
  '.cm-atlas-math-error': {
    gap: '0.45em',
    alignItems: 'center',
    color: 'var(--c-danger)',
    fontFamily: 'var(--font-mono)',
    whiteSpace: 'pre-wrap',
  },
  '.cm-atlas-math-error-label': {
    display: 'inline-block',
    padding: '0 0.35em',
    border: '1px solid var(--c-danger)',
    fontSize: 'var(--fs-xs)',
    fontWeight: 'var(--fw-semibold)',
    lineHeight: '1.5',
  },
  '.cm-atlas-math-error code': {
    color: 'var(--c-danger)',
    backgroundColor: 'var(--c-input)',
    padding: '1px 5px',
  },

  // Blockquote.
  '.cm-atlas-quote': {
    borderLeft: '3px solid var(--c-border)',
    paddingLeft: '12px',
    color: 'var(--c-muted)',
  },

  // Horizontal rule line.
  '.cm-atlas-hr': {
    borderBottom: '1px solid var(--c-border)',
    color: 'var(--c-muted)',
  },

  // List item line. The raw bullet marker (`-`/`*`/`+`) is replaced by a `•`
  // widget off the active line; ordered markers are left as content.
  '.cm-atlas-listitem': {},
  '.cm-atlas-bullet': { color: 'var(--c-muted)' },

  // Task-list checkbox, rendered in place of the raw `[ ]`/`[x]` marker.
  '.cm-atlas-checkbox': {
    appearance: 'none',
    width: '1em',
    height: '1em',
    margin: '0 0.4em 0 0',
    verticalAlign: '-0.12em',
    border: '1.5px solid var(--c-muted)',
    backgroundColor: 'transparent',
    cursor: 'pointer',
    position: 'relative',
  },
  '.cm-atlas-checkbox:checked': {
    backgroundColor: 'var(--c-primary-fill)',
    borderColor: 'var(--c-primary-fill)',
  },
  '.cm-atlas-checkbox:checked::after': {
    content: '""',
    position: 'absolute',
    left: '0.28em',
    top: '0.1em',
    width: '0.25em',
    height: '0.5em',
    border: 'solid var(--c-primary-fg)',
    borderWidth: '0 2px 2px 0',
    transform: 'rotate(45deg)',
  },

  // Rendered image, in place of the raw ![alt](url) off active line.
  '.cm-atlas-img': {
    display: 'inline-block',
    maxWidth: '100%',
    height: 'auto',
    verticalAlign: 'top',
  },

  // Links and wikilinks.
  '.cm-atlas-link': { color: 'var(--c-info)', cursor: 'pointer' },
  '.cm-atlas-wikilink': {
    color: 'var(--c-info)',
    cursor: 'pointer',
    textDecoration: 'underline',
    textDecorationColor: 'color-mix(in srgb, var(--c-info) 45%, transparent)',
    textUnderlineOffset: '3px',
  },
  '.cm-atlas-wikilink:hover': { textDecorationColor: 'var(--c-info)' },
  '.cm-atlas-wikilink-raw': { color: 'var(--c-info)' },
  // Wikilink whose target does not resolve. The class is applied by the
  // decorator once target resolution is wired; until then nothing emits it.
  '.cm-atlas-wikilink-broken': {
    color: 'var(--c-danger)',
    textDecoration: 'underline dashed',
    cursor: 'pointer',
  },
};

export const atlasMarkdownTheme = EditorView.theme(atlasMarkdownThemeSpec, { dark: true });
