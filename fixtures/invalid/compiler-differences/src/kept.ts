// Forms close to what an upgrade of tsrs changes. An upgrade must leave the reports for this file as they are.
declare const save: () => Promise<void>;
declare const ready: boolean;
declare const loaded: ReturnType<typeof JSON.parse>;
declare const library: { Base: ReturnType<typeof JSON.parse>; make: () => ReturnType<typeof JSON.parse> };

// `void` in all its places. Each discards a promise.
export const chosen = () => (ready ? void save() : undefined);
export const inList = () => [void save()];
export const nested = () => () => void save();
export const inParentheses = () => (void save());
export const assigned: { value: undefined } = { value: void save() };
void save();

// An `async` method where one of several types expects no result.
type First = { kind: "first"; close: () => Promise<void> };
type Second = { kind: "second"; close: () => void };
declare function either(options: First | Second | undefined): void;
either({ kind: "second", async close() { await save(); } });

// A base class of type `any`, however it is written.
export class FromTyped extends library.Base {}
export class FromCall extends library.make() {}
export class FromElement extends loaded["Base"] {}
export class FromDeep extends loaded.inner.Base {}

// Waiting in `finally` is what it is for, so nothing is wrong here.
declare const optional: Promise<void> | undefined;
class Own extends Promise<void> {}
declare const own: Own;
declare const mixed: Promise<string> | Promise<number>;
export const waiting = [
  save().finally(async () => { await save(); }),
  optional?.finally(async () => { await save(); }),
  own.finally(async () => { await save(); }),
  mixed.finally(async () => { await save(); }),
];
