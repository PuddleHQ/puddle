# Direct SSH: the switch

Direct SSH means Puddle opens an SSH way into a workspace that the user's own tools can use:
desktop VS Code Remote-SSH, other IDEs, a terminal `ssh`, `scp`, `sftp`. Puddle cannot tell these
apart, because the bridge only relays an encrypted stream, so one switch covers all of them.

Why it is a switch: desktop editors over SSH let code in the workspace run commands on the user's
computer and read the editor's secrets (a signed-in GitHub token). The browser editor does not.

1. Each workspace has an "Allow direct SSH" setting (`direct_ssh`), off by default. A global default
   (`workspace_defaults.direct_ssh`, also off) applies to workspaces that set none; a workspace's own
   value wins.
2. While it is off for a workspace, Puddle opens no SSH endpoint for it, and writes no ssh config
   entry (an entry that was there goes when the switch goes off, or the workspace stops). The check is `HostWorkspaces::direct_ssh_allowed`; anything that opens a way in must
   call it first. A settings document that cannot be read counts as off.
3. A change applies at once to a running workspace: the endpoint opens or closes without a restart.
   Nothing inside the workspace can change the setting.
4. A desktop attach of a running workspace with the switch off is refused with 409 ("direct SSH is
   off for this workspace; allow it first"). The browser editor and Puddle's own port forwards do
   not use the SSH endpoint and are never affected.
5. Turning the switch on, for one workspace or as the global default, shows the trust text first
   and changes nothing until the user confirms. Turning it off needs no question.
6. A workspace with direct SSH on is shown as "Trusted" on its card and its page. The API reports
   it as `direct_ssh` on the workspace. The old `first_connect_notice_due` field is deprecated and
   always `false`.
7. The setting is in the connect step, the workspace's Settings tab and the global Settings page.
8. Puddle keeps its own ssh config file, `ssh/config` in its data folder, with one `Host
   puddle-<id>` entry per running workspace that has direct SSH on: the workspace's session user (`agent` by default; `root` for a
   workspace made to run as root), the
   `puddle ssh-bridge` as `ProxyCommand`, and a login key that only Puddle holds
   (`ssh/login_ed25519`; the host gives the runtime only its public half). The entry never uses the
   user's own keys or ssh agent. Puddle rewrites the whole file from what is running, and empties
   it when it starts, so an entry never outlives its endpoint. `<id>` is the workspace's id, which
   never changes; the name the user gave the workspace is display text and is in no host name, file
   name or key, so renaming a workspace touches none of this.
9. The one change to the user's own `~/.ssh/config` is an `Include` line for that file at its top,
   written when the first entry is about to be, which is after the user confirmed the trust text
   (it says so). Everything else in the file stays byte for byte, a symlinked config is followed and
   its permissions kept, and a line already there is enough when it comes before the file's first
   `Host` or `Match` line. A config that cannot be read or written, is read-only, is a link to a file
   that is not there, or was saved by another program meanwhile is reported as a problem on the
   workspace; nothing is overwritten.
10. The host key of a workspace's sandbox is remembered in a file of Puddle's own, named by the workspace's id, and
   forgotten when the endpoint is a new one, since a rebuilt sandbox has a new key, and kept when an
   attach finds the endpoint the entry already names.
11. "Open in VS Code" runs VS Code's `code` command on the workspace's ssh host
    (`--folder-uri`, or `--file-uri` for the multi-root file). It refuses with the reason when
    direct SSH is off, the endpoint or entry is missing, or `code` is not found or fails.
12. A direct SSH that is on but not usable (no endpoint, no login key, an entry that cannot be
    written) is a problem on the workspace, with the reason, until it works or the switch goes off:
    the "Trusted" mark is never the only thing the user sees.
13. Reload Window in desktop VS Code reconnects to the workspace's running VS Code server and leaves a
    terminal process in the workspace running, with Remote-SSH's default `remote.SSH.useLocalServer` off and
    with it on. The runtime keeps the `setsid` children of a session that ends, and the server is one, as
    on any Linux host with Remote-SSH. The process ends when the workspace stops. Puddle does not change
    that setting.
14. One workspace's endpoint serves at most 128 SSH clients at once (each holds a connection on the computer and an SSH
    connection in the workspace). A 129th gets a refusal that says there are too many open sessions; it works again as soon as
    one of the others ends.
