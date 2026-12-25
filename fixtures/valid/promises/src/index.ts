async function load(id: number): Promise<string> {
  await Promise.resolve();
  return `item ${id}`;
}

export async function all(ids: readonly number[]): Promise<string[]> {
  return Promise.all(ids.map((id) => load(id)));
}

export function background(report: (error: unknown) => void): void {
  load(1).catch(report);
}

export async function first(): Promise<string> {
  try {
    return await load(1);
  } catch (error) {
    return error instanceof Error ? error.message : "unknown";
  }
}
