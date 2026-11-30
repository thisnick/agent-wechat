# Checks on a hosted Mac (Revyl)

Use `scripts/revyl/run.mjs` when a change needs a real macOS desktop and you don't have a Mac: alerts, windows, Keychain, or building and running the app. It starts a [Revyl](https://revyl.com) Mac, puts your checkout on it, runs a command inside the logged-in desktop session, takes screenshots, and stops the Mac. For Linux builds and tests use [Boat](../boat/boat.md), which is cheaper.

## Set up once

```bash
uv tool install 'revyl==0.2.113'   # or: pipx install 'revyl==0.2.113'
revyl auth login                   # approve in a browser; or set REVYL_API_KEY
revyl auth status
```

Macs need Revyl's Pro plan (a card, no monthly fee). `revyl billing status` shows the plan, usage and rate; set a monthly limit in Revyl's Billing settings.

## Run

```bash
# Start a Mac, run, stop it. The exit code is the command's, or non-zero if the Mac could not be stopped.
node scripts/revyl/run.mjs -- cargo clippy --locked --manifest-path packages/native-client-rust/Cargo.toml -p wechat-audio

# Screenshots: at 3 and 6 seconds after the command starts, and one when it ends
node scripts/revyl/run.mjs --setup none --shot work/a.png@3 --shot work/b.png@6 --shot work/end.png -- 'open -a TextEdit; sleep 8'

# Leave a Mac on while you iterate; it bills until you stop it
node scripts/revyl/run.mjs start --setup rust
node scripts/revyl/run.mjs --setup rust -- cargo clippy --locked --manifest-path packages/native-client-rust/Cargo.toml -p wechat-audio
node scripts/revyl/run.mjs shot work/now.png
revyl computer click "$(node scripts/revyl/run.mjs id)" --x 1213 --y 98   # click what a screenshot shows
node scripts/revyl/run.mjs stop
```

`--setup` installs the pinned Rust, Node and pnpm (`all`, about a minute), only `rust` or `node`, or `none`. `--help` lists the other options.

## How it works

- **Code:** the Mac fetches the public commit your branch is based on (`--base`, `origin/main` by default). Only the difference is sent, including uncommitted changes, with the same untracked-file rules as Boat (`work/` is left out; `--committed` leaves out uncommitted changes).
- **Desktop session:** commands start outside it on some Macs, where alerts and windows never appear, so the script always enters it. `$HOME` is `/Users/computer`.
- **Stopping:** a one-off run stops its Mac even when the command fails or you press Ctrl-C. If Revyl can't be reached, the run fails, says so, and `stop` tries again. Revyl also deletes the Mac after `--lifetime` (1 hour by default).

## Good to know

- **Never put secrets, signing keys or account data on it, and never sign in to WeChat.** Revyl may keep a recording of the desktop and the list of commands.
- The first alert from an app shows a permission request instead. Run the command once with `start`, hover the request, choose **Options > Allow** with `revyl computer move` and `click`, then run it again. Banners last about 5 seconds, so take several timed screenshots.
- Ctrl-C during a run on a Mac you left on doesn't end the command there. Use `stop`, or wait for it.
- Save screenshots under `work/`, which is never sent to the Mac.
- It's a virtual machine: don't use it to judge hardware video encoding, cameras, microphones or speed.
- Which image you get varies. Some Macs refuse `revyl computer upload`, `download` and live output, so output may appear only when the command ends and `--pull` may be limited to 1 MiB.
- "No Mac is free yet" is retried for five minutes.
