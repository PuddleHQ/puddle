# 10. Quality requirements

This section breaks the quality goals of section 1.3 down into a tree. Each leaf becomes a
scenario with a measurable bar and the test or CI job that checks it. The performance budgets are
in section 8.11 and are not repeated here. Section 11 lists the bars that are not met today.

## 10.1 Quality tree

The tree holds the five ranked goals of section 1.3 and two goals that every release is judged by
as a whole. Usability means a developer can do a day's work with the release, and efficiency means
it stays inside its budgets.

```mermaid
flowchart LR
    Q[Quality]
    Q --> C[Containment]
    Q --> T[Transparency]
    Q --> E[Explainability]
    Q --> D[Durability]
    Q --> P[Portability]
    Q --> U[Usability]
    Q --> F[Efficiency]
    C --> C1[No way out but the proxy]
    C --> C2[No real credential in the guest]
    C --> C3[Puddle's own endpoints unreachable]
    C --> C4[Boot files cannot be changed from the guest]
    T --> T1[Real concurrency and transfer sizes]
    T --> T2[No stall over 5 s]
    T --> T3[Real tools against real registries]
    T --> T4[Sleep and resume]
    E --> E1[Every refusal says why and the way out]
    E --> E2[One record per connection]
    E --> E3[Missing prerequisites named with the fix]
    D --> D1[Work survives rebuilds, restarts and upgrades]
    D --> D2[A working day without leaks]
    D --> D3[Git survives a power cut]
    P --> P1[Windows WHP and Linux KVM]
    P --> P2[Company networks]
    U --> U1[The usable bar, end to end]
    U --> U2[WCAG 2.2 AA]
    F --> F1[Budgets of section 8.11]
```

## 10.2 Quality scenarios

Each scenario names a stimulus, the response Puddle must give and the measure that decides it.
"Every PR" means the check runs on pull requests that touch the area. "Nightly" and "weekly" mean
scheduled runs on `develop` and runs by dispatch.

### Containment

| Scenario                                                                                                             | Required response and measure                                                                                                                                                                                                    | Checked by                                                                      |
| -------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------- |
| A root process in the guest kills the agent and speaks to the vsock route with its own client                        | It reaches only Puddle's proxy, which decides as for any request. Nothing leaves by another path                                                                                                                                 | `crates/puddle-host/tests/vm_hostile.rs` (Linux KVM and Windows WHP)            |
| Root in the guest remounts Puddle's boot files writable and writes to them                                           | No byte of the host's copy changes. As a negative control, the test's judge fails when the share is made writable                                                                                                                | `crates/puddle-compute-msb/tests/vm_hostile_boot.rs`, `mount_attack_control.rs` |
| A guest connects to the API, the pull proxy or another of Puddle's endpoints, with every local-destination toggle on | Refused. No toggle and no rule reaches Puddle's own endpoints                                                                                                                                                                    | `crates/puddle-netpolicy/src/guard/tests.rs`                                    |
| A tool signs in inside the workspace and the answer has a token Puddle cannot keep                                   | The login fails with a `502`, and the real token never reaches the workspace                                                                                                                                                     | `crates/puddle-logins` tests; `crates/puddle-host/tests/vm_logins.rs`           |
| A workspace sends a captured login's stand-in to another host, or another workspace uses it                          | The stand-in is not swapped there. It is worth nothing outside its workspace and host                                                                                                                                            | `crates/puddle-host/tests/vm_logins.rs`                                         |
| The guest's editor page loads an `img` or calls `fetch` for a host nobody allowed                                    | The request is refused or never leaves. The proxy's rules or a content security policy on the front's answers decide. Today the policy is missing, so the request leaves on the host's network (section 8.1, boundary crossings) | Not checked today. The case comes with the policy                               |
| A security-relevant change lands                                                                                     | It carries a hostile-guest test that treats everything from the guest as an attack                                                                                                                                               | [STANDARDS.md](../STANDARDS.md), "Testing"; review                              |

### Transparency

Every case has the same bar. Real high-concurrency workloads, and synthetic tests up to the
tools' widest, finish with zero failures and no stall over 5 s. A stall is a gap with no progress
on a stream. Each run measures throughput and reports it next to a direct connection.

