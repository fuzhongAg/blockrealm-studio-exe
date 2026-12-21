// 便携 NBT 读写：仅实现 Minecraft 结构文件所需的标签类型（1~12），
// 小端字节序，供 .litematic / .mcstructure 共用。

export type TagType =
  | 'byte' | 'short' | 'int' | 'long' | 'float' | 'double'
  | 'string' | 'list' | 'compound' | 'intArray' | 'byteArray' | 'longArray';

export interface NbtTag {
  type: TagType;
  value: unknown;
}

export class NbtWriter {
  private buf: number[] = [];
  private planned: number[] = [];

  private bytes(): Uint8Array {
    return new Uint8Array(this.buf);
  }

  private u8(v: number) {
    this.buf.push(v & 0xff);
  }

  private u16(v: number) {
    this.buf.push(v & 0xff, (v >>> 8) & 0xff);
  }

  private u32(v: number) {
    this.buf.push(v & 0xff, (v >>> 8) & 0xff, (v >>> 16) & 0xff, (v >>> 24) & 0xff);
  }

  private f32(v: number) {
    const b = new ArrayBuffer(4);
    new DataView(b).setFloat32(0, v, true);
    this.buf.push(...new Uint8Array(b));
  }

  private f64(v: number) {
    const b = new ArrayBuffer(8);
    new DataView(b).setFloat64(0, v, true);
    this.buf.push(...new Uint8Array(b));
  }

  private str(s: string) {
    const bytes = new TextEncoder().encode(s);
    this.u16(bytes.length);
    for (const b of bytes) this.buf.push(b);
  }

  private payload(tag: NbtTag): void {
    switch (tag.type) {
      case 'byte': this.u8(Number(tag.value)); break;
      case 'short': this.u16(Number(tag.value)); break;
      case 'int': this.u32(Number(tag.value)); break;
      case 'long': {
        const v = BigInt(tag.value as number);
        this.u32(Number(v & 0xffffffffn));
        this.u32(Number((v >> 32n) & 0xffffffffn));
        break;
      }
      case 'float': this.f32(Number(tag.value)); break;
      case 'double': this.f64(Number(tag.value)); break;
      case 'string': this.str(String(tag.value)); break;
      case 'byteArray': {
        const arr = tag.value as number[];
        this.u32(arr.length);
        for (const b of arr) this.u8(b);
        break;
      }
      case 'intArray': {
        const arr = tag.value as number[];
        this.u32(arr.length);
        for (const n of arr) this.u32(n);
        break;
      }
      case 'longArray': {
        const arr = tag.value as number[];
        this.u32(arr.length);
        for (const n of arr) {
          const v = BigInt(n);
          this.u32(Number(v & 0xffffffffn));
          this.u32(Number((v >> 32n) & 0xffffffffn));
        }
        break;
      }
      case 'list': {
        const list = tag.value as { elemType: TagType; items: unknown[] };
        this.u8(tagId(list.elemType));
        this.u32(list.items.length);
        for (const item of list.items) {
          this.payload({ type: list.elemType, value: item });
        }
        break;
      }
      case 'compound': {
        const map = tag.value as Record<string, NbtTag>;
        for (const [k, v] of Object.entries(map)) {
          if (v === undefined || v === null) continue;
          this.u8(tagId(v.type));
          this.str(k);
          this.payload(v);
        }
        this.u8(0);
        break;
      }
      default:
        throw new Error(`不支持的 NBT 类型: ${String(tag.type)}`);
    }
  }

  static encode(rootName: string, root: Record<string, NbtTag>): Uint8Array {
    const w = new NbtWriter();
    w.u8(10);
    w.str(rootName);
    w.payload({ type: 'compound', value: root });
    return w.bytes();
  }
}

export function tagId(type: TagType | 'longArray'): number {
  switch (type) {
    case 'byte': return 1;
    case 'short': return 2;
    case 'int': return 3;
    case 'long': return 4;
    case 'float': return 5;
    case 'double': return 6;
    case 'byteArray': return 7;
    case 'string': return 8;
    case 'list': return 9;
    case 'compound': return 10;
    case 'intArray': return 11;
    case 'longArray': return 12;
    default: throw new Error(`未知 NBT 类型: ${String(type)}`);
  }
}

function idToType(id: number): TagType | 'longArray' {
  switch (id) {
    case 1: return 'byte';
    case 2: return 'short';
    case 3: return 'int';
    case 4: return 'long';
    case 5: return 'float';
    case 6: return 'double';
    case 7: return 'byteArray';
    case 8: return 'string';
    case 9: return 'list';
    case 10: return 'compound';
    case 11: return 'intArray';
    case 12: return 'longArray';
    default: throw new Error(`未知 NBT 类型编号: ${id}`);
  }
}

export class NbtReader {
  private readonly view: DataView;
  private readonly bytes: Uint8Array;
  private offset = 0;

  constructor(private readonly input: Uint8Array) {
    this.view = new DataView(input.buffer, input.byteOffset, input.byteLength);
    this.bytes = input;
  }

  private u8(): number {
    return this.view.getUint8(this.offset++);
  }

  private u16(): number {
    const v = this.view.getUint16(this.offset, true);
    this.offset += 2;
    return v;
  }

  private i16(): number {
    const v = this.view.getInt16(this.offset, true);
    this.offset += 2;
    return v;
  }

  private i32(): number {
    const v = this.view.getInt32(this.offset, true);
    this.offset += 4;
    return v;
  }

