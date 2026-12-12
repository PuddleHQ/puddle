// SPDX-License-Identifier: AGPL-3.0-or-later
//! The scripted guest that answers every command Puddle runs in a sandbox.

use super::*;

/// The scripted guest: answers every command Puddle runs in a sandbox.
#[derive(Default)]
pub(super) struct Guest {
    pub(super) commands: Mutex<Vec<String>>,
    /// Everything every command the guest was shown carried, handled or not: program, arguments,
    /// environment and standard input, as text. What `guest_has` searches.
    pub(super) exec_material: Mutex<Vec<String>>,
    /// Who each command ran as, `<kind> <user>` (`-` when it named none), in order.
    pub(super) users: Mutex<Vec<String>>,
    /// The boot plan (stdin) of every run of the boot hook, with the sandbox it ran in.
    pub(super) plans: Mutex<Vec<(String, Vec<u8>)>>,
    /// The environment the sandbox was made with, at every run of the boot hook.
    pub(super) boot_envs: Mutex<Vec<GuestEnv>>,
    pub(super) dirty: AtomicBool,
    /// The delete check also reports a commit on no remote in its first checkout.
    pub(super) unpushed: AtomicBool,
    /// Workspaces (by id) whose delete check reports unsaved work, whatever `dirty` says. The
    /// check runs in the workspace's maintenance sandbox, `m--<id>`.
    pub(super) dirty_workspaces: Mutex<Vec<String>>,
    /// Clones of this address fail the way git does for a repository it cannot reach.
    pub(super) fail_clone_of: Mutex<Option<String>>,
    /// The `sync` after the clones fails.
    pub(super) fail_sync: AtomicBool,
    /// The arguments of every clone, in order.
    pub(super) clones: Mutex<Vec<Vec<String>>>,
    /// Runs at every clone with its address, before the guest answers: a look at what Puddle had
    /// set up by then.
    pub(super) at_clone: Mutex<Option<CloneLook>>,
    pub(super) fail_boot: AtomicBool,
    /// The folder the guest is asked to make for the workspace cannot be made.
    pub(super) fail_layout: AtomicBool,
    /// What the lock-clearing script answers, as exit code and stdout, instead of "nothing to do".
    pub(super) locks_answer: Mutex<Option<(i32, &'static str)>>,
    /// The disk trim fails, in a running workspace's stop.
    pub(super) fail_trim: AtomicBool,
    /// Runs once, inside the next run of the boot hook: a change made while the guest boots.
    pub(super) during_boot: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// How long the boot hook stays busy after it ran `during_boot`.
    pub(super) boot_busy: Mutex<Duration>,
    /// What the shell-init check answers, as exit code and stdout, instead of "quiet".
    pub(super) check_answer: Mutex<Option<(i32, &'static str)>>,
    /// What `puddle-agent mise-fetch` answers on standard error with exit code 1, instead of
    /// success.
    pub(super) mise_failure: Mutex<Option<&'static str>>,
    /// Every `puddle-agent mise-fetch` as (arguments, user).
    pub(super) mise_fetches: Mutex<Vec<(Vec<String>, Option<String>)>>,
    /// The tools `puddle-agent mise-install` finds missing; a good install clears them.
    pub(super) tools_missing: Mutex<Vec<String>>,
    /// What an install (not a report) answers on standard error with exit code 1, leaving the
    /// tools missing, instead of installing them.
    pub(super) tools_failure: Mutex<Option<&'static str>>,
    /// Runs inside every install (not a report), before it answers: what the tools asked of the
    /// network while it ran.
    pub(super) at_install: Mutex<Option<Box<dyn Fn() + Send>>>,
    /// Every `puddle-agent mise-install` as (arguments, user), reports included.
    pub(super) tools_runs: Mutex<Vec<(Vec<String>, Option<String>)>>,
    /// A report (`--missing`) answers with lines that are not the agent's.
    pub(super) tools_report_garbled: AtomicBool,
    /// The root `mise.toml` as `puddle-agent mise-tools` sees it: its tools and how often it
    /// changed (the hash is made from the count; 0 is no file).
    pub(super) mise_root: Mutex<(std::collections::BTreeMap<String, String>, u64)>,
    /// What every `mise-tools` call answers on standard error with exit code 1, instead of its
    /// answer.
    pub(super) mise_tools_failure: Mutex<Option<&'static str>>,
    /// What `mise-tools registry` answers instead of its one tool, as `reg` records.
    pub(super) mise_registry: Mutex<Option<&'static str>>,
    /// `mise-tools list` prints lines that are not the agent's.
    pub(super) mise_tools_garbled: AtomicBool,
    /// Every `puddle-agent mise-tools` as (arguments after the workspace folder, user).
    pub(super) mise_tools_runs: Mutex<Vec<(Vec<String>, Option<String>)>>,
    /// How often the trust step for a new JDK ran, and as whom.
    pub(super) java_trusts: Mutex<Vec<Option<String>>>,
    /// The trust step for a new JDK fails.
    pub(super) java_trust_fails: AtomicBool,
    /// The script (stdin) of every shell-init check, and what the guest saw at the mounted file
    /// while it ran.
    pub(super) checks: Mutex<Vec<(String, Option<String>)>>,
    /// Lines the next boot hook prints after its own, once: what the hook says about a file it
    /// put back.
    pub(super) boot_says: Mutex<String>,
    /// The folder the guest is asked about as the start folder is not there.
    pub(super) start_folder_missing: AtomicBool,
    /// How many entries that are no checkout the listing reports under the volume root.
    pub(super) other_entries: AtomicUsize,
    /// When set, the clone turns this path into a folder, so the next save of the workspace
    /// list fails (a stand-in for a full disk or a locked file).
    pub(super) break_list_on_clone: Mutex<Option<PathBuf>>,
    /// The checkouts on the volumes as (workspace sandbox, directory, remote address): every successful
    /// clone adds one under the sandbox it ran in, a test may add or change one by hand. A
    /// sandbox's listing prints its own, and the ones put by hand under no sandbox
    /// ([`Guest::put_checkout`]), which every sandbox sees.
    pub(super) volume: Mutex<Vec<(Option<String>, String, String)>>,
    /// How many times the listing script ran, for all checkouts or for one.
    pub(super) listings: Mutex<Vec<Option<String>>>,
    /// Each import's arguments, with what the guest read at its mounted source's `HEAD`,
    /// whether a file beside the `.git` (the working tree) could be read there, and the hook
    /// setting its environment gave git.
    pub(super) imports: Mutex<Vec<SeenImport>>,
    /// Every import fails the way git does for a repository it can't read.
    pub(super) fail_import: AtomicBool,
    /// The listing script fails the way it does for a volume it cannot enter.
    pub(super) fail_listing: AtomicBool,
    /// The listing script finds no git in the image (it exits 4 and says so).
    pub(super) git_missing: AtomicBool,
    /// Checkouts the listing reports as unreadable, by directory and message.
    pub(super) unreadable: Mutex<Vec<(String, String)>>,
    /// The next listing waits here before it answers, and says so in `listing_waits`.
    pub(super) listing_hold: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    pub(super) listing_waits: AtomicBool,
    /// The next command of one of these kinds waits here (see [`Guest::hold_next`]).
    pub(super) hold: Mutex<Option<(&'static [&'static str], HeldCommand)>>,
    /// Guest paths a clone has begun to write and not finished: git makes its target folder
    /// first, so a clone that dies part way leaves it behind.
    pub(super) partial: Mutex<Vec<(String, String)>>,
}

/// The guest's side of a hold: it says when it is reached and waits for the test's word.
pub(super) struct HeldCommand {
    pub(super) reached: std::sync::mpsc::Sender<()>,
    /// A word on it says the host died at the command.
    pub(super) died: std::sync::mpsc::Receiver<()>,
}

/// The test's side of a hold.
pub(super) struct Held {
    pub(super) reached: std::sync::mpsc::Receiver<()>,
    pub(super) died: std::sync::mpsc::Sender<()>,
}

impl Held {
    /// Waits until the held command has started (at most 20 s).
    pub(super) fn wait_reached(&self) {
        tokio::task::block_in_place(|| {
            let reached = self.reached.recv_timeout(Duration::from_secs(20));
            assert!(reached.is_ok(), "the held guest command never ran");
        });
    }

