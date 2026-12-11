# Logging

Puddle logs to stderr and to a file in its data folder (`logs/puddle.log`; the file rolls over at
8 MiB and one older file, `puddle.log.1`, is kept). This page says how much it logs, how to turn
that up, and how to send a log to someone who can read it.

## Levels

| Level | What it holds |
|---|---|
| `error` | Puddle could not do what you asked. |
| `warn` | Something was worked around or retried. |
| `info` | One line for each thing Puddle did or decided. This is the default. |
| `debug` | Detail for each step: workspace start and stop, each egress decision, each API request (method, path and status), Git requests and which identity covered them, SSH sessions and commands, start-up steps, the guest agent's connections. |
| `trace` | Everything `debug` has, plus byte counts and protocol steps. The log grows fast, so keep it on for a few minutes only. |

`debug` and `trace` never log a token, a password, a cookie, a header value, a request body or a
query string. That holds for Puddle's own code. A library Puddle uses may log more at its own
`debug` or `trace`, so the level you pick applies to Puddle's crates only; every other crate stays
at `info` unless you name it (`trace,hyper=debug` turns `hyper` up on purpose).

## Turning it up

There are two ways, and neither needs a new build.

- In the app, under Settings, This computer, Diagnostic log, Log detail. The level takes effect at
  once, with no restart, and is kept across restarts.
- By variable, for one run: start the desktop app with `PUDDLE_LOG=debug` set. The app reads
  `RUST_LOG` when `PUDDLE_LOG` is not set. The guest agent reads `PUDDLE_AGENT_LOG`. A level set this
  way wins over the setting in the app until Puddle restarts without it. A build with the dormant
  [`puddle serve`](serve.md) reads the same variable, and `puddle serve` also takes `--log <filter>`.

## Sending a log

After Puddle crashed or did not start, the next launch shows one notice in the main window with the
date, the first line of the reason for a failed start and an Export log bundle button. Dismissing it
records the newest crash, so the same one is not announced again.

Raise the level to `debug`, repeat the problem, then make a bundle:

- In the app, under Settings, This computer, Diagnostic log, Export log bundle.
- On the command line, with `puddle logs bundle [--output <path>]`. It takes `--data-dir` and
  `--config` to find the data folder, and prints where the file went.

The bundle is one `.tar.gz` with `info.txt` (the Puddle version, the platform and the level),
`settings.json`, the log files and any crash files (`crashes/`) and `startup-error.txt`; `info.txt` says
how many crash files it holds. A redaction step removes these from every text on its way into
the bundle: the value of any key named like a secret (`token`, `secret`, `password`, `api_key`, ...), an
`Authorization` or `Cookie` header, a `Bearer` or `Basic` credential, a word shaped like a known
token (GitHub, GitLab, npm, Slack, AWS, Anthropic keys, JSON web tokens), the user and password of
a web address and its query string, and your home folder (shown as `~`). Redaction is the second
defence; the first is that Puddle does not log secrets. The bundle still names your hosts, workspaces and
repositories, so read the bundle before you share it.

## For contributors

- Build a filter only through `puddle-log` (`ScopedFilter`, `init_logging`). A binary starts logging
  once, as early as it can, and calls `puddle_log::attach_log_file` when it knows the data folder.
- Use structured fields (`debug!(workspace = %id, host = %host, "egress decision")`). Log names,
  ports, counts, states and durations. Never log a value that came from a header, a body, a
  credential source or a settings secret; log which identity or source was used instead.
- Put a `debug!` where a failure would otherwise leave no trace: before and after a step that talks
  to the outside (the VM runtime, a credential source, the network) and at each decision. Leave
  `trace!` for per-chunk or per-frame detail.
- The redaction lives in `puddle-log` (`redact`, `redact_json`). A new kind of secret goes there with
  a test that puts the secret into a bundle and reads every file back (see the bundle test in
  `crates/puddle-log/src/tests.rs`).
