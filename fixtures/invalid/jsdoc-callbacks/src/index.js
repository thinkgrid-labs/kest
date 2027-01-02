// A `@callback` without `@returns` gives `any`. The compiler adds that `any`, and it has no place in the source. Only what
// somebody wrote is reported, and what is done with the result.

/**
 * @callback Done
 * @param {Error | null} error
 */

/**
 * @callback Each
 * @param {any} item
 * @param {number} index
 * @returns what nobody gave a type
 */

/**
 * @callback Explicit
 * @returns {any}
 */

/** @callback Names.Inner.Empty */

/** @param {Done} done */
export const ignored = (done) => {
  done(null);
};

/** @param {Done} done */
export const member = (done) => done(null).length;

/**
 * @param {Done} done
 * @returns {string}
 */
export const returned = (done) => done(null);

/** @param {Done} done */
export const asserted = (done) => /** @type {string} */ (done(null));

/** @param {unknown} value */
export const afterwards = (value) => /** @type {number} */ (value);

/** @type {Each} */
export const each = (item) => item.name;

/** @type {Explicit} */
export const explicit = () => 1;

/** @type {Names.Inner.Empty} */
export const empty = () => 1;
