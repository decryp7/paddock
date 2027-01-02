// The shared CI image (plan X53): its pins, its scripts and the workflow that uses it must agree. Nothing here builds an image or
// touches Docker; the scripts run with a PATH of shims in a scratch folder.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { after, describe, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { parse as parseYaml } from 'yaml';
import { workflowFiles } from '../conformance/test/lib/workflow.mjs';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const read = (p) => readFileSync(join(root, p), 'utf8');
const dockerfile = read('ci-image/Dockerfile');
const ci = read('.gitea/workflows/ci.yml');
const scratch = mkdtempSync(join(tmpdir(), 'ci-image-test-'));
after(() => rmSync(scratch, { recursive: true, force: true }));

const arg = (name) => {
  const m = dockerfile.match(new RegExp(`^ARG ${name}=(\\S+)$`, 'm'));
  assert.ok(m, `ARG ${name} is missing from the Dockerfile`);
  return m[1];
};

describe('pins', () => {
  test('every checksum is 64 lowercase hex digits and every version has an amd64 and an arm64 sum (Chrome: amd64 only)', () => {
    const sums = [...dockerfile.matchAll(/^ARG (\w+_SHA256_(AMD64|ARM64))=(\S+)$/gm)];
    assert.ok(sums.length >= 9, `only ${sums.length} checksums found`);
    for (const [, name, , value] of sums) assert.match(value, /^[0-9a-f]{64}$/, name);
    for (const tool of ['SCCACHE', 'HAKARI', 'MACHETE', 'XWIN', 'SHELLCHECK']) {
      assert.ok(dockerfile.includes(`ARG ${tool}_SHA256_AMD64=`) && dockerfile.includes(`ARG ${tool}_SHA256_ARM64=`), tool);
      assert.match(arg(`${tool}_VERSION`), /^\d+\.\d+\.\d+$/);
    }
    assert.ok(dockerfile.includes('ARG CHROME_SHA256_AMD64='));
  });

  test('Chrome for Testing is the build the apps download (paddock-chromium chromium.toml, linux-x86_64)', () => {
    const toml = read('crates/paddock-chromium/src/chromium.toml');
    const version = toml.match(/^version = "([^"]+)"$/m)[1];
    const linux = toml.split('[[platform]]').find((t) => t.includes('key = "linux-x86_64"'));
    assert.equal(arg('CHROME_VERSION'), version);
    assert.equal(arg('CHROME_SHA256_AMD64'), linux.match(/sha256 = "([0-9a-f]{64})"/)[1]);
    assert.ok(linux.includes(`/${version}/linux64/chrome-linux64.zip`));
  });

  test('shellcheck is the v0.11.0 release pin shared with engineering-playbook, fetched only through the verified download', () => {
    assert.equal(arg('SHELLCHECK_VERSION'), '0.11.0');
    assert.equal(arg('SHELLCHECK_SHA256_AMD64'), '8c3be12b05d5c177a04c29e3c78ce89ac86f1595681cab149b65b97c4e227198');
    assert.match(dockerfile, /fetch-verified "https:\/\/github\.com\/koalaman\/shellcheck\/releases\/download\/v\$\{SHELLCHECK_VERSION\}\//);
  });

  test('Node is the .nvmrc major', () => {
    const nvmrc = read('.nvmrc').trim().replace(/^v/, '').split('.')[0];
    assert.equal(arg('NODE_MAJOR'), nvmrc);
  });

  // Roadmap 1967: no app has a web part any more (1706), and Debrief fetches its DuckDB itself because the image's was another one.
  test('the web parts and DuckDB are out, and what came along with them is named', () => {
    const text = dockerfile.replace(/^#.*$/gm, '');
    for (const gone of [/playwright/i, /webkit/i, /gtk/i, /tauri/i, /duckdb/i]) assert.doesNotMatch(text, gone);
    for (const p of ['libwayland-dev', 'libxcb1-dev', 'libfontconfig-dev', 'libnss3', 'libgbm1', 'libasound2t64', 'fonts-liberation', 'fonts-noto-color-emoji', 'mesa-vulkan-drivers', 'xvfb', 'dbus', 'lsof']) {
      assert.match(text, new RegExp(`^ +(?:.* )?${p}(?: |$)`, 'm'), p);
    }
  });

  test('the checks for Windows find their tools, and nothing of Microsoft is fetched (roadmap 2062)', () => {
    const text = dockerfile.replace(/^#.*$/gm, '');
    assert.match(text, /^ +"clang-\$L" "clang-tools-\$L" "lld-\$L" "llvm-\$L" /m);
    assert.doesNotMatch(text, /^ +(?:.* )?(clang|llvm|lld)(?: |$)/m, 'Ubuntu\'s own choice is 18, and Microsoft\'s C++ library refuses it');
    assert.ok(Number(arg('LLVM_VERSION').split('.')[0]) >= 19, 'the C++ library of 14.44 wants clang 19 (STL1000)');
    assert.match(text, /rustup target add x86_64-pc-windows-msvc --toolchain "\$\{RUST_VERSION\}"/);
    assert.doesNotMatch(text, /xwin (cache|clippy|build|check)|cargo xwin|microsoft/i);
  });

  test('Rust is the channel of the root rust-toolchain.toml, so the image names it and setup-rust downloads nothing', () => {
    const channel = read('rust-toolchain.toml').match(/^channel *= *"([^"]+)"/m)[1];
    assert.equal(arg('RUST_VERSION'), channel);
    assert.match(dockerfile, /rustup toolchain install "\$\{RUST_VERSION\}"/);
    assert.match(dockerfile, /rustup default "\$\{RUST_VERSION\}"/);
  });

  test('the Dockerfile has exactly two stages and one Rust install (a bad edit once doubled it: CI run 8043)', () => {
    assert.equal((dockerfile.match(/^FROM /gm) || []).length, 2);
    assert.equal((dockerfile.match(/^RUN rustup /gm) || []).length, 1);
  });

  test('the base is the garage image and the stage-2 copies of the version ARGs agree', () => {
    assert.match(arg('GARAGE_IMAGE').replace('dev.decryptology.net/decryp7/', ''), /^garage:slim-24\.04-\d{8}-r\d+@sha256:[0-9a-f]{64}$/);
    for (const name of ['CHROME_VERSION', 'SCCACHE_VERSION', 'SHELLCHECK_VERSION', 'XWIN_VERSION', 'DRAWIO_VERSION']) {
      const values = new Set([...dockerfile.matchAll(new RegExp(`^ARG ${name}=(\\S+)$`, 'gm'))].map((m) => m[1]));
      assert.equal(values.size, 1, `${name} differs between stages`);
    }
  });

  test('nothing is downloaded except through the checksum-verified fetch, and the build ends in the verification', () => {
    assert.ok(!/\bcurl\b/.test(dockerfile.replace(/^#.*$/gm, '')), 'a raw curl in the Dockerfile');
    assert.ok(!/\|\s*(ba)?sh\b/.test(dockerfile.replace(/^#.*$/gm, '')), 'a download piped into a shell');
    const last = dockerfile.lastIndexOf('paddock-ci-verify');
    assert.ok(last > dockerfile.indexOf('COPY verify.sh'), 'verify.sh is copied and then run');
    for (const e of ['EXPECT_RUST', 'EXPECT_NODE_MAJOR', 'EXPECT_SCCACHE', 'EXPECT_SHELLCHECK', 'EXPECT_CHROME', 'EXPECT_DRAWIO', 'EXPECT_GPUI', 'EXPECT_XWIN', 'EXPECT_LLVM']) assert.ok(dockerfile.includes(e), e);
  });
});

describe('the workflow and ci.yml', () => {
  const version = read('ci-image/VERSION').trim();
  const image = `dev.decryptology.net/decryp7/paddock-ci:v${version}`;

  test('VERSION is a number', () => assert.match(version, /^[1-9]\d*$/));

  test('every workflow runs its Linux jobs in the image named by VERSION, and in no other of ours', () => {
    const found = (text) => [...text.matchAll(/dev\.decryptology\.net\/decryp7\/paddock-ci:[\w.-]+/g)].map((m) => m[0]);
    const all = workflowFiles(root).filter((f) => f !== 'ci-image.yml').map((f) => [f, found(read(`.gitea/workflows/${f}`))]);
    for (const [f, refs] of all) for (const r of refs) assert.equal(r, image, f);
    // A hash goes behind the version, so that this test sees the line; and it is one and the same.
    const hashes = all.flatMap(([f]) => [...read(`.gitea/workflows/${f}`).matchAll(/decryp7\/paddock-ci(\S*)@(sha256:[0-9a-f]+)/g)]);
    assert.ok(hashes.length >= 2, 'the jobs that sign and publish name the image by its hash');
    for (const m of hashes) assert.deepEqual([m[1], m[2]], [`:v${version}`, hashes[0][2]]);
    assert.ok(all.find(([f]) => f === 'ci.yml')[1].length >= 9, 'image references in ci.yml');
    assert.ok(all.filter(([, refs]) => refs.length).length >= 12, 'workflows that name the image');
  });

  test('a job that runs in garage directly takes the image that ours stands on, with its one Rust', () => {
    const files = workflowFiles(root).map((f) => [f, read(`.gitea/workflows/${f}`)]);
    const refs = files.flatMap(([f, text]) => [...text.matchAll(/dev\.decryptology\.net\/decryp7\/garage\S*/g)].map((m) => [f, m[0]]));
    assert.ok(refs.length >= 1, 'workflows that name garage');
    for (const [f, r] of refs) assert.equal(r, arg('GARAGE_IMAGE'), f);
    for (const [f, text] of files) assert.doesNotMatch(text, /RUSTUP_TOOLCHAIN: stable/, `${f}: garage has the version of rust-toolchain.toml and no \`stable\``);
  });

  // The next app would be forgotten. Should an app ever need an image of its own, its paddock.ci.json says so.
  test('no name of an app or a workspace chooses the image of a job', () => {
    const choosing = (text) => text.split('\n').filter((l) => /^ {4,}(container|image):/.test(l) && /(matrix\.app|inputs\.(app|workspace))\b/.test(l));
    const files = workflowFiles(root);
    assert.ok(files.length >= 10, `${files.length} workflows`);
    for (const f of files) assert.deepEqual(choosing(read(`.gitea/workflows/${f}`)), [], f);
    assert.equal(choosing(`    container: \${{ matrix.app == 'dyno' && 'a:v4' || 'a:v3' }}`).length, 1, 'the search finds what it looks for');
  });

  test('ci.yml no longer installs Node, browsers or system packages per job', () => {
    assert.ok(!ci.includes('actions/setup-node'), 'setup-node is back');
    // Linux jobs get the browsers from the image. A host-runner job (no container) may install one, only into a kept host
    // folder keyed by the Playwright version and only when it is missing.
    for (const m of ci.matchAll(/^ {6}- name: .*\n(?: {8,}.*\n|\n)*?(?= {6}- |\S|$)/gm)) {
      if (!/playwright install/.test(m[0])) continue;
      assert.ok(/PW_VERSION=/.test(m[0]) && /paddock-playwright\/\$PW_VERSION/.test(m[0]), 'the browser folder is not keyed by the version');
      assert.ok(/if \[ ! -f "\$BROWSERS\/\.installed-webkit" \]/.test(m[0]), 'the browser is installed even when present');
      assert.ok(!/GITHUB_WORKSPACE|~\/|HOME\/(Library|Documents|Desktop|Downloads)/.test(m[0].replace(/\$HOME\/\.cache/, '')), 'the browser folder is in the workspace or a user folder');
    }
    for (const job of ci.split(/^ {2}(?=[\w-]+:\n)/m).filter((j) => /playwright install/.test(j))) {
      assert.ok(/runs-on: macos-latest/.test(job) && !/container:/.test(job), 'only a host-runner job installs a browser');
    }
    assert.ok(!/apt-get/.test(ci), 'apt-get is back');
  });

  test('the build workflow is a manual dispatch that pushes the VERSION tag from the repo, with no local credentials', () => {
    const wf = read('.gitea/workflows/ci-image.yml');
    assert.match(wf, /^on:\n {2}workflow_dispatch:\n/m);
    const triggers = wf.match(/^on:\n((?: .*\n)+)/m)[1];
    assert.ok(!/^\s+(push|pull_request|schedule):/m.test(triggers), 'it must not run on push');
    assert.ok(wf.includes('paddock-ci:v${{ steps.v.outputs.image }}'));
    assert.ok(wf.includes('ci-image/VERSION') && wf.includes('.nvmrc'));
    assert.ok(wf.includes('secrets.DOCKER_USERNAME') && wf.includes('secrets.DOCKER_PASSWORD'));
    assert.ok(wf.includes('platforms: linux/amd64'));
  });

  // Version 4 was built from a branch while `ci-image/VERSION` on main said 3: a build from main would have replaced v3 under the jobs that used it.
  describe('a version is pushed once', () => {
    const wf = parseYaml(read('.gitea/workflows/ci-image.yml'));
    const steps = wf.jobs.push_to_registry.steps;
    const at = (name) => steps.findIndex((s) => s.name === name);
    const step = steps[at('The version is new')];
    /** The step's own text with a store that answers `status` (`null`: no answer at all) for the version, and a token unless `token` is false. */
    const ask = (status, { token = true } = {}) => {
      const m = mkdtempSync(join(scratch, 'store-'));
      writeFileSync(join(m, 'curl'), `#!/bin/bash
echo "$@" >> "${m}/asked"
case "$*" in
  */v2/token*) ${token ? `echo '{"token":"abc"}'` : 'echo "curl: (22) 503" >&2; exit 22'} ;;
  *) ${status === null ? 'echo "curl: (28) timed out" >&2; printf 000; exit 28' : `printf '%s' ${status}`} ;;
esac
`, { mode: 0o755 });
      const r = spawnSync('bash', ['-c', step.run], { env: { PATH: `${m}:${process.env.PATH}`, IMAGE: '5' }, encoding: 'utf8' });
      return { code: r.status, out: `${r.stdout}${r.stderr}`, asked: existsSync(join(m, 'asked')) ? readFileSync(join(m, 'asked'), 'utf8') : '' };
    };

    test('a version that the store does not have is built', () => {
      const r = ask(404);
      assert.equal(r.code, 0, r.out);
      assert.match(r.asked, /\/v2\/decryp7\/paddock-ci\/manifests\/v5/);
    });

    test('a version that is there is refused, and so is every answer that does not say "not there"', () => {
      const there = ask(200);
      assert.equal(there.code, 1, there.out);
      assert.match(there.out, /::error file=ci-image\/VERSION::.*v5 is in the store already.*Raise ci-image\/VERSION/);
      for (const r of [ask(401), ask(500), ask(null), ask(404, { token: false })]) {
        assert.notEqual(r.code, 0, r.out);
        assert.match(r.out, /::error::.*not known/);
      }
    });

    test('the question comes before the build, and no moving name is pushed', () => {
      assert.ok(at('The version is new') >= 0 && at('The version is new') < at('Build and push the image'));
      assert.equal(step.env.IMAGE, '${{ steps.v.outputs.image }}');
      const tags = steps[at('Build and push the image')].with.tags.trim().split('\n');
      assert.deepEqual(tags.map((l) => l.replace(/^.*paddock-ci:/, '')), ['v${{ steps.v.outputs.image }}', 'ubuntu-24.04-${{ steps.v.outputs.date }}-r${{ github.run_number }}']);
    });
  });

  test('the setup-rust action skips the toolchain install inside the image', () => {
    const action = read('.gitea/actions/setup-rust/action.yml');
    assert.ok(action.includes('/etc/paddock-ci-release'));
  });
});

const sh = (script, args, { env = {}, cwd = scratch } = {}) => {
  const r = spawnSync('/bin/bash', [join(root, 'ci-image', script), ...args], { cwd, env, encoding: 'utf8' });
  return { code: r.status, out: `${r.stdout}${r.stderr}` };
};

describe('fetch-verified.sh', () => {
  test('the download is bounded and logged: connect timeout, total time, size cap, duration', () => {
    const script = read('ci-image/fetch-verified.sh');
    for (const flag of ['--connect-timeout', '--max-time', '--max-filesize']) assert.ok(script.includes(flag), flag);
    assert.match(script, /downloaded .* bytes in .* s/);
  });

  const dir = join(scratch, 'fetch');
  mkdirSync(dir, { recursive: true });
  const body = 'hello pinned world\n';
  const src = join(dir, 'src.txt');
  writeFileSync(src, body);
  const sum = createHash('sha256').update(body).digest('hex');
  // A no-op `sleep` first on PATH: the download loop waits between tries and a test must not (no real sleeps).
  const stubs = join(dir, 'stubs');
  mkdirSync(stubs, { recursive: true });
  writeFileSync(join(stubs, 'sleep'), '#!/bin/sh\nexit 0\n', { mode: 0o755 });
  const env = { PATH: `${stubs}:${process.env.PATH}` };

  test('a curl that exits 0 and writes no file is a failed download (the macOS 27.3 behaviour with a retry option)', () => {
    const only = join(dir, 'liar');
    mkdirSync(only, { recursive: true });
    writeFileSync(join(only, 'curl'), '#!/bin/sh\necho "curl: (22) 404" >&2\nexit 0\n', { mode: 0o755 });
    const dest = join(dir, 'liar.txt');
    const r = sh('fetch-verified.sh', [`file://${src}`, sum, dest], { env: { PATH: `${only}:${stubs}:${process.env.PATH}` } });
    assert.equal(r.code, 1, r.out);
    assert.ok(!existsSync(dest));
    assert.match(r.out, /download failed/);
    assert.doesNotMatch(r.out, /checksum mismatch|^verified /m);
  });

  test('keeps a file whose checksum matches', () => {
    const dest = join(dir, 'ok', 'a.txt');
    const r = sh('fetch-verified.sh', [`file://${src}`, sum, dest], { env });
    assert.equal(r.code, 0, r.out);
    assert.equal(readFileSync(dest, 'utf8'), body);
    assert.match(r.out, /verified a\.txt/);
  });

  test('deletes a file whose checksum differs and says both sums', () => {
    const dest = join(dir, 'bad.txt');
    const wrong = '0'.repeat(64);
    const r = sh('fetch-verified.sh', [`file://${src}`, wrong, dest], { env });
    assert.equal(r.code, 1);
    assert.ok(!existsSync(dest), 'the unverified file must not stay');
    assert.match(r.out, /checksum mismatch/);
    assert.ok(r.out.includes(wrong) && r.out.includes(sum));
  });

  test('a failed download leaves nothing behind', () => {
    const dest = join(dir, 'gone.txt');
    const r = sh('fetch-verified.sh', [`file://${join(dir, 'nope')}`, sum, dest], { env });
    assert.equal(r.code, 1);
    assert.ok(!existsSync(dest));
    assert.match(r.out, /download failed/);
  });

  test('refuses a malformed checksum or the wrong number of arguments before downloading', () => {
    for (const bad of ['', 'ABC', 'z'.repeat(64), 'a'.repeat(63), 'A'.repeat(64)]) {
      const r = sh('fetch-verified.sh', [`file://${src}`, bad, join(dir, 'x.txt')], { env });
      assert.equal(r.code, 2, `'${bad}': ${r.out}`);
      assert.ok(!existsSync(join(dir, 'x.txt')));
    }
    assert.equal(sh('fetch-verified.sh', ['only-one'], { env }).code, 2);
  });
});

describe('verify.sh', () => {
  // A machine of shims: only what the script calls, so a missing tool is really missing.
  function machine(over = {}) {
    const m = mkdtempSync(join(scratch, 'm-'));
    const bin = join(m, 'bin');
    mkdirSync(bin);
    for (const real of ['head', 'ls', 'date', 'cat', 'dirname', 'mktemp', 'rm', 'readlink']) {
      for (const d of ['/usr/bin', '/bin']) if (existsSync(join(d, real))) { symlinkSync(join(d, real), join(bin, real)); break; }
    }
    const put = (name, text) => { writeFileSync(join(bin, name), `#!/bin/bash\n${text}\n`); chmodSync(join(bin, name), 0o755); };
    const tools = {
      rustc: 'echo "rustc 1.100.0 (x 2026-11-09)"', cargo: 'case "$1" in clippy) echo "clippy 0.1.99";; nextest) echo "cargo-nextest 0.9.149";; llvm-cov) echo "cargo-llvm-cov 0.9.1";; deny) echo "cargo-deny 0.20.2";; hakari) echo "cargo-hakari 0.9.39";; machete) echo "0.9.2";; xwin) echo "cargo-xwin-xwin 0.23.1";; *) echo "cargo 1.100.0";; esac',
      rustfmt: 'echo "rustfmt 1.10.0-stable"', sccache: 'echo "sccache 0.18.0"', shellcheck: 'printf "ShellCheck - tool\\nversion: 0.11.0\\n"', node: 'echo "v24.19.0"', npm: 'echo "11.17.0"', 'xvfb-run': 'true',
      'pkg-config': 'case "$2" in xkbcommon|xkbcommon-x11|xcb|wayland-client|fontconfig) echo 1.0;; *) exit 1;; esac',
      ldconfig: 'for l in libvulkan.so.1 libEGL.so.1 libGL.so.1 libwayland-client.so.0 libfontconfig.so.1; do echo "$l (libc6,x86-64) => /usr/lib/$l"; done',
      'dbus-daemon': 'true', lsof: 'true', clang: 'echo "Ubuntu clang version 20.1.2 (0ubuntu1~24.04.3)"', 'clang-cl': 'echo "Ubuntu clang version 20.1.2 (0ubuntu1~24.04.3)"',
      'lld-link': 'echo "Ubuntu LLD 20.1.2"', 'llvm-rc': 'true',
      'fc-list': 'echo "Liberation Sans"; echo "Noto Color Emoji"', find: 'exec /usr/bin/find "$@"',
      rustup: 'echo x86_64-pc-windows-msvc; echo x86_64-unknown-linux-gnu',
      ...over.tools,
    };
    for (const [n, t] of Object.entries(tools)) if (t !== null) put(n, t);
    if (tools['llvm-rc'] !== null) {
      // As in the image: the plain name is a link to the one version's own folder.
      const own = join(m, over.llvmRcFrom ?? 'llvm-20', 'bin');
      mkdirSync(own, { recursive: true });
      renameSync(join(bin, 'llvm-rc'), join(own, 'llvm-rc'));
      symlinkSync(join(own, 'llvm-rc'), join(bin, 'llvm-rc'));
    }
    const drivers = join(m, 'icd.d');
    mkdirSync(drivers);
    if (!over.noDriver) writeFileSync(join(drivers, 'lvp_icd.x86_64.json'), '{}');
    const chrome = join(m, 'chrome');
    put('chrome', over.chrome ?? `case "$*" in *--screenshot=*) for a in "$@"; do case "$a" in --screenshot=*) echo png > "\${a#--screenshot=}";; esac; done;; *) echo "Google Chrome for Testing 156.0.8078.47 ";; esac`);
    writeFileSync(chrome, readFileSync(join(bin, 'chrome')));
    chmodSync(chrome, 0o755);
    const env = {
      PATH: bin, TMPDIR: m, VULKAN_DRIVERS: drivers, MICROSOFT_UNDER: m, CHROMIUM_TEST_PATH: chrome,
      EXPECT_RUST: '1.100.0', EXPECT_NODE_MAJOR: '24', EXPECT_SCCACHE: '0.18.0', EXPECT_GPUI: '1', EXPECT_XWIN: '0.23.1', EXPECT_LLVM: '20.1.2', EXPECT_SHELLCHECK: '0.11.0', EXPECT_CHROME: '156.0.8078.47', ...over.env,
    };
    return { m, env, manifest: join(m, 'release') };
  }
  const run = (mc) => sh('verify.sh', ['--manifest', mc.manifest], { env: mc.env });

  test('a complete machine passes and writes the manifest with every version', () => {
    const mc = machine();
    const r = run(mc);
    assert.equal(r.code, 0, r.out);
    const text = readFileSync(mc.manifest, 'utf8');
    for (const s of ['rustc 1.100.0', 'cargo-nextest 0.9.149', 'cargo-hakari 0.9.39', 'cargo-machete: 0.9.2', 'sccache: sccache 0.18.0', 'node: v24.19.0', 'chrome for testing: Google Chrome for Testing 156.0.8078.47', 'draws a page', 'shellcheck: 0.11.0', 'xkbcommon-x11: 1.0', 'cargo-xwin: cargo-xwin-xwin 0.23.1', 'clang-cl: Ubuntu clang version 20.1.2', 'lld-link: Ubuntu LLD 20.1.2', 'llvm-20/bin/llvm-rc', 'no file of Microsoft']) {
      assert.ok(text.includes(s), `${s}\n${text}`);
    }
  });

  test('a missing tool fails the build and is named, without writing a manifest', () => {
    const mc = machine({ tools: { sccache: null, 'xvfb-run': null } });
    const r = run(mc);
    assert.equal(r.code, 1);
    assert.match(r.out, /sccache is missing/);
    assert.match(r.out, /xvfb-run \(xvfb\) is missing/);
    assert.ok(!existsSync(mc.manifest));
  });

  test('versions off their pin fail: sccache, Node major, Chrome', () => {
    assert.match(run(machine({ tools: { sccache: 'echo "sccache 0.19.0"' } })).out, /sccache is 'sccache 0\.19\.0', the image pins 0\.18\.0/);
    assert.match(run(machine({ tools: { node: 'echo "v22.1.0"' } })).out, /node is v22\.1\.0, \.nvmrc wants major 24/);
    const r = run(machine({ chrome: 'echo "Google Chrome for Testing 150.0.1.2"' }));
    assert.equal(r.code, 1);
    assert.match(r.out, /Chrome for Testing is 'Google Chrome for Testing 150\.0\.1\.2', the image pins 156\.0\.8078\.47/);
  });

  test('Rust off the pin fails: a rebuild after a newer release does not silently move the image', () => {
    const r = run(machine({ tools: { rustc: 'echo "rustc 1.101.0 (x 2026-12-21)"' } }));
    assert.equal(r.code, 1);
    assert.match(r.out, /rustc is 'rustc 1\.101\.0 \(x 2026-12-21\)', the image pins 1\.100\.0/);
  });

  test('shellcheck missing or off its pin fails', () => {
    assert.match(run(machine({ tools: { shellcheck: null } })).out, /shellcheck is missing/);
    assert.match(run(machine({ tools: { shellcheck: 'printf "ShellCheck\\nversion: 0.9.0\\n"' } })).out, /shellcheck is '0\.9\.0', the image pins 0\.11\.0/);
  });

  test('missing Chrome, libraries, drivers and fonts are each reported', () => {
    const r = run(machine({ noDriver: true, env: { CHROMIUM_TEST_PATH: '/nonexistent/chrome' }, tools: { 'pkg-config': 'exit 1', ldconfig: 'true', 'dbus-daemon': null, lsof: null, 'fc-list': 'echo "DejaVu Sans"' } }));
    assert.equal(r.code, 1);
    for (const said of [/Chrome for Testing is missing/, /xkbcommon-x11 \(to link GPUI\) is missing/, /libvulkan\.so\.1 \(GPUI loads it\) is missing/, /software Vulkan driver is missing/, /dbus-daemon is missing/, /lsof is missing/, /font Liberation Sans is missing/, /font Noto Color Emoji is missing/]) assert.match(r.out, said);
  });

  test('a Chrome that says its version but draws no page fails', () => {
    const r = run(machine({ chrome: 'case "$*" in *--screenshot=*) echo "error while loading shared libraries: libgbm.so.1" >&2; exit 127;; *) echo "Google Chrome for Testing 156.0.8078.47";; esac' }));
    assert.equal(r.code, 1);
    assert.match(r.out, /Chrome for Testing draws no page: .*libgbm\.so\.1/);
  });

  test('what the checks for Windows need is there, and no file of Microsoft is', () => {
    const r = run(machine({ tools: { clang: null, 'clang-cl': null, 'lld-link': null, 'llvm-rc': null, rustup: 'echo x86_64-unknown-linux-gnu' } }));
    assert.equal(r.code, 1);
    for (const said of [/clang is missing/, /clang-cl is missing/, /lld-link is missing/, /llvm-rc is missing/, /the Rust target x86_64-pc-windows-msvc is missing/]) assert.match(r.out, said);
    assert.match(run(machine({ env: { EXPECT_XWIN: '0.24.0' } })).out, /cargo-xwin is 'cargo-xwin-xwin 0\.23\.1', the image pins 0\.24\.0/);
    // The images can be fetched without a login, and the licence doesn't allow to hand these files on.
    // The real `find` over a folder that holds one of them, as cargo-xwin and Microsoft write their names.
    for (const name of ['kernel32.lib', 'Windows.h', 'vcruntime.h', 'msvcrt.lib']) {
      const mc = machine();
      mkdirSync(join(mc.m, 'xwin', 'sdk'), { recursive: true });
      writeFileSync(join(mc.m, 'xwin', 'sdk', name), '');
      const files = run(mc);
      assert.equal(files.code, 1, `${name}: ${files.out}`);
      assert.ok(files.out.includes(`Microsoft's files are in the image: ${join(mc.m, 'xwin', 'sdk', name)}`), files.out);
    }
    const unread = run(machine({ tools: { find: 'echo "find: /opt: Input/output error" >&2; exit 1' } }));
    assert.equal(unread.code, 1);
    assert.match(unread.out, /whether Microsoft's files are in the image is not known/);
  });

  // Run 15903: Ubuntu's own clang is 18, and version 5 asked only whether there is one.
  test('a clang, linker or resource compiler of another version fails', () => {
    for (const [tool, text, said] of [
      ['clang', 'echo "Ubuntu clang version 18.1.3 (1ubuntu1)"', /clang is 'Ubuntu clang version 18\.1\.3 \(1ubuntu1\)', the image pins 20\.1\.2/],
      ['clang-cl', 'echo "Ubuntu clang version 20.1.20"', /clang-cl is 'Ubuntu clang version 20\.1\.20', the image pins 20\.1\.2/],
      ['lld-link', 'echo "Ubuntu LLD 18.1.3"', /lld-link is 'Ubuntu LLD 18\.1\.3', the image pins 20\.1\.2/],
    ]) {
      const r = run(machine({ tools: { [tool]: text } }));
      assert.equal(r.code, 1, tool);
      assert.match(r.out, said);
      assert.equal(r.out.match(/^ {2}- /gm).length, 1, r.out);
    }
    const rc = run(machine({ llvmRcFrom: 'llvm-18' }));
    assert.equal(rc.code, 1);
    assert.match(rc.out, /llvm-rc is \S+\/llvm-18\/bin\/llvm-rc, the image pins 20\.1\.2/);
  });

  test('garage\'s cargo tools off a pin the image sets fail (the arm64 stand-in sets EXPECT_NEXTEST, EXPECT_LLVM_COV, EXPECT_DENY)', () => {
    const pinned = { EXPECT_NEXTEST: '0.9.149', EXPECT_LLVM_COV: '0.9.1', EXPECT_DENY: '0.20.2' };
    assert.equal(run(machine({ env: pinned })).code, 0);
    const off = run(machine({ env: { ...pinned, EXPECT_NEXTEST: '0.9.150', EXPECT_LLVM_COV: '0.9', EXPECT_DENY: '0.20.20' } }));
    assert.equal(off.code, 1);
    assert.match(off.out, /cargo-nextest is 'cargo-nextest 0\.9\.149', the image pins 0\.9\.150/);
    assert.match(off.out, /cargo-llvm-cov is 'cargo-llvm-cov 0\.9\.1', the image pins 0\.9$/m);
    assert.match(off.out, /cargo-deny is 'cargo-deny 0\.20\.2', the image pins 0\.20\.20/);
  });

  test('an expectation that is not set is not checked', () => {
    const mc = machine({ env: { EXPECT_CHROME: '', EXPECT_GPUI: '', EXPECT_XWIN: '', EXPECT_SCCACHE: '', EXPECT_NODE_MAJOR: '' }, tools: { lsof: null, clang: null, sccache: 'echo "sccache 9.9.9"', node: 'echo v1.0.0' } });
    assert.equal(run(mc).code, 0);
  });
});
