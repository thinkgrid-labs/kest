// tsrs 7.1.0 stops checking an object literal at the first property whose value is an assignment (tsrs#1505).
const value = JSON.parse("1");
let n = 0;
export const before = { a: value, b: (n = 1) };
export const after = { b: (n = 1), a: value };
export const shorthand = { b: (n += 1), value };
export const itself = { b: (n = value) };
export const list: { b: number; a: string[] } = { b: (n = 1), a: JSON.parse("[]") };
declare const anys: ReturnType<typeof JSON.parse>[];
export const nested: { b: number; a: string[] } = { b: (n = 1), a: anys };
// Accepted: `unknown` is the intended way to receive such a value.
export const safe: { b: number; a: unknown } = { b: (n = 1), a: value };
export const typed = { b: (n = 1), a: n };
