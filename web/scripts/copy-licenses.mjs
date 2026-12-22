import { copyFileSync } from 'node:fs';

// Native installs and container images both ship the contents of web/dist.
for (const [source, name] of [['LICENSE', 'TaleShelf.txt'], ['NOTICE', 'NOTICE.txt']]) {
  copyFileSync(
    new URL(`../../${source}`, import.meta.url),
    new URL(`../dist/licenses/${name}`, import.meta.url),
  );
}
