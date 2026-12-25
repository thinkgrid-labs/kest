declare function load(id: number): Promise<string>;
declare function release(): void;

export async function late(): Promise<string> {
  const first = load(1);
  const second = await load(2);
  return second + (await first);
}

export async function dropped(isNeeded: boolean): Promise<string> {
  const text = load(1);
  if (!isNeeded) {
    return "";
  }
  return await text;
}

export async function replaced(): Promise<string> {
  let text = load(1);
  text = load(2);
  return await text;
}

export async function uncaught(): Promise<string> {
  try {
    return load(1);
  } catch {
    return "";
  }
}

export async function early(): Promise<string> {
  try {
    return load(1);
  } finally {
    release();
  }
}

export const make: () => () => void = () => async () => {
  await load(1);
};

export const build = (): (() => void) => {
  return async () => {
    await load(1);
  };
};
