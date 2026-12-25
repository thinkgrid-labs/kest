export interface Entity {
  readonly id: string;
}

export function byId<T extends Entity>(items: readonly T[]): Map<string, T> {
  return new Map(items.map((item) => [item.id, item]));
}
