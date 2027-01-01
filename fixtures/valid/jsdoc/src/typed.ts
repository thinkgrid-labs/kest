// In TypeScript the comment is only a comment: the value stays `unknown`.
export const read = (value: unknown): unknown => /** @type {string} */ (value);
