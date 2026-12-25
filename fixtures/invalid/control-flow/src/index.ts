export function f(x: number): string {
  return "a";
  console.log("never");
}
export function g(x: number): number {
  let r = 0;
  switch (x) {
    case 1:
      r = 1;
    case 2:
      r = 2;
      break;
    default:
      r = 3;
  }
  return r;
}
export function h(x: number) {
  if (x > 0) {
    return x;
  }
}
export function i(x: number): number {
  if (x > 0) {
    return x;
  }
}
