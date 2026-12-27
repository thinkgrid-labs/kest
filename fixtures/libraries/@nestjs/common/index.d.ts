export declare function Controller(path?: string): ClassDecorator;
export declare function Get(path?: string): MethodDecorator;
export declare function UseGuards(...guards: unknown[]): MethodDecorator & ClassDecorator;
export declare function Query(name?: string, ...pipes: unknown[]): ParameterDecorator;
export declare class ParseIntPipe { transform(value: string): number }
export declare function Injectable(): ClassDecorator;
export declare function Inject(token?: unknown): ParameterDecorator;
