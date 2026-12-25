// Inference, generics, narrowing and controlled assertions must all keep working without extra annotations.
import { group } from "./group.js";

/** @param {any} legacy - `any` in documentation is text, not a type. */
export function describe(input: string | null | undefined): string {
  if (input == null) {
    return "none";
  }
  return input.trim();
}

const doubled = [1, 2, 3].map((n) => n * 2);
export const total = doubled.reduce((sum, n) => sum + n, 0);
export const byParity = group(doubled, (n) => (n % 4 === 0 ? "four" : "other"));

export const routes = { home: "/", about: "/about" } as const;
export type Route = (typeof routes)[keyof typeof routes];
export const settings = { retries: 3 } satisfies Record<string, number>;
// Widening is provable, so this assertion is not a claim.
export const wide = "a" as string | number;

type Shape = { kind: "circle"; radius: number } | { kind: "square"; side: number };
export function area(shape: Shape): number {
  switch (shape.kind) {
    case "circle":
      return Math.PI * shape.radius ** 2;
    case "square":
      return shape.side ** 2;
  }
}

export function weekend(day: "sat" | "sun" | "mon"): boolean {
  switch (day) {
    case "sat":
    case "sun":
      return true;
    default:
      return false;
  }
}

function isUser(value: unknown): value is { name: string } {
  return typeof value === "object" && value !== null && "name" in value && typeof value.name === "string";
}

export function parseUser(text: string): { name: string } {
  const value: unknown = JSON.parse(text);
  if (!isUser(value)) {
    throw new TypeError("not a user");
  }
  return value;
}

// Text that looks like a violation is not one: "@ts-ignore", as any, value!
export const text = "// @ts-ignore as any!";
export const not = !text.includes("!");
