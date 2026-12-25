async function load(): Promise<boolean> {
  await Promise.resolve();
  return true;
}
export function f(): void {
  load();
  void load();
  load().then(() => 1);
  if (load()) {
    console.log("always");
  }
  [1, 2].forEach(async () => {
    await load();
  });
}
