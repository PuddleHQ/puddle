# 0006: Workspace storage, a named msb disk volume per workspace

Date: 2026-10-04

Status: accepted. The storage method, the seeding and the lifecycle were decided on 2026-10-04. The
requirements that came out of the measurement rerun (6 to 9) are built.

Evidence: workspace storage measurements on msb 0.7.6, rerun on 2026-10-04 with a sounder method.
The measurement record and raw logs predate this repository and are not published. The numbers that
decide it are below.

## Context

The original plan bind-mounted a Windows folder into the microVM as the workspace. On msb 0.7.6 that
does not work.

- It is broken. Every rename on a virtiofs bind of an NTFS folder returns `EIO` and breaks the
  folder until the sandbox restarts (upstream
  [#1638](https://github.com/superradcompany/microsandbox/issues/1638), open, not fixed in 0.7.6 or
  on the 0.7.7 and 0.8.0 prep branches). `git clone`, `checkout` and `init` fail 5 times out of 5,
  and so does every dotnet build. Host edits produce no inotify events in the guest, the tree is
  case-insensitive unless the folder is flagged, and a junction makes its whole folder unreadable.
- It is slow, apart from #1638. It is 26 times slower than native NTFS for `npm ci` (426 s against
  16 s), and 20 times slower for a warm `git status` and for creating small files. The acceptance
  bar was 2 times. Against a guest-local volume it is 64, 98 and 480 times slower.
  `stat-virt=off` does not fix it, because the virtiofs round trip into Win32 takes most of the
  time.
- Guest-local ext4 is fast. A named msb disk volume (ext4 on virtio-blk) is as fast as an owned
  disk, the rootfs and WSL2 ext4 on every workload, and faster than native NTFS with Defender: 2.4
  times for `npm ci`, 5 times for `git status`, 3.7 times for a checkout and 1.36 times for a cold
  dotnet build.
- The named volume behaves well. It survives `msb rm` and a recreate (same HEAD, clean `fsck`, a
  549-file manifest matches). msb refuses to attach it to a second sandbox while the first runs.
  ext4 replays cleanly after a VMM kill (10 out of 10). A sandbox with a volume is created in about
  1.2 s, the same as without one.

Three findings from the rerun put requirements on Puddle, not on the choice:

- Git with default settings lost HEAD in all 5 VMM kills. With `core.fsync=committed`, all 5 repos
  passed `git fsck --full`.
- With `core.fsync=committed`, host power loss lost no acknowledged commit (31 cuts of the disk
  behind the volume, 30 more with `added`), and `e2fsck` passed on the volume image after all 66
  cuts. Git's default lost the newest commits in the first cut. Two git files are not covered: the
  index (2 corrupt in 31 cuts with `committed`, none with `added`) and `HEAD` after a branch switch
  (1 zero-filled in 61 cuts; no `core.fsync` value syncs it). Neither loses a commit.
- Disk images never shrink when files are deleted. The volume still held 8.8 GB after `rm -rf` of
  everything, and `fstrim` in the guest brought it to 104 MB. msb mounts volumes without `discard`.
  The layered root disk refused `fstrim /` (`discard not supported`) and held 5.4 GB.

## Decision

1. Each workspace is a named msb disk volume, `ws-<id>` (ext4, `--mount-named
   ws-<id>:/workspace:kind=disk,size=N`), in Puddle's private `MSB_HOME`. Puddle bundles its own
   msb runtime, so its images and volumes never mix with an msb the user installed separately. No
   Windows folder is bind-mounted as the workspace.

   The `<id>` is Puddle's own: eight random lowercase Crockford base32 characters, the first a
   letter, picked at create and never given to a second workspace. A deleted workspace's id stays
   retired in Puddle's workspace list, and Puddle draws again when a new id meets a kept volume, a
   sandbox or a data-folder file of that id. The name the user types is display text and names no
   volume, sandbox or folder, so a workspace created again under a deleted one's name finds none of
   its data. Workspaces created before Puddle generated ids keep the id they have, which is the name
   they were created with.

   A delete keeps the workspace's entry in the list, marked as being deleted, until the volume and
   the cleanup are done. When a start finds a marked entry whose volume is gone, it finishes the
   delete and retires the id. When the volume is still there, it lists the workspace again. Every
   start also sweeps each retired id in the background and removes a sandbox, store rows,
   credential-store values, the settings file and the browser editor's data still named by it. An
   id whose leftovers are all gone is listed as cleaned and not swept again. A quit waits at most ten
   seconds for the sweep, and the next start carries on from where it stopped.

   The volume is mounted at `/workspace` in every sandbox (amended 2026-11-18; it was
   `/workspaces/<id>`). A sandbox holds one workspace, so the folder needs no id, and a shorter path
   reads better in a prompt. A sandbox created with the volume at the old folder is kept, root disk
   and all, and a boot step binds the old folder at `/workspace` at every boot (amended 2026-11-27).
   msb cannot move the mount of a sandbox it has created, and creating the sandbox again lost the
   home folder and the installed packages on every upgrade (QA 11 F1).
