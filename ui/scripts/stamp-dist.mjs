// Stamps ui/dist with the hash of its sources after `ng build paddock-ui`, for `./dev deps ui` (source-hash.ts).
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { stampBuild } from './source-hash.ts';

stampBuild(join(dirname(fileURLToPath(import.meta.url)), '..'), 'dist');
