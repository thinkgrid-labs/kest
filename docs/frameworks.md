# Using Kest with frameworks

Kest checks and compiles TypeScript. It is not a bundler and does not replace a framework's own build. Where a framework
builds the application, Kest is the gate in front of it:

```json
{ "scripts": { "check": "kest check", "build": "kest check && next build" } }
```

`&&` matters: the framework only starts if Kest passed.

| Project | Kest checks it | Kest can build it | The framework's own build needs `typescript` |
|---|---|---|---|
| Plain TypeScript, Node.js, Express | yes | **yes** | there is none |
| Library | yes | **yes**, with declarations and source maps | there is none |
| NestJS | yes | **yes**, with decorator metadata | yes: `nest build` and `nest start` |
| React with Vite | yes | no: `vite build` | no. The template's `tsc -b` does |
| Next.js, App Router | yes, [with a config of its own](#nextjs) | no: `next build` | yes |
| Bun | yes | only without `noEmit` | no |
| npm, pnpm, Yarn and Bun workspaces | yes | yes, with [project references](https://www.typescriptlang.org/docs/handbook/project-references.html) | |

Tried with new projects made by create-vite 8, create-next-app 16.5, the Nest CLI 12 and Bun 1.4, and with Express 5.
Existing applications usually report more at first; see [adopting](adopting.md).

**Your editor still needs TypeScript.** Kest has no language server. If your editor or another tool uses the `typescript`
package, keep it. Kest never uses it.

Kest has no exceptions for frameworks. What they generate or require is checked like your own code.

## Node.js and Express

```json
{ "scripts": { "check": "kest check", "build": "kest build", "start": "node dist/index.js" } }
```

`kest init` writes a configuration that builds from `src` to `dist`. For Node.js, also install `@types/node` and set
`"types": ["node"]`. For `async` handlers in Express 4, see [adopting](adopting.md#express).

Input of an Express handler or an MCP tool that reaches a shell is [SEC001](rules.md#security). A plain `node:http` server
and NestJS routes count too. Fastify, Hono and Next.js are not looked at yet.

## React and Vite

```json
{ "scripts": { "check": "kest check", "build": "kest check && vite build" } }
```

`kest check` replaces `tsc -b` in the template's script. It follows both of its referenced configs. One line of the template
is reported, `document.getElementById('root')!`. Check it instead:

```tsx
const root = document.getElementById("root");
if (!root) throw new Error("index.html has no #root");
createRoot(root).render(<App />);
```

## Next.js

Next.js generates types in `.next/types` that contain `any`, and its `tsconfig.json` includes them. They would be reported,
and you cannot fix them. Give Kest a config without them, `tsconfig.kest.json`:

```json
{
  "extends": "./tsconfig.json",
  "include": ["next-env.d.ts", "**/*.ts", "**/*.tsx", "**/*.mts"]
}
```

```json
{ "scripts": { "check": "next typegen && kest check -p tsconfig.kest.json --require-coverage", "build": "npm run check && next build" } }
```

- `next typegen` writes the types that your pages use, such as `LayoutProps`. Without it, a new checkout fails with TS2304.
- `next build` still runs its own type check, with the generated files. Keep `typescript` installed for it.
- `--require-coverage` makes sure that the new config leaves none of your sources out.
- Do not turn on `ignoreBuildErrors`. Kest does not check what Next.js checks there, such as the exports of a page.

## NestJS

```json
{ "scripts": { "check": "kest check", "build": "kest build -p tsconfig.build.json", "start:prod": "node dist/main" } }
```

A new project passes, and what `kest build` writes runs without `typescript`. Three warnings name settings of the template
that have no effect with Kest. `nest build` can do more than compile, such as copying assets. If you need that, use
`kest check && nest build`.

DTOs and entities whose fields are never set are reported by design; see [adopting](adopting.md#nestjs).

## Bun

`bun init` sets `noEmit`, so Kest checks and Bun runs or bundles:

```json
{ "scripts": { "check": "kest check", "build": "kest check && bun build src/index.ts --outdir dist" } }
```

Without Node.js on the machine, use `bun run --bun kest check`.

## Workspaces

Install Kest at the root. With project references, one command checks everything in the right order, and
[nothing has to be built before](architecture.md):

```bash
kest check -p packages/app
```

Without references, a package sees another one through its built declarations, so build that one first. Yarn Plug'n'Play is
not supported: set `nodeLinker: node-modules`.
