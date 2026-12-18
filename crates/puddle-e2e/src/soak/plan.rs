// SPDX-License-Identifier: AGPL-3.0-or-later
//! The soak run's timeline: the soak playbook's day (its schedule of events and its
//! workloads) in playbook minutes, and the profiles that fit it into the time a runner has.
//! A profile only says how many real seconds a playbook hour lasts; the order of the day, the
//! loops' rounds and the sample count per hour stay the playbook's.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Minutes of one playbook hour.
const MINUTES: u64 = 60;

/// How long a run's playbook hour lasts, and how long its night is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Profile {
    /// The name `--profile` takes.
    pub name: &'static str,
    /// Real seconds of one playbook hour.
    pub hour_secs: u64,
    /// Playbook hours of load: the loops and the events.
    pub active_hours: u64,
    /// Playbook hours of the idle night that follows.
    pub idle_hours: u64,
}

/// The real day on a runner with no time limit: 8 hours of load and a 4 hour night (12 h).
pub const FULL: Profile = Profile {
    name: "full",
    hour_secs: 3600,
    active_hours: 8,
    idle_hours: 4,
};

/// The same day in 20 minutes an hour (4 h, 4 h 7 min with the start), so a hosted runner's job
/// keeps about 90 minutes under its 355 minute limit after the 15 minute build. At 22.5 minutes
/// an hour (4.5 h) the job took 292 minutes, and the limit cannot rise past the 360 minute cap.
/// Nothing is dropped: the events, the rounds, the night and the samples per playbook hour are
/// the playbook's, and every round and event takes seconds against the 10 minutes or more of real
/// time between two of them.
pub const HOSTED: Profile = Profile {
    name: "hosted",
    hour_secs: 1200,
    active_hours: 8,
    idle_hours: 4,
};

/// A minute an hour (10 minutes): the pull-request run and the planted-leak canary.
pub const SMOKE: Profile = Profile {
    name: "smoke",
    hour_secs: 60,
    active_hours: 8,
    idle_hours: 2,
};

/// Six seconds an hour (about 15 seconds a run): the harness's own tests drive `puddle-soak run`
/// with it; no workflow uses it.
pub const QUICK: Profile = Profile {
    name: "quick",
    hour_secs: 6,
    active_hours: 1,
    idle_hours: 1,
};

/// Every profile.
pub const PROFILES: [Profile; 4] = [FULL, HOSTED, SMOKE, QUICK];

impl Profile {
    /// The profile called `name`.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        PROFILES.into_iter().find(|p| p.name == name)
    }

    /// Real time from hour 0 to playbook minute `minute`.
    #[must_use]
    pub const fn at(self, minute: u64) -> Duration {
        Duration::from_millis(minute * self.hour_secs * 1000 / MINUTES)
    }

    /// Real length of the loaded part.
    #[must_use]
    pub const fn active(self) -> Duration {
        self.at(self.active_hours * MINUTES)
    }

    /// Real length of the idle night.
    #[must_use]
    pub const fn idle(self) -> Duration {
        self.at(self.idle_hours * MINUTES)
    }

    /// The sampler's period: 5 playbook minutes, never under a second.
    #[must_use]
    pub fn sample_every(self) -> Duration {
        self.at(5).max(Duration::from_secs(1))
    }

    /// The pause between the web-app requests: 10 s in the full profile, 1/6 playbook minute
    /// elsewhere, never under a second.
    #[must_use]
    pub fn w4_every(self) -> Duration {
        (self.at(1) / 6).max(Duration::from_secs(1))
    }

    /// Seconds the failed-request share covers: 5 playbook minutes (300 s in the full profile), at
    /// least two requests.
    #[must_use]
    pub fn w4_window_secs(self) -> u64 {
        self.at(5).max(self.w4_every() * 2).as_secs().max(2)
    }

    /// How long the sampler runs alone before the workloads start: 15 playbook minutes.
    #[must_use]
    pub const fn sampler_alone(self) -> Duration {
        self.at(15)
    }
}

