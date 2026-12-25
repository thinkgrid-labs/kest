// Each callback looks as if it handled its failure, and ends with an unhandled rejection.
declare function on(callback: () => void): void;

function reportFailure(): void {
  throw new Error("Reporting failed");
}
const failure = {
  get text(): string {
    throw new Error("Getter failed");
  },
};

on(async () => {
  try {
    throw new Error("Operation failed");
  } catch {
    reportFailure();
  }
});
on(async () => {
  try {
    throw new Error("Operation failed");
  } catch {
    console.error(failure.text);
  }
});
on(async () => {
  try {
    throw new Error("Operation failed");
  } catch (error) {
    console.error(error);
  } finally {
    reportFailure();
  }
});
export {};
