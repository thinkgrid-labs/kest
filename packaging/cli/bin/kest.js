#!/usr/bin/env node
// Starts the program that the package manager installed for this platform. It downloads nothing and takes no settings.
"use strict";

const { spawn } = require("node:child_process");
const { version, optionalDependencies } = require("../package.json");

const platform = `@kest-sh/${process.platform}-${process.arch}`;

// 3 is "no verdict": whatever goes wrong here must not look like a result.
function fail(message) {
  process.stderr.write(`kest: ${message}\nno verdict: the project was not verified\n`);
  process.exitCode = 3;
}

function locate() {
  if (!optionalDependencies[platform]) {
    const supported = Object.keys(optionalDependencies).map((name) => name.replace("@kest-sh/", ""));
    return fail(`there is no program for ${process.platform}-${process.arch}; supported are ${supported.join(", ")}`);
  }
  let found;
  try {
    found = require(`${platform}/package.json`).version;
  } catch {
    return fail(
      `the package ${platform} is not installed. Install again without \`--omit=optional\` or \`--no-optional\`. ` +
        "If node_modules or the lockfile came from another platform, delete node_modules and install here.",
    );
  }
  if (found !== version) {
    return fail(`${platform} is version ${found}, but @kest-sh/cli is ${version}. Delete node_modules and install again.`);
  }
  return require.resolve(`${platform}/bin/kest${process.platform === "win32" ? ".exe" : ""}`);
}

function run(program) {
  const signals = ["SIGINT", "SIGTERM", "SIGHUP"];
  let child;
  // Without this, stopping the wrapper would leave the program running. It comes before the start, so that there is no moment
  // in which a signal ends only the wrapper.
  for (const signal of signals) process.on(signal, () => child.kill(signal));
  child = spawn(program, process.argv.slice(2), { stdio: "inherit" });
  child.on("error", (error) => fail(`cannot start ${program}: ${error.message}`));
  child.on("exit", (code, signal) => {
    process.exitCode = code ?? 3;
    if (signal) {
      for (const name of signals) process.removeAllListeners(name);
      process.kill(process.pid, signal);
    }
  });
}

try {
  const program = locate();
  if (program) run(program);
} catch (error) {
  fail(error.message);
}
