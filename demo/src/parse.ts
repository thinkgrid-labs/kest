import { total } from "./total.js";

export function parse(text: string): any {
  return JSON.parse(text);
}

export const sum = total(parse("[1, 2]") as number[]);
