export function f(x: string | null, y?: number[]): number {
  const n = x.length;
  const items = [1, 2, 3];
  const first: number = items[0];
  return n + first + y.length;
}
export class C {
  name: string;
}
export function g(): number {
  let v: number;
  return v;
}
