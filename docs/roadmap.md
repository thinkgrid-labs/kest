# Vision and roadmap

## Vision

**Kest finds JavaScript and TypeScript that is demonstrably dangerous, also where every type is correct, and does not
let it into a build.**

A type checker answers one question: do the types fit together? Much code that fails in production passes that test. An
unhandled rejection can end a Node.js process, and `void save()` that loses an error is well typed. So is a shell command
built from user input.

Coding agents make this matter more. They write code that compiles, quickly and in large amounts, and "it compiles" is
then taken for "it works".

What stays the same, whatever Kest learns to find:

1. **Demonstrable.** A finding points at the code and says what goes wrong and when. A suspicion is not an error. Where
   Kest cannot tell, it does not claim that the code is safe.
2. **Mandatory.** Code, comments and settings cannot switch a rule off. Exceptions are narrow, listed, owned and end.
3. **Deterministic.** The same input gives the same result. No AI model is involved.
4. **Small.** Kest stays fast and light enough to run on every change.

**What it will not be.** Not a proof that a program is correct or secure, not a replacement for tests, review or a
security audit, and not a collection of style rules.

## Roadmap

| Milestone | Goal | Status |
|---|---|---|
| M1 | Mandatory type strictness, verified builds, exceptions and baselines | Done |
| M2 | Make strictness practical in real projects, without weakening it: approved promise functions, guides for adoption, CI and coding agents, validation on real projects | Done |
| M3 | Behavioral and runtime safety analysis | Done: promises that lose their failure (PRM003, PRM004), handlers that always fail (PRM001), async callbacks behind a condition (PRM002), JavaScript behind declarations (COV001) |
| M4 | Security-oriented static analysis | Done: input from outside that reaches a shell (SEC001), also past a check that does not keep commands out; connections that accept any certificate (SEC002); both in ES modules and CommonJS |
| 0.1.0 | First public release: npm packages, programs for six platforms, guides for frameworks | Prepared. [Releases](https://github.com/thinkgrid-labs/kest/releases) shows whether it is published |

There are no dates. Of the ideas for M3 and M4, only the rules named above exist. The examples below show the direction, and
none of them is promised. Further rules were left out, because real projects gave too little evidence for them.

After 0.1.0, corrections come first: what people report, and the [known gaps](rules.md#known-gaps).

### M3: behavioral and runtime safety

Code whose types are right and whose behavior is wrong. For example:

- Errors that are caught and dropped
- Timers, listeners and connections that are never released
- State that is changed on both sides of an `await` in a way that loses an update
- Loops and recursion that cannot end

### M4: security

Code that is dangerous when someone means harm. For example:

- Text from outside that reaches a database query, `eval` or HTML. For a shell, this is SEC001
- Secrets written in source
- Weak randomness or cryptography where a secret is made
- Paths and addresses taken from a request without a check

Kest will not become a general security scanner. A rule is added only if the source can prove the problem. Tools such as
[CodeQL](https://codeql.github.com/) look for far more, and accept false alarms for it. Use one of them as well.

**Not built: text from outside in a database query, and in code that is run**, such as `eval`. We looked at published fixes of
such holes in TypeScript and JavaScript. Nearly all of them are inside database libraries, template engines and sandboxes, where
the input comes from the program that uses them. In the applications, the database came from a package or an adapter, so that
Kest could not prove which function gets the text. No fix was found that such a rule would report before and accept after. This
is looked at again when there is one.

What Kest reports today has to stay as certain as it is: no warnings on suspicion, no general tracking of
values through a program, and no new settings to turn something off.

### What a new rule has to show

A rule in M3 or M4 is mandatory like all others, so a wrong one costs every user. Before it is added:

- It finds the problem in real projects, not only in made-up examples.
- Its false alarms on those projects are counted and published.
- The message explains the danger and a fix that works.
- Its cost in time and memory is measured.
- What it misses is written down in [rules.md](rules.md#known-gaps).
