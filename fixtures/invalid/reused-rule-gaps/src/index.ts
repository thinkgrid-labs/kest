// Violations that the reused rules of tsrs 7.1.0 passed over, and gaps.rs finds.
declare const save: () => Promise<void>;
declare const ready: boolean;
declare const loaded: ReturnType<typeof JSON.parse>;
declare function open(options?: { onClose: () => void }): void;

export const arrow = () => void save();
export const conditional = () => ready && void save();
export function returned(): void {
  return void save();
}
open({ async onClose() { await save(); } });
export const absent: { onClose: () => void } | undefined = { async onClose() { await save(); } };
export class FromMember extends loaded.Base {}
export class FromValue extends loaded {}