    /// Ends the host's work at the held command the way a killed process ends: the command and
    /// the code waiting for it never go on.
    pub(super) fn kill(self) {
        self.died.send(()).unwrap();
    }
}

/// One import as the fake guest saw it: its arguments, its source's `HEAD`, whether the working
/// tree was readable, and the hook setting its environment gave git.
pub(super) type SeenImport = (Vec<String>, String, bool, Option<String>);

impl Guest {
    pub(super) fn install(self: &Arc<Self>, runtime: &FakeRuntime) {
        let guest = self.clone();
        runtime.on_exec(move |ctx: &mut ExecContext<'_>, r: &ExecRequest| guest.answer(ctx, r));
    }

    pub(super) fn answer(&self, ctx: &mut ExecContext<'_>, r: &ExecRequest) -> Option<ExecOutput> {
        self.keep_material(r);
        let second = r.args.get(1).map(String::as_str);
        if let Some(answer) = self
            .answer_volume_question(ctx, r)
            .or_else(|| self.answer_tools(r))
        {
            return Some(answer);
        }
        let kind = match (r.program.as_str(), r.args.first().map(String::as_str)) {
            ("/bin/sh", Some("/puddle/boot.sh")) => "boot",
            ("sh", _) if second == Some(PREPARE_SH) => "layout",
            ("sh", _) if second == Some(CLONE_SH) => "clone",
            ("sh", _) if r.args.get(2).map(String::as_str) == Some("puddle-start-folder") => {
                "start-folder"
            }
            ("sh", _) if second == Some(CLEAR_LOCKS_SH) => "locks",
            ("sh", _) if second == Some(FINISH_IMPORT_SH) => "finish-import",
            ("git", _) if r.args.iter().any(|a| a == "--no-local") => "import",
            ("sh", _) if second == Some(DELETE_CHECK_SH) => "check",
            ("sh", _) if second.is_some_and(|s| s.contains("fstrim")) => "shutdown-trim",
            ("sh", _) if second.is_some_and(|s| s.contains("mktemp")) => "shell-init-check",
            ("fstrim", _) => "trim",
            ("sync", _) => "sync",
            _ => return None,
        };
        self.record(ctx, kind, r);
        if kind == "clone" {
            self.clone_begins(ctx, r);
        }
        self.wait_if_held(kind);
        if kind == "boot" {
            self.boot_envs.lock().unwrap().push(ctx.env().clone());
            self.plans
                .lock()
                .unwrap()
                .push((ctx.sandbox().to_string(), r.stdin.clone()));
        }
        Some(match kind {
            "boot" if self.fail_boot.load(Ordering::SeqCst) => {
                ExecOutput::new(5, "", "boot.sh: no disk")
            }
            "boot" if self.during_boot.lock().unwrap().is_some() => {
                let change = self.during_boot.lock().unwrap().take().unwrap();
                change();
                ctx.delay(*self.boot_busy.lock().unwrap());
                self.boot_ok()
            }
            "boot" => self.boot_ok(),
            "start-folder" => self.answer_start_folder(),
            "import" => self.answer_import(ctx, r),
            "finish-import" => {
                let (dest, url) = (&r.args[3], &r.args[5]);
                let dir = dest.rsplit('/').next().unwrap_or_default().to_owned();
                self.volume
                    .lock()
                    .unwrap()
                    .push((Some(volume_key(ctx)), dir, url.clone()));
                ExecOutput::new(0, "", "")
            }
            "shell-init-check" => self.answer_shell_init_check(ctx, r),
            "layout" if self.fail_layout.load(Ordering::SeqCst) => ExecOutput::new(
                1,
                "",
                "cannot create /workspace/.puddle: read-only file system",
            ),
            "layout" => ExecOutput::new(0, "D\n", ""),
            "locks" => match *self.locks_answer.lock().unwrap() {
                Some((code, out)) => ExecOutput::new(code, out, ""),
                None => ExecOutput::new(0, "D\n", ""),
            },
            "trim" | "shutdown-trim" if self.fail_trim.load(Ordering::SeqCst) => {
                ExecOutput::new(1, "", "fstrim: the discard operation is not supported")
            }
            "check" => self.answer_check(ctx),
            "trim" | "shutdown-trim" => ExecOutput::new(0, "/workspace: 4096 bytes trimmed\n", ""),
            "clone" => self.answer_clone(ctx, r),
            "sync" if self.fail_sync.load(Ordering::SeqCst) => {
                ExecOutput::new(1, "", "sync: I/O error")
            }
            _ => ExecOutput::new(0, "", ""),
        })
    }

    /// The managed tools commands: the mise fetch, the install and the trust step for a new JDK.
    /// They run in the background after a start, so their place among the commands a test counts
    /// is a race: they stay out of the command log and have logs of their own.
    pub(super) fn answer_tools(&self, r: &ExecRequest) -> Option<ExecOutput> {
        Some(
            match (r.program.as_str(), r.args.first().map(String::as_str)) {
                ("/puddle/puddle-agent", Some("mise-fetch")) => self.answer_mise_fetch(r),
                ("/puddle/puddle-agent", Some("mise-install")) => self.answer_mise_install(r),
                ("/puddle/puddle-agent", Some("mise-tools")) => self.answer_mise_tools(r),
                ("sh", Some(puddle_certs::JAVA_STEP_PATH)) => {
                    self.java_trusts.lock().unwrap().push(r.user.clone());
                    if self.java_trust_fails.load(Ordering::SeqCst) {
                        ExecOutput::new(1, "", "keytool: permission denied")
                    } else {
                        ExecOutput::new(0, "java-trust: 1 store updated\n", "")
                    }
                }
                _ => return None,
            },
        )
    }

    /// Records a `mise-fetch` and answers as set up.
    pub(super) fn answer_mise_fetch(&self, r: &ExecRequest) -> ExecOutput {
        self.mise_fetches
            .lock()
            .unwrap()
            .push((r.args.clone(), r.user.clone()));
        match *self.mise_failure.lock().unwrap() {
            Some(said) => ExecOutput::new(1, "", said),
            None => ExecOutput::new(0, "installed\n", ""),
        }
    }

    /// Records a `mise-install` and answers like the agent: the missing tools, and for an install
    /// what landed or failed, then `end`.
    pub(super) fn answer_mise_install(&self, r: &ExecRequest) -> ExecOutput {
        self.tools_runs
            .lock()
            .unwrap()
            .push((r.args.clone(), r.user.clone()));
        let report_only = r.args.get(2).map(String::as_str) == Some("--missing");
        if report_only && self.tools_report_garbled.load(Ordering::SeqCst) {
            return ExecOutput::new(0, "Segmentation fault\n", "");
        }
        let before = self.tools_missing.lock().unwrap().clone();
        let mut out = String::new();
        for tool in &before {
            writeln!(out, "missing {tool}").unwrap();
        }
        if report_only || before.is_empty() {
            out.push_str("end\n");
            return ExecOutput::new(0, out, "");
        }
        if let Some(during) = self.at_install.lock().unwrap().as_ref() {
            during();
        }
        let failure = *self.tools_failure.lock().unwrap();
        let word = if failure.is_some() {
            "failed"
        } else {
            "installed"
        };
        for tool in &before {
            writeln!(out, "{word} {tool}").unwrap();
        }
        out.push_str("end\n");
        if let Some(said) = failure {
            return ExecOutput::new(1, out, said);
        }
        self.tools_missing.lock().unwrap().clear();
        ExecOutput::new(0, out, "")
    }

    /// Answers `mise-tools` like the agent over a stand-in root file: a listing, an edit that
    /// refuses a stale hash with exit code 5, the registry and the versions.
    pub(super) fn answer_mise_tools(&self, r: &ExecRequest) -> ExecOutput {
        let words: Vec<String> = r.args.iter().skip(2).cloned().collect();
        self.mise_tools_runs
            .lock()
            .unwrap()
            .push((words.clone(), r.user.clone()));
        if let Some(said) = *self.mise_tools_failure.lock().unwrap() {
            return ExecOutput::new(1, "", said);
        }
        let mut file = self.mise_root.lock().unwrap();
        let hash = |revision: u64| {
            if revision == 0 {
                "absent".to_owned()
            } else {
                format!("{revision:064x}")
            }
        };
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        match words.as_slice() {
            ["list"] if self.mise_tools_garbled.load(Ordering::SeqCst) => {
                ExecOutput::new(0, "Segmentation fault\n", "")
            }
            ["list"] => {
                let mut out = format!("hash\t{}\n", hash(file.1));
                for (name, version) in &file.0 {
                    writeln!(out, "tool\tmise.toml\t{name}\t{version}\t0").unwrap();
                }
                out.push_str("end\n");
                ExecOutput::new(0, out, "")
            }
            ["set" | "remove", ..] if words.last().copied() != Some(hash(file.1).as_str()) => {
                ExecOutput::new(5, "", "mise.toml changed since it was listed")
            }
            ["set", name, version, _] => {
                file.0.insert((*name).to_owned(), (*version).to_owned());
                file.1 += 1;
                ExecOutput::new(0, format!("hash\t{}\nend\n", hash(file.1)), "")
            }
            ["remove", name, _] => {
                file.0.remove(*name);
                file.1 += 1;
                ExecOutput::new(0, format!("hash\t{}\nend\n", hash(file.1)), "")
            }
            ["registry"] => match *self.mise_registry.lock().unwrap() {
                Some(records) => ExecOutput::new(0, format!("{records}end\n"), ""),
                None => ExecOutput::new(0, "reg\tnode\tJavaScript runtime\nend\n", ""),
            },
            ["versions", _] => ExecOutput::new(0, "ver\t22.1.0\nver\t22.0.0\nend\n", ""),
            other => ExecOutput::new(2, "", format!("unexpected {other:?}")),
        }
    }

    /// The installs (not the reports) `mise-install` ran.
    #[cfg(feature = "mise")]
    pub(super) fn tool_installs(&self) -> usize {
        self.tools_runs
            .lock()
            .unwrap()
            .iter()
            .filter(|(args, _)| args.len() == 2)
            .count()
    }

    /// Records the script a shell-init check ran and the file it saw, then answers as set up.
    pub(super) fn answer_shell_init_check(
        &self,
        ctx: &ExecContext<'_>,
        r: &ExecRequest,
    ) -> ExecOutput {
        let seen = ctx
            .read(&GuestPath::new("/puddle/shell-init/init.sh").unwrap())
            .ok()
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
        let script = String::from_utf8_lossy(&r.stdin).into_owned();
        self.checks.lock().unwrap().push((script, seen));
        match *self.check_answer.lock().unwrap() {
            Some((code, out)) => ExecOutput::new(code, out, ""),
            None => ExecOutput::new(0, "", ""),
        }
    }

    /// Records an import: what its mounted source's `HEAD` reads, and whether the working tree
    /// next to the `.git` is there to read (it must not be).
    pub(super) fn answer_import(&self, ctx: &ExecContext<'_>, r: &ExecRequest) -> ExecOutput {
        let src = &r.args[r.args.len() - 2];
        let read = |p: &str| ctx.read(&GuestPath::new(p).unwrap()).ok();
        let head = read(&format!("{src}/.git/HEAD"))
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        let tree_visible = read(&format!("{src}/.env")).is_some();
        let hooks = (0..8).find_map(|i| {
            (ctx.env().get(&format!("GIT_CONFIG_KEY_{i}")) == Some("core.hooksPath"))
                .then(|| {
                    ctx.env()
                        .get(&format!("GIT_CONFIG_VALUE_{i}"))
                        .map(str::to_owned)
                })
                .flatten()
        });
        self.imports
            .lock()
            .unwrap()
            .push((r.args.clone(), head, tree_visible, hooks));
        if self.fail_import.load(Ordering::SeqCst) {
            return ExecOutput::new(128, "", "fatal: bad object HEAD\n");
        }
        ExecOutput::new(0, "", "")
    }

    /// What the guest says about the start folder: a missing one fails the `[ -d ]` test.
    pub(super) fn answer_start_folder(&self) -> ExecOutput {
        let missing = self.start_folder_missing.load(Ordering::SeqCst);
        ExecOutput::new(i32::from(missing), "", "")
    }

    /// The two commands that look at the volume: the checkouts listing and the existence check.
    pub(super) fn answer_volume_question(
        &self,
        ctx: &ExecContext<'_>,
        r: &ExecRequest,
    ) -> Option<ExecOutput> {
        if r.program != "sh" {
            return None;
        }
        match r.args.get(2).map(String::as_str) {
            Some("puddle-checkouts") if r.args.get(4).map(String::as_str) == Some("--names") => {
                Some(self.list_volume_names(ctx))
            }
            Some("puddle-checkouts") => Some(self.list_volume(ctx, r.args.get(4).cloned())),
            Some("puddle-exists") => {
                let dir = r
                    .args
                    .get(3)
                    .and_then(|p| p.rsplit('/').next())
                    .unwrap_or("");
                let path = r.args.get(3).map_or("", String::as_str);
                let sandbox = volume_key(ctx);
                let there = self
                    .volume
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|(s, d, _)| d == dir && sees(s.as_ref(), &sandbox))
                    || self
                        .partial
                        .lock()
                        .unwrap()
                        .iter()
                        .any(|(s, p)| *s == sandbox && p == path);
                Some(ExecOutput::new(i32::from(!there), "", ""))
            }
            _ => None,
        }
    }

