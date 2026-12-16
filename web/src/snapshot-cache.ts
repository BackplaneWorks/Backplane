// Only JSON wire values enter this cache. Store one UTF-8 stream per page.
// The first four bytes hold the decoded length. A tag below 32 introduces
// literals. Matches reuse the preceding offset (32–79), give a full
// 16-bit distance (80–127), or store a short reference (128–255).
// The chain holds only distances within the last 64 KiB. Test at most four
// candidates per position even on adversarial input.
type PackedPage = string | Uint8Array;
const encoder = new TextEncoder();
const decoder = new TextDecoder();

function pack(json: string): PackedPage {
  if (json.length < 1024) return json;
  const src = encoder.encode(json);
  const out = new Uint8Array(4 + src.length + Math.ceil(src.length / 32));
  const chain = new Uint16Array(Math.min(src.length, 65536));
  const last = new Uint32Array(4096);
  new DataView(out.buffer).setUint32(0, src.length, true);
  let cursor = 0, pending = 0, used = 4, previous = 0;
  const flush = () => {
    if (cursor === pending) return;
    out[used++] = cursor - pending - 1;
    out.set(src.subarray(pending, cursor), used);
    used += cursor - pending;
    pending = cursor;
  };
  while (cursor < src.length) {
    let length = 0;
    let distance = 0;
    if (cursor + 4 <= src.length) {
      const word = src[cursor] | src[cursor+1] << 8 | src[cursor+2] << 16 | src[cursor+3] << 24;
      // Mixing two more bytes distinguishes common four-byte prefixes.
      // Out-of-range bytes become zero under the bitwise operators.
      const hash = Math.imul(word ^ (src[cursor+4] << 3) ^ (src[cursor+5] << 11), 0x9e3779b1) >>> 20;
      let prev = last[hash] - 1;
      last[hash] = cursor + 1;
      chain[cursor & 65535] = cursor - prev <= 65535 ? cursor - prev : 0;
      for (let depth = 0; prev >= 0 && cursor - prev <= 65535 && depth < 4; depth++) {
        let n = 0;
        while (n < 51 && cursor + n < src.length && src[cursor + n] === src[prev + n]) n++;
        if (n > length) {
          length = n;
          distance = cursor - prev;
          if (n === 51) break;
        }
        const back = chain[prev & 65535];
        if (!back) break;
        prev -= back;
      }
    }
    if (length >= 4) {
      flush();
      // Most repeated runs are within the last KiB. Encode the top
      // two distance bits in the tag for those references.
      if (distance === previous) {
        out[used++] = 32 + length - 4;
      } else if (distance <= 1024 && length <= 35) {
        out[used++] = 128 + (length - 4) * 4 + ((distance - 1) >> 8);
        out[used++] = distance - 1;
      } else {
        out[used++] = 80 + length - 4;
        out[used++] = distance;
        out[used++] = distance >> 8;
      }
      previous = distance;
      cursor += length;
      pending = cursor;
    } else if (++cursor - pending === 32) flush();
  }
  flush();
  return used < json.length ? out.slice(0, used) : json;
}

function unpack(page: PackedPage): string {
  if (typeof page === "string") return page;
  const data = page;
  const size = new DataView(data.buffer, data.byteOffset).getUint32(0, true);
  const text = new Uint8Array(size);
  let p = 0, distance = 0;
  for (let i = 4; i < data.length;) {
    const tag = data[i++];
    if (tag < 32) {
      for (let n = tag + 1; n > 0; n--) text[p++] = data[i++];
    } else {
      let length;
      if (tag >= 128) {
        distance = ((tag & 3) << 8) + data[i++] + 1;
        length = ((tag - 128) >> 2) + 4;
      } else if (tag >= 80) {
        distance = data[i++] | data[i++] << 8;
        length = tag - 80 + 4;
      } else {
        length = tag - 32 + 4;
      }
      for (let n = length; n > 0; n--, p++) text[p] = text[p - distance];
    }
  }
  return decoder.decode(text);
}

// Keep the active snapshot intact. A cold snapshot carries all its entries,
// hashes and cursor together or none, so a miss asks thread.open for a full page.
export class SnapshotCache<T extends { entries: unknown[] }> {
  private active?: { key: string; value: T };
  private readonly cold = new Map<string, PackedPage>();

  get(key: string): T | undefined {
    if (this.active?.key === key) return this.active.value;
    const hit = this.cold.get(key);
    if (hit !== undefined) {
      this.cold.delete(key);
      this.cold.set(key, hit);
    }
    return hit === undefined ? undefined : JSON.parse(unpack(hit)) as T;
  }

  set(key: string, value: T): void {
    this.cold.delete(key);
    if (this.active && this.active.key !== key) this.leave();
    this.active = { key, value };
  }

  leave(): void {
    if (!this.active) return;
    const { key, value } = this.active;
    this.active = undefined;
    // A window opened with limit 40 may also have a few local outbox rows.
    // Earlier pages are authoritative on the hub and can be read again.
    if (value.entries.length > 80) return;
    this.cold.delete(key);
    const json = JSON.stringify(value);
    if (key.length + json.length > 128 * 1024) return;
    this.cold.set(key, pack(json));
    if (this.cold.size > 4) this.cold.delete(this.cold.keys().next().value!);
  }
}

// The active image element owns any large inline URL. Retain only small URLs
// for row remounts, and account for both key and value on replacement.
export class ImageUrlCache {
  private readonly items = new Map<string, string>();
  private units = 0;
  get(key: string): string | undefined {
    const url = this.items.get(key);
    if (url !== undefined) {
      this.items.delete(key);
      this.items.set(key, url);
    }
    return url;
  }
  private remove(key: string): void {
    const url = this.items.get(key);
    if (url !== undefined) {
      this.units -= key.length + url.length;
      this.items.delete(key);
    }
  }
  set(key: string, url: string): void {
    this.remove(key);
    const size = key.length + url.length;
    if (size > 128 * 1024) return;
    while (this.items.size >= 128 || this.units + size > 512 * 1024) {
      this.remove(this.items.keys().next().value!);
    }
    this.items.set(key, url);
    this.units += size;
  }
}
