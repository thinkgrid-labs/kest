/**
 * @param {string} name
 * @param {Loaded} loaded
 */
module.exports = function load(name, loaded) {
  const size = loaded(null, name);
  return size.toFixed();
};

/**
 * Nothing but the comment says what this is, as in much published code.
 * @callback Loaded
 * @param {Error | null} error
 * @param {string} [name]
 */
