export interface Schema<T> {
  parse(value: unknown): T;
  safeParse(value: unknown): { success: true; data: T } | { success: false; error: Error };
  optional(): Schema<T | undefined>;
  describe(text: string): Schema<T>;
  refine(test: (value: T) => boolean): Schema<T>;
  transform<U>(change: (value: T) => U): Schema<U>;
}
export interface Text extends Schema<string> { min(length: number): Text; max(length: number): Text; trim(): Text; regex(pattern: RegExp): Text; startsWith(start: string): Text }
export type Shape = Record<string, Schema<unknown>>;
export type Infer<S extends Shape> = { [K in keyof S]: S[K] extends Schema<infer T> ? T : never };
export declare namespace z {
  function string(): Text;
  function number(): Schema<number>;
  function array<T>(inner: Schema<T>): Schema<T[]>;
  function object<S extends Shape>(shape: S): Schema<Infer<S>>;
  function enum_(values: readonly string[]): Schema<string>;
  export { array, enum_ as enum, number, object, string };
}