2. In the first milestone, code gets in by cloning inside the VM through Puddle's proxy, which
   injects the git HTTPS credentials. "Start from my Windows checkout" comes right after. The
   measurements showed that its mechanism works: a read-only bind of the checkout and a `git clone`
   inside the guest took 0.6 s for `nestjs/nest`, and reads do not hit #1638. Prefer `clone` over
   `cp -a`, which carries the host's `core.filemode=false` and `core.symlinks=false` into the guest
   repository. A plain file copy comes only as an explicit option, if at all.
3. The volume outlives the sandbox. Rebuilding a sandbox (an image bump, a config change, an msb
   upgrade) attaches the same volume again. Deleting a workspace is a separate, explicit action that
   first lists uncommitted changes, unpushed commits and stashes, and asks. A recycle bin may come
   later if people ask for undo.
4. Windows has no access to the live tree in the first milestone or in v1. Mounting sandbox folders
   into Windows, as a drive or a network share for copying files out, is an optional feature after
   v1.
5. Nested Docker's data stays on an owned disk (`--mount-owned /var/lib/docker:kind=disk`). It
   belongs to one sandbox and is disposable, so it should go when the sandbox goes. Puddle does not
   use flat root disks.

### Requirements from the rerun

6. Guest git uses `core.fsync=added` and `core.fsyncMethod=batch`. There is no Puddle image to bake
   this into (ADR 0005), so Puddle's boot-time guest setup writes it into Puddle's own git config
   file in the guest, `/etc/puddle/gitconfig`, which `/etc/gitconfig` pulls in with one `include`
   line. This sits next to the rest of the boot setup (inotify limits, proxy config, the PATH fix,
   the git identity). Puddle rewrites the file at every boot, so a workspace created earlier gets the
   current settings at its next start. `added` also syncs the index, which `committed` leaves out,
   and `batch` syncs a whole bulk add at once instead of every object. Measured on a busy host with
   `committed` alone, 1 000 commits take about 4 times as long (113 s against 29 s, 3 fsyncs per
   commit), a `git add -A` of 50 000 new files takes 33 times as long (692 s against 21 s), and a
   checkout takes the same time. With `batch` the bulk add takes seconds, and `added` with `batch`
   costs about 12 % more per commit than `committed` with `batch`, which is within the run-to-run
   range.
7. Puddle trims workspace volumes. It runs `fstrim` on the volume's mount point when it stops a
   sandbox, before the VM goes down, and offers a manual "reclaim space" action per workspace. A
   timer for long-running sandboxes can come later if disk use shows a need.
8. Puddle refuses a second attach itself. It tracks which sandbox has a workspace's volume and
   refuses a second attach with a message that names the sandbox holding it, instead of relying on
   msb's `already attached with an incompatible disk mode`. If msb does refuse a create, Puddle
   removes the stopped sandbox record msb leaves behind, and any orphan `sandboxes\<id>` folder a
   failed create leaves. The failed create's id is retired like a deleted one's.
9. Puddle always passes `kind=disk,size=N` with `--mount-named`, also for an existing volume. msb
   0.7.6 otherwise treats it as a folder mount.

## Consequences

- The first sandbox work is the workspace volume lifecycle instead of bind mounts. Puddle creates
  `ws-<id>` (`msb volume create --kind disk --size N`) or reuses it, attaches it, tracks the
  attachment, and deletes it after the unpushed-work check. The check runs in the guest, so a delete
  needs a running sandbox or a short one started for it. Puddle also removes the volume of a create
  that never finished and cleans up refused or failed creates. A `ws-*` volume that no workspace in
  Puddle's list claims is kept and reported, never removed, because the list may be what is missing
  or wrong and the volume may hold the only copy of the work. Most Windows path handling goes away.
  msb is not known to support resizing a volume, so the size is set at creation.
- The IDE attaches into the VM. VS Code Remote-SSH and JetBrains Gateway open `/workspace` over
  `msb ssh`. Because the tree is local to the guest, inotify works and the git extension is fast.
  Windows-native tools (Visual Studio, Rider local, Explorer, Windows git GUIs) cannot reach the live
  tree until the post-v1 Windows mount feature (4).
