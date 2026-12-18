// SPDX-License-Identifier: AGPL-3.0-or-later
use super::git::git_author_name;
use super::*;
use crate::machine::MACHINE_SETTINGS_GUEST;
use puddle_types::FileMode;

fn image(entrypoint: &[&str], cmd: &[&str], path: Option<&str>) -> ImageConfig {
    ImageConfig {
        entrypoint: entrypoint.iter().map(|s| (*s).to_owned()).collect(),
        cmd: cmd.iter().map(|s| (*s).to_owned()).collect(),
        env: path
            .map(|p| vec![("PATH".to_owned(), p.to_owned())])
            .unwrap_or_default(),
        ..ImageConfig::default()
    }
}

fn file(path: &str, contents: &str) -> GuestFile {
    GuestFile::new(GuestPath::new(path).unwrap(), contents.as_bytes().to_vec())
}

fn text(plan: &BootPlan, path: &str) -> String {
    let f = plan
        .files()
        .iter()
        .find(|f| f.path().as_str() == path)
        .unwrap_or_else(|| panic!("no {path}"));
    String::from_utf8(f.contents().to_vec()).unwrap()
}

#[test]
fn puddle_files_come_first_then_providers_in_order() {
    let plan = BootPlan::builder(&image(&[], &["bash"], Some("/x:/bin")))
        .file(file("/etc/b", "b"))
        .files([file("/etc/a", "a")])
        .build()
        .unwrap();
    let paths: Vec<_> = plan.files().iter().map(|f| f.path().as_str()).collect();
    assert_eq!(
        paths,
        [
            ENV_FILE_GUEST,
            PATH_FILE_GUEST,
            GIT_CONFIG_GUEST,
            MACHINE_SETTINGS_GUEST,
            "/etc/b",
            "/etc/a"
        ]
    );
}

#[test]
fn entrypoint_is_chained_only_when_the_image_declares_one() {
    let debian = BootPlan::builder(&image(&[], &["bash"], None))
        .build()
        .unwrap();
    assert_eq!(debian.entrypoint(), None);
    let dind = BootPlan::builder(&image(&["dockerd-entrypoint.sh"], &["--tls=false"], None))
        .build()
        .unwrap();
    assert_eq!(
        dind.entrypoint().unwrap(),
        ["dockerd-entrypoint.sh", "--tls=false"]
    );
    let req = dind.exec_request(Duration::from_secs(9));
    assert_eq!(req.program, "/bin/sh");
    assert_eq!(
        req.args,
        [BOOT_SH_GUEST, "dockerd-entrypoint.sh", "--tls=false"]
    );
    assert_eq!(req.user.as_deref(), Some("root"));
    assert_eq!(req.env.get("PUDDLE_ROOT"), Some(""));
    assert_eq!(req.timeout, Duration::from_secs(9));
    assert_eq!(req.stdin, dind.render());
}

#[test]
fn image_workdir_is_used_only_when_valid_and_chaining() {
    let mut img = image(&["run"], &[], None);
    img.working_dir = Some("/srv/app".into());
    let plan = BootPlan::builder(&img).build().unwrap();
    let rendered = String::from_utf8(plan.render()).unwrap();
    assert!(rendered.contains("puddle_entrypoint_cwd '/srv/app'\n"));
    img.working_dir = Some("relative".into());
    let rendered = String::from_utf8(BootPlan::builder(&img).build().unwrap().render()).unwrap();
    assert!(!rendered.contains("puddle_entrypoint_cwd"));
    let mut no_entry = image(&[], &["bash"], None);
    no_entry.working_dir = Some("/srv".into());
    let rendered =
        String::from_utf8(BootPlan::builder(&no_entry).build().unwrap().render()).unwrap();
    assert!(!rendered.contains("puddle_entrypoint_cwd"));
}

#[test]
fn path_file_restores_the_image_path_quoted() {
    let plan = BootPlan::builder(&image(&[], &[], Some("/usr/local/cargo/bin:/it's")))
        .build()
        .unwrap();
    assert_eq!(
        text(&plan, PATH_FILE_GUEST),
        format!("{GENERATED}export PATH='/usr/local/cargo/bin:/it'\\''s'\n")
    );
    let none = BootPlan::builder(&image(&[], &[], None)).build().unwrap();
    assert!(
        none.files()
            .iter()
            .all(|f| f.path().as_str() != PATH_FILE_GUEST)
    );
}