    /// What the delete check prints: one record per checkout on the volume (`api` when there is
    /// none), the first with the unsaved work the test set up.
    fn answer_check(&self, ctx: &ExecContext<'_>) -> ExecOutput {
        let sandbox = volume_key(ctx);
        let mut dirs: Vec<String> = self
            .volume
            .lock()
            .unwrap()
            .iter()
            .filter(|(s, ..)| sees(s.as_ref(), &sandbox))
            .map(|(_, dir, _)| dir.clone())
            .collect();
        dirs.sort();
        dirs.dedup();
        if dirs.is_empty() {
            dirs.push("api".to_owned());
        }
        let dirty = self.dirty.load(Ordering::SeqCst) || self.dirty_here(ctx.sandbox().as_str());
        let mut out = String::new();
        for (i, dir) in dirs.iter().enumerate() {
            writeln!(out, "R\t{dir}").unwrap();
            if i == 0 && dirty {
                out.push_str("U\t?? notes.txt\n");
            }
            if i == 0 && self.unpushed.load(Ordering::SeqCst) {
                out.push_str("C\tabc1234 a commit on no remote\n");
            }
        }
        out.push_str("D\n");
        ExecOutput::new(0, out, "")
    }

    /// What the listing script prints for the volume, all checkouts or only `only`.
    pub(super) fn list_volume(&self, ctx: &ExecContext<'_>, only: Option<String>) -> ExecOutput {
        let hold = self.listing_hold.lock().unwrap().take();
        if let Some(hold) = hold {
            self.listing_waits.store(true, Ordering::SeqCst);
            wait_for(&hold);
        }
        if self.git_missing.load(Ordering::SeqCst) {
            return ExecOutput::new(4, "E\t.\tgit is not installed in the image\n", "");
        }
        if self.fail_listing.load(Ordering::SeqCst) {
            return ExecOutput::new(3, "E\t.\tcannot enter /workspace\n", "");
        }
        let mut lines: Vec<(String, String)> = Vec::new();
        for (dir, why) in self.unreadable.lock().unwrap().iter() {
            lines.push((dir.clone(), format!("E\t{dir}\t{why}\n")));
        }
        let sandbox = volume_key(ctx);
        for (_, dir, remote) in self
            .volume
            .lock()
            .unwrap()
            .iter()
            .filter(|(s, ..)| sees(s.as_ref(), &sandbox))
        {
            lines.push((
                dir.clone(),
                format!("C\t{dir}\t{remote}\tmain\tabc1234\t0\n"),
            ));
        }
        lines.sort();
        let mut out = String::new();
        for (dir, line) in lines {
            if only.as_ref().is_none_or(|o| *o == dir) {
                out.push_str(&line);
            }
        }
        if only.is_none() {
            let others = self.other_entries.load(Ordering::SeqCst);
            out.push_str("O\t");
            out.push_str(&others.to_string());
            out.push('\n');
        }
        out.push_str("D\n");
        self.listings.lock().unwrap().push(only);
        ExecOutput::new(0, out, "")
    }

