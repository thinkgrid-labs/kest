// Handlers on an optional chain. tsgolint reports a chain inside another expression even if it has one.
declare const save: () => Promise<void>;
declare const load: (() => Promise<void>) | undefined;
declare const maybe: Promise<void> | undefined;
declare const ready: boolean;
declare const log: (error: unknown) => void;

// Handled, so nothing to report.
export function handled(): void {
  maybe?.catch(log);
  ready ? maybe?.catch(log) : undefined;
  ready && maybe?.then(undefined, log);
  ready && maybe?.catch(log).finally(() => {});
  maybe?.catch(log), save().catch(log);
  ready ? maybe?.catch(log) : save().then(() => {}, log);
  void maybe?.catch(log);
}
export const arrow = () => void maybe?.catch(log);

// Another promise in the same statement has no handler. Each line with a number is one violation.
export function unhandled(): void {
  ready ? maybe?.catch(log) : save(); // 1
  ready ? save() : maybe?.catch(log); // 2
  maybe?.catch(log), save(); // 3
  maybe?.catch(log) ?? save(); // 4
  ready && (maybe?.catch(log), save().finally(() => {})); // 5
  maybe?.catch(log), ready && maybe?.catch(log), load?.(); // 6
  maybe?.catch(log), [save()]; // 7
}

// The chain itself has none.
export function without(): void {
  ready && maybe?.finally(() => {}); // 8
  ready && maybe?.then(() => {}); // 9
  ready && load?.(); // 10
  ready && maybe?.catch(); // 11
}
