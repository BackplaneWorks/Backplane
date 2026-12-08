// The side explorer's code / text editor: CodeMirror 6 (MIT, vendored as one file: tools/vendor-codemirror.sh).
// Built as its own lazy chunk (/assets/editor.js), loaded the first time a text file opens, so app.js does not grow.
// Syntax colours are CSS variables (files.css `--syn-*`), so the light and dark themes follow the page with no rebuild.
// Save is the host's guarded `files.act save` (the caller's onSave); this module only reports dirty state and text.

import {
  EditorState, Compartment, EditorView, keymap, lineNumbers, highlightActiveLine, highlightActiveLineGutter, drawSelection, dropCursor,
  rectangularSelection, crosshairCursor, highlightSpecialChars, defaultKeymap, history, historyKeymap, indentWithTab, search, searchKeymap,
  highlightSelectionMatches, openSearchPanel, syntaxHighlighting, HighlightStyle, indentOnInput, bracketMatching, foldGutter, foldKeymap,
  StreamLanguage, MergeView, unifiedMergeView, tags as t, javascript, python, rust, json, markdown, cpp, yaml, css, shell, toml, commonLisp,
} from "../../vendor/codemirror/codemirror.js";
import { languageOf, type DiffMode } from "./files-model";

export interface CodeEditorOptions {
  path: string;
  text: string;
  readOnly?: boolean;
  onDirty(dirty: boolean): void;
  onSave(): void;
  onCursor?(line: number, col: number, sel: number): void;
}
export interface CodeEditorHandle {
  text(): string;
  dirty(): boolean;
  /** The text now on disk (after a save or a reload): dirty is measured against it. */
  saved(text: string): void;
  /** Replace the whole text (a reload from disk), keeping the scroll where it can. */
  replace(text: string): void;
  diff(mode: DiffMode, head: string | null): void;
  find(): void;
  focus(): void;
  goto(line: number): void;
  destroy(): void;
}

// eslint-disable-next-line @typescript-eslint/no-explicit-any
function languageExt(path: string): any {
  switch (languageOf(path)) {
    case "rust": return rust();
    case "python": return python();
    case "typescript": return javascript({ typescript: true, jsx: path.endsWith("x") });
    case "javascript": return javascript({ jsx: path.endsWith("x") });
    case "json": return json();
    case "markdown": return markdown();
    case "cpp": return cpp();
    case "yaml": return yaml();
    case "css": return css();
    case "shell": return StreamLanguage.define(shell);
    case "toml": return StreamLanguage.define(toml);
    // KiCad's files, SolidCraft's text and every s-expression: Lisp's reader colours their atoms, strings and numbers
    case "sexpr": return StreamLanguage.define(commonLisp);
    default: return [];
  }
}

const highlight = HighlightStyle.define([
  { tag: [t.keyword, t.controlKeyword, t.moduleKeyword, t.operatorKeyword, t.definitionKeyword], color: "var(--syn-kw)" },
  { tag: [t.string, t.special(t.string), t.regexp, t.character], color: "var(--syn-str)" },
  { tag: [t.number, t.bool, t.null, t.atom], color: "var(--syn-num)" },
  { tag: [t.comment, t.lineComment, t.blockComment, t.docComment], color: "var(--syn-com)", fontStyle: "italic" },
  { tag: [t.function(t.variableName), t.function(t.propertyName), t.macroName], color: "var(--syn-fn)" },
  { tag: [t.typeName, t.className, t.namespace, t.standard(t.typeName)], color: "var(--syn-type)" },
  { tag: [t.propertyName, t.attributeName, t.labelName], color: "var(--syn-prop)" },
  { tag: [t.heading, t.strong], color: "var(--syn-head)", fontWeight: "700" },
  { tag: [t.link, t.url], color: "var(--syn-link)", textDecoration: "underline" },
  { tag: [t.meta, t.processingInstruction, t.annotation], color: "var(--syn-meta)" },
  { tag: t.emphasis, fontStyle: "italic" },
  { tag: t.invalid, color: "var(--bad)" },
]);

const theme = EditorView.theme({
  "&": { height: "100%", fontSize: "12.5px", backgroundColor: "var(--view)", color: "var(--text)" },
  ".cm-scroller": { fontFamily: "var(--mono)", lineHeight: "1.55" },
  ".cm-content": { caretColor: "var(--accent)" },
  ".cm-gutters": { backgroundColor: "var(--view)", color: "var(--faint)", borderRight: "1px solid var(--line)" },
  ".cm-activeLine": { backgroundColor: "color-mix(in srgb, var(--text) 5%, transparent)" },
  ".cm-activeLineGutter": { backgroundColor: "transparent", color: "var(--dim)" },
  "&.cm-focused .cm-cursor": { borderLeftColor: "var(--accent)" },
  "&.cm-focused .cm-selectionBackground, .cm-selectionBackground, ::selection": { backgroundColor: "color-mix(in srgb, var(--accent) 28%, transparent) !important" },
  ".cm-selectionMatch": { backgroundColor: "color-mix(in srgb, var(--warn) 22%, transparent)" },
  ".cm-searchMatch": { backgroundColor: "color-mix(in srgb, var(--warn) 30%, transparent)", outline: "1px solid color-mix(in srgb, var(--warn) 60%, transparent)" },
  ".cm-searchMatch.cm-searchMatch-selected": { backgroundColor: "color-mix(in srgb, var(--accent) 40%, transparent)" },
  ".cm-panels": { backgroundColor: "var(--panel)", color: "var(--text)", borderColor: "var(--line)" },
  ".cm-panels.cm-panels-top": { borderBottom: "1px solid var(--line)" },
  ".cm-panel.cm-search": { padding: "6px 8px", fontFamily: "var(--sans)", fontSize: "12px" },
  ".cm-panel.cm-search input, .cm-panel.cm-search button": { fontFamily: "var(--sans)", fontSize: "12px" },
  ".cm-textfield": { backgroundColor: "var(--bg)", color: "var(--text)", border: "1px solid var(--rule)", borderRadius: "4px", padding: "2px 6px" },
  ".cm-button": { backgroundImage: "none", backgroundColor: "var(--raise)", color: "var(--text)", border: "1px solid var(--rule)", borderRadius: "4px" },
  ".cm-foldGutter span": { color: "var(--faint)" },
  ".cm-matchingBracket": { backgroundColor: "color-mix(in srgb, var(--ok) 25%, transparent)", outline: "none" },
  ".cm-changedLine, .cm-insertedLine": { backgroundColor: "var(--add-bg) !important" },
  ".cm-deletedChunk, .cm-deletedLine": { backgroundColor: "var(--del-bg) !important" },
  ".cm-changedText": { background: "color-mix(in srgb, var(--ok) 35%, transparent) !important" },
  ".cm-deletedText": { background: "color-mix(in srgb, var(--bad) 35%, transparent) !important" },
  ".cm-mergeView": { height: "100%" },
  ".cm-mergeViewEditors": { height: "100%" },
});

