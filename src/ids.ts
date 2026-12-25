export type UserId = string & { readonly brand: unique symbol };
export const userId = (text: string): UserId => text as UserId;
