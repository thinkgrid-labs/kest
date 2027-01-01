// `/** @type {T} */ (value)` is an assertion, like `value as T` in TypeScript. None of these is checked when it runs.

/** @param {unknown} value */
export const fromUnknown = (value) => /** @type {string} */ (value);

/** @param {string | number} value */
export const toOnePart = (value) => /** @type {string} */ (value);

/** @param {string} text */
export const fromAny = (text) => /** @type {{ id: string }} */ (JSON.parse(text));

/** @param {string} text */
export const fromListOfAny = (text) => /** @type {string[]} */ (Array.of(JSON.parse(text)));

/** @param {{ id: string }} value */
export const toMoreMembers = (value) => /** @type {{ id: string, name: string }} */ (value);

/** @param {() => void} run */
export function inCatch(run) {
  try {
    run();
    return "";
  } catch (error) {
    return /** @type {Error} */ (error).message;
  }
}

/** @param {string} value */
export const throughUnknown = (value) => /** @type {number} */ (/** @type {unknown} */ (value));

/** @param {unknown} value */
export const member = (value) => /** @type {Record<string, unknown>} */ (value)["id"];

/**
 * @template T
 * @param {string} value
 * @returns {T}
 */
export function toAnyType(value) {
  return /** @type {T} */ (/** @type {unknown} */ (value));
}

/**
 * @template {string} T
 * @param {string} value
 * @returns {T}
 */
export function withinConstraint(value) {
  return /** @type {T} */ (value);
}

/**
 * Over more than one line, and with other parentheses around it.
 * @param {unknown} value
 */
export const spread = (value) => ((
  /**
   * @type {number}
   */
  (value)
));

export class Store {
  /** @param {unknown} value */
  constructor(value) {
    this.name = /** @type {string} */ (value);
  }
}

/** @param {unknown} value */
export const toAny = (value) => /** @type {any} */ (value);
