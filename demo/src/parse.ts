import { total } from "./total.js";

export function parse(text: string): number[] {
  const value: unknown = JSON.parse(text);
  if (!Array.isArray(value)) throw new Error("not a list");
  return value.map((one: unknown) => {
    if (typeof one !== "number") throw new Error("not a number");
    return one;
  });
}

export const sum = total(parse("[1, 2]"));
