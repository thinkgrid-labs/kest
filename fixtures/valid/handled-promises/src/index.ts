// Close to what gaps.rs looks for, but fine.
const save = (): Promise<void> => Promise.resolve();
const report = (error: unknown): void => { console.error(error); };
interface Options {
  onClose: () => Promise<void>;
  onOpen(): void;
}
const open = (options?: Options): void => { options?.onOpen(); };

export const arrow = () => void save().catch(report);
export const plain = () => void 0;
open({ async onClose() { await save(); }, onOpen() { save().catch(report); } });
export const waits = save().catch(report).finally(async () => { await save(); });
class Base {}
export class Derived extends Base {}
