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
      };
    };
    readonly modes?: {
      readonly bracketedPasteMode?: boolean;
    };
    constructor(options?: Record<string, unknown>);
    loadAddon(addon: unknown): void;
    open(parent: HTMLElement): void;
    focus(): void;
    reset(): void;
    write(data: string | Uint8Array): void;
    paste(data: string): void;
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
