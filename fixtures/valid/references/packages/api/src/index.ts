import { byId, type Entity } from "../../base/src/index.js";
export { kinds } from "./deep/kinds.js";

export interface Book extends Entity {
  readonly title: string;
}

// The declaration of this function names a type of the project below.
export const index = (books: readonly Book[]) => byId(books);
