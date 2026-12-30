# Manual tests

> **The web window is gone (30 December 2026, roadmap 1706).** Until the GPUI version there is no app to build, install or start from this
> source. The steps about the window, the tray and updates are for the released web version (1.0.x) and stay as the list of what the GPUI version
> has to show; the steps about the server work as they are.

Some behaviour depends on the operating system, the GPU or the real engine and cannot be covered by the fake-engine tests, the
browser build with the mock backend, or Tauri's mock runtime: installing a real engine build, loading a real model, GPU use,
the tray, the service and updates. Run this checklist on each platform (Windows, macOS, Linux) before a release, against a
release build (see [releasing](releasing.md)). Automated coverage is described in [development](development.md).

Write down the platform, GPU, build (version and tag) and anything that differs from the expected result. **Only macOS on Apple
Silicon has been run for real so far** (section "Real-model smoke test", all steps passed with Metal `b11669`); Windows, Linux,
CUDA and Vulkan are unverified until these tests are run there and recorded.

Conventions: `PW=http://127.0.0.1:11435`, `PITWALL_KEY` is a key from pairing or **Create app**, `MODEL` is the id of the test
model below (`qwen3.5-2b-q4_k_m`). Use a separate data folder for a clean run: `PITWALL_HOME=/tmp/pitwall-test`
(on Windows a temp folder) when starting `pitwall-server` by hand. Never use real confidential content in prompts.

## Real-model smoke test (every platform)

The test model is **Qwen3.5 2B Q4_K_M** (about 1.3 GB), from the starter catalog
(`unsloth/Qwen3.5-2B-GGUF`). Delete it afterwards (Models > Library > Delete) if you do not want to keep it.