- Backups are `git push`. Unpushed work exists only inside `disk.raw` under `MSB_HOME`. A company's
  workstation backup does not cover it, and should not. msb's host helpers cannot read files inside
  a disk image, so getting files out needs a running sandbox. The delete check (3) is the safety net.
  Named volumes are not part of msb snapshots or forks.
- Git credentials come from proxy injection. Clone, fetch and push run in the guest, and the proxy
  adds the credential for github.com and dev.azure.com, so the guest sees only a placeholder. The
  first milestone is HTTPS-only and relies on this injection. Git over SSH comes later, and until
  then an SSH remote fails with an explicit message.
- Sparse images grow with use and shrink only on a trim (7). Each image's 64 MiB ext4 journal is
  the exception. The runtime writes it when it creates the image, which halves the host's journal
  commits for a guest's first writes, and a trim never returns it. Each sandbox's root disk grows
  too. `fstrim /` never works there, because the root is an overlay that does not pass the trim on,
  but the runtime's fork can expose the root disk's own ext4 at `/.msb/rootfs/upperfs`, which
  `fstrim` accepts.
- Filesystem consistency after a VMM crash and after host power loss is measured on Linux, where
  msb turns a guest flush into an `fsync` of the image. The Windows `FlushFileBuffers` path is not
  measured. A power cut can leave a zero-filled git index or `HEAD`, which the boot step
  (`guest/clear-locks.sh`) repairs.

## Open risks

- Caches on the root disk are not trimmed yet. The overlay root is the cause. The runtime fork now
  keeps the root disk's ext4 reachable at `/.msb/rootfs/upperfs`: with 512 MiB written and deleted,
  the image went from 577 MiB back to 65 MiB after `fstrim` of that path. Puddle's trim of every
  mounted filesystem (`fstrim -a`) should reach it once the pinned runtime carries the fix (a fork
  release and a pin bump). Nobody has checked that end to end yet. Until then npm, NuGet and similar
  caches in `~`, and build output outside the workspace, live in the sandbox's `upper.ext4`. It grew
  to 5.4 GB in one session, and only recreating the sandbox reclaims it. The options are undecided:
  redirect caches onto the workspace volume or a second owned disk, or offer "recreate sandbox" as
  the way to reclaim the space, which is cheap because the workspace survives it.
- Power-loss durability on Windows is untested. On Linux it is measured (see Consequences).
- The single-writer behaviour is only shown for a running first sandbox. Two cases are untested: a
  second sandbox attaching while the first is only stopped, and whether `msb rm` ever touches a named
  volume. Puddle's own tracking (8) covers this in practice.
- `core.fsync=added` with `core.fsyncMethod=batch` was run under power cuts: no corrupt index in 62
  index events, against 4 in 63 with `committed`. Its cost is measured (see decision 6).
- #1638 has no fix date. It does not affect this decision, but it blocks any writable host-folder
  feature until it is fixed and re-measured. The speed gap stands either way.

## Alternatives considered

| Option | Why not |
|---|---|
| virtiofs bind mount of a Windows folder (default `strict`, `relaxed`, `off`) | Broken by #1638 (renames, git, dotnet build) and 20 to 26 times slower than NTFS regardless. No inotify for host edits, case-insensitive by default, and junctions break folders. A writable bind may come back later as an opt-in for content that is mostly read, re-measured after #1638 |
| Owned disk (`--mount-owned …:kind=disk`) | Same speed, but it goes when the sandbox goes, so a rebuild (an image bump, a config change) loses unpushed work. Right for disposable data such as `/var/lib/docker` |
| Workspace on the layered rootfs | Same speed, but it goes with the sandbox, ties the work to the image, and `fstrim /` is refused (overlay) |
| Owned or named directory volume | Uses virtiofs, the same backend as the bind mount, so it is expected to be as slow (not measured) |
| Dev Drive or ReFS, or `--mount-disk` of a VHDX on one | Not tested. Creating a Dev Drive needs admin rights, which the reference workstation and probably most managed machines lack. It would only change how fast the disk image is on the host, not the decision |
| WSL2 ext4 shared into the VM | Puts WSL in the path, which Puddle avoids |

## Revisit if

- #1638 ships and a re-measure puts a bind within about 3 times of NTFS. That is unlikely, because
  the round trip takes most of the time.
- msb gains host-side file access to disk volumes, `discard` mounts or volume resize.
- Users need Windows-native tools on the live tree before the post-v1 Windows mount feature lands.