#[test]
fn a_path_among_the_variables_is_the_one_login_shells_get() {
    let mut env = GuestEnv::new();
    env.set("PATH", "/shims:/usr/local/cargo/bin:/bin").unwrap();
    let plan = BootPlan::builder(&image(&[], &[], Some("/usr/local/cargo/bin:/bin")))
        .env(&env)
        .build()
        .unwrap();
    assert_eq!(
        text(&plan, PATH_FILE_GUEST),
        format!("{GENERATED}export PATH='/shims:/usr/local/cargo/bin:/bin'\n")
    );
    // An image that sets none still gets the file once a path is among the variables.
    let bare = BootPlan::builder(&image(&[], &[], None))
        .env(&env)
        .build()
        .unwrap();
    assert!(text(&bare, PATH_FILE_GUEST).contains("/shims:"));
}

#[test]
fn env_file_exports_every_variable_quoted() {
    let mut env = GuestEnv::new();
    env.set("HTTPS_PROXY", "http://127.0.0.1:3128").unwrap();
    env.set("ODD", "a'b $c\nd").unwrap();
    let plan = BootPlan::builder(&ImageConfig::default())
        .env(&env)
        .build()
        .unwrap();
    assert_eq!(
        text(&plan, ENV_FILE_GUEST),
        format!(
            "{GENERATED}export HTTPS_PROXY='http://127.0.0.1:3128'\nexport ODD='a'\\''b $c\nd'\n"
        )
    );
}

