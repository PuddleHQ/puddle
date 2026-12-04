# Sandboxing the VM process on Linux

Date: 2026-11-12
Verdict: **DRAWBACKS** (details at the end). A seccomp allowlist of 105 system calls plus `no_new_privs` and a
Landlock ruleset ran the whole Linux VM test suite on a kernel with Landlock, and the seccomp part ran it on a
kernel without. But Landlock is missing or partial on kernels Puddle supports, and a Landlock denial reads as a
plain "Permission denied". The ruleset that passes still lets the VMM list every directory and connect to any Unix
socket the user can, and every workspace shares one writable msb home. A wrapper around the runtime binary also
breaks the tools that inspect that binary.

This is research. No product code changed.

## The problem

On Linux, a workspace's VM runs in `msb machine`, the msb runtime process that hosts libkrun's VMM. The msb SDK
inside Puddle starts it with the user's full rights. Its only isolation is a new session (`setsid`). There is no
seccomp filter, no `no_new_privs`, no Landlock and no namespace. libkrun carries a `SIGSYS` handler for seccomp
faults but never registers it, and it installs no filter. The VMM emulates the virtio-fs server, block through
imago, balloon, console, vsock and rng. A guest that finds one bug in any of these devices runs code as the user,
with the user's files, sockets and credentials in reach. libkrun's own security model says the virtio-fs export is
no sandbox for the VMM and recommends confining the VMM with the host's own controls.

## How this was measured

- **Debian 13 host with KVM.** Proxmox kernel `7.0.14-6-pve`, an LXC container, 40 cores, 128 GB, glibc 2.41.
  Landlock is compiled in but off at boot there, so `landlock_create_ruleset(..., LANDLOCK_CREATE_RULESET_VERSION)`
  returns `EOPNOTSUPP`. The host runs every other check of the project, so its load moved between 14 and 66
  during the runs.
- **GitHub's `ubuntu-24.04` runner.** Kernel `7.0.0-1017-azure`, Landlock ABI 8, glibc 2.39. The runs are
  43124052972, 43125575850, 43128284029, 43130416957, 43132444937, 43134451798, 43138168063, 43141914756,
  43145505130 and 43156687358 of the `vm-linux` workflow, on a research branch that never lands. A step after the
  runtime download installs the prototype. The baseline is the scheduled develop run 43006488632, where 168 of 168
  tests passed.
- **WSL2.** Kernel `6.6.114.1-microsoft-standard-WSL2`, Landlock ABI 3, no `/dev/kvm`. It measured Landlock
  behaviour and path-walk cost only.
- The msb runtime is the pinned fork release `v0.7.12-puddle.3`, with libkrun fork tag `msb_krun-v0.1.42-puddle.1`.
  It is the glibc build the releases ship, dynamically linked, and it needs glibc 2.34 or later.
- The VM test suite is the repository's own, using `vm-linux`'s selection. The host ran 176 tests, the CI selection
  plus the soak tests. CI ran 168.
- **Prototype.** `msb-jail` is a throwaway C program outside the product. It is installed in place of the `msb`
  binary, with the real binary renamed beside it. It carries a copy of the real binary's `.msbver` section, because
  the SDK reads the runtime version from that section and treats a script (`#!`) as an older runtime with another
  launch contract. It has two modes.
  - `strace` runs the runtime under `strace -D -f -ff -tt -y`. The `-D` form keeps the runtime's process id, which
    the SDK checks.
  - `jail` sets `no_new_privs`, applies a Landlock ruleset, installs a seccomp allowlist, then `exec`s the real
    runtime. A syscall outside the allowlist meets one of two outcomes. Either it goes to a supervisor process
    through `SECCOMP_RET_USER_NOTIF`, which logs the thread, syscall and arguments and then lets the call run (log
    mode) or fails it with `EPERM` (deny mode), or it kills the process (`SECCOMP_RET_KILL_PROCESS`). The supervisor
    gets the listener with `pidfd_getfd` through a shared page, so the wrapper makes no filtered call before the
    supervisor holds it.
  - `SECCOMP_RET_LOG` was not usable. Its records go to the kernel audit log, which an unprivileged user or an LXC
    container cannot read. The user-notification supervisor is the log mode that works without root.