/// One event of the schedule, on top of the loops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// 0:00: workloads up, the baseline probes and build times.
    Baseline,
    /// Once an hour: the Inbox answered in a batch (deny the stand-in's made-up `qa-soak-` hosts, allow every other pending host).
    InboxBatch,
    /// 1:00: the JavaScript workspace stopped and started.
    RestartJs,
    /// 2:00: Puddle quit and started again.
    RestartPuddle,
    /// 2:30: Activity loaded, scrolled to the end, exported (Playwright).
    Activity,
    /// 3:00: 200 rules added and deleted through the API, 20 through the UI (Playwright).
    Rules,
    /// 3:30: 500 new hosts from the agent's workspace at once, then the Inbox (Playwright).
    Flood,
    /// 4:30: `puddle backup` while the loops run.
    Backup,
    /// 5:00: the hard kill of `puddle serve`; the next start reconciles.
    HardKill,
    /// 7:00: the Inbox batch with keyboard shortcuts (Playwright).
    InboxKeys,
    /// 8:00: the loops stop; the night begins.
    StopLoops,
}

impl Event {
    /// Whether the event drives the UI (the `--ui` command runs it).
    #[must_use]
    pub const fn in_the_ui(self) -> bool {
        matches!(
            self,
            Self::Activity | Self::Rules | Self::Flood | Self::InboxKeys
        )
    }

    /// Whether the event ends a round of `workload` that is in flight: a restart of the
    /// JavaScript workspace cuts its round only; a restart or hard kill of `puddle serve` ends
    /// every exec session, so it cuts all of them. The cut round is expected, not a finding.
    #[must_use]
    pub const fn cuts(self, workload: Workload) -> bool {
        match self {
            Self::RestartJs => matches!(workload, Workload::Js),
            Self::RestartPuddle | Self::HardKill => true,
            _ => false,
        }
    }

    /// The name the run log and the UI command use.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Baseline => "baseline",
            Self::InboxBatch => "inbox-batch",
            Self::RestartJs => "restart-js",
            Self::RestartPuddle => "restart-puddle",
            Self::Activity => "activity",
            Self::Rules => "rules",
            Self::Flood => "flood",
            Self::Backup => "backup",
            Self::HardKill => "hard-kill",
            Self::InboxKeys => "inbox-keys",
            Self::StopLoops => "stop-loops",
        }
    }
}

/// The planned events that began during the day, to tell a round they cut from one that failed.
#[derive(Debug, Clone, Default)]
pub struct Cuts(Arc<Mutex<Vec<(Instant, Event)>>>);

impl Cuts {
    /// Notes that `event` begins now.
    pub fn began(&self, event: Event) {
        self.0.lock().unwrap().push((Instant::now(), event));
    }

    /// The event that cut a round of `workload` started at `started`: one that began after it
    /// and ends its exec session. `None` for a round nothing planned touched.
    #[must_use]
    pub fn cut(&self, started: Instant, workload: Workload) -> Option<Event> {
        let events = self.0.lock().unwrap();
        events
            .iter()
            .find(|&&(at, e)| at >= started && e.cuts(workload))
            .map(|&(_, e)| e)
    }
}

/// The events at fixed hours, as playbook minute and event. The 1:30, 4:00 and 6:00 events are
/// settled by other tests (the playbook's table of who runs what), so they are not here.
const FIXED: [(u64, Event); 10] = [
    (0, Event::Baseline),
    (60, Event::RestartJs),
    (120, Event::RestartPuddle),
    (150, Event::Activity),
    (180, Event::Rules),
    (210, Event::Flood),
    (270, Event::Backup),
    (300, Event::HardKill),
    (420, Event::InboxKeys),
    (480, Event::StopLoops),
];

