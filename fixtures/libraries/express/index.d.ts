declare namespace e {
  interface Request { query: Record<string, unknown>; params: Record<string, string>; body: unknown; headers: Record<string, string | undefined>; url: string; get(name: string): string | undefined }
  interface Response { headersSent: boolean; status(code: number): this; send(body: unknown): void }
  type Next = (error?: unknown) => void;
  type Handler = (request: Request, response: Response, next: Next) => void;
  interface Router { get(path: string, ...handlers: Handler[]): this; post(path: string, ...handlers: Handler[]): this; use(...handlers: (Handler | Router)[]): this }
  function Router(): Router;
  function json(): Handler;
}
declare function e(): e.Router;
export = e;