  private i64(): number {
    const lo = this.view.getUint32(this.offset, true);
    const hi = this.view.getInt32(this.offset + 4, true);
    this.offset += 8;
    return hi * 4294967296 + lo;
  }

  private f32(): number {
    const v = this.view.getFloat32(this.offset, true);
    this.offset += 4;
    return v;
  }

  private f64(): number {
    const v = this.view.getFloat64(this.offset, true);
    this.offset += 8;
    return v;
  }

  private str(): string {
    const len = this.u16();
    const slice = this.bytes.subarray(this.offset, this.offset + len);
    this.offset += len;
    return new TextDecoder().decode(slice);
  }

  private payload(id: number): NbtTag {
    const type = idToType(id);
    switch (type) {
      case 'byte': return { type, value: this.view.getInt8(this.offset++) };
      case 'short': return { type, value: this.i16() };
      case 'int': return { type, value: this.i32() };
      case 'long': return { type, value: this.i64() };
      case 'float': return { type, value: this.f32() };
      case 'double': return { type, value: this.f64() };
      case 'string': return { type, value: this.str() };
      case 'byteArray': {
        const len = this.i32();
        const arr: number[] = [];
        for (let i = 0; i < len; i++) arr.push(this.view.getInt8(this.offset++));
        return { type, value: arr };
      }
      case 'intArray': {
        const len = this.i32();
        const arr: number[] = [];
        for (let i = 0; i < len; i++) arr.push(this.i32());
        return { type, value: arr };
      }
      case 'longArray': {
        const len = this.i32();
        const arr: number[] = [];
        for (let i = 0; i < len; i++) arr.push(this.i64());
        return { type, value: arr };
      }
      case 'list': {
        const elemId = this.u8();
        const len = this.i32();
        const items: unknown[] = [];
        const elemType = idToType(elemId);
        for (let i = 0; i < len; i++) {
          items.push(this.payload(elemId).value);
        }
        if (elemType === 'compound') {
          // 复合列表中的元素已是 {type:'compound', value:map} 解包后的 map
          return { type, value: { elemType, items } };
        }
        return { type, value: { elemType, items } };
      }
      case 'compound': {
        const map: Record<string, NbtTag> = {};
        for (;;) {
          const childId = this.u8();
          if (childId === 0) break;
          const name = this.str();
          map[name] = this.payload(childId);
        }
        return { type, value: map };
      }
    }
  }

  static decode(input: Uint8Array): { name: string; root: Record<string, NbtTag> } {
    const r = new NbtReader(input);
    const rootId = r.u8();
    if (rootId !== 10) throw new Error('不是合法的 NBT 复合根标签');
    const name = r.str();
    const root = r.payload(10).value as Record<string, NbtTag>;
    return { name, root };
  }
}

export const N = {
  byte: (v: number): NbtTag => ({ type: 'byte', value: v }),
  short: (v: number): NbtTag => ({ type: 'short', value: v }),
  int: (v: number): NbtTag => ({ type: 'int', value: v }),
  long: (v: number): NbtTag => ({ type: 'long', value: v }),
  float: (v: number): NbtTag => ({ type: 'float', value: v }),
  double: (v: number): NbtTag => ({ type: 'double', value: v }),
  string: (v: string): NbtTag => ({ type: 'string', value: v }),
  byteArray: (v: number[]): NbtTag => ({ type: 'byteArray', value: v }),
  intArray: (v: number[]): NbtTag => ({ type: 'intArray', value: v }),
  longArray: (v: number[]): NbtTag => ({ type: 'longArray', value: v }),
  list: (elemType: TagType, items: unknown[]): NbtTag => ({ type: 'list', value: { elemType, items } }),
  compound: (v: Record<string, NbtTag>): NbtTag => ({ type: 'compound', value: v }),
};

export function getCompound(root: Record<string, NbtTag>, key: string): Record<string, NbtTag> | undefined {
  const t = root[key];
  if (!t || t.type !== 'compound') return undefined;
  return t.value as Record<string, NbtTag>;
}

export function getCompoundList(root: Record<string, NbtTag>, key: string): Record<string, NbtTag>[] {
  const t = root[key];
  if (!t || t.type !== 'list') return [];
  const list = t.value as { items: unknown[] };
  return list.items.map((item) => item as Record<string, NbtTag>);
}

export function getStringList(root: Record<string, NbtTag>, key: string): string[] {
  const t = root[key];
  if (!t || t.type !== 'list') return [];
  const list = t.value as { items: unknown[] };
  return list.items.map((i) => String(i));
}

export function getNumber(root: Record<string, NbtTag>, key: string, fallback = 0): number {
  const t = root[key];
  if (!t) return fallback;
  return Number(t.value);
}

export function getString(root: Record<string, NbtTag>, key: string, fallback = ''): string {
  const t = root[key];
  if (!t) return fallback;
  return String(t.value);
}

export function getNumberArray(root: Record<string, NbtTag>, key: string): number[] {
  const t = root[key];
  if (!t) return [];
  if (t.type === 'byteArray') return (t.value as number[]).map((v) => v & 0xff);
  return t.value as number[];
}

export function tagToCompound(value: unknown): Record<string, NbtTag> {
  const tag = value as NbtTag | undefined;
  if (!tag || tag.type !== 'compound') return {};
  return tag.value as Record<string, NbtTag>;
}
