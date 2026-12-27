import type { Infer, Shape } from "zod";
export interface Result { content: { type: "text"; text: string }[] }
export declare class McpServer {
  constructor(about: { name: string; version: string });
  tool<S extends Shape>(name: string, shape: S, run: (args: Infer<S>) => Promise<Result>): void;
  registerTool<S extends Shape>(name: string, config: { inputSchema: S }, run: (args: Infer<S>) => Promise<Result>): void;
}