## 1. What the VM process needs

The whole suite ran under `strace` on the Debian host. 172 of 176 tests passed. The four failures come from
strace's cost and its own exit code, and section 7 lists them. The suite made 1,454 runtime launches and 9,233
threads.

**Processes.** The SDK starts one `msb machine --name … --config-fd 96 --lifecycle-lock-fd 99 --parent-watch-fd 97`
per sandbox. Before that it probes the binary with four to nine short `msb __launch-protocol` runs per start. The
`machine` process starts no other process. The msb **CLI** does, because `msb run` forks and `setsid`s the VMM, and
Puddle's doctor test boot uses it.

**System calls.** The suite made 107 distinct calls. Three of them (`ptrace`, `alarm`, `pause`) came only from
strace's own attach attempts. `listxattr` came only from a CI run, described below. Removing the three and adding
`listxattr` gives 105. Per thread role, named by the name each thread gives itself:

| Thread | Calls | What it does that matters |
|---|---|---|
| main | 80 | creates the VM (`/dev/kvm`), sockets (`agent.sock`, `control.sock`), SQLite, the trampoline root, `memfd_create` for the init binary, `pidfd_open` |
| vCPU (`fc_vcpu N`) | 23 | `ioctl(KVM_RUN)` (4.9 M calls), `clock_gettime`, `write` to eventfds, `sched_yield`, `futex` |
| virtio-fs (`fs worker`) | 37 | `openat2` (`RESOLVE_BENEATH`), `statx`, `getxattr`/`setxattr`, `renameat2`, `unlinkat`, `mkdirat`, `utimensat`, `preadv`/`pwritev` |
| block (`block worker`, `virtio-blk-writer`) | 27 + 14 | `preadv`, `pwritev`, `fdatasync`, `fallocate`, `ftruncate`, `sync_file_range` |
| vsock (`vsock muxer`, `vsock reaper`) | 19 + 12 | `recvfrom`, `sendto`, `epoll_*` on the host Unix sockets of the routes |
| console (`console port`) | 18 | `read`, `write`, `poll` |
| VMM event loop (`vmm worker`) | 16 | `ioctl` on the VM fd (interrupt routing), `sched_yield` |
| control, log, parent watch, SQLite, tokio workers | 12 to 65 | `accept4`, `recvmsg`, `rename`, `fsync`, `clock_nanosleep`, `mremap` |

No thread used `io_uring_*`, `userfaultfd`, `bpf`, `perf_event_open`, `ptrace`, `mount`, `unshare`, `setns`,
`keyctl`, `add_key`, `process_vm_*`, `execveat`, `kexec_*`, `init_module`, `chroot` or `pivot_root`. `execve`
appears only once per launch, as the wrapper's own exec of the runtime. The appendix has the full list.

**KVM ioctls.** The runtime uses 22 distinct KVM ioctls. On `/dev/kvm` it uses `GET_API_VERSION`, `CREATE_VM`,
`GET_MSR_INDEX_LIST`, `CHECK_EXTENSION`, `GET_VCPU_MMAP_SIZE` and `GET_SUPPORTED_CPUID`. On the VM it uses
`CREATE_VCPU`, `SET_USER_MEMORY_REGION`, `SET_TSS_ADDR`, `ENABLE_CAP`, `CHECK_EXTENSION`, `IRQFD`, `IOEVENTFD` and
`SET_GSI_ROUTING`, which made 158,000 calls for MSI routing updates. On each vCPU it uses `RUN`, `SET_REGS`,
`GET_SREGS`, `SET_SREGS`, `SET_FPU`, `GET_LAPIC`, `SET_LAPIC`, `SET_MSRS` and `SET_CPUID2`. The only other ioctls
are `TCGETS` on `/dev/null` and `FIONBIO`.

**Files.** The runtime opens these:

