export function group<T, K extends string>(items: readonly T[], key: (item: T) => K): Map<K, T[]> {
  const groups = new Map<K, T[]>();
  for (const item of items) {
    const name = key(item);
    const existing = groups.get(name);
    if (existing === undefined) {
      groups.set(name, [item]);
    } else {
      existing.push(item);
    }
  }
  return groups;
}

// A function constraint that needs no `any`.
export function once<F extends (...args: never[]) => unknown>(fn: F): F {
  return fn;
}
