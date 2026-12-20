#!/usr/bin/env node
const { existsSync } = require('node:fs');
const { join } = require('node:path');
const { spawnSync } = require('node:child_process');

const arch = process.arch === 'ppc64' && require('node:os').endianness() === 'LE' ? 'ppc64le' : process.arch;
const platform = process.platform + '-' + arch;
const file = join(__dirname, '..', 'native', platform + (process.platform === 'win32' ? '.exe' : ''));
if (!existsSync(file) || (process.arch === 'arm' && Number(process.config.variables.arm_version) < 7)) {
  console.error('This codexer package has no binary for ' + platform);
  process.exit(1);
}
const result = spawnSync(file, process.argv.slice(2), { stdio: 'inherit' });
if (result.error) {
  console.error(result.error.message);
  process.exit(1);
}
if (result.signal) process.kill(process.pid, result.signal);
else process.exitCode = result.status ?? 1;