| Scenario                                                                                   | Required response and measure                                               | Checked by                                                                                                              |
| ------------------------------------------------------------------------------------------ | --------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------- |
| 1 024 parallel connects through the proxy                                                  | All succeed, no stall                                                       | `crates/puddle-e2e/tests/transparency.rs`, in the Rust tests of `.github/workflows/ci.yml`                              |
| 1 000 requests in a row on one kept-alive tunnel                                           | All answered, the slowest reported                                          | same file                                                                                                               |
| 1 GiB up and 1 GiB down through the proxy                                                  | Every byte arrives with no stall, and throughput is reported against direct | same file                                                                                                               |
| A connection closed in one direction; a client reading 1 KiB a second for a minute         | The other direction keeps working, and the slow reader is not cut off       | same file                                                                                                               |
| A storm of 2 048 requests, each on its own tunnel; many HTTP/2 streams with a big download | All succeed                                                                 | same file                                                                                                               |
| The same shapes from inside a real guest with `curl`                                       | Same bar, through the agent and the vsock                                   | `vm_host_transparency_bar_curl_at_its_widest_through_agent_and_proxy` in `crates/puddle-host/tests/vm_host.rs`          |
| 256 parallel downloads in a guest                                                          | Every one completes with every byte, none goes 5 s without progress         | `vm_perf_vsock_256_parallel_downloads_complete_without_a_stall` in `crates/puddle-host/tests/vm_perf_vsock.rs`, nightly |
| 1 000 requests on one kept-alive connection from a guest                                   | The cost per request on Windows stays within 3 times the Linux figure       | `vm_perf_keepalive_request_costs_within_three_times_linux`, same file, nightly                                          |
| A cold `npm` install in a guest                                                            | Within 2.0 times the same install on the host                               | measured by hand; no standing test (section 11)                                                                         |
| apt, npm, pnpm, cargo, go and maven fetch cold from real registries, decrypted and spliced | They finish, and a failure becomes a new synthetic case                     | "real-tool radar" in `.github/workflows/full-test.yml` (non-blocking, by dispatch)                                      |
| The host sleeps for 5 minutes with a workspace busy                                        | The workspace and its connections carry on after resume                     | `vm_soak_host_sleep_fake_5_min` in `crates/puddle-host/tests/vm_sleep.rs`                                               |

### Explainability

| Scenario                                                     | Required response and measure                                                                       | Checked by                                                                                                                                       |
| ------------------------------------------------------------ | --------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------ |
| A tool connects to a host no rule covers                     | An immediate `403` whose body names the pending request and how to allow it, and a row in the Inbox | `crates/puddle-proxy/src/proxy/admit.rs` tests; the `usable` job                                                                                 |
| `ssh` to a host Puddle does not serve as a Git host          | An explicit refusal with the reason, not a bare "connection closed"                                 | the `usable` job in `.github/workflows/msi.yml`                                                                                                  |
| Any connection, allowed or refused                           | One audit record with the decision, the rule or block reason, and the workspace                     | `crates/puddle-store` audit tests; section 8.3                                                                                                   |
| A prerequisite is missing (hypervisor, runtime, disk, store) | `puddle doctor` and the first-run check name it and give the exact fix                              | `crates/puddle-doctor` tests; `vm_doctor_through_the_api_boots_a_test_machine_and_needs_the_token` in `crates/puddle-host/tests/vm_first_run.rs` |

### Durability

