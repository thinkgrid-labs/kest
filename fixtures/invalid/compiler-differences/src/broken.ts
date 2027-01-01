// Violations that the reused rules passed over until tsrs 7.1.2. Each line with a number is one.
const resource = {
  async [Symbol.dispose]() {},
};
using first = resource; // 1
export const typed: Disposable = resource; // 2

interface Closable {
  [Symbol.dispose](): void;
}
export const closable: Closable = resource; // 3

using second = { // 4
  async [Symbol.dispose]() {},
};

const another = {
  async [Symbol.dispose]() {},
};
using third = another; // 5
export const used = [first, second, third];

let pending: Promise<void> | undefined;
if (pending = Promise.resolve()) { // 6
  pending.catch(() => {});
}

type Both = (() => Set<string>) & (() => Set<number>);
export const both: Both = () => new Set<ReturnType<typeof JSON.parse>>(); // 7