/// The day's events in time order: the fixed ones and an Inbox batch at every half past (the
/// playbook answers the Inbox "once an hour", the first at 0:30) except 7:30, where the 7:00
/// keyboard batch already did it. With `workloads` off only the baseline and the stop remain.
#[must_use]
pub fn events(profile: Profile, workloads: bool) -> Vec<(u64, Event)> {
    let end = profile.active_hours * MINUTES;
    let mut out: Vec<(u64, Event)> = FIXED
        .iter()
        .copied()
        .filter(|&(m, e)| {
            m <= end && (workloads || matches!(e, Event::Baseline | Event::StopLoops))
        })
        .map(|(m, e)| (m.min(end), e))
        .collect();
    if workloads {
        out.extend(
            (0..profile.active_hours)
                .map(|h| h * MINUTES + 30)
                .filter(|&m| m != 450)
                .map(|m| (m, Event::InboxBatch)),
        );
    }
    out.sort_by_key(|&(m, _)| m);
    out
}

/// One workload loop of the day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Workload {
    /// The Rust build loop.
    Build,
    /// The pnpm install and build loop.
    Js,
    /// The simulated agent's rounds against the lab forge.
    Agent,
}

impl Workload {
    /// Every loop.
    pub const ALL: [Self; 3] = [Self::Build, Self::Js, Self::Agent];

    /// Playbook minutes between rounds.
    #[must_use]
    pub const fn period(self) -> u64 {
        match self {
            Self::Build => 20,
            Self::Js => 30,
            Self::Agent => 15,
        }
    }

    /// The workspace name of the playbook.
    #[must_use]
    pub const fn workspace(self) -> &'static str {
        match self {
            Self::Build => "qa-soak-build",
            Self::Js => "qa-soak-js",
            Self::Agent => "qa-soak-agent",
        }
    }

    /// How long one round may run before it counts as stuck and is killed: twice its period, but
    /// never less than its fixed work takes on a slow hosted runner. A profile scales the period,
    /// not the work: a Js round is a whole vite install and build, and in the smoke profile its
    /// two periods are 60 s. On ubuntu-24.04 runners its smoke rounds took 32 to 45 s on the
    /// faster machines GitHub hands out and 49 to 60 s on the slower ones, whose release build of
    /// the program takes 12.5 instead of 9.5 minutes as well (soak runs 47408679807 and
    /// 47428150268 on develop two hours apart; 50270040050 killed one at 60 s). 120 s is twice
    /// the slowest. In the smoke profile a round past three periods (90 s) is still MAJOR, as the
    /// third skipped round.
    #[must_use]
    pub fn limit(self, profile: Profile) -> Duration {
        let least = match self {
            Self::Js => Duration::from_secs(120),
            Self::Build | Self::Agent => Duration::ZERO,
        };
        profile.at(2 * self.period()).max(least)
    }

    /// The script under the scripts folder that runs one round (`$1` is the round number).
    #[must_use]
    pub const fn script(self) -> &'static str {
        match self {
            Self::Build => "build-round.sh",
            Self::Js => "js-round.sh",
            Self::Agent => "agent-round.sh",
        }
    }
}

/// The playbook minutes `workload` starts a round at: from 0 every period, while the loops run.
#[must_use]
pub fn rounds(profile: Profile, workload: Workload) -> Vec<u64> {
    (0..profile.active_hours * MINUTES)
        .step_by(usize::try_from(workload.period()).unwrap_or(usize::MAX))
        .collect()
}

/// Whether the round of `workload` planned at playbook minute `minute` is already late when the
/// day reaches it `elapsed` into the day: its next round is due too. A baseline or an event that
/// runs longer than a period holds the day back; the rounds it held are stale, and starting them
/// now would only queue each one behind the round started a moment before.
#[must_use]
pub fn late(profile: Profile, workload: Workload, minute: u64, elapsed: Duration) -> bool {
    elapsed >= profile.at(minute + workload.period())
}

#[cfg(test)]
mod tests;
