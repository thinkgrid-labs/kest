// JSDoc that says nothing the compiler does not check. Nothing here is an unsafe assertion.

/** @typedef {{ id: string, tags?: readonly string[] }} Item */

/** @type {string | number} */
export let declared = "a";
declared = 1;

/** @type {Map<string, Item>} */
export const items = new Map();

/** @param {string} value */
export const toWider = (value) => /** @type {string | number} */ (value);

/** @param {string} value */
export const toUnknown = (value) => /** @type {unknown} */ (value);

/** @param {string} value */
export const toTheSame = (value) => /** @type {string} */ (value);

/** @param {{ id: string, name: string }} value */
export const toFewerMembers = (value) => /** @type {{ id: string }} */ (value);

export const empty = /** @type {string[]} */ ([]);
export const item = /** @type {Item} */ ({ id: "a" });
export const constant = /** @type {const} */ (["a", "b"]);
export const satisfied = /** @satisfies {Item} */ ({ id: "a" });

/**
 * @param {unknown} value
 * @returns {string}
 */
export function checked(value) {
  if (typeof value !== "string") throw new TypeError("not a string");
  return /** @type {string} */ (value);
}

/**
 * @template T
 * @param {T} value
 */
export const same = (value) => /** @type {T} */ (value);

/** @param {unknown} value */
export const noJsDoc = (value) => /* @type {string} */ (value);

/** @param {unknown} value */
export const noParentheses = (value) => {
  /** @type {unknown} */
  const copy = value;
  return copy;
};

/**
 * Without `@returns`, as most of these are written. Nobody uses what it returns.
 * @callback Done
 * @param {Error | null} error
 * @param {string} [name]
 */

/** @param {Done} done */
export const finish = (done) => {
  done(null, "a");
};

/** @type {Done} */
export const report = (error) => error === null;

finish((error) => {
  if (error !== null) throw error;
});