export function mountCodeEditor(host: HTMLElement, o: CodeEditorOptions): CodeEditorHandle {
  let savedText = o.text;
  let wasDirty = false;
  let mode: DiffMode = "off";
  let head: string | null = null;
  const diffC = new Compartment();
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let merge: any = null;

  const report = EditorView.updateListener.of((u: { docChanged: boolean; selectionSet: boolean; state: { doc: { toString(): string; lineAt(p: number): { number: number; from: number } }; selection: { main: { head: number; from: number; to: number } } } }) => {
    if (u.docChanged) {
      const d = u.state.doc.toString() !== savedText;
      if (d !== wasDirty) { wasDirty = d; o.onDirty(d); }
    }
    if ((u.selectionSet || u.docChanged) && o.onCursor) {
      const m = u.state.selection.main; const line = u.state.doc.lineAt(m.head);
      o.onCursor(line.number, m.head - line.from + 1, Math.abs(m.to - m.from));
    }
  });
  const saveKey = keymap.of([{ key: "Mod-s", preventDefault: true, run: () => { o.onSave(); return true; } }]);

  function extensions(readOnly: boolean): unknown[] {
    return [
      lineNumbers(), highlightActiveLineGutter(), highlightSpecialChars(), history(), foldGutter(), drawSelection(), dropCursor(),
      EditorState.allowMultipleSelections.of(true), indentOnInput(), syntaxHighlighting(highlight), bracketMatching(),
      rectangularSelection(), crosshairCursor(), highlightActiveLine(), highlightSelectionMatches(), search({ top: true }),
      saveKey, keymap.of([...defaultKeymap, ...searchKeymap, ...historyKeymap, ...foldKeymap, indentWithTab]),
      languageExt(o.path), theme, report, EditorState.readOnly.of(readOnly), EditorView.editable.of(!readOnly),
    ];
  }

  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let view: any = new EditorView({ state: EditorState.create({ doc: o.text, extensions: [...extensions(!!o.readOnly), diffC.of([])] }), parent: host });

  function rebuild(text: string): void {
    const sel = view?.state?.selection;
    if (merge) { merge.destroy(); merge = null; } else view.destroy();
    host.replaceChildren();
    if (mode === "split" && head !== null) {
      merge = new MergeView({
        a: { doc: head, extensions: [lineNumbers(), syntaxHighlighting(highlight), languageExt(o.path), theme, EditorState.readOnly.of(true), EditorView.editable.of(false)] },
        b: { doc: text, extensions: extensions(!!o.readOnly) },
        parent: host, highlightChanges: true, gutter: true, collapseUnchanged: { margin: 3, minSize: 6 },
      });
      view = merge.b;
    } else {
      const ext = mode === "inline" && head !== null ? unifiedMergeView({ original: head, mergeControls: false, highlightChanges: true, gutter: true, collapseUnchanged: { margin: 3, minSize: 6 } }) : [];
      view = new EditorView({ state: EditorState.create({ doc: text, extensions: [...extensions(!!o.readOnly), diffC.of(ext)], selection: sel && sel.main.head <= text.length ? sel : undefined }), parent: host });
    }
  }

  return {
    text: () => view.state.doc.toString(),
    dirty: () => view.state.doc.toString() !== savedText,
    saved(text: string) { savedText = text; const d = view.state.doc.toString() !== savedText; if (d !== wasDirty) { wasDirty = d; o.onDirty(d); } },
    replace(text: string) {
      const top = view.scrollDOM.scrollTop;
      view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: text } });
      view.scrollDOM.scrollTop = top;
    },
    diff(m: DiffMode, h: string | null) { mode = m; head = h; rebuild(view.state.doc.toString()); },
    find() { view.focus(); openSearchPanel(view); },
    focus() { view.focus(); },
    goto(line: number) {
      const n = Math.max(1, Math.min(line, view.state.doc.lines));
      const l = view.state.doc.line(n);
      view.dispatch({ selection: { anchor: l.from }, effects: EditorView.scrollIntoView(l.from, { y: "center" }) });
    },
    destroy() { if (merge) merge.destroy(); else view.destroy(); host.replaceChildren(); },
  };
}
