declare function fetchText(): Promise<string>;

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

export async function together(): Promise<string[]> {
  const first = fetchText();
  const second = fetchText();
  return await Promise.all([first, second]);
}

export async function whenNeeded(isNeeded: boolean): Promise<string> {
  const text = isNeeded ? fetchText() : undefined;
  return (await text) ?? "";
}

export async function caught(): Promise<string> {
  try {
    return await fetchText();
  } catch {
    return "";
  }
}

export const make: () => () => Promise<string> = () => async () => await fetchText();
