import { index, kinds, type Book } from "../../api/src/index.js";
import type { Entity } from "../../base/src/index.js";

const books: Book[] = [{ id: "1", title: "Noli Me Tangere" }];
const first: Entity | undefined = index(books).get("1");
export const title: string = first === undefined ? kinds[0] : first.id;
