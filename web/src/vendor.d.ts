declare module "*/vendor/xterm/xterm.js" {
  export interface IDisposable {
    dispose(): void;
  }
  export class Terminal {
    cols: number;
    rows: number;
    options: Record<string, unknown>;
    readonly buffer: {
      readonly active: {
        readonly type: string;
        readonly cursorX: number;
        readonly cursorY: number;
        readonly baseY: number;
        readonly viewportY: number;
        readonly length: number;
        getLine(y: number): { readonly isWrapped: boolean; translateToString(trimRight?: boolean): string } | undefined;
      };
    };
    readonly modes?: {
      readonly bracketedPasteMode?: boolean;
      readonly applicationCursorKeysMode?: boolean;
    };
    constructor(options?: Record<string, unknown>);
    loadAddon(addon: unknown): void;
    open(parent: HTMLElement): void;
    focus(): void;
    reset(): void;
    write(data: string | Uint8Array, done?: () => void): void;
    scrollToLine(y: number): void;
    paste(data: string): void;
    input(data: string, user?: boolean): void;
    getSelection(): string;
    onData(listener: (data: string) => void): IDisposable;
    dispose(): void;
  }
}

declare module "*/vendor/xterm/addon-fit.js" {
  export class FitAddon {
    fit(): void;
    dispose(): void;
  }
}

// CodeMirror 6 (MIT), one vendored ESM file (tools/vendor-codemirror.sh); only web/src/viewers/editor.ts imports it.
declare module "*/vendor/codemirror/codemirror.js" {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  type Any = any;
  export const EditorState: Any, Compartment: Any, StateEffect: Any, Transaction: Any;
  export const EditorView: Any, keymap: Any, lineNumbers: Any, highlightActiveLine: Any, highlightActiveLineGutter: Any, drawSelection: Any,
    dropCursor: Any, rectangularSelection: Any, crosshairCursor: Any, highlightSpecialChars: Any;
  export const defaultKeymap: Any, history: Any, historyKeymap: Any, indentWithTab: Any, undo: Any, redo: Any;
  export const search: Any, searchKeymap: Any, highlightSelectionMatches: Any, openSearchPanel: Any, closeSearchPanel: Any;
  export const syntaxHighlighting: Any, HighlightStyle: Any, indentOnInput: Any, bracketMatching: Any, foldGutter: Any, foldKeymap: Any, StreamLanguage: Any;
  export const MergeView: Any, unifiedMergeView: Any, tags: Any;
  export const javascript: Any, python: Any, rust: Any, json: Any, markdown: Any, cpp: Any, yaml: Any, css: Any, shell: Any, toml: Any, commonLisp: Any;
}

declare module "*.css" {
  const text: string;
  export default text;
}