| # | Steps | Expected |
|---|-------|----------|
| 1 | Fresh data folder. Start Pitwall. `curl -s $PW/x/v1/health` | `{"ok":true,"name":"pitwall","apiVersion":1,"serving":"serving",...,"loadedModels":0}`. `discovery.json` exists in the data folder with the port. |
| 2 | llama.cpp installs itself: open the llama.cpp page (or the Dashboard) at once and note the suggested build (Metal on a Mac; CUDA/Vulkan/CPU elsewhere). | A banner "Installing llama.cpp..." with progress shows the GitHub host; a model download started meanwhile stays Queued. When it ends the card shows tag `b11669`, the devices found and "Self-test passed". The folder `engines/<id>/` contains `llama-server`, its libraries and `build.json`; no `.new` folder is left. |
| 3 | Models > Discover. Find Qwen3.5 2B, check the verdict (Fits), Download the Q4_K_M. | Progress, speed and host `huggingface.co` (or its CDN host). Verifying appears at the end. The model appears in Library as `qwen3.5-2b-q4_k_m` with capabilities chat and json. |
| 4 | Compare the file's SHA-256 with the one Hugging Face shows on the file page (`shasum -a 256 <file>` or `Get-FileHash`). | Identical. (Pitwall already checked it; this confirms the check is meaningful.) |
| 5 | Apps & keys > Create app "smoke" with defaults. Copy the key. `curl -s $PW/v1/models` without a key, then with `-H "Authorization: Bearer $PITWALL_KEY"`. | 401 with "a valid Pitwall API key is required..." without; with the key the model is listed. |
| 6 | OpenAI, not streamed: `curl -si $PW/v1/chat/completions -H "Authorization: Bearer $PITWALL_KEY" -H 'Content-Type: application/json' -d '{"model":"'$MODEL'","messages":[{"role":"user","content":"Say hello in five words."}]}'` | 200 with `choices[0].message.content`, `usage` token counts, and headers `x-pitwall-model: qwen2.5-0.5b-instruct-q4_k_m`, `x-pitwall-engine: llama.cpp`, `x-pitwall-chosen-by: explicit` and `x-pitwall-cold-start-ms` (the model was loaded for this request). The Dashboard shows the model loaded with an idle countdown. |
| 7 | OpenAI, streamed: same with `"stream":true` and `curl -sN`. | `data: {...}` chunks arrive incrementally, a usage chunk, then `data: [DONE]`. |
| 8 | Anthropic: `curl -s $PW/v1/messages -H "x-api-key: $PITWALL_KEY" -H 'Content-Type: application/json' -d '{"model":"'$MODEL'","max_tokens":64,"messages":[{"role":"user","content":"Say hello."}]}'` and again with `"stream":true`. | A `message` object with `content[0].text` and `stop_reason`; the stream shows `message_start`, `content_block_delta` events and `message_stop`. No cold-start header the second time (model already hot). |
| 9 | Ollama: `curl -s $PW/api/chat -H "Authorization: Bearer $PITWALL_KEY" -d '{"model":"'$MODEL'","stream":false,"messages":[{"role":"user","content":"Say hello."}]}'`; then without `"stream":false` | One JSON object with `message.content` and `done:true`; the streamed form is NDJSON lines ending with `"done":true`. `curl -s $PW/api/ps` lists the model with an expiry. |
| 10 | JSON-schema output (OpenAI `response_format` and Ollama `format`, see the [user guide](user-guide.md#openai-compatible)). | The content parses as JSON and has the required keys, every time. |
| 11 | `auto:` selection: `"model":"auto:chat,fast"` and `curl -s $PW/x/v1/select -H "Authorization: Bearer $PITWALL_KEY" -d '{"model":"auto:vision"}'` | The first answers with `x-pitwall-chosen-by: capabilities`; the second is 404 "no installed model offers vision ..." (the test model has no projector). |
| 12 | Speed: note `timings` in the Requests page for a 200-token answer. | Tokens per second is shown. Reference: about 213 generated tokens per second on an M4 Pro with Metal. Record your own number with the machine load next to it. |
| 13 | Requests page and Dashboard. | Every request above is listed with app "smoke", endpoint, priority, queue time, time to first token and tokens. The prompt text is not shown. |
| 14 | Quit the app (not the server). Repeat step 6. | Still answers: the server runs without the window. |
| 15 | Delete the model and the app. | The model file is gone from `models/`; `GET /v1/models` is empty; the key no longer works (401). |

## Memory and queue

| # | Steps | Expected |
|---|-------|----------|
| 16 | Settings > Memory > Low memory preset (release after 2 minutes). Make one request, then wait 2.5 minutes. | The Dashboard countdown reaches zero; the event feed says "Released <model> (Idle)"; `GET /api/ps` is empty. |
| 17 | Send another request. | It answers (a cold start): `x-pitwall-cold-start-ms` is present again. |
| 18 | Pin the model (Keep loaded), wait past the idle time. | It stays loaded. Unpin. |
| 19 | Start a long generation (`max_tokens` 2000), and meanwhile open the dashboard "..." menu and choose Release memory. | The busy model is **not** released; it is after the answer ends. |
| 20 | Pause serving, send a request. | 503 "Pitwall has paused serving. Resume it in Pitwall's window or tray menu." Resume; requests work. |
| 21 | Send 6 simultaneous requests with `X-Pitwall-Priority: batch` and one interactive. | The interactive one starts first; all complete; `GET /x/v1/jobs` shows the queue while they run. `DELETE /x/v1/jobs/<id>` for a queued one cancels it. |
| 22 | Load a model that does not fit (a large model on a small machine). | The verdict says Won't fit before download; if forced, the request fails with `insufficient_memory`, the machine does not start swapping. |
| 23 | Kill the `llama-server` process of a loaded model. | Within about five seconds the event feed says the engine exited unexpectedly and is restarting in 1 s; the model is loaded again by itself and the Dashboard shows no problem. Pitwall itself is unaffected. |
| 23a | Kill it again each time it comes back, six times within ten minutes (the delays double: 1, 2, 4, 8 s). | After the sixth the Dashboard shows the model with "keeps crashing", the reason and a Retry button; a request for it gets an error saying Pitwall stopped restarting it. Retry loads it again. |
| 23b | Memory pressure: with a model loaded and idle, fill memory with another program (macOS `memory_pressure -l warn`; Linux `stress-ng --vm 1 --vm-bytes 90%`; Windows: open many large apps) until the OS reports pressure. | Within five seconds the idle model is released with reason pressure (event feed); a busy model is not touched. |
| 23c | Idle context: set a model's release time to 2 minutes (Models > Release when idle), use it once and wait 70 seconds. | The event feed says the context was cleared and the weights stay loaded; after two minutes the model is released. |
| 23d | Start Pitwall a second time (double-click the app again; Windows/Linux also launch from the command line). | No second tray icon appears; the existing window comes to the front (rebuilt if it was closed). Autostart at login while it is already running changes nothing. |

## llama.cpp, packs and failures

| # | Steps | Expected |
|---|-------|----------|
| 24 | Install a second build (for example CPU next to the GPU one) and select it, then Roll back. | The active build changes each time and chat requests keep working. |
| 25 | Disconnect the network midway through a model download, reconnect, start it again. | The message says the part is kept; the download resumes (same `.part` file) and ends verified. |
| 26 | Start an install with the network disconnected. | The install fails with a message naming the network. No finished file is left behind. Reconnect. |
| 27 | Put a broken `bad.models.toml` (for example no `id`), an old `x.engine.toml` and a valid `*.models.toml` in `packs/`; restart the server. | Models > Discover shows the problems for the two bad files naming what to fix; the valid pack still loads. |
| 28 | Fresh data folder, network disconnected: start Pitwall. | The Dashboard and the llama.cpp page say llama.cpp could not be installed because the network is unreachable, with **Retry**. Reconnect and press Retry: it installs. |
| 28f | Put a folder `engines/pack-llamafile/` with any file in the data folder and open the llama.cpp page. | "Left over from an older version" lists llamafile with its size; nothing is deleted until you press **Remove llamafile**. |
| 28g | Settings > General > When you quit Pitwall: choose *Stop serving*, load a model, then choose Quit in the tray menu. | The engine process ends, the service stays registered, and after opening Pitwall again the Dashboard says Serving. *Ask each time* shows the dialog with Remember my choice. **Quit and stop serving** does it whatever the setting says. |

### Engine pins, rollback and capability gating

| # | Steps | Expected |
|---|-------|----------|
| 28a | On the llama.cpp page, click **Pin** on an installed build. | The button turns violet and says **Pinned**; the card says automatic choice is off; a toast names loaded models that keep their engine until loaded again. Click it again: back to automatic. |
| 28b | In Models, pin one model to a different build with its build menu. | The row shows "pinned to <build> <tag>". Unload and load it: the Dashboard process uses that build. Choose "follows global choice": back to normal. |
| 28c | Pin a build, then delete its folder under `engines/` (or remove it on the llama.cpp page) and restart. | The llama.cpp page shows "Install it on the llama.cpp page, or remove the pin"; a chat request answers 503 `engine_pin_unavailable` with that message; unpinning fixes it. |
| 28d | Install a second build, select it, then click **Roll back**. | The button names the earlier build and asks first; after confirming it is pinned for all models. Damage a build's `build.json` to `"self_test":"failed"` and the button is gone with the reason shown. |
| 28e | Use a build older than the floors in `capabilities.json` (edit a build's `build.json` tag to `b4000` for the test) and send a request with tools, an image, or a JSON schema. | 503 `engine_build_too_old` in the OpenAI, Anthropic (`overloaded_error`) and Ollama shapes, naming the build needed. **Features** on that build lists them as "Needs bNNNN". `GET /x/v1/models` moves those capabilities to `unavailable`. |
| 28f | Corrupt `engine-pins.json`, restart. | Pitwall starts; the backup is used (or no pins) and the Events list says the pins file was damaged. |

## Caching

Needs a build with caching (ADR 0019) and a small real model. Use `temperature: 0` for every request below.

| # | Steps | Expected |
|---|-------|----------|
| C1 | Send the same chat request twice with an app that has Cache responses off. | Both answers carry `X-Pitwall-Cache: bypass`; Requests shows two model runs. |
| C2 | Turn Cache responses on for the app; send the request twice, once streamed and once not. | First `miss`, then `hit` with the same text; a streamed hit arrives in several chunks; the hit shows no queue time and no model load (unload the model first to check); the Dashboard shows one hit and one miss. |
| C3 | Add `Cache-Control: no-cache` (then `no-store`). | `bypass`; the model runs; nothing new is stored. |
| C4 | Send with temperature 0.8 and no seed, then with a seed. | Without a seed `bypass`; with a seed the second identical request is a `hit`. A request with tools is always `bypass`. |
| C5 | Enable the cache on a preset instead (app off) and use the preset's name as the model. | `miss` then `hit`. |
| C6 | Two apps, both opted in, send the same request. | The second app gets a `hit` (answers are shared). An app that has not opted in gets `bypass`. |
| C7 | Cancel a streamed request midway, then repeat it. | `miss` (a cancelled answer is not stored); the repeat completes and the next one is a `hit`. |
| C8 | Settings > Caching: set the response expiry to 1 hour, check "Expires after"; with a debug clock or by editing `created` in a copy of `cache.sqlite`, make an entry older than that and repeat the request. | The expired entry is not served (`miss`) even before the clean-up; "Next clean-up" shows a time; after it ran the entry count drops. |
| C9 | Set a tiny size limit (for example 1 MiB), then make many distinct requests. | The size in use stays under the limit; the oldest-unused entries go first. |
| C10 | Delete the model (or change the engine pin) and repeat a cached request after reinstalling. | `miss`: entries for the removed model or old build are gone or unused. Editing the preset drops its entries at once. |
| C11 | Clear now; clear for one app; clear for one model. | The entry count and size drop; other apps' entries stay for the per-app and per-model clears. |
| C12 | Embeddings: send `input` with 3 texts, then 5 texts including those 3. | The second call computes only 2 (check the engine log or Requests) and returns 5 vectors in order; the vectors of the 3 are identical. |
| C13 | Switch storage to Memory only and restart; switch back to On disk. | Memory entries are gone after restart; with disk they survive a restart. `cache.sqlite` has owner-only permissions (`ls -l`). |
| C14 | Quit Pitwall, overwrite `cache.sqlite` with garbage, start it. | It starts; the damaged file is renamed aside (`cache.sqlite.corrupt-...`); the cache is empty and works. Make the data folder read-only for the file: the cache uses memory and Settings says why. |
| C15 | Slot affinity: with 2 or more slots, hold a conversation of 3 turns with a long system prompt (cache responses off). | Request details show `cachedTokens` growing on turns 2 and 3; usage shows prefix tokens. A parallel unrelated request does not evict it. |
| C16 | Keep warm on a preset: chat, unload the model, chat again. | The second load restores slot state (`slots/` has a file); the first answer has cached tokens. Changing the preset removes the file. |

## Pairing and security

| # | Steps | Expected |
|---|-------|----------|
| 29 | `curl -s -X POST $PW/x/v1/pair -d '{"name":"Pair test"}'` | 202 with `pairingId`, a `pollToken`, a six-digit `code`, `expiresInSecs: 300`. The Dashboard and Apps & keys show the same code and name. |
| 30 | Poll `GET $PW/x/v1/pair/<id>` (header `X-Pitwall-Pair-Token: <pollToken>`; without it the answer is `denied`) before approving, approve with a limited permission set (one model, 5 requests per minute), poll again, poll a third time. | `pending`; then `approved` with a `pw_...` key; then `approved` with `key: null` and "the key was already delivered". |
| 31 | Use the key with a model it is not allowed, and 6 requests in a minute. | 403 "this app may not use the model ..."; 429 "rate limit: at most 5 requests per minute ..." with `Retry-After`. |
| 32 | Deny a second request; let a third expire for 5 minutes. | `denied`. |
| 33 | `curl -s $PW/v1/models -H 'Host: example.com' -H "Authorization: Bearer $PITWALL_KEY"` and with `-H 'Origin: https://example.com'`. | 403 "this request's Host header is not a local address..." and 403 "requests from web pages on other sites are refused". |
| 34 | From another computer on the LAN, connect to `http://<this computer's address>:11435`. | Connection refused: the server listens on loopback only. |
| 35 | Revoke the key in Apps & keys (the key row's "..." menu), repeat a request. | 401. |
| 36 | Check `admin.key` permissions (`ls -l`, or `icacls` on Windows). | Readable only by the owner. |
| 37 | Search the logs (`logs/`) for a word from one of your prompts. | Not found. |

## Service, tray and updates

| # | Steps | Expected |
|---|-------|----------|
| 38 | First run (no service installed, nothing asked before): the window opens with "Run Pitwall's server in the background?". Choose Run in the background (or later use Settings > Background service > Install service; Remove service undoes it). macOS: approve in System Settings > General > Login Items (macOS 13 or later). Windows: the administrator (UAC) prompt, installed with the NSIS installer `Pitwall_<version>_x64-setup.exe`. Linux: no prompt (a systemd user unit). "No thanks" is remembered; "Not now" asks again next time. Start at login is a separate switch in Settings > General (your OS's login item). Check the service: Windows `sc.exe query Pitwall`; macOS `launchctl print gui/$(id -u)/net.decryptology.pitwall.service`; Linux `systemctl --user status pitwall.service`. | The service runs; `GET /x/v1/health` answers. |
| 39 | Kill the server process. | The OS restarts it within about 10 seconds (Windows: recovery actions at 10 s, 60 s, 5 min; systemd `RestartSec=10`; launchd KeepAlive). The window reconnects. |
| 40 | Log out and in (Linux: with `loginctl enable-linger $USER` the server also runs with nobody logged in). | The server is running again without opening the app. |
| 41 | Close the window; use the tray/menu-bar icon > Open. Repeat three times; on macOS also use the Dock icon. | The window reopens with content every time (never blank). Quit from the tray exits the app; the server keeps running. Linux with no tray: closing the window quits the app only. |
| 41a | Close the main window (⌘W / Ctrl+W, so it is destroyed). Open the tray popover and press **Open Pitwall**; close the window again, have an app wait to pair (the popup's notice) and press its **Review**; then, with a model update on offer, add the Updates widget (⋯ > Customize widgets…) and press its row. | Each time the main window is rebuilt and comes to the front, on the Dashboard for Open Pitwall and a pairing's Review, on Models for the Updates row; the popover closes. With the window already open (behind another app) the same buttons bring it forward and switch its screen. |
| 41b | In the popover's ⋯ menu choose **Customize widgets…**; with Settings already open on another page, choose it again. Add Downloads, drag a widget, remove one and press Undo, then press the tray icon again. | Settings opens at the Tray popup page (an open Settings window is pointed there, not just focused); the preview beside the list changes with every edit; the popup shows the same layout after reopening and after restarting Pitwall. |
| 41c | With the default widgets, stop the server (kill it, or stop the service). | The popup's pill says No answer, one red notice says the server is not answering, the widgets keep their last readings marked as paused, and nothing is blank; when the server returns, the notice goes and the readings are live again within seconds. |
| 42 | Install a newer build over the old one while the server is idle (and once while a request streams). | The server restarts itself onto the new program only when idle; the streaming request finishes first; `version` in `/x/v1/health` changes; models reload on demand. |
| 43 | Uninstall the service. | The server stops; the data folder, models and keys stay. |

## Update

Local only: these run on the maintainer's machines and VMs and never in CI (no VM, no real service and no signing key in
CI). Machines: a **Tart macOS** VM, a **Win11 ARM** VM in Fusion and an **OrbStack Linux** machine (Ubuntu with systemd and a
desktop session for the AppImage). Take a snapshot of every VM before the first step and restore it between sections.
Use a throwaway data folder only where a step says so; never real confidential content in prompts or fixtures.

**Setup for the updater tests (sections B to D).** Never use the family key. Make a test key pair
(`npx tauri signer generate -w $TMP/test-updater.key`, scratch folder, not in a repo). Build two installers of one commit
with a build-time override: 1.1.0-rc (the "old" one) and a test 1.1.1 (bump the version only in the working copy), both with
`createUpdaterArtifacts` and the test public key (`TAURI_UPDATER_PUBKEY` and `tauri build --config` as in
[releasing](releasing.md)), the endpoint pointed at the VM-local feed (`--config` override of `plugins.updater.endpoints`,
for example `http://10.0.2.2:8099/latest.json`, a build for tests only and never published). Write `latest.json` by hand
from the 1.1.1 installers and their `.sig` files (the script that wrote it is gone, roadmap 1706), and serve the folder with
`python3 -m http.server 8099` on the host. The committed config keeps `pubkey` empty; do not commit the overrides.

### A. By hand: 1.0.3 to 1.1.0 (service kept, re-registered once)

Pitwall 1.0.x updates do not look at the new feed, so this is the path every existing user takes.

| # | Platform | Steps | Expected |
|---|----------|-------|----------|
| U1 | All | Install the published 1.0.3 build, pair an app, load a model, note `GET /x/v1/health` (`version` 1.0.3) and the models and keys listed. Leave the service installed. | Baseline recorded. |
| U2 | macOS | Install 1.1.0 over it (drag to Applications, replace). Open the app. | The app opens; on the first start it repairs the service registration once (Settings > Background service shows "Repaired" or running); Login Items lists Pitwall; no second repair on the next start. |
| U3 | Windows | Run the 1.1.0 `...-setup.exe` over 1.0.3 (no uninstall first). | The installer stops the `Pitwall` service, replaces the files, registers and starts the service again; `sc.exe query Pitwall` shows RUNNING. |
| U4 | Linux | Install the 1.1.0 `.deb` over 1.0.3 (`sudo apt install ./pitwall_1.1.0_amd64.deb`); separately replace an AppImage. | `systemctl --user status pitwall.service` is active with the new binary path; the AppImage case points the unit at the stable copy. |
| U5 | All | `GET /x/v1/health`; list models, keys and apps; send one chat request. | `version` is 1.1.0; models, keys, apps and settings are the same as in U1; the request is answered. |
| U6 | All | Restart the OS and log in. | The service is running without opening the app, still registered exactly once (no duplicate login item, service or unit). |

### B. Updater install: 1.1.0-rc to a test 1.1.1

| # | Platform | Steps | Expected |
|---|----------|-------|----------|
| U7 | All | Install the 1.1.0-rc test build (signed with the test key, feed on the host). Help > Check for updates… (the Updates window). | "1.1.1 is available" with the release notes; the check made one GET of `latest.json` and nothing else (watch the host's server log). |
| U8 | All | Choose Install, then **Cancel** while the download runs; repeat and cancel at the very start; then watch the "Installing" phase. | The download stops, the state returns to "1.1.1 is available", nothing is half-installed, the app and the server still run 1.1.0-rc; Install works again afterwards. During "Installing" Cancel is unavailable (disabled, with the reason), because an install cannot be undone half-way. |
| U9 | All | Install, with a streaming request running through the server. | The download and the install finish; the app restarts. The server does not restart until it is idle: the stream completes first, then the server restarts once onto the new binary (no restart while requests, queued jobs or downloads are active). |
| U10 | All | Afterwards `GET /x/v1/health`, then Help > Check for updates…. | `version` is 1.1.1; "You have the latest version"; models, keys and settings unchanged. |
| U11 | All | Serve a `latest.json` whose `.sig` was made with a different key (or edit one byte of the installer). | The install is refused with a signature message; the old version keeps running. |
| U12 | All | Stop the host feed, then check for updates. | A clear "could not check" message and a next step; no crash, no retry loop. |

### C. Windows specifics

| # | Steps | Expected |
|---|-------|----------|
| U13 | While the service runs, start the updater install (U9). Watch `sc.exe query Pitwall` during the install. | The NSIS pre-install hook stops the service (`pitwall-server.exe uninstall`), the files are replaced without a "file in use" error, the post-install hook registers and starts the service again, and the server runs in the logged-on user's session. |
| U14 | Run the installer silently (`/S`) over a running install. | Same result; no dialog; a failed registration is silent but visible in Settings > Service. |

### E. Uninstall leaves nothing behind

| # | Platform | Steps | Expected |
|---|----------|-------|----------|
| U16 | macOS | Quit Pitwall, Settings > Background service > Remove service, move the app to the Trash. Check `launchctl print gui/$(id -u)/net.decryptology.pitwall.service`, Login Items, `ps aux \| grep pitwall`. | No launch agent, no Login Item, no process. The data folder (`~/Library/Application Support/Pitwall`) stays only if the user keeps it; deleting it by hand leaves nothing under `~/Library` (check `Caches`, `Preferences`, `Logs`, `Saved Application State` for `pitwall`). |
| U17 | Windows | Uninstall from Settings > Apps. Check `sc.exe query Pitwall`, `Get-Process pitwall*`, Task Scheduler, the Run keys and `%ProgramFiles%\Pitwall`. | The service is removed, the processes are gone, no scheduled task or Run entry, the install folder is gone. `%APPDATA%\Pitwall` stays (models, keys) until deleted by hand. |
| U18 | Linux | Remove the `.deb` (`sudo apt remove pitwall`) and delete the AppImage. Check `systemctl --user status pitwall.service`, `~/.config/systemd/user`, `~/.config/autostart`, `ps`. | No unit, no autostart entry, no process; only the data folder remains. |

Record the platform, build versions and each result in the release notes' verification status ([releasing](releasing.md)).

## UI

| # | Steps | Expected |
|---|-------|----------|
| 44 | Walk every screen (Dashboard, Models, llama.cpp, Apps & keys, Requests, Playground, Benchmarks, Settings, tray popover) in light and dark and with the system theme changing. | Readable, no clipped text, status colours always with words or shapes; keyboard focus rings visible; text is not selectable except where it should be (log text, ids). |
| 45 | Disconnect the server (stop it) while the window is open. | Panels show an inline error with Retry, never an endless skeleton. |
| 46 | Run a chat in the Playground, cancel it midway. | Generation stops; the job leaves the queue. |
| 47 | Benchmarks > Run on the test model, then quit and start Pitwall again. | A tokens-per-second figure appears and is still listed after the restart (`benchmarks.json` in the data folder). |
| 47a | Settings > Privacy > Keep request content on, make a request that contains a fake key (`pw_` followed by 30 letters), open it in Requests. | The prompt and the answer show; the key is shown as `[redacted]`; turning the setting off keeps no new content; restarting Pitwall empties the list. |
| 47aa | Settings > Pitwall: switch **Serve other devices on your network** and press ⌘W (Ctrl+W) within 500 ms. Open Settings again (⌘, / Ctrl+,). Repeat with **Requests at once**: type a new number without pressing Enter or Tab, then ⌘W within 500 ms. Repeat both once more and quit the app (tray > Quit) instead of ⌘W, then start it and open Settings. | The switch and the number show the new values each time; `GET /x/v1/health` (or the Dashboard) agrees. After a quit the next Settings window sends the edit it found unsent (it is never older than ten minutes). |
| 47ab | Make Settings refuse one change: stop the server (`launchctl kill`/`sc.exe stop`/`systemctl --user stop`, before the OS restarts it) and change **Port**. Start the server again, change **When you quit Pitwall**, then press ⌘W (Ctrl+W). | The banner says "Port could not be saved: <the server's reason>" with **Undo port change** and Retry. Once the server is back the quit choice saves while the port stays refused (not sent again until Retry or a new edit). ⌘W does not close at once: the window says "Port was not saved: <reason>" with Close anyway and Keep editing. |
| 47b | Help > Check for updates… (the Updates window) (a build with an updater key only). | Nothing is contacted until you press the button; with an update, Install and restart. A build without a key says "Not configured". |
| 47c | Make a few requests with an app's key, then Apps & keys > that app > Usage over time. Switch 24h, 7d, 30d and Tokens, Requests, Peak memory. | Totals match the requests made; the chart has one bar per period; peak memory equals the size of the model that served them (Models shows its memory); the Dashboard's Usage by app chart shows the same app, and its legend link opens the app. |
| 47d | Set Requests per day to 3 for the app and make 4 requests; then set Memory share to 1 percent and make another. | The 4th answers 429 "this app has made its 3 requests for today ..."; the Limits list shows "Limit reached"; at 80 % (the 3rd of 4, or 2.4) a "Close to the limit" warning and one event appear; the memory share answers 403 naming the model's MiB and the share. Raising the limits lets requests through again. |
| 47e | Quit Pitwall, damage `usage.json` (write `{ not json`), start it. | It starts; the app's usage comes back from `usage.json.bak` (at most 30 s older); with both damaged the charts start empty. |
| 47f | Models > Presets > New preset: name `try-it`, serves from the test model, temperature 0.2, system prompt "Answer in one word." Then `curl` a chat with `"model":"try-it"` and a user message only. | The editor shows "Would serve" the test model before you save; the answer carries `X-Pitwall-Alias: try-it`; `GET /v1/models` lists `try-it`; Requests shows the row "via try-it" and the details "Preset asked for / Resolved to". Sending your own system message or temperature in the request leaves the preset's out. |
| 47g | Delete the test model (Models > Library), then repeat the `curl` with `try-it`. Edit the preset to an installed model. | 404 "the preset "try-it" points to the model ..., which is no longer installed"; the list says "Model removed"; after the edit the request works. |
| 47h | Quit Pitwall, damage `presets.json` (write `{ not json`), start it. | It starts; the presets come back from `presets.json.bak`; with both damaged the list is empty and the Dashboard events say so. |
| 47i | Models > Library > Slots of the test model. Pick 1, then 8; drag Context per slot. | Each choice says "adds ~X GB"; the table lists 1, 2, 4, 8 slots with memory, longest context and Fits/Tight/Won't fit in words; the answer under it says how many slots fit at the context. |
| 47j | Save 4 slots, send a request, then `ps`/Dashboard. Then save 1 slot while a long request is running. | The Dashboard says "4 slots"; with 1 saved during a request the model stays loaded and keeps 4 slots ("applies the next time it loads"); after Unload and a new request it runs with 1. More simultaneous requests than slots wait in the Jobs queue. |
| 47k | Quit Pitwall, write `slots = 99` under the model's `[models.prefs.<id>]` in `settings.toml`, start it. | It starts; the model uses the default slots; other settings are kept. |
| 47l | Settings > Model updates. Look at the switch, then turn it on and pick Every day. | It starts off; the text says only repository ids of models you downloaded are sent to huggingface.co. After turning it on a check starts within seconds and "Last checked" appears; the next check is about a day away. |
| 47m | Download a small model from a Hugging Face repository, then (with a copy of its file listing changed, or after the repository publishes a new file) press Check now; on a machine where nothing changed press it twice. | Unchanged: "Checked: your models are up to date." and a second press within a minute says to wait N seconds. With a newer file or a higher quantisation that fits: a banner on Models, "Update available: ..." on the row, a line on the Dashboard and an entry in the tray. |
| 47n | Press Get it on a notice, then Cancel; press it again and Download. | The dialog names the file, its size and `huggingface.co`; Cancel downloads nothing (Downloads stays empty); Download starts the normal download and the notice goes. A newer revision replaces the file only after verification. |
| 47o | Dismiss one notice and Remind me in a week on another; restart Pitwall; Check now. | Both stay hidden; the dismissed one comes back only if Hugging Face offers something different. |
| 47q | Quit Pitwall, damage `model-updates.json` (write `{ not json`), start it; also delete one model's `.origin.json`. | It starts; an event says the notices file was damaged and started empty (or it is restored from `.bak`); Check now rebuilds it; the model without a record is compared by size. |
| 48 | Reduced-motion and large-text settings of the OS. | Animations are off; layouts survive. |

## Command line

| # | Steps | Expected |
|---|-------|----------|
| 29 | With Pitwall running run `pitwall status`, `pitwall ps`, `pitwall models`, each also with `--json`. | Tables for people, the server's JSON with `--json`; no key appears in any output. |
| 30 | `pitwall pull unsloth/Qwen3.5-2B-GGUF/Qwen3.5-2B-Q4_K_M.gguf`; interrupt it with Ctrl-C and run it again. | Progress on stderr naming `huggingface.co`; the second run resumes; the Models page shows the same download. With the network disconnected: exit code 4 and a message naming `huggingface.co` (not "server not running"). |
| 31 | `pitwall load <model>`, `pitwall ps`, `pitwall unload <model>`; load a model larger than the free memory. | Loaded, listed, released; the oversized load exits with 4 and says to unload another model. |
| 32 | `pitwall keys create cli-test --new`, then `export PITWALL_API_KEY=...; pitwall chat <model> "Say hi"`. | The key is printed once on stdout; the answer streams to stdout. `pitwall keys` shows only the id and prefix. |
| 33 | `pitwall keys revoke cli-test <key-id>`, then chat again. | The chat fails with exit 1 and a message about the key. |
| 34 | Quit Pitwall (and stop the service), run `pitwall status`; run `pitwall frobnicate`. | Exit 3 with "start the Pitwall app"; exit 2. |
| 35 | On a machine without the Pitwall app, put the server's `admin.key` in a file and run `pitwall --key-file <file> status` and with `PITWALL_ADMIN_KEY`. | Both work; `pitwall status --key abc` is refused with exit 2. |

Automated: `cargo test -p pitwall-cli` runs the unit tests and `tests/cli.rs`, which starts the built binary against a fake
local server on an ephemeral port with a temp data folder.

## Per-platform extras

- **Real-engine automated run (any platform):** `PITWALL_LLAMA_E2E=1 cargo test -p pitwall-server --test llama_e2e` downloads the
  pinned engine build and a tiny model into a temporary folder, asks one chat question and deletes everything. It is off in CI.
- **macOS (13 or later):** install from the `.dmg` (unsigned: right-click > Open the first time, or allow in System Settings > Privacy and
  Security); the Metal build uses the GPU (`--list-devices` shows `MTL0`).
- **Linux:** install the `.deb` and run the AppImage; with an NVIDIA card check `nvidia-smi` shows the process under the CUDA
  build, with an AMD/Intel card the Vulkan build; in a container without a GPU only the CPU build works. The AppImage's temporary
  mount must not be used by the service (the unit points at a stable copy).
- **Windows:** install with the NSIS installer (SmartScreen warns while it is unsigned: More info > Run anyway); the service
  `Pitwall` shows in `services.msc`; over Remote Desktop the window and server both work; the `llama-server.exe` processes run
  without a console window and at below-normal priority.
