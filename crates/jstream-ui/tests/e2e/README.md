# jstream-ui end-to-end tests

## Purpose

The web UI tested in a real browser: [Playwright](https://playwright.dev/) drives a trunk build of `jstream-ui`
against a mock daemon. The UI's logic is tested natively against `MockEngine`; these tests cover what only a browser
shows: the page loading under the served Content-Security-Policy, the WebSocket client, the components wired to the
engine, and pointer and keyboard input. Nothing here ships.

## Map

- `mock-daemon/`: the test-only crate `jstream-ui-e2e`. It puts `jstream-control`'s `MockEngine` behind
  `jstream-server` on `127.0.0.1` with an ephemeral port, serves `dist/` from the same port, seeds a small studio and
  prints the page's URL first. Its flags and the seeded studio are in its rustdoc.
- `fixtures.js`: the fixtures and helpers every spec uses (a daemon per test, connecting, opening panels and
  dialogs, and routes that feed the page what the mock engine can't, such as meter ticks, source sizes and live
  data). Each helper's comment says what it does.
- `global-setup.js`: builds the mock daemon and checks that `dist/` exists. It does not run trunk.
- `playwright.config.js`: the browser and the run's settings.
- `specs/*.spec.js`: one file per area of the UI. Each opens with a comment saying what it covers.

## Invariants

- **One daemon per test**, with a random token, so tests share no state and run in parallel. A spec passes extra
  flags with `test.use({ daemonArgs: [...] })`.
- **Console errors fail a test.** Every console error and uncaught exception on a test's pages fails it unless the
  test allows that message. A Content-Security-Policy violation is a console error, so a style or script the policy
  refuses fails too.
- **The browser signs in as a person's does**: HTTP Basic with the token as the password, leaving the connect
  form's token field empty.
- **The harness stays out of the UI's layers.** `jstream-ui` (layer 3) may not depend on `jstream-server` (layer 4),
  not even for tests ([R-ARCH-002](../../../../docs/RULES.md#R-ARCH-002)), so the mock daemon is its own crate.
- `@playwright/test` is pinned exactly in `package.json` and `package-lock.json`.

## Testing

```sh
cd crates/jstream-ui && trunk build     # the page under test, into dist/
cd tests/e2e
npm ci --ignore-scripts                 # Playwright, from the lockfile
npx playwright test                     # builds the mock daemon, then runs every spec
```

Playwright needs a Chromium: point `JSTREAM_E2E_CHROMIUM` at one, or set `PLAYWRIGHT_BROWSERS_PATH` to a directory
holding the build this Playwright version expects. `JSTREAM_E2E_DAEMON` and `JSTREAM_E2E_DIST` name a prebuilt
daemon and page. A failed test keeps a trace under `test-results/` (`npx playwright show-trace <trace.zip>`).

CI's `ui-e2e` job builds the page as the `wasm` job does, installs Playwright with `npm ci --ignore-scripts` and runs
the tests in the runner's Google Chrome, so it downloads no browser. No test needs hardware.

## Pitfalls

- **Headless Chromium throttles a page that isn't in front** to about one animation frame a second. A test with a
  second client calls `bringToFront()` on the page it drives with drags or clicks that wait on frames.
- **The mock engine sends no ticks.** It runs no pipeline, so meters, stream stats, source sizes and live data come
  from the routes in `fixtures.js`. A ticking route re-sends its last tick every 100 ms, or the panel would blank
  the meters while a slow run is still asserting.
- **A browser flag needs its own browser.** A test that needs one (`wheel-chords.spec.js`'s real device pixel
  ratio) launches a browser from the same executable and checks console errors itself.
- **A request for `/favicon.ico` is ignored.** Chrome asks for it, but the page's icon is `icon.png`.
