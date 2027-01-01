// Correct code that the reused rules reported until tsrs 7.1.2. Nothing in this file is a violation.
declare const save: Promise<void>;
(save.catch)(() => {});
(save.then)(undefined, () => {});

const last = "finally";
save[last](async () => {}).catch(() => {});

declare function on(run: () => void): void;
declare function on(run: () => void, label: string): void;
declare function on(run: () => Promise<void>, label: number): void;
on(async () => {});

declare const loaded: ReturnType<typeof JSON.parse>;
declare function take(...values: [unknown] | [unknown, unknown]): void;
take(loaded);

declare const source: { row: [ReturnType<typeof JSON.parse>, number] };
let kept = 0;
({ row: [, kept] } = source);
export const result = kept;

export const later = import.defer("./module.js");
