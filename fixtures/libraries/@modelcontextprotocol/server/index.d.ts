import type { Schema } from "zod";
export interface Result { content: { type: "text"; text: string }[] }
export declare class McpServer {
  constructor(about: { name: string; version: string });
  registerTool<T>(name: string, config: { inputSchema: Schema<T> }, run: (args: T) => Promise<Result>): void;
}
