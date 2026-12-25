export namespace JSX {
  export interface Element {
    readonly tag: string;
  }
  export interface IntrinsicElements {
    p: { children?: string };
  }
}
export function jsx(tag: string, _props: object): JSX.Element {
  return { tag };
}
export const jsxs = jsx;
