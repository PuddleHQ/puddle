// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[test]
fn the_full_day_is_twelve_real_hours_and_the_hosted_one_fits_a_six_hour_job() {
    assert_eq!(FULL.active() + FULL.idle(), Duration::from_hours(12));
    let hosted = HOSTED.active() + HOSTED.idle();
    assert_eq!(hosted, Duration::from_mins(4 * 60 + 30));
    assert_eq!(SMOKE.active() + SMOKE.idle(), Duration::from_mins(10));
}

#[test]
fn a_playbook_minute_scales_with_the_hour() {
    assert_eq!(FULL.at(150), Duration::from_mins(150));
    assert_eq!(HOSTED.at(60), Duration::from_secs(1350));
    assert_eq!(SMOKE.at(30), Duration::from_secs(30));
    assert_eq!(FULL.sample_every(), Duration::from_mins(5));
    assert_eq!(SMOKE.sample_every(), Duration::from_secs(5));
    assert_eq!(SMOKE.sampler_alone(), Duration::from_secs(15));
}

#[test]
fn profiles_are_found_by_name() {
    assert_eq!(Profile::named("hosted"), Some(HOSTED));
    assert_eq!(Profile::named("nope"), None);
}

#[test]
fn the_day_has_the_playbooks_events_in_order() {
    let day = events(FULL, true);
    let at = |e: Event| -> Vec<u64> {
        day.iter()
            .filter(|&&(_, x)| x == e)
            .map(|&(m, _)| m)
            .collect()
    };
    assert_eq!(at(Event::Baseline), [0]);
    assert_eq!(at(Event::RestartPuddle), [120]);
    assert_eq!(at(Event::HardKill), [300]);
    assert_eq!(at(Event::InboxKeys), [420]);
    assert_eq!(at(Event::StopLoops), [480]);
    assert_eq!(at(Event::InboxBatch), [30, 90, 150, 210, 270, 330, 390]);
    assert!(day.windows(2).all(|w| w[0].0 <= w[1].0), "{day:?}");
    let ui: Vec<Event> = day
        .iter()
        .map(|&(_, e)| e)
        .filter(|e| e.in_the_ui())
        .collect();
    assert_eq!(
        ui,
        [
            Event::Activity,
            Event::Rules,
            Event::Flood,
            Event::InboxKeys
        ]
    );
}

#[test]
fn without_workloads_only_the_baseline_and_the_stop_remain() {
    assert_eq!(
        events(SMOKE, false),
        [(0, Event::Baseline), (480, Event::StopLoops)]
    );
}

#[test]
fn each_loop_starts_a_round_every_period_while_the_loops_run() {
    assert_eq!(rounds(FULL, Workload::Build).len(), 24);
    assert_eq!(rounds(FULL, Workload::Js).len(), 16);
    let agent = rounds(FULL, Workload::Agent);
    assert_eq!(agent.len(), 32);
    assert_eq!(agent.first(), Some(&0));
    assert_eq!(agent.last(), Some(&465));
}

#[test]
fn a_smoke_js_round_gets_its_real_cost_and_the_others_twice_their_period() {
    // Soak run 50270040050 killed a 60 s smoke Js round; the slow runners' rounds reach 60 s.
    assert_eq!(Workload::Js.limit(SMOKE), Duration::from_secs(120));
    assert_eq!(Workload::Build.limit(SMOKE), Duration::from_secs(40));
    assert_eq!(Workload::Agent.limit(SMOKE), Duration::from_secs(30));
    assert_eq!(Workload::Js.limit(HOSTED), Duration::from_secs(1350));
    assert_eq!(Workload::Js.limit(FULL), Duration::from_secs(3600));
}

#[test]
fn rounds_held_back_by_a_long_baseline_are_late_and_the_one_still_due_is_not() {
    // Soak run 47377695237: the smoke baseline held the day for 99 s, past six agent rounds.
    let held = Duration::from_secs(99);
    let started: Vec<u64> = rounds(SMOKE, Workload::Agent)
        .into_iter()
        .take_while(|&m| SMOKE.at(m) <= held)
        .filter(|&m| !late(SMOKE, Workload::Agent, m, held))
        .collect();
    assert_eq!(started, [90]);
    // The same baseline is shorter than one hosted round: that round is still due.
    assert!(!late(HOSTED, Workload::Agent, 0, held));
}

#[test]
fn a_round_on_time_or_just_behind_is_not_late() {
    assert!(!late(SMOKE, Workload::Agent, 30, SMOKE.at(30)));
    assert!(!late(SMOKE, Workload::Agent, 30, SMOKE.at(44)));
    assert!(late(SMOKE, Workload::Agent, 30, SMOKE.at(45)));
}

#[test]
fn a_restart_cuts_the_rounds_it_ends_and_no_others() {
    for w in Workload::ALL {
        assert!(Event::RestartPuddle.cuts(w) && Event::HardKill.cuts(w));
        assert!(!Event::Backup.cuts(w) && !Event::InboxBatch.cuts(w));
    }
    assert!(Event::RestartJs.cuts(Workload::Js));
    assert!(!Event::RestartJs.cuts(Workload::Build) && !Event::RestartJs.cuts(Workload::Agent));
}

#[test]
fn a_round_is_cut_only_by_an_event_that_began_after_it_started() {
    let cuts = Cuts::default();
    let before = Instant::now();
    assert_eq!(cuts.cut(before, Workload::Js), None);
    cuts.began(Event::Backup);
    assert_eq!(cuts.cut(before, Workload::Js), None);
    cuts.began(Event::RestartJs);
    assert_eq!(cuts.cut(before, Workload::Build), None);
    assert_eq!(cuts.cut(before, Workload::Js), Some(Event::RestartJs));
    cuts.began(Event::HardKill);
    assert_eq!(cuts.cut(before, Workload::Build), Some(Event::HardKill));
    assert_eq!(cuts.cut(Instant::now(), Workload::Js), None);
}

#[test]
fn the_web_app_window_is_five_playbook_minutes_in_every_profile() {
    assert_eq!(FULL.w4_every(), Duration::from_secs(10));
    assert_eq!(FULL.w4_window_secs(), 300);
    assert_eq!(HOSTED.w4_every(), Duration::from_millis(3750));
    assert_eq!(HOSTED.w4_window_secs(), 112);
    // A smoke hour is 60 s: the window is 5 s, not five hours.
    assert_eq!(SMOKE.w4_every(), Duration::from_secs(1));
    assert_eq!(SMOKE.w4_window_secs(), 5);
}

#[test]
fn every_event_and_workload_has_the_name_and_script_the_run_log_and_the_guest_use() {
    let names: Vec<&str> = [
        Event::Baseline,
        Event::InboxBatch,
        Event::RestartJs,
        Event::RestartPuddle,
        Event::Activity,
        Event::Rules,
        Event::Flood,
        Event::Backup,
        Event::HardKill,
        Event::InboxKeys,
        Event::StopLoops,
    ]
    .iter()
    .map(|e| e.name())
    .collect();
    assert_eq!(
        names,
        [
            "baseline",
            "inbox-batch",
            "restart-js",
            "restart-puddle",
            "activity",
            "rules",
            "flood",
            "backup",
            "hard-kill",
            "inbox-keys",
            "stop-loops"
        ]
    );
    let loops: Vec<(&str, &str)> = Workload::ALL
        .iter()
        .map(|w| (w.workspace(), w.script()))
        .collect();
    assert_eq!(
        loops,
        [
            ("qa-soak-build", "build-round.sh"),
            ("qa-soak-js", "js-round.sh"),
            ("qa-soak-agent", "agent-round.sh")
        ]
    );
}
