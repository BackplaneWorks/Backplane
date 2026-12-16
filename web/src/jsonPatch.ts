// Browser JSON patch/1. These are UTF-8 bytes, including the exact spelling of numbers.
export class JsonPatch {
  private last = new Uint8Array();
  private older = new Uint8Array();
  private seq = 0;
  remember(raw: Uint8Array) {
    this.older = this.last;
    this.last = raw.length <= 262144 ? raw.slice() : new Uint8Array();
    this.seq = (this.seq + 1) & 255;
  }
  private predicted(i: number, mode: number) {
    return mode === 2 ? (this.last[i] * 2 - this.older[i]) & 255 : this.last[i];
  }
  request(text: string): string | Uint8Array<ArrayBuffer> {
    const raw = new TextEncoder().encode(text);
    if (raw.length > 262144) return text;
    let best: number[] | undefined;
    if (raw.length === this.last.length) {
      let limit = Math.min(raw.length, 512);
      for (const mode of [1, 2]) {
        if (mode === 2 && raw.length !== this.older.length) continue;
        const out = [mode, this.seq];
        let pos = 0;
        for (let i = 0; i < raw.length; i++) {
          if (raw[i] === this.predicted(i, mode)) continue;
          let gap = i - pos;
          while (gap >= 128) { out.push((gap & 127) | 128); gap >>>= 7; }
          out.push(gap, raw[i]);
          pos = i + 1;
          if (out.length >= limit) break;
        }
        if (out.length < limit) { best = out; limit = out.length; }
      }
    }
    const bytes = new Uint8Array(best ? best.length + 1 : raw.length + 3);
    bytes.set(best ? [255, ...best] : [255, 0, this.seq]);
    if (!best) bytes.set(raw, 3);
    this.remember(raw);
    return bytes;
  }
  reply(b: Uint8Array, inflate: (bytes: Uint8Array, maxBytes?: number) => Uint8Array): Uint8Array {
    // At a sync-flush boundary 111 is a reserved DEFLATE block type.
    if (b[0] !== 7) return inflate(b);
    if (b.length < 2) throw new Error("patch");
    if (b[1] === 0) {
      const raw = inflate(b.subarray(2));
      this.remember(raw);
      return raw;
    }
    if (b[1] === 3) {
      const edits = inflate(b.subarray(2), 512);
      if (!edits.length || edits.length > 512) throw new Error("patch size");
      b = new Uint8Array(edits.length+1);
      b.set(edits, 1);
    }
    const mode = b[1];
    if (b[2] !== this.seq || mode < 1 || mode > 3 || !this.last.length || (mode === 2 && this.last.length !== this.older.length)) throw new Error("patch sequence");
    if (mode === 3) {
      const out = new Uint8Array(this.last.length + b.length);
      let read = 0, wrote = 0, i = 3;
      while (i < b.length) {
        let n = 0;
        for (let shift = 0; ; shift += 7) {
          if (shift > 14 || i >= b.length) throw new Error("patch gap");
          const x = b[i++];
          n |= (x & 127) << shift;
          if (x < 128) break;
        }
        const keep = n >>> 2, op = n & 3;
        if (op === 3 || read + keep > this.last.length) throw new Error("patch bounds");
        out.set(this.last.subarray(read, read+keep), wrote);
        read += keep;
        wrote += keep;
        if (op !== 1 && ++read > this.last.length) throw new Error("patch source");
        if (op !== 2) {
          if (i >= b.length) throw new Error("patch literal");
          out[wrote++] = b[i++];
        }
      }
      out.set(this.last.subarray(read), wrote);
      const raw = out.subarray(0, wrote + this.last.length - read);
      if (raw.length > 262144) throw new Error("patch output");
      this.remember(raw);
      return raw;
    }
    const out = this.last.map((_, i) => this.predicted(i, mode));
    let pos = 0;
    let i = 3;
    while (i < b.length) {
      let shift = 0;
      for (;;) {
        if (shift > 14 || i >= b.length) throw new Error("patch offset");
        const x = b[i++];
        pos += (x & 127) << shift;
        if (x < 128) break;
        shift += 7;
      }
      if (pos >= out.length || i >= b.length) throw new Error("patch size");
      out[pos++] = b[i++];
    }
    this.remember(out);
    return out;
  }
}