    /// What the listing script prints with `--names`: the checkout directories alone, from any
    /// image (it runs no git).
    pub(super) fn list_volume_names(&self, ctx: &ExecContext<'_>) -> ExecOutput {
        let sandbox = volume_key(ctx);
        let mut dirs: Vec<String> = self
            .volume
            .lock()
            .unwrap()
            .iter()
            .filter(|(s, ..)| sees(s.as_ref(), &sandbox))
            .map(|(_, d, _)| d.clone())
            .collect();
        dirs.sort();
        let mut out = String::new();
        for dir in dirs {
            writeln!(out, "C\t{dir}\t\t\t\t0").unwrap();
        }
        out.push_str("O\t0\nD\n");
        ExecOutput::new(0, out, "")
    }

    /// `sh -c CLONE_SH puddle-clone <url> <stage> <checkout>`: kept as the git clone it runs
    /// into the checkout, with what that leaves on the volume.
    pub(super) fn answer_clone(&self, ctx: &ExecContext<'_>, r: &ExecRequest) -> ExecOutput {
        let taken = self.break_list_on_clone.lock().unwrap().take();
        if let Some(list) = taken {
            make_unwritable(&list);
        }
        let url = r.args.get(3).cloned().unwrap_or_default();
        let stage = r.args.get(4).cloned().unwrap_or_default();
        let checkout = r.args.get(5).cloned().unwrap_or_default();
        self.clones.lock().unwrap().push(vec![
            "clone".to_owned(),
            "--".to_owned(),
            url.clone(),
            checkout.clone(),
        ]);
        if let Some(look) = self.at_clone.lock().unwrap().as_ref() {
            look(&url);
        }
        // Git removes its folder again when it fails by itself; only a death leaves it.
        let sandbox = volume_key(ctx);
        self.partial
            .lock()
            .unwrap()
            .retain(|(s, p)| *s != sandbox || *p != stage);
        if self.fail_clone_of.lock().unwrap().as_deref() == Some(url.as_str()) {
            ExecOutput::new(
                128,
                "",
                format!("fatal: unable to access '{url}': Could not resolve host"),
            )
        } else {
            let dir = checkout.rsplit('/').next();
            self.volume.lock().unwrap().push((
                Some(sandbox),
                dir.unwrap_or_default().to_owned(),
                url,
            ));
            ExecOutput::new(0, "", "")
        }
    }

