// server.mjs <folder> <port> <log>: a plain file server on 127.0.0.1 for the update proof; logs one line per request.
import { createServer } from 'node:http';
import { appendFileSync, createReadStream, statSync } from 'node:fs';
import { join, normalize, sep } from 'node:path';

const [root, port, log] = process.argv.slice(2);
if (!root || !port || !log) { console.error('usage: server.mjs <folder> <port> <log>'); process.exit(2); }
const base = normalize(root) + sep;
createServer((req, res) => {
  const name = decodeURIComponent((req.url ?? '/').split('?')[0]);
  const file = normalize(join(root, name));
  const ok = file.startsWith(base) && statSync(file, { throwIfNoEntry: false })?.isFile();
  appendFileSync(log, `${Date.now()} ${req.method} ${name} ${ok ? 200 : 404}\n`);
  if (!ok) { res.writeHead(404).end(); return; }
  res.writeHead(200, { 'content-length': statSync(file).size });
  createReadStream(file).pipe(res);
}).listen(Number(port), '127.0.0.1');
