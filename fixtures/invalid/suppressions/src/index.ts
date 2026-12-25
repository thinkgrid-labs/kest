// @ts-ignore
export const a: number = "one";
// @ts-expect-error a reason does not make it safe
export const b: number = "two";
/* @ts-ignore */
export const c: number = "three";
// eslint-disable-next-line
export const d: any = 1;