#[test]
fn git_config_has_fsync_identity_and_no_credential_helper() {
    let without_id = BootPlan::builder(&ImageConfig::default()).build().unwrap();
    assert_eq!(
        text(&without_id, GIT_CONFIG_GUEST),
        format!("{GENERATED}[core]\n\tfsync = added\n\tfsyncMethod = batch\n")
    );
    let as_agent = BootPlan::builder(&ImageConfig::default())
        .session_user(SessionUser::Agent)
        .build()
        .unwrap();
    assert_eq!(
        text(&as_agent, GIT_CONFIG_GUEST),
        format!(
            "{GENERATED}[core]\n\tfsync = added\n\tfsyncMethod = batch\n[safe]\n\tdirectory = *\n"
        ),
        "root may work in the session user's checkouts"
    );
    let id = GitIdentity::new(r#"Ada "the" \Countess"#, "ada@example.org").unwrap();
    assert_eq!(id.name(), r#"Ada "the" \Countess"#);
    assert_eq!(id.email(), "ada@example.org");
    let plan = BootPlan::builder(&ImageConfig::default())
        .git_identity(id)
        .build()
        .unwrap();
    let git = text(&plan, GIT_CONFIG_GUEST);
    assert!(git.ends_with(
        "[user]\n\tname = \"Ada \\\"the\\\" \\\\Countess\"\n\temail = \"ada@example.org\"\n"
    ));
    for f in plan.files() {
        let body = String::from_utf8_lossy(f.contents()).to_lowercase();
        assert!(!body.contains("credential"), "{}", f.path());
    }
}

fn author(name: &str) -> GitIdentity {
    GitIdentity::new(name, &format!("{}@example.org", name.to_lowercase())).unwrap()
}

fn rule(globs: &[&str], name: &str) -> GitAuthorRule {
    GitAuthorRule::new(
        globs.iter().map(|g| (*g).to_owned()).collect(),
        author(name),
    )
    .unwrap()
}

#[test]
fn author_rules_become_include_if_blocks_in_order_each_with_its_own_file() {
    let plan = BootPlan::builder(&ImageConfig::default())
        .git_identity(author("Ada"))
        .git_author_rule(rule(
            &["https://github.com/**", "https://*@github.com/**"],
            "Bob",
        ))
        .git_author_rule(rule(&["https://github.com/acme/**"], "Cy"))
        .build()
        .unwrap();
    let bob = format!("/etc/puddle/{}", git_author_name(&author("Bob")));
    let cy = format!("/etc/puddle/{}", git_author_name(&author("Cy")));
    let name_of = |path: &str| path.rsplit('/').next().unwrap().to_owned();
    assert_eq!(
        text(&plan, GIT_CONFIG_GUEST),
        format!(
            "{GENERATED}[core]\n\tfsync = added\n\tfsyncMethod = batch\n\
                 [user]\n\tname = \"Ada\"\n\temail = \"ada@example.org\"\n\
                 [includeIf \"hasconfig:remote.*.url:https://github.com/**\"]\n\tpath = {bob}\n\
                 [includeIf \"hasconfig:remote.*.url:https://*@github.com/**\"]\n\tpath = {bob}\n\
                 [includeIf \"hasconfig:remote.*.url:https://github.com/acme/**\"]\n\tpath = {cy}\n",
            bob = name_of(&bob),
            cy = name_of(&cy),
        )
    );
    assert_eq!(
        text(&plan, &bob),
        format!("{GENERATED}[user]\n\tname = \"Bob\"\n\temail = \"bob@example.org\"\n")
    );
    assert!(text(&plan, &cy).contains("\"Cy\""));
    // The name is a hash of the author's text and never changes: a guest that holds a file of
    // this name keeps meaning the same author.
    assert_eq!(
        git_author_name(&author("Bob")),
        "git-author-8c0e9b6c6bfc0aef.gitconfig"
    );
    // No rule file without a rule, and still no credential helper anywhere.
    let none = BootPlan::builder(&ImageConfig::default()).build().unwrap();
    assert!(
        none.files()
            .iter()
            .all(|f| !f.path().as_str().contains("git-author"))
    );
    for f in plan.files() {
        let body = String::from_utf8_lossy(f.contents()).to_lowercase();
        assert!(!body.contains("credential"), "{}", f.path());
    }
}

/// The guest takes a plan's files one at a time while git may read them: a file name that stands
/// for one author for good, and files written before the config that names them, keep every
/// remote on one author or the next, never on a mix.
#[test]
fn an_author_file_keeps_its_author_and_is_written_before_the_config_that_names_it() {
    let plan_of = |first: &str, second: &str| {
        BootPlan::builder(&ImageConfig::default())
            .git_author_rule(rule(&["https://github.com/**"], first))
            .git_author_rule(rule(&["https://github.com/acme/**"], second))
            .build()
            .unwrap()
    };
    let before = plan_of("Work", "Cy");
    let after = plan_of("Personal", "Work");
    let holder = |plan: &BootPlan, who: &str| {
        plan.files()
            .iter()
            .filter(|f| f.path().as_str().contains("git-author-"))
            .find(|f| String::from_utf8_lossy(f.contents()).contains(who))
            .map(|f| f.path().to_string())
    };
    // Work's file is the same path whether the rule is first or second.
    assert_eq!(holder(&before, "\"Work\""), holder(&after, "\"Work\""));
    assert_ne!(holder(&after, "\"Personal\""), holder(&after, "\"Work\""));
    // The same author in two rules is one file.
    let twice = BootPlan::builder(&ImageConfig::default())
        .git_author_rule(rule(&["https://a.example/**"], "Bob"))
        .git_author_rule(rule(&["https://b.example/**"], "Bob"))
        .build()
        .unwrap();
    assert_eq!(
        twice
            .files()
            .iter()
            .filter(|f| f.path().as_str().contains("git-author-"))
            .count(),
        1
    );
    let order: Vec<&str> = after.files().iter().map(|f| f.path().as_str()).collect();
    let config_at = order.iter().position(|p| *p == GIT_CONFIG_GUEST).unwrap();
    assert!(
        order
            .iter()
            .enumerate()
            .filter(|(_, p)| p.contains("git-author-"))
            .all(|(i, _)| i < config_at),
        "{order:?}"
    );
}

#[test]
fn author_rules_are_checked() {
    let a = author("Ada");
    let globs = |n: usize| (0..n).map(|i| format!("https://h{i}.example/**")).collect();
    for (bad, why) in [
        (GitAuthorRule::new(vec![], a.clone()), "no remote glob"),
        (
            GitAuthorRule::new(globs(MAX_GIT_AUTHOR_GLOBS + 1), a.clone()),
            "too many",
        ),
        (GitAuthorRule::new(vec![String::new()], a.clone()), "empty"),
        (
            GitAuthorRule::new(vec!["a".repeat(1025)], a.clone()),
            "over-long",
        ),
        (
            GitAuthorRule::new(vec!["a\nb".into()], a.clone()),
            "control",
        ),
        (GitAuthorRule::new(vec!["a\"b".into()], a.clone()), "quote"),
        (
            GitAuthorRule::new(vec!["a\\b".into()], a.clone()),
            "backslash",
        ),
    ] {
        let err = bad.unwrap_err();
        assert!(
            matches!(err, PlanError::GitAuthorRule { .. }),
            "{why}: {err}"
        );
        assert!(err.to_string().starts_with("git author rule "), "{err}");
    }
    let ok = GitAuthorRule::new(globs(MAX_GIT_AUTHOR_GLOBS), a).unwrap();
    assert_eq!(ok.globs().len(), MAX_GIT_AUTHOR_GLOBS);
    assert_eq!(ok.author(), &author("Ada"));
    let mut builder = BootPlan::builder(&ImageConfig::default());
    for _ in 0..=MAX_GIT_AUTHOR_RULES {
        builder = builder.git_author_rule(rule(&["https://x.example/**"], "Ada"));
    }
    assert!(matches!(
        builder.build().unwrap_err(),
        PlanError::GitAuthorRule { .. }
    ));
}

#[test]
fn a_plan_holds_exactly_the_most_rules_and_keeps_the_most_hook_output() {
    let mut builder = BootPlan::builder(&ImageConfig::default());
    for _ in 0..MAX_GIT_AUTHOR_RULES {
        builder = builder.git_author_rule(rule(&["https://x.example/**"], "Ada"));
    }
    assert!(builder.build().is_ok());
    assert_eq!(BootPlan::HOOK_MAX_OUTPUT, 262_144);
}

#[test]
fn git_identity_rejects_empty_and_control_characters() {
    let cases = [
        ("", "a@b", "user.name is empty"),
        ("a", " ", "user.email is empty"),
        ("a\nb", "a@b", "user.name contains a control character"),
        ("a", "a@b\0", "user.email contains a control character"),
    ];
    for (name, email, want) in cases {
        let err = GitIdentity::new(name, email).unwrap_err();
        assert_eq!(err.to_string(), format!("git {want}"));
    }
}

#[test]
fn plan_refuses_conflicting_or_unusable_files() {
    let build = |f: GuestFile| BootPlan::builder(&ImageConfig::default()).file(f).build();
    assert_eq!(
        build(file(ENV_FILE_GUEST, "x")).unwrap_err(),
        PlanError::DuplicatePath {
            path: ENV_FILE_GUEST.into()
        }
    );
    assert_eq!(
        build(file("/puddle/boot.sh", "x")).unwrap_err(),
        PlanError::ReservedPath {
            path: "/puddle/boot.sh".into()
        }
    );
    let err = build(file("/etc/a\nb", "x")).unwrap_err();
    assert!(matches!(err, PlanError::UnsafePath { .. }));
    assert!(err.to_string().contains("control character"));
    let two = BootPlan::builder(&ImageConfig::default())
        .file(file("/etc/x", "1"))
        .file(file("/etc/x", "2"))
        .build()
        .unwrap_err();
    assert_eq!(two.to_string(), "two boot files claim /etc/x");
}

#[test]
fn plan_refuses_reserved_env_and_bad_image_values() {
    let mut env = GuestEnv::new();
    env.set("PUDDLE_ROOT", "/tmp").unwrap();
    let err = BootPlan::builder(&ImageConfig::default())
        .env(&env)
        .build()
        .unwrap_err();
    assert_eq!(
        err.to_string(),
        "environment variable PUDDLE_ROOT is reserved for Puddle's boot hook"
    );
    let err = BootPlan::builder(&image(&[], &[], Some("/a\n/b")))
        .build()
        .unwrap_err();
    assert_eq!(
        err.to_string(),
        "the image's ENV PATH contains a NUL or newline"
    );
    let err = BootPlan::builder(&image(&["a\0"], &[], None))
        .build()
        .unwrap_err();
    assert_eq!(err.to_string(), "the image's ENTRYPOINT/CMD contains a NUL");
    // A newline in an argument is a legal byte of an exec argument and passes through.
    let plan = BootPlan::builder(&image(&["sh", "-c", "echo a\necho b"], &[], None))
        .build()
        .unwrap();
    assert_eq!(plan.entrypoint().unwrap(), ["sh", "-c", "echo a\necho b"]);
}

#[test]
fn capture_is_on_unless_switched_off_or_there_is_no_agent() {
    let img = image(&["e"], &[], None);
    let render = |plan: &BootPlan| String::from_utf8(plan.render()).unwrap();

    let on = BootPlan::builder(&img).build().unwrap();
    assert!(on.capture());
    assert!(render(&on).contains("puddle_agent '/puddle/puddle-agent' 3128\npuddle_capture on\n"));

    let off = BootPlan::builder(&img).no_capture().build().unwrap();
    assert!(!off.capture());
    assert!(render(&off).contains("\npuddle_capture off\n"));

    let none = BootPlan::builder(&img).no_agent().build().unwrap();
    assert!(!none.capture(), "capture needs the agent");
    assert!(!render(&none).contains("puddle_capture"));
}

#[test]
fn render_has_header_files_steps_and_end_marker() {
    let plan = BootPlan::builder(&image(&["e"], &[], Some("/bin")))
        .file(file("/etc/it's", "50%\n").with_mode(FileMode::new(0o600)))
        .agent(AgentConfig {
            binary: GuestPath::new("/opt/agent").unwrap(),
            port: 4000,
        })
        .build()
        .unwrap();
    let r = String::from_utf8(plan.render()).unwrap();
    let lines: Vec<&str> = r.lines().collect();
    assert_eq!(lines.first(), Some(&PLAN_HEADER));
    assert_eq!(lines.last(), Some(&"puddle_plan_end"));
    assert!(r.contains("puddle_file '/etc/it'\\''s' 0600 '50\\045\\012'\n"));
    assert!(
        r.contains("puddle_on_change '/usr/local/share/ca-certificates' update-ca-certificates\n")
    );
    assert!(r.contains("puddle_git_include '/etc/puddle/gitconfig'\n"));
    assert!(r.contains("puddle_agent '/opt/agent' 4000\n"));
    assert_eq!(lines.get(1), Some(&"puddle_merge_tool '/opt/agent'"));
    assert!(r.contains(&format!(
        "puddle_entrypoint_env '{ENV_FILE_GUEST}'\npuddle_entrypoint_env '{PATH_FILE_GUEST}'\n"
    )));
    assert_eq!(plan.agent().unwrap().port, 4000);
    // Every line is one call: content newlines are escaped.
    assert_eq!(lines.len(), 2 + plan.files().len() + 7);
    // The agent's port is the one VS Code is told to ignore.
    assert!(text(&plan, MACHINE_SETTINGS_GUEST).contains("\"4000\""));
}

#[test]
fn steps_run_after_the_ca_trigger_once_each_and_must_be_plan_files() {
    let step = GuestPath::new("/usr/local/lib/puddle/step.sh").unwrap();
    let other = GuestPath::new("/usr/local/lib/puddle/other.sh").unwrap();
    let plan = BootPlan::builder(&ImageConfig::default())
        .file(file(step.as_str(), "true\n"))
        .file(file(other.as_str(), "true\n"))
        .step(other.clone())
        .step(step.clone())
        .step(other.clone())
        .build()
        .unwrap();
    assert_eq!(plan.steps(), [other, step.clone()]);
    let r = String::from_utf8(plan.render()).unwrap();
    let trigger = r.find("puddle_on_change").unwrap();
    let first = r
        .find("puddle_step '/usr/local/lib/puddle/other.sh'\n")
        .unwrap();
    let second = r
        .find("puddle_step '/usr/local/lib/puddle/step.sh'\n")
        .unwrap();
    assert!(trigger < first && first < second, "{r}");
    assert_eq!(r.matches("puddle_step ").count(), 2);

    let err = BootPlan::builder(&ImageConfig::default())
        .step(step.clone())
        .build()
        .unwrap_err();
    assert_eq!(
        err,
        PlanError::StepNotInPlan {
            path: step.to_string()
        }
    );
    assert!(err.to_string().contains("/usr/local/lib/puddle/step.sh"));
}

#[test]
fn agent_settings_follow_the_agent_line_quoted() {
    let plan = BootPlan::builder(&ImageConfig::default())
        .agent_env("PUDDLE_AGENT_EDITOR_DIR", "/puddle/code-server")
        .agent_env("PUDDLE_AGENT_EDITOR_DATA", "/w/it's here")
        .build()
        .unwrap();
    let r = String::from_utf8(plan.render()).unwrap();
    assert!(
        r.contains(
            "puddle_agent '/puddle/puddle-agent' 3128\n\
                 puddle_agent_env 'PUDDLE_AGENT_EDITOR_DIR' '/puddle/code-server'\n\
                 puddle_agent_env 'PUDDLE_AGENT_EDITOR_DATA' '/w/it'\\''s here'\n"
        ),
        "{r}"
    );
    assert_eq!(plan.agent_env().len(), 2);
}

#[test]
fn unusable_agent_settings_are_refused_by_name() {
    let build = |env: &[(&str, &str)], agent: bool| {
        let mut b = BootPlan::builder(&ImageConfig::default());
        for (k, v) in env {
            b = b.agent_env(*k, *v);
        }
        if !agent {
            b = b.no_agent();
        }
        b.build().unwrap_err().to_string()
    };
    for (env, why) in [
        (vec![("HTTP_PROXY", "x")], "PUDDLE_AGENT_ name"),
        (vec![("PUDDLE_AGENT_", "x")], "PUDDLE_AGENT_ name"),
        (vec![("PUDDLE_AGENT_x", "x")], "PUDDLE_AGENT_ name"),
        (vec![("PUDDLE_AGENT_A", "a\nb")], "NUL or newline"),
        (vec![("PUDDLE_AGENT_A", "a\0b")], "NUL or newline"),
        (
            vec![("PUDDLE_AGENT_A", "1"), ("PUDDLE_AGENT_A", "2")],
            "set twice",
        ),
    ] {
        let err = build(&env, true);
        assert!(err.contains(why) && err.contains(env[0].0), "{err}");
    }
    let err = build(&[("PUDDLE_AGENT_A", "1")], false);
    assert!(err.contains("starts no agent"), "{err}");
}

#[test]
fn no_agent_leaves_the_agent_step_out() {
    let plan = BootPlan::builder(&ImageConfig::default())
        .no_agent()
        .build()
        .unwrap();
    assert!(plan.agent().is_none());
    let r = String::from_utf8(plan.render()).unwrap();
    assert!(!r.contains("puddle_agent "));
    // Merged files still have their tool: the agent binary's default mount.
    assert!(r.contains("puddle_merge_tool '/puddle/puddle-agent'\n"));
    assert!(text(&plan, MACHINE_SETTINGS_GUEST).contains("\"3128\""));
}

#[test]
fn merged_files_render_their_spec_and_are_counted() {
    use puddle_types::{MergeEntry, MergeFormat, MergeSpec};
    let spec = MergeSpec::new(
        MergeFormat::Json,
        vec![MergeEntry::json(&["a"], &serde_json::json!("50%"))],
    )
    .unwrap();
    let merged = GuestFile::merged(GuestPath::new("/root/c.json").unwrap(), spec)
        .with_mode(FileMode::new(0o600));
    // Every plan merges VS Code's Machine settings.
    let without = BootPlan::builder(&ImageConfig::default()).build().unwrap();
    assert_eq!(without.merged_paths(), [MACHINE_SETTINGS_GUEST]);
    let plan = BootPlan::builder(&ImageConfig::default())
        .file(merged)
        .build()
        .unwrap();
    assert!(plan.merged_paths().contains(&"/root/c.json".to_owned()));
    assert!(
        plan.merged_paths()
            .contains(&MACHINE_SETTINGS_GUEST.to_owned())
    );
    assert_eq!(plan.merge_tool().as_str(), AGENT_GUEST);
    let r = String::from_utf8(plan.render()).unwrap();
    assert!(
            r.contains(
                r#"puddle_merge '/root/c.json' 0600 '{"format":"json","entries":[{"key":["a"],"value":"\134"50\045\134""}]}'"#
            ),
            "{r}"
        );
}

#[test]
fn a_session_owned_file_is_announced_just_before_its_own_line() {
    let plan = BootPlan::builder(&ImageConfig::default())
        .file(file("/opt/g/a", "x").with_session_owner())
        .file(file("/opt/g/b", "y"))
        .build()
        .unwrap();
    let r = String::from_utf8(plan.render()).unwrap();
    assert!(
        r.contains("\npuddle_session_owned '/opt/g/a'\npuddle_file '/opt/g/a' 0644 "),
        "{r}"
    );
    assert_eq!(r.matches("puddle_session_owned").count(), 1, "{r}");
}

#[test]
fn a_kept_file_renders_as_its_path_alone() {
    let plan = BootPlan::builder(&ImageConfig::default())
        .file(GuestFile::kept(
            GuestPath::new("/w/.puddle/editor/w.code-workspace").unwrap(),
        ))
        .build()
        .unwrap();
    let r = String::from_utf8(plan.render()).unwrap();
    assert!(
        r.contains("\npuddle_keep '/w/.puddle/editor/w.code-workspace'\n"),
        "{r}"
    );
    assert!(!r.contains("puddle_merge '/w/"), "{r}");
}

fn env_of(pairs: &[(&str, &str)]) -> GuestEnv {
    let mut env = GuestEnv::new();
    for (name, value) in pairs {
        env.set(name, value).unwrap();
    }
    env
}

#[test]
fn sudo_keeps_every_variable_of_the_plan_and_the_file_is_not_writable() {
    let env = env_of(&[("API_TOKEN", "stand-in"), ("HTTPS_PROXY", "http://p:1")]);
    let plan = BootPlan::builder(&ImageConfig::default())
        .env(&env)
        .build()
        .unwrap();
    assert_eq!(
        text(&plan, SUDOERS_ENV_GUEST),
        format!("{GENERATED}Defaults env_keep += \"API_TOKEN HTTPS_PROXY\"\n")
    );
    let f = plan
        .files()
        .iter()
        .find(|f| f.path().as_str() == SUDOERS_ENV_GUEST)
        .unwrap();
    assert_eq!(f.mode(), 0o440);
}

#[test]
fn bash_and_zsh_startup_files_get_the_same_exports_as_a_merged_block() {
    let env = env_of(&[("ODD", "a'b $c"), ("PLAIN", "x")]);
    let plan = BootPlan::builder(&ImageConfig::default())
        .env(&env)
        .build()
        .unwrap();
    for path in [BASH_RC_GUEST, ZSH_ENV_GUEST] {
        let f = plan
            .files()
            .iter()
            .find(|f| f.path().as_str() == path)
            .unwrap_or_else(|| panic!("no {path}"));
        let ApplyKind::Merge(spec) = f.apply() else {
            panic!("{path} is not merged")
        };
        assert_eq!(spec.format(), puddle_types::MergeFormat::ShellBlock);
        // Both start with the same exports; bash then adds the shell init (tested below).
        assert!(
            spec.entries()[0].value().starts_with(
            "if [ -z \"${PUDDLE_SHELL_ENV_APPLIED:-}\" ]; then\n  export PUDDLE_SHELL_ENV_APPLIED=1\n  export ODD='a'\\''b $c'\n  export PLAIN='x'\nfi"
        ));
    }
}

fn shell_block_of(plan: &BootPlan, path: &str) -> String {
    let f = plan
        .files()
        .iter()
        .find(|f| f.path().as_str() == path)
        .unwrap_or_else(|| panic!("no {path}"));
    let ApplyKind::Merge(spec) = f.apply() else {
        panic!("{path} is not merged")
    };
    spec.entries()[0].value().to_owned()
}

/// Runs `script` in `sh` with only `env` in its environment and returns its stdout.
fn sh_out(script: &str, env: &[(&str, &str)]) -> String {
    let out = std::process::Command::new("sh")
        .args(["-c", script])
        .env_clear()
        .envs(env.iter().copied())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn a_nested_shell_keeps_what_its_caller_set_instead_of_the_blocks_exports() {
    let plan = BootPlan::builder(&ImageConfig::default())
        .env(&env_of(&[("TEST_OVERRIDE", "from-plan")]))
        .build()
        .unwrap();
    let block = shell_block_of(&plan, BASH_RC_GUEST);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("block.sh");
    std::fs::write(&file, &block).unwrap();
    // `sh` reads a backslash in a Windows temp path as an escape, so it gets forward slashes.
    let source = format!(". '{}'", file.display().to_string().replace('\\', "/"));
    // A first shell has no sentinel: the block applies.
    assert_eq!(
        sh_out(&format!("{source}; printf %s \"$TEST_OVERRIDE\""), &[]),
        "from-plan"
    );
    // The caller overrode the variable and a shell below it sources the block again: it stays.
    let nested = format!(
        "{source}; TEST_OVERRIDE=caller; export TEST_OVERRIDE; sh -c '{source}; printf %s \"$TEST_OVERRIDE\"'"
    );
    assert_eq!(sh_out(&nested, &[]), "caller");
    // Without the sentinel (after `sudo`) the block applies again.
    let after_sudo = format!(
        "TEST_OVERRIDE=caller; export TEST_OVERRIDE; {source}; printf %s \"$TEST_OVERRIDE\""
    );
    assert_eq!(sh_out(&after_sudo, &[]), "from-plan");
}

#[test]
fn the_bash_startup_block_loads_the_prompt_name_file_and_zsh_does_not() {
    let plan = BootPlan::builder(&ImageConfig::default())
        .env(&env_of(&[("PLAIN", "x")]))
        .build()
        .unwrap();
    let load = format!(". {PROMPT_NAME_FILE_GUEST}");
    assert!(shell_block_of(&plan, BASH_RC_GUEST).contains(&load));
    assert!(!shell_block_of(&plan, ZSH_ENV_GUEST).contains(&load));
}

#[test]
fn interactive_bash_sources_the_shell_init_once_and_zsh_not_at_all() {
    let plan = BootPlan::builder(&ImageConfig::default())
        .env(&env_of(&[("PLAIN", "x")]))
        .build()
        .unwrap();
    let block = shell_block_of(&plan, BASH_RC_GUEST);
    assert!(block.contains(". /puddle/shell-init/init.sh"), "{block}");
    assert!(!shell_block_of(&plan, ZSH_ENV_GUEST).contains("shell-init"));
    // Run the block twice in one interactive `sh` (as a login bash does: bash.bashrc, then the
    // loader) against a stand-in init that counts: it runs once. The block's path is the guest's,
    // so the stand-in replaces it in the text.
    let dir = tempfile::tempdir().unwrap();
    let init = dir.path().join("init.sh");
    std::fs::write(&init, "RUNS=$((${RUNS:-0}+1))\n").unwrap();
    let init_path = init.display().to_string().replace('\\', "/");
    let text = block.replace("/puddle/shell-init/init.sh", &init_path);
    let write = |name: &str, text: &str| {
        let file = dir.path().join(name);
        std::fs::write(&file, text).unwrap();
        format!(". '{}'", file.display().to_string().replace('\\', "/"))
    };
    // `$-` holds `i` in an interactive shell; the test's `sh -c` is not one, so it is faked.
    let interactive = write("on.sh", &text.replace("case $- in", "case i in"));
    let twice = format!("{interactive}; {interactive}; printf %s \"$RUNS\"");
    assert_eq!(sh_out(&twice, &[]), "1");
    // Not interactive: the init is left alone.
    let not_interactive = write("off.sh", &text);
    assert_eq!(
        sh_out(
            &format!("{not_interactive}; printf %s \"${{RUNS-none}}\""),
            &[]
        ),
        "none"
    );
}

#[test]
fn interactive_shells_activate_mise_only_with_the_layer_on_and_the_code_trusted() {
    let build = |pairs: &[(&str, &str)]| {
        BootPlan::builder(&ImageConfig::default())
            .env(&env_of(pairs))
            .build()
            .unwrap()
    };
    let on = build(&[
        ("MISE_DATA_DIR", "/w/data"),
        ("MISE_TRUSTED_CONFIG_PATHS", "/w"),
    ]);
    let bash = shell_block_of(&on, BASH_RC_GUEST);
    assert!(
        bash.contains(
            "*i*) command -v mise >/dev/null 2>&1 && eval \"$(mise activate bash)\" ;; esac\n"
        ),
        "{bash}"
    );
    assert!(bash.contains("  export MISE_DATA_DIR="), "{bash}");
    let zsh = shell_block_of(&on, ZSH_ENV_GUEST);
    assert!(
        zsh.contains("[[ -o interactive ]]") && zsh.contains("mise activate zsh"),
        "{zsh}"
    );

    let no_trust = build(&[("MISE_DATA_DIR", "/w/data")]);
    let off = build(&[("OTHER", "x")]);
    for plan in [&no_trust, &off] {
        for path in [BASH_RC_GUEST, ZSH_ENV_GUEST] {
            assert!(!shell_block_of(plan, path).contains("mise activate"));
        }
    }
}

#[test]
fn an_empty_environment_writes_no_sudo_or_shell_files() {
    let plan = BootPlan::builder(&ImageConfig::default()).build().unwrap();
    for path in [SUDOERS_ENV_GUEST, BASH_RC_GUEST, ZSH_ENV_GUEST] {
        assert!(plan.files().iter().all(|f| f.path().as_str() != path));
    }
}

#[test]
fn an_environment_too_large_for_the_shell_files_is_refused_by_name() {
    let env = env_of(&[("HUGE", &"x".repeat(300 << 10))]);
    let err = BootPlan::builder(&ImageConfig::default())
        .env(&env)
        .build()
        .unwrap_err();
    assert!(
        matches!(&err, PlanError::ShellEnv { reason } if reason.contains("too large")),
        "{err}"
    );
}

#[test]
fn session_user_is_the_one_the_plan_was_given() {
    let agent = BootPlan::builder(&ImageConfig::default())
        .session_user(SessionUser::Agent)
        .build()
        .unwrap();
    assert_eq!(agent.session_user(), SessionUser::Agent);
}
