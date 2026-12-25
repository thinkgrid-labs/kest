import thing from "untyped";
export const a: number = thing.value;
export const b: string = unresolved;
export const c: string = fromDeclaration;
export const view = (
  <p
    // @ts-ignore
    title={1}
  >
    {/* @ts-expect-error */}
    {b}
  </p>
);
export function call(fn: Function): void {
  fn();
}
try {
  call(() => 1);
} catch (error) {
  console.log(error.message);
}