- the msb home (database, image cache, sandbox folders, `run/` sockets and lock files);
- the guest share and every read-only mount source, including a checkout's `.git` outside Puddle's folders, the
  one mount source that may lie anywhere;
- `/dev/kvm`, `/dev/null`, `/dev/urandom` and `/dev/shm/msb-met-*`, a metrics segment shared with the SDK;
- the runtime folder (`libkrunfw.so.5`), `/etc/ld.so.cache`, `/etc/resolv.conf`, `/etc/microsandbox/managed.json`
  (msb's administrator config) and the system libraries;
- in `/proc` and `/sys`, `self/fd`, `self/maps`, `self/mountinfo`, `self/cgroup`, `meminfo`,
  `sys/kernel/random/boot_id`, `sys/kernel/pid_max`, `sys/vm/dirty_background_bytes`, `sys/vm/overcommit_memory`,
  `devices/system/cpu/online` and the cgroup `cpu.max` files.

The passthrough file server opens `/` itself as a directory and resolves every share path beneath it with
`openat2(RESOLVE_BENEATH)`, then reopens files through `/proc/self/fd/N`.

**Sockets.** The runtime binds Unix stream sockets (`agent.sock`, `control.sock`) and connects to the host sockets
of the vsock routes. Two UDP sockets `connect` to `192.0.2.1:443` and `2001:db8::1:443` as a route probe and send
nothing. Two ICMP datagram sockets fail with `EACCES` because of the host's `ping_group_range`. These four come only
from tests that turn on msb's own user-mode network, which Puddle keeps off. There is no TCP connect or bind.
`memfd_create` for the guest init binary is the only anonymous file.

**Features covered.** Live balloon and free-page reporting, root-disk grow live and offline, trim, snapshots,
restore of an unheld volume, capture and the DNS stub, git over HTTPS and SSH, SSH attach and the desktop attach,
the browser editors, extra shares and checkouts, port forwards across a restart, nested Docker and Docker-in-Docker,
the kind warning, 2,000 concurrent guest connections, 256 parallel vsock downloads, flood caps, the doctor and the
soak tests (15 minutes idle SSH, 5 minutes host pause).

## 2. Seccomp

- **Who could install it.** libkrun has no filter of its own, and its `SIGSYS` handler, inherited from
  Firecracker, is never registered. msb installs none. So Puddle has to add it, in one of three places. A launcher
  can apply it before `exec` (the prototype), a patch in the msb fork can apply it at the start of `msb machine`,
  or a patch in the libkrun fork can apply it per thread. BoxLite applies a Firecracker-style filter around libkrun
  and reports that it had to widen its entries to whole syscalls to make libkrun work.
- **Size.** The runtime needs 105 syscalls. The filter is 217 BPF instructions with a linear compare. The kernel's
  seccomp cache (Linux 5.11 and later) answers a syscall that the filter always allows without running the
  program, so the hot calls (`ioctl`, `futex`, `read`, `write`) cost nothing extra.
- **Per thread.** Only code inside the process can do this, because a thread inherits its filter at `clone` and
  can only narrow it. A vCPU thread needs 23 calls, so a second filter at thread start in the libkrun fork would
  shrink what a vCPU-side bug reaches. A launcher can only give every thread the union.
- **Arguments.** A filter can narrow `ioctl` by request number to the 22 KVM requests plus `TCGETS` and `FIONBIO`.
  A launcher can do that, but it was not tried. A filter can narrow `socket` by family. It cannot narrow `clone3`,
  because the `clone3` flags are in memory and seccomp cannot read memory. The usual answer is to fail `clone3` with
  `ENOSYS`. glibc then falls back to `clone`, whose flags a filter can check, so it can refuse `CLONE_NEWUSER`.
- **What `exec` costs.** A filter applied before `exec` must allow `execve`. Inside msb, the runtime could add a
  second filter after start that refuses `execve`, `clone` with `CLONE_NEW*` and the socket families it never uses.
- **Variance.** The runtime links against the host's glibc, so its syscalls follow the user's distribution. A newer
  glibc starts to use new calls, for example `clone3` (glibc 2.34), `rseq` (2.35), `fchmodat2` (2.39) and the vDSO
  `getrandom` (2.41). On the Ubuntu runner (glibc 2.39) the suite made only one call that the Debian 13 host (glibc
  2.41) had not made. That call was `listxattr`, from the virtio-fs thread, because a guest listed extended
  attributes in that run. So the set also depends on what the guest does. The file server turns guest requests
  into host calls, and a request the suite never sends, such as an attribute list, a copy range or a lock, can need
  a call no trace saw. The allowlist has to come from the file server's request handlers, not only from traces.
  Ubuntu 22.04 (glibc 2.35, kernel 5.15), Fedora, Arch and a musl build were not measured. A static musl runtime
  would fix the set at build time, but msb `dlopen`s `libkrunfw`, which a static binary cannot do.
- **How a missing syscall shows.** With `KILL_PROCESS` the VMM dies with `SIGSYS` and nothing names the call,
  because the audit record needs root. With `ERRNO` the call fails, and the runtime reports whatever that failure
  causes, far from the cause. Two forms are diagnosable. One is `SECCOMP_RET_TRAP` with libkrun's handler
  registered, which logs the syscall number and exits and needs the fork. The other is a user-notification
  supervisor that names the call, as in the prototype. That needs Linux 5.5 or later, and 5.6 for the
  `pidfd_getfd` hand-off the prototype uses.
- **Drift.** A new msb or libkrun version, a new Rust standard library or a new host glibc can change the set. Once
  the filter is in the runtime, the vm-linux job is the drift test. The prototype ran it in deny mode, so a missing
  call fails a test and the supervisor names it. The job covers only the CI runner's glibc.

## 3. no_new_privs, Landlock and namespaces

- **`no_new_privs`.** No side effect was found. The runtime runs no set-user-id helper, such as `newuidmap`,
  `fusermount` or `sudo`; `sudo` in the guest is the guest's own. Landlock needs `no_new_privs` or `CAP_SYS_ADMIN`.
- **Landlock per kernel.** ABI 1 arrived in Linux 5.13, 2 in 5.19 (`REFER`), 3 in 6.2 (`TRUNCATE`), 4 in 6.7
  (TCP bind and connect), 5 in 6.10 (device `ioctl`), 6 in 6.12 (abstract Unix socket and signal scoping) and 7 in
  6.15 (audit logging). Later ABIs add pathname Unix sockets (9) and UDP (10). The Debian/Proxmox host has Landlock
  **off** (`EOPNOTSUPP`). WSL2 6.6 has ABI 3, and the Ubuntu runner (7.0) has ABI 8. Ubuntu enables Landlock by
  default since 22.04, whose first kernel, 5.15, has ABI 1, which means file rules only. A distribution or a custom
  kernel can leave Landlock out of the LSM list.
- **What the ruleset needs.** This ruleset passed on the Ubuntu runner:
  - read and execute on `/usr`, `/lib`, `/lib64`, `/etc`, `/proc`, `/sys` and the runtime folder;
  - read on `/dev/urandom`;
  - read and write on `/dev/null`, `/dev/shm` and the msb home;
  - device `ioctl` on `/dev/kvm`;
  - per launch, every path the launch config names: the database, log, runtime, run and sandbox folders,
    `libkrunfw` and each mount source, read-only when the mount is;
  - **read-directory on `/`**, because the file server opens `/` as a directory.

  The ruleset handles TCP bind and connect and allows neither. It scopes abstract Unix sockets and signals. Two
  inputs exist only at launch, the msb home and the mount sources, since a checkout's `.git` can be anywhere. The
  prototype parsed them out of the launch config. msb itself has them as typed fields.
- **The trial-and-error, on CI.** Each step took one CI run. The config descriptor is `--config-fd 96`, not 3 (146
  tests failed). `/` must be listable (130 failed, all with `trampoline rootfs: Permission denied`). Mounts are
  `tag:/host/path[:ro]` strings (7 failed). The doctor copies the runtime binary and clears the environment (2
  failed). No failure named Landlock.
- **Without Landlock.** The prototype logs "unavailable" and starts with seccomp and `no_new_privs` only. The
  whole host suite ran that way. A kernel with a lower ABI gets the rights it knows, following the best-effort rule
  of the kernel documentation. On ABI 3 or less there is no network rule, no device `ioctl` rule and no scoping.
- **User and mount namespaces.** This alternative was not prototyped. A private mount namespace could show the
  VMM only its own folders, which closes the directory listing and Unix-socket gaps below. But Ubuntu 23.10 and
  later restrict unprivileged user namespaces. An unconfined process gets a namespace without capabilities unless
  an AppArmor profile allows it, and root must install that profile. `/dev/kvm` and the share folders would have
  to be bind-mounted in, and file ownership inside a user namespace changes what the file server sees as owner.
  None of this was measured.

## 4. Where it goes and who owns it

| Option | Effort | Upstream | After an msb upgrade | Notes |
|---|---|---|---|---|
| Launcher binary in place of `msb` (the prototype) | 2 to 3 days | none needed | the wrapper stays; its launch-config parsing can drift | must copy the `.msbver` section at build time (a script wrapper changes the launch contract); must be found by the doctor, which copies the runtime binary and clears the environment; must allow `execve`; one filter for all threads |
| Patch in the msb fork, start of `msb machine` | 3 to 4 days | likely (msb has no sandbox; as an opt-in) | rebased with the fork | the launch config is typed, so the ruleset is exact; can register libkrun's `SIGSYS` handler, add a second filter after start (no `execve`) and narrow vCPU threads; covers the doctor's and the CLI's VMM too |
| Patch in the libkrun fork, per thread | 2 days on top of the msb patch | possible (Firecracker-style filters) | rebased with the fork | seccomp only; libkrun does not know the paths |
| SDK spawn hook (`pre_exec` in the msb SDK) applying rules Puddle computes | 2 to 3 days | possible | rebased with the fork | no second binary; Puddle owns the ruleset; still one filter, `execve` allowed |
| `systemd-run --user` with `SystemCallFilter`, `ProtectHome` and the like | not viable | n/a | n/a | needs a systemd user instance (none in many containers); the SDK passes descriptors (config, locks, pipes) and checks the child's process id, which a transient unit breaks |

The Windows study (`2026-11-vm-sandbox-windows.md`) reached the same conclusion. Both platforms need a hook in the
SDK spawn path.

## 5. What it costs

Two machines ran the same five guest workloads per variant, interleaved per round. Each guest was alpine 3.20 with
2 vCPUs and 1 GiB, and each time is a whole `msb run` including boot. The workloads:

- `boot` runs `true`;
- `fs-read` is a `dd` of a 1 GiB file from a read-only share;
- `fs-meta` is an `ls -l` of 20,000 files on the share and a `cat` of 11,111 of them;
- `blk-write` writes 1 GiB to the root disk with `fsync`;
- `build` copies, tars, gzips and untars `/usr` on the root disk. It is light, because alpine's `/usr` is small.

Medians in seconds:

| Workload | Ubuntu runner: none | seccomp + nnp | + Landlock | Debian host: none | seccomp + nnp |
|---|---|---|---|---|---|
| boot | 1.18 | 1.17 (−0.7 %) | 1.21 (+2.2 %) | 1.83 | 1.67 (−8.5 %) |
| fs-read | 4.61 | 4.60 (−0.2 %) | 4.60 (−0.2 %) | 3.06 | 3.29 (+7.3 %) |
| fs-meta | 6.72 | 6.86 (+2.2 %) | 6.84 (+1.8 %) | 6.05 | 6.16 (+1.8 %) |
| blk-write | 7.65 | 7.68 (+0.5 %) | 7.65 (0.0 %) | 7.85 | 7.79 (−0.9 %) |
| build | 1.23 | 1.23 (+0.3 %) | 1.24 (+0.9 %) | 1.68 | 1.66 (−1.4 %) |

- **The runner.** It has 4 vCPUs, was quiet and ran 5 rounds, so it gives the clean measurement. Every range is
  within 3 % of the base except `fs-meta`. There the seccomp variants are 1.8 to 2.2 % slower, and the ranges do
  not overlap (6.70 to 6.81 against 6.83 to 6.90). That workload is all virtio-fs requests, so it makes the most
  host system calls per second.
- **The host.** It ran 15 rounds and shares its 40 cores with every other check of the project (load 10 to 18).
  Its spread is ±20 % and the medians move both ways. It shows no slowdown above its noise and cannot resolve
  anything finer.
- **Per call.** A tight loop of `getpid`, `ioctl(FIONREAD)`, `open` and `close`, and `pread` ran before and after
  the 105-entry filter. On WSL2 the filter added 4 to 6 ns a call (`getpid` went from 54 to 59 ns). On the host
  the change was below the run-to-run noise. Its syscalls cost 650 to 840 ns inside the container, which already
  has a filter of its own. Landlock on WSL2 (ABI 3) added 190 ns per `open` of a file 14 directories deep, about
  19 %, and the file server pays that on each path lookup. The runner's `fs-meta` shows that Landlock costs
  nothing beyond seccomp there.
- **Memory and CPU.** The VMM's `VmHWM` and its user plus system time on the host were identical within 3 % per
  workload (`fs-meta` 174 MB and 2.83 s against 174 MB and 2.81 s). The prototype's kill mode has no supervisor
  process, and the logging supervisor of deny mode is idle unless it refuses a call.
- **Start-up.** The wrapper's own work, building the rules and the filter, took 0.5 to 1.4 ms per launch.
- **Old kernels.** Kernels before 5.16 turn on the speculative store bypass mitigation for every seccomp process
  by default (`spec_store_bypass_disable=seccomp`). That costs CPU-bound code more than the filter itself. The
  filter can opt out with `SECCOMP_FILTER_FLAG_SPEC_ALLOW`. The kernels measured here (6.6, 7.0) default to
  `prctl` and do not turn it on.

## 6. What it protects against

Assume a guest has code execution in the VMM. With the prototype's rules:

| Asset | Today | seccomp + nnp | + Landlock (ABI 8, as prototyped) |
|---|---|---|---|
| `~/.ssh`, browser profiles, any user file outside the rules | read and write | read and write | **refused** (verified on WSL2: `cat` of a file outside the rules is `EACCES`) |
| Puddle's token file and data folder (outside the msb home) | read and write | read and write | **refused** |
| Names of every file on the machine | listed | listed | **still listed** (read-directory on `/`) |
| Other workspaces' disks and the shared msb database | read and write | read and write | **still read and write** (one msb home for all) |
| The credential store (Secret Service over D-Bus), ssh-agent, a Docker socket, Puddle's own sockets | reachable | reachable | **still reachable** (pathname Unix sockets need ABI 9) |
| Other processes (signals, `ptrace`, `/proc/<pid>/mem`) | yes | `ptrace` refused; `/proc/<pid>/mem` left to Yama | signals scoped; tracing access to processes outside the sandbox refused |
| Network: TCP / UDP | yes | yes | TCP refused / UDP still open |
| Kernel attack surface: `bpf`, `io_uring`, `userfaultfd`, `keyctl`, `mount`, `unshare` | open | **refused** | refused |
| Running another program | yes | `execve` allowed (launcher) | only from the folders with the execute right: the system folders, and in this prototype also the writable msb home (a real ruleset drops execute there) |

**Escape chains from the earlier VM-escape review.** The guest-written root-disk journal attaches a host file as
a writable disk. The runtime opens that file, so Landlock refuses a file outside the msb home but not another
workspace's disk inside it. The balloon range bug and the device panics end in VMM code execution, which the table
above bounds. The resource floods are unchanged, because they use the runtime's own files and memory.

**Residual risk.** These stay open:

- the shared msb home and database;
- pathname Unix sockets, where D-Bus can run commands outside the sandbox through `systemd --user`;
- directory names;
- UDP;
- the 105 allowed syscalls with free arguments, `ioctl` included unless narrowed;
- a kernel bug reachable through `/dev/kvm`;
- every kernel without Landlock, which gets seccomp only.

## 7. Prototype runs

| Run | Where | Mode | Result |
|---|---|---|---|
| strace, whole suite | Debian host | trace | 172 of 176 pass; fails: vsock 256-download stall test, flood caps (slow under strace), doctor ×2 (exit 111 from strace's attach) |
| seccomp deny + nnp, whole suite | Debian host (no Landlock) | user-notify, `EPERM` | 173 of 176 pass; **no syscall of the runtime denied**; the 3 failures are the doctor (this early wrapper confined the CLI too, so the doctor's copy of the wrapper was refused `landlock_create_ruleset`, `seccomp` and `getppid` inside the outer filter); Landlock logged "unavailable" on every launch and the runtime started without it |
| seccomp kill + nnp, whole suite | Debian host (no Landlock) | `KILL_PROCESS` | **176 of 176 pass** in 7473 s; all 304 `machine` launches logged `default kill` and "landlock: unavailable"; the doctor's CLI ran unconfined (only `msb machine` is wrapped) |
| seccomp log + Landlock, iterations | Ubuntu runner | user-notify log | 22 → 38 → 161 → 165 of 168 as the ruleset grew (section 3) |
| seccomp deny + Landlock, final allowlist | Ubuntu runner | user-notify, `EPERM` | 166 of 168; no syscall denied; the 2 failures are the doctor's copy of the wrapper without its config |
| seccomp kill + Landlock | Ubuntu runner, two runs | `KILL_PROCESS` | **168 of 168 pass, both runs**; all 295 `machine` launches logged `landlock: ABI 8 enforced` and `default kill`; the doctor's CLI ran unconfined and its VMM confined |

In log mode on CI, before the allowlist took the strace union, the supervisor saw these calls outside the
allowlist: `renameat2`, `getuid`, `fallocate`, `shutdown`, `mremap`, `clock_nanosleep`, `syncfs`,
`restart_syscall`, `getsockopt` and `listxattr`. All but `listxattr` were in the host trace. With the final
allowlist, it saw none from the runtime on either machine.

## Verdict: DRAWBACKS

| # | Drawback | Severity | Workaround researched | How well proven | Open |
|---|---|---|---|---|---|
| 1 | Landlock, the part that protects the user's files, is off or partial on kernels Puddle runs on: off on the Debian/Proxmox test host, ABI 3 on WSL2 6.6 (no network rules, no device `ioctl` rule, no scoping), ABI 1 on Ubuntu 22.04 | high | best effort per ABI; seccomp and `no_new_privs` everywhere; Puddle names "the VM runs without file confinement on this kernel" as a problem and in the doctor, never a failed start | measured: the whole host suite passed with Landlock unavailable (176 of 176 in kill mode); ABI 3 and 8 measured | how many users run without it; the problem's wording and whether it is a setting |
| 2 | A Landlock denial is a plain `Permission denied` far from its cause; four CI rounds were needed to find the rules | medium | build the ruleset inside msb from the typed launch config (not by parsing it); a Puddle check before start that each mount source is inside the rules; Landlock's audit log (ABI 7) needs root | measured (CI rounds above) | none |
| 3 | The rules that pass let the VMM list every directory on the machine (read-directory on `/`), because the file server opens `/` as a directory | medium | fork patch: open the base with `O_PATH`, which `openat2` accepts as a directory and Landlock does not check | code read (`passthroughfs/unix/mod.rs`, `open_root_no_symlink`); not tried | the patch and a test |
| 4 | Pathname Unix sockets stay reachable until Landlock ABI 9: the session D-Bus (and through it `systemd --user`, which can start any command outside the sandbox), ssh-agent, a Docker socket, Puddle's own sockets | high | a mount namespace that hides `/run/user` (needs unprivileged user namespaces: restricted by AppArmor on Ubuntu 23.10 and later); an ABI 9 kernel; seccomp cannot filter by path, and the vsock routes need `connect` | not tried | the namespace route, and which kernel brings ABI 9 to users |
| 5 | Every workspace's VMM shares one writable msb home: disks of other workspaces and the shared msb database stay readable and writable | high | per-sandbox rules (own sandbox folder writable, image cache read-only) need msb to stop writing shared state from the runtime (the database, `run/` locks), or a home per workspace | code read and the ruleset that passed; not tried | an msb design change; the size of it |
| 6 | The syscall set follows the host glibc and the guest: one call (`listxattr`) appeared only when a guest listed attributes on CI | medium | derive the allowlist from the file server's request handlers plus the traces; a superset for glibc fallbacks (`clone`, `newfstatat`); a filter that names the call (user notification or libkrun's `SIGSYS` handler); vm-linux in deny mode as the drift test; a distribution matrix for glibc | measured on glibc 2.39 and 2.41 | Ubuntu 22.04, Fedora, Arch, arm64 |
| 7 | A wrapper binary breaks what inspects the runtime binary: the SDK's version section (a script wrapper changes the launch contract), the doctor (copies the binary, clears the environment) | medium | apply the controls inside `msb machine` (fork patch) or through an SDK spawn hook, not as a wrapper | measured (CI runs 43138168063, 43141914756; the shell-wrapper path from the SDK source) | none |
| 8 | A filter applied before `exec` must allow `execve` and gives every thread the union | low | a second, narrower filter inside msb after start (no `execve`; 23 calls on vCPU threads) | code read; not tried | the per-thread split |
| 9 | Cost: up to 2.2 % on the virtio-fs metadata workload (above the 3 % bar nowhere, but not zero) | low | `SECCOMP_FILTER_FLAG_SPEC_ALLOW` on kernels before 5.16 | measured on the runner (5 rounds) and the host (15 rounds, noisy) | Landlock's cost with deep share paths |
| 10 | Not measured: Ubuntu 22.04 (ABI 1), Fedora, Arch, arm64, a guest kernel with modules, the user-namespace route | unknown | the degrade path of drawback 1 | not measured | all of it |

**What could start now without these drawbacks.** An implementation row decides, and nothing is built. The
candidate is seccomp with the allowlist in this document plus `no_new_privs`, applied inside `msb machine` through
a fork patch, in a mode that names a refused call, with vm-linux as the drift test. It passed every VM test on both
machines. It costs 4 to 6 ns per system call, up to 2.2 % on the metadata-heavy share workload, and it needs no
kernel feature that might be missing. It does not keep a VMM exploit away from the user's files. That needs
Landlock, with drawbacks 3 to 5 solved first. On kernels without Landlock it needs something else, such as
namespaces, or nothing can be done.

## Appendix: the allowlist (x86_64)

The list has 105 calls, the union over the host suite under strace and the CI runs. `clone`, `setsid`, `wait4`,
`kill`, `uname` and `getgid` come from the CLI's `msb run` path, which the doctor uses. A `machine`-only list would
be a little shorter, but it was not measured separately.

```
accept4 access arch_prctl bind brk chmod clock_gettime clock_nanosleep clone clone3 close connect
dup dup2 epoll_create1 epoll_ctl epoll_wait eventfd2 execve exit exit_group fallocate fcntl
fdatasync flock fstat fsync ftruncate futex getdents64 geteuid getgid getpeername getpid getrandom
getsockopt gettid getuid getxattr ioctl kill listen listxattr lseek madvise memfd_create mincore
mkdir mkdirat mmap mprotect mremap munmap newfstatat openat openat2 pidfd_open pipe2 poll prctl
pread64 preadv prlimit64 pwrite64 pwritev read readlink readlinkat recvfrom recvmsg removexattr
rename renameat2 restart_syscall rseq rt_sigaction rt_sigprocmask rt_sigreturn sched_getaffinity
sched_yield sendmsg sendto set_robust_list set_tid_address setsid setxattr shutdown sigaltstack
socket socketpair statx symlink sync_file_range syncfs tgkill timerfd_create timerfd_settime umask
uname unlink unlinkat utimensat wait4 write writev
```
