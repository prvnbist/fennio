#!/usr/bin/env node
// Starts the fennio program for this Mac. npm installs it as an optional
// dependency, so nothing is downloaded or run during installation.
"use strict";

const { spawn } = require("node:child_process");

const name = `fennio-${process.platform}-${process.arch}`;

let program;
try {
  program = require.resolve(`${name}/bin/fennio`);
} catch {
  console.error(
    `error: the package ${name} is missing\n` +
      "hint: fennio runs on macOS only. On a Mac, reinstall without `--omit=optional` or `--no-optional`.",
  );
  process.exit(3);
}

const child = spawn(program, process.argv.slice(2), { stdio: "inherit" });

for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
  process.on(signal, () => child.kill(signal));
}

child.on("error", (error) => {
  console.error(`error: could not start ${program}: ${error.message}`);
  process.exit(3);
});

child.on("exit", (code, signal) => {
  if (signal) {
    // End the same way as the program did.
    process.removeAllListeners(signal);
    process.kill(process.pid, signal);
  } else {
    process.exit(code);
  }
});
