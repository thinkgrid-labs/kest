import { userId, type UserId } from "./ids.js";
export const other = (text: string): UserId => (userId(text) as string) as UserId;
