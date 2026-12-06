Run `wx --help`, `wx GROUP --help` or `wx GROUP COMMAND --help` for the same information in the terminal. Commands print readable results; add `--json` for machine-readable output, including errors and progress. Event watches print one JSON event per line.

Flags win over environment variables, which win over saved settings (`wx config servers select`, `wx accounts select`, `wx profiles select`). Selecting a server or account doesn't sign in or connect. Two environment variables have no flag: `AGENT_WECHAT_TOKEN` holds the token itself (prefer `--token-file`), and `AGENT_WECHAT_NO_PROMPTS=1` hides one-time CLI notices (they are also hidden when `CI` is set).

## Shell completions

`wx completions SHELL` prints a completion script for `bash`, `zsh`, `fish` or `powershell`. Installing the npm package doesn't install completions. Re-run it after upgrading `wx` to pick up new commands.

```bash
# Bash (needs bash-completion; or add eval "$(wx completions bash)" to ~/.bashrc)
mkdir -p "${XDG_DATA_HOME:-$HOME/.local/share}/bash-completion/completions"
wx completions bash > "${XDG_DATA_HOME:-$HOME/.local/share}/bash-completion/completions/wx"

# Zsh (put ~/.zfunc on $fpath before compinit in ~/.zshrc)
mkdir -p ~/.zfunc && wx completions zsh > ~/.zfunc/_wx

# Fish
mkdir -p ~/.config/fish/completions && wx completions fish > ~/.config/fish/completions/wx.fish
```

In PowerShell, run `wx completions powershell | Out-String | Invoke-Expression` or add it to your `$PROFILE`.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Done, or queued with `--detach` |
| 1 | Other error (`operation_failed`); if it looks like a bug, run `wx feedback` to report it |
| 2 | Bad input or configuration |
| 3 | Can't reach the daemon |
| 4 | Token rejected or missing a scope |
| 5 | Login needed |
| 6 | Needs you: approve on the phone or scan the QR |
| 7 | Still running when the wait ended; check again later with `wx media-jobs get JOB_ID` or `wx account-operations get OPERATION_ID` |
| 8 | Unknown outcome (`needs_review`): don't resend |
| 9 | Failed |
| 130 | Interrupted (the daemon keeps working) |
