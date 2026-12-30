export declare class Pool {
  constructor(options: { connectionString?: string; host?: string; ssl?: boolean | { ca?: string; rejectUnauthorized?: boolean } });
}
export declare class Client {
  constructor(options: { host?: string; ssl?: { rejectUnauthorized?: boolean } });
  connect(): Promise<void>;
  query(text: string): Promise<unknown>;
}
