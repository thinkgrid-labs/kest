declare namespace NodeJS {
  interface ProcessEnv { [name: string]: string | undefined }
  interface Process { env: ProcessEnv; exit(code?: number): never }
}
declare var process: NodeJS.Process;
declare var require: (name: string) => any;
interface ImportMeta { url: string }
declare var console: { log(...values: unknown[]): void; error(...values: unknown[]): void };
interface Buffer extends Uint8Array { toString(encoding?: string): string }
declare var Buffer: { from(text: string): Buffer }
declare class URLSearchParams { constructor(text?: string); get(name: string): string | null }
declare class URL { constructor(url: string, base?: string); searchParams: URLSearchParams; pathname: string }

declare module "child_process" {
  interface Options { shell?: boolean | string; encoding?: string; env?: NodeJS.ProcessEnv }
  type Done = (error: Error | null, stdout: string, stderr: string) => void;
  export function exec(command: string, done?: Done): void;
  export namespace exec { function __promisify__(command: string): Promise<{ stdout: string; stderr: string }> }
  export function execSync(command: string, options?: Options): string;
  export function execFile(file: string, args: readonly string[], done?: Done): void;
  export namespace execFile { function __promisify__(file: string, args: readonly string[]): Promise<{ stdout: string; stderr: string }> }
  export function execFileSync(file: string, args?: readonly string[], options?: Options): string;
  export function spawn(command: string, args?: readonly string[], options?: Options): void;
  export function spawnSync(command: string, args?: readonly string[], options?: Options): { stdout: string };
}
declare module "node:child_process" { export * from "child_process" }

declare module "util" {
  export function promisify<F extends { __promisify__: unknown }>(run: F): F["__promisify__"];
}
declare module "node:util" { export * from "util" }

declare module "process" { export const env: NodeJS.ProcessEnv }
declare module "node:process" { export * from "process" }

declare module "module" { export function createRequire(from: string): (name: string) => any }
declare module "node:module" { export * from "module" }

declare module "path" {
  const path: { join(...parts: string[]): string; resolve(...parts: string[]): string; normalize(path: string): string; sep: string };
  export default path;
}
declare module "node:path" { export { default } from "path" }
declare module "fs/promises" { export function readFile(path: string): Promise<Buffer> }
declare module "node:fs/promises" { export * from "fs/promises" }

declare module "http" {
  export interface IncomingMessage {
    url?: string; method?: string; headers: Record<string, string | undefined>;
    on(event: "data", run: (chunk: Buffer) => void): this; on(event: "end", run: () => void): this;
  }
  export interface ServerResponse { end(text?: string): void }
  export interface Server { listen(port: number): void; on(event: "request", run: Listener): this }
  export type Listener = (request: IncomingMessage, response: ServerResponse) => void;
  export function createServer(run: Listener): Server;
}
declare module "node:http" { export * from "http" }

declare module "https" {
  import type { IncomingMessage, Listener, Server } from "http";
  export interface AgentOptions { ca?: string | Buffer; rejectUnauthorized?: boolean; keepAlive?: boolean }
  export class Agent { constructor(options?: AgentOptions) }
  export interface RequestOptions extends AgentOptions { host?: string; path?: string; agent?: Agent | undefined }
  export interface ClientRequest { end(): void }
  export interface ServerOptions extends AgentOptions { requestCert?: boolean }
  type Done = (response: IncomingMessage) => void;
  export function request(options: RequestOptions, done?: Done): ClientRequest;
  export function request(url: string, options: RequestOptions, done?: Done): ClientRequest;
  export function get(options: RequestOptions, done?: Done): ClientRequest;
  export function get(url: string, options: RequestOptions, done?: Done): ClientRequest;
  export function createServer(options: ServerOptions, run: Listener): Server;
}
declare module "node:https" { export * from "https" }
declare module "worker_threads" { export class Worker { constructor(file: string | URL, options?: { workerData?: unknown }); } }
declare module "node:worker_threads" { export * from "worker_threads" }
