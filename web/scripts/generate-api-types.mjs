import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const args = process.argv.slice(2);
const check = args[0] === '--check';
const source = args[check ? 1 : 0] ?? fileURLToPath(new URL('../../api/openapi.yaml', import.meta.url));
if (args.length > (check ? 2 : 1)) {
  console.error('用法  npm run api:generate [-- <openapi.yaml>] 或 npm run api:check [-- <openapi.yaml>]');
  process.exit(2);
}
const input = readFileSync(source);
const hash = createHash('sha256').update(input).digest('hex');
const generator = fileURLToPath(new URL('../node_modules/openapi-typescript/bin/cli.js', import.meta.url));
const target = fileURLToPath(new URL('../src/api/schema.ts', import.meta.url));
const generated = execFileSync(process.execPath, [generator, source], { encoding: 'utf8', maxBuffer: 16 * 1024 * 1024 });
const header = `/**\n * 源文件 SHA-256： ${hash}\n * 生成命令 npm run api:generate\n * 校验命令 npm run api:check\n */\n`;
const output = header + generated;
if (check) {
  let existing;
  try { existing = readFileSync(target, 'utf8'); } catch { existing = ''; }
  if (existing !== output) {
    console.error('Generated API types differ from source; run npm run api:generate.');
    process.exit(1);
  }
  console.log(`API types match source SHA-256 ${hash}`);
} else {
  writeFileSync(target, output);
  console.log(`Generated API types from source SHA-256 ${hash}`);
}