    /// Holds the next command of one of `kinds` (see [`Guest::answer`]) until the test kills the
    /// host there or lets it go (or 20 s pass, and the held command panics).
    pub(super) fn hold_next(&self, kinds: &'static [&'static str]) -> Held {
        let (reached_tx, reached) = std::sync::mpsc::channel();
        let (died, died_rx) = std::sync::mpsc::channel();
        *self.hold.lock().unwrap() = Some((
            kinds,
            HeldCommand {
                reached: reached_tx,
                died: died_rx,
            },
        ));
        Held { reached, died }
    }

    /// Waits at a command of `kind` the test holds; panics (ending the host task that ran it,
    /// as a killed process ends) when the test says the host died there.
    pub(super) fn wait_if_held(&self, kind: &str) {
        let held = {
            let mut hold = self.hold.lock().unwrap();
            if hold
                .as_ref()
                .is_some_and(|(kinds, _)| kinds.contains(&kind))
            {
                hold.take().map(|(_, held)| held)
            } else {
                None
            }
        };
        let Some(held) = held else { return };
        held.reached.send(()).unwrap();
        // flake-ok: a fake guest command that blocks until the test gives its word, not a test
        // waiting for a condition; the 20 s cap is below nextest's kill.
        let died = tokio::task::block_in_place(|| held.died.recv_timeout(Duration::from_secs(20)));
        assert_ne!(
            died,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout),
            "a held command was neither released nor killed within 20 s"
        );
        if died.is_ok() {
            // Unwinds this host task only; the test's own task goes on.
            std::panic::resume_unwind(Box::new("the host process died at this guest command"));
        }
    }

    /// The clone script removes what an earlier clone of the checkout left in its stage, and git
    /// makes the stage before it fetches anything: from here until the clone ends, the stage holds
    /// a half-written repository.
    pub(super) fn clone_begins(&self, ctx: &ExecContext<'_>, r: &ExecRequest) {
        if let Some(stage) = r.args.get(4) {
            let mut partial = self.partial.lock().unwrap();
            let sandbox = volume_key(ctx);
            partial.retain(|(s, p)| *s != sandbox || p != stage);
            partial.push((sandbox, stage.clone()));
        }
    }

    /// A checkout that is on every sandbox's volume without Puddle having cloned it; it replaces
    /// any checkout of the same directory.
    pub(super) fn put_checkout(&self, dir: &str, remote: &str) {
        let mut volume = self.volume.lock().unwrap();
        volume.retain(|(_, d, _)| d != dir);
        volume.push((None, dir.to_owned(), remote.to_owned()));
    }

    /// Whether a workspace marked in `dirty_workspaces` owns `sandbox` (its own or its
    /// maintenance one).
    pub(super) fn dirty_here(&self, sandbox: &str) -> bool {
        let id = sandbox.strip_prefix("m--").unwrap_or(sandbox);
        self.dirty_workspaces
            .lock()
            .unwrap()
            .iter()
            .any(|d| d == id)
    }

    /// A checkout that is on one sandbox's volume only.
    pub(super) fn put_checkout_in(&self, sandbox: &str, dir: &str, remote: &str) {
        let mut volume = self.volume.lock().unwrap();
        volume.retain(|(s, d, _)| s.as_deref() != Some(sandbox) || d != dir);
        volume.push((Some(sandbox.to_owned()), dir.to_owned(), remote.to_owned()));
    }

    pub(super) fn boot_ok(&self) -> ExecOutput {
        let said = std::mem::take(&mut *self.boot_says.lock().unwrap());
        ExecOutput::new(0, format!("{said}puddle-boot: ready\n"), "")
    }

    pub(super) fn keep_material(&self, r: &ExecRequest) {
        let mut text = format!("{} {}", r.program, r.args.join(" "));
        for (k, v) in r.env.iter() {
            write!(text, " {k}={v}").unwrap();
        }
        write!(text, " {}", String::from_utf8_lossy(&r.stdin)).unwrap();
        self.exec_material.lock().unwrap().push(text);
    }

    /// Notes that `r` ran in `ctx`'s sandbox as a command of `kind`, and as whom.
    pub(super) fn record(&self, ctx: &ExecContext<'_>, kind: &str, r: &ExecRequest) {
        self.commands
            .lock()
            .unwrap()
            .push(format!("{} {kind}", ctx.sandbox()));
        self.users
            .lock()
            .unwrap()
            .push(format!("{kind} {}", r.user.as_deref().unwrap_or("-")));
    }

    pub(super) fn commands(&self) -> Vec<String> {
        self.commands.lock().unwrap().clone()
    }

    /// The users the commands of `kind` ran as, in order.
    pub(super) fn users_of(&self, kind: &str) -> Vec<String> {
        self.users
            .lock()
            .unwrap()
            .iter()
            .filter_map(|u| u.strip_prefix(kind)?.strip_prefix(' ').map(str::to_owned))
            .collect()
    }

    /// Every clone's arguments, joined.
    pub(super) fn clone_commands(&self) -> Vec<String> {
        self.clones
            .lock()
            .unwrap()
            .iter()
            .map(|args| args.join(" "))
            .collect()
    }

    pub(super) fn syncs(&self) -> usize {
        self.commands()
            .iter()
            .filter(|c| c.ends_with(" sync"))
            .count()
    }

    /// The boot plan number `n` (from 0) as sent to the guest.
    pub(super) fn plan_bytes(&self, n: usize) -> Vec<u8> {
        self.plans.lock().unwrap()[n].1.clone()
    }

    /// The files the boot plan number `n` (from 0) wrote, by guest path.
    pub(super) fn plan_files(&self, n: usize) -> std::collections::BTreeMap<String, Vec<u8>> {
        plan_files(&self.plans.lock().unwrap()[n].1)
    }

    /// The merge specs of boot plan number `n` (from 0), by guest path.
    pub(super) fn plan_merges(&self, n: usize) -> std::collections::BTreeMap<String, Vec<u8>> {
        plan_calls(&self.plans.lock().unwrap()[n].1, "merge")
    }

    /// The host keys block boot plan number `n` merges into `ssh_known_hosts`, if it does.
    pub(super) fn known_hosts_block(&self, n: usize) -> Option<String> {
        let merges = self.plan_merges(n);
        let spec = merges.get("/etc/ssh/ssh_known_hosts")?;
        let spec: serde_json::Value = serde_json::from_slice(spec).unwrap();
        assert_eq!(spec["format"], "known_hosts");
        Some(spec["entries"][0]["value"].as_str().unwrap().to_owned())
    }

    pub(super) fn boots(&self) -> usize {
        self.plans.lock().unwrap().len()
    }

    /// Waits until the hook has run `n` times in all.
    pub(super) async fn boots_reach(&self, n: usize) {
        eventually(
            &format!("the boot hook ran {n} times"),
            Duration::from_secs(10),
            || self.boots() >= n,
        )
        .await;
    }
}