| Scenario                                                                                                                                    | Required response and measure                                                                                                                                   | Checked by                                                                                                                      |
| ------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------- |
| The installed app is upgraded from every published release with a workspace that has files                                                  | The workspace and its files are there after the upgrade                                                                                                         | jobs "upgrade (from <tag>, a workspace with files)" in `.github/workflows/msi.yml`, one per release                             |
| Puddle quits with workspaces running                                                                                                        | Each VM is trimmed within 30 s and stopped within 45 s. The volume and the root disk are kept                                                                   | `crates/puddle-lifecycle/src/shutdown.rs`; section 6.7                                                                          |
| A VM is killed during `git commit` or a large `git add`                                                                                     | The index is intact at the next boot                                                                                                                            | the power-cut measurement behind the Git settings (section 9.4.3); `crates/puddle-boot/src/plan.rs`                             |
| The user deletes a workspace                                                                                                                | Puddle first lists uncommitted changes, unpushed commits and stashes on its volume                                                                              | `crates/puddle-workspace` delete check                                                                                          |
| A working day: four busy workspaces, Inbox batches, a stop and start, a quit and start, a backup under load, a hard kill, then a night idle | No MAJOR finding, which means no leak, no growth against hour 0 and API latency within its bar. On Windows, the editor window closes after each close, 10 of 10 | `.github/workflows/soak.yml` and `soak-windows.yml` (weekly and by dispatch; a canary run proves the judge sees a planted leak) |
| Ten browser editor opens and closes                                                                                                         | No extension host left behind, and the memory comes back                                                                                                        | `vm_soak_browser_code_server_ten_opens_and_closes_*` in `crates/puddle-host/tests/vm_browser_editor.rs`                         |

### Portability

| Scenario                                                                      | Required response and measure                                 | Checked by                                                                                                                                                   |
| ----------------------------------------------------------------------------- | ------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| The same change on Linux KVM and on Windows WHP                               | The VM suites pass on both hosted runners                     | `.github/workflows/vm-linux.yml`, `.github/workflows/vm-windows.yml`                                                                                         |
| Three workspaces created at once                                              | Three machines, all stopped together at quit                  | `vm_three_workspaces_created_at_once_are_three_machines_and_stop_at_once` in `crates/puddle-host/tests/vm_first_run.rs`                                      |
| The installed app behind a company network: PAC, NTLM sign-in, TLS inspection | The whole usable run passes                                   | job "usable (behind the company network: PAC, NTLM sign-in, TLS inspection)" in `.github/workflows/msi.yml`; `.github/workflows/company-network-windows.yml` |
| Puddle on macOS                                                               | The doctor reports the system as unsupported, with the reason | `.github/workflows/macos.yml`; `crates/puddle-doctor/src/diagnose.rs`                                                                                        |

### Usability

The usable bar is the release bar a person would otherwise check by hand. CI runs it with no
person present. It covers install, create, approve, edit, build and push.

| Scenario                                                                                                                                                              | Required response and measure                                                                                                                          | Checked by                                                                                                                                                                     |
| --------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Install the unsigned per-user MSI on a clean Windows machine; upgrade it; uninstall it                                                                                | Each step succeeds without administrator rights. The upgrade keeps the data folder, and the uninstall leaves nothing outside Puddle's own data folders | job "msi install (install, start, boot a workspace, upgrade, uninstall)" in `.github/workflows/msi.yml` (`ci/msi-install-test.ps1`)                                                                      |
| Create a workspace from a Git remote, approve its first request in the Inbox, open the browser editor, run a real build, push over HTTPS with the injected credential | Each step succeeds in the installed app, driven through its window                                                                                     | job "usable (installed app: create, approve, editor, build, push)" in `.github/workflows/msi.yml` (`crates/puddle-app/e2e/usable.mjs`)                                         |
| Attach desktop VS Code to a workspace                                                                                                                                 | The checkouts show and the guest reaches the host as documented                                                                                        | `vm_vscode_attach_shows_the_checkouts_and_the_guest_reaches_this_computer_as_documented` in `crates/puddle-host/tests/vm_vscode.rs`, run by `.github/workflows/vm-windows.yml` |
| SSH to a Git host Puddle serves, and to one it does not                                                                                                               | The first works, and the second fails with the explicit message                                                                                        | `crates/puddle-host/tests/vm_git_ssh.rs`; the `usable` job                                                                                                                     |
| Every screen in both themes, by keyboard only                                                                                                                         | Zero axe violations at WCAG 2.2 AA, and every action is reachable by keyboard                                                                          | `ui/e2e` (the `ui-e2e` gate)                                                                                                                                                   |

### Efficiency

Section 8.11 lists the ceilings and the files that check them. They cover termination cost,
memory per connection, kept-alive round trips, API latency at volume, bundle size and the rules
screen at 1 000 rules. `.github/workflows/perf.yml` measures the proxy throughput and memory of the
release build nightly.
