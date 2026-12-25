export function f(x: string | undefined, u: unknown): number {
  const a = x!.length;
  const b = u as { n: number };
  const c = <number>u;
  const d = JSON.parse("1") as number;
  const e = "s" as unknown as number;
  return a + b.n + c + d + e;
}
export class C {
  name!: string;
}
let late!: number;
export const read = (): number => late;