/// The files a rendered boot plan writes: each `puddle_file '<path>' <mode> '<printf format>'`
/// line, with the format decoded the way `printf` reads it (`\NNN` is an octal byte).
pub(super) fn plan_files(plan: &[u8]) -> std::collections::BTreeMap<String, Vec<u8>> {
    plan_calls(plan, "file")
}

/// The same for the lines of one call: `file` (a file's contents) or `merge` (a merge spec).
pub(super) fn plan_calls(plan: &[u8], call: &str) -> std::collections::BTreeMap<String, Vec<u8>> {
    let text = String::from_utf8(plan.to_vec()).unwrap();
    let mut files = std::collections::BTreeMap::new();
    for line in text.split("\npuddle_") {
        let Some(rest) = line
            .strip_prefix(call)
            .and_then(|rest| rest.strip_prefix(' '))
        else {
            continue;
        };
        let rest = rest.strip_prefix('\'').unwrap();
        let (path, rest) = rest.split_once("' ").unwrap();
        let (_mode, rest) = rest.split_once(' ').unwrap();
        let format = rest.strip_prefix('\'').unwrap();
        let format = &format[..format.rfind('\'').unwrap()];
        let mut bytes = Vec::new();
        let mut chars = format.bytes().peekable();
        while let Some(b) = chars.next() {
            if b == b'\\' {
                let octal: String = (0..3).map(|_| char::from(chars.next().unwrap())).collect();
                bytes.push(u8::from_str_radix(&octal, 8).unwrap());
            } else {
                bytes.push(b);
            }
        }
        files.insert(path.to_owned(), bytes);
    }
    files
}
