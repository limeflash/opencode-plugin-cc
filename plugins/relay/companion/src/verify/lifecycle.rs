//! One background job: the launcher, its worker, a second worker started by mistake, `cancel`, and the
//! sweep every listing does. Launcher and workers can die at any point; pids can be reused.

use std::sync::OnceLock;

use super::{explore, Model};
use crate::jobs::{self, Job, Kind, Status};

/// The part of a job record the rules are about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Record {
    status: Status,
    pid: Option<u32>,
}

const QUEUED: Record = Record {
    status: Status::Queued,
    pid: None,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Launcher {
    WriteFile,
    WriteSummary,
    Spawn,
    RecordPid,
    Gone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Worker {
    NotStarted,
    Started,
    Running,
    Gone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Cancel {
    NotAsked,
    /// Read an active job, with this pid.
    Read(Option<u32>),
    /// Marked it cancelled, and will stop this pid.
    Marked(Option<u32>),
    Succeeded,
    Refused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Sweep {
    Idle,
    /// Saw a stale summary.
    Found,
    /// Marked the job failed, and will stop what this worker left behind.
    Marked(u32),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct State {
    /// `jobs/<id>.json`
    file: Option<Record>,
    /// The entry in `state.json`, which listings read without a lock.
    summary: Option<Record>,
    launcher: Launcher,
    workers: [Worker; 2],
    /// The opencode or codex each worker started, still running.
    engines: [bool; 2],
    /// The worker's pid belongs to an unrelated program by now.
    reused: [bool; 2],
    cancel: Cancel,
    sweep: Sweep,
    /// More than 60 s have passed since the job was created.
    late: bool,
    claims: u8,
}

/// Turned off one at a time to see that the exploration notices.
struct Lifecycle {
    keeps_cancelled: bool,
    claims_only_queued: bool,
    notices_reused_pids: bool,
    cancel_stops_orphans: bool,
}

const REAL: Lifecycle = Lifecycle {
    keeps_cancelled: true,
    claims_only_queued: true,
    notices_reused_pids: true,
    cancel_stops_orphans: true,
};

fn pid(worker: usize) -> u32 {
    100 + u32::try_from(worker).expect("small")
}

fn job(record: Record) -> Job {
    static BASE: OnceLock<Job> = OnceLock::new();
    let base = BASE.get_or_init(|| Job::new(Kind::Task, "t", "s", std::path::Path::new("/w")));
    Job {
        status: record.status,
        pid: record.pid,
        ..base.clone()
    }
}

fn record(job: &Job) -> Record {
    Record {
        status: job.status,
        pid: job.pid,
    }
}

impl State {
    fn runs(&self, worker: usize) -> bool {
        matches!(self.workers[worker], Worker::Started | Worker::Running)
    }

    /// `process::may_be_ours`, or only "some process has this pid".
    fn is_running(&self, model: &Lifecycle, who: u32) -> bool {
        (0..2).any(|w| {
            pid(w) == who && (self.runs(w) || (self.reused[w] && !model.notices_reused_pids))
        })
    }

    fn is_stale(&self, model: &Lifecycle, record: Record) -> bool {
        let job = job(record);
        let created = time::OffsetDateTime::parse(
            &job.created_at,
            &time::format_description::well_known::Rfc3339,
        )
        .expect("time");
        let now = created + time::Duration::seconds(if self.late { 61 } else { 1 });
        jobs::is_stale_at(&job, &|p| self.is_running(model, p), now)
    }

    /// `Store::update_job`: one step for others, because it holds the state lock. A process that dies
    /// inside leaves the file written and the summary not (`dies`).
    fn update(&mut self, model: &Lifecycle, dies: bool, change: impl FnOnce(&mut Job)) -> Record {
        let before = job(self.file.expect("written before anyone knows the id"));
        let mut after = before.clone();
        change(&mut after);
        if model.keeps_cancelled {
            jobs::keep_cancelled(&before, &mut after);
        }
        self.file = Some(record(&after));
        if !dies {
            self.write_summary(model, record(&after));
        }
        record(&after)
    }

    /// `state::upsert`
    fn write_summary(&mut self, model: &Lifecycle, new: Record) {
        let mut summary = job(new);
        if let (Some(old), true) = (self.summary, model.keeps_cancelled) {
            jobs::keep_cancelled(&job(old), &mut summary);
        }
        self.summary = Some(record(&summary));
    }

    /// `kill_tree` on a worker takes its engine along.
    fn kill(&mut self, who: u32) {
        for w in 0..2 {
            if pid(w) == who {
                self.workers[w] = Worker::Gone;
                self.engines[w] = false;
            }
        }
    }

    fn kill_orphans(&mut self, group: u32) {
        for (w, engine) in self.engines.iter_mut().enumerate() {
            if pid(w) == group {
                *engine = false;
            }
        }
    }

    /// A listing made after everything has settled.
    fn swept(&self, model: &Lifecycle) -> Self {
        let mut s = self.clone();
        s.late = true;
        if s.summary.is_some_and(|r| s.is_stale(model, r)) {
            s.sweep = Sweep::Found;
            s = s.sweep_step(model);
            if let Sweep::Marked(_) = s.sweep {
                s = s.sweep_step(model);
            }
        }
        s
    }

    /// `jobs::sweep_dead`
    fn sweep_step(&self, model: &Lifecycle) -> Self {
        let mut s = self.clone();
        match s.sweep {
            Sweep::Idle => s.sweep = Sweep::Found,
            Sweep::Found => {
                let stale = self.is_stale(model, s.file.expect("file"));
                let mut orphaned = None;
                s.update(model, false, |j| {
                    if stale {
                        orphaned = j.pid;
                        jobs::mark_dead(j);
                    }
                });
                s.sweep = orphaned.map_or(Sweep::Idle, Sweep::Marked);
            }
            Sweep::Marked(group) => {
                s.kill_orphans(group);
                s.sweep = Sweep::Idle;
            }
        }
        s
    }
}

impl Lifecycle {
    fn launcher(&self, s: &State, add: &mut impl FnMut(&str, State)) {
        let mut n = s.clone();
        match s.launcher {
            Launcher::Gone => return,
            Launcher::WriteFile => {
                n.file = Some(QUEUED);
                n.launcher = Launcher::WriteSummary;
            }
            Launcher::WriteSummary => {
                n.write_summary(self, QUEUED);
                n.launcher = Launcher::Spawn;
            }
            Launcher::Spawn => {
                n.workers[0] = Worker::Started;
                n.launcher = Launcher::RecordPid;
            }
            Launcher::RecordPid => {
                n.update(self, false, |j| jobs::record_pid(j, pid(0)));
                n.launcher = Launcher::Gone;
                let mut dies = s.clone();
                dies.update(self, true, |j| jobs::record_pid(j, pid(0)));
                dies.launcher = Launcher::Gone;
                add("launcher dies while recording the pid", dies);
            }
        }
        add(&format!("launcher: {:?}", s.launcher), n);
        let mut dead = s.clone();
        dead.launcher = Launcher::Gone;
        add("launcher dies", dead);
    }

    fn worker(&self, s: &State, w: usize, add: &mut impl FnMut(&str, State)) {
        let me = pid(w);
        match s.workers[w] {
            Worker::NotStarted => {
                if w == 1 && s.summary.is_some() {
                    let mut n = s.clone();
                    n.workers[1] = Worker::Started;
                    add("a second worker starts", n);
                }
            }
            Worker::Started => {
                for dies in [false, true] {
                    let mut n = s.clone();
                    let now = n.update(self, dies, |j| {
                        if self.claims_only_queued {
                            jobs::claim(j, me);
                        } else {
                            j.status = Status::Running;
                            j.pid = Some(me);
                        }
                    });
                    if dies {
                        n.workers[w] = Worker::Gone;
                        add(&format!("worker {w} dies while claiming"), n);
                    } else if jobs::is_claimed_by(&job(now), me) {
                        n.workers[w] = Worker::Running;
                        n.engines[w] = true;
                        n.claims += 1;
                        add(&format!("worker {w} claims the job"), n);
                    } else {
                        n.workers[w] = Worker::Gone;
                        add(&format!("worker {w} leaves the job alone"), n);
                    }
                }
            }
            Worker::Running => {
                for dies in [false, true] {
                    let mut n = s.clone();
                    n.engines[w] = false;
                    n.update(self, dies, |j| j.status = Status::Completed);
                    n.workers[w] = Worker::Gone;
                    let how = if dies {
                        "dies while finishing"
                    } else {
                        "finishes"
                    };
                    add(&format!("worker {w} {how}"), n);
                }
            }
            Worker::Gone => {
                // The system does not reuse a pid while the group it named has members.
                if !s.reused[w] && !s.engines[w] {
                    let mut n = s.clone();
                    n.reused[w] = true;
                    add(&format!("pid of worker {w} goes to another program"), n);
                }
            }
        }
        if s.runs(w) {
            let mut n = s.clone();
            n.workers[w] = Worker::Gone;
            add(&format!("worker {w} dies"), n);
        }
    }

    /// `jobs::cancel`
    fn cancel(&self, s: &State, add: &mut impl FnMut(&str, State)) {
        let mut n = s.clone();
        match s.cancel {
            Cancel::NotAsked => {
                let Some(seen) = s.summary.filter(|r| r.status.is_active()) else {
                    return;
                };
                n.cancel = Cancel::Read(seen.pid);
            }
            Cancel::Read(seen) => {
                let now = n.update(self, false, jobs::mark_cancelled);
                n.cancel = if now.status == Status::Cancelled {
                    Cancel::Marked(now.pid.or(seen))
                } else {
                    Cancel::Refused
                };
            }
            Cancel::Marked(target) => {
                if let Some(target) = target {
                    if (0..2).any(|w| pid(w) == target && s.runs(w)) {
                        n.kill(target);
                    } else if self.cancel_stops_orphans {
                        n.kill_orphans(target);
                    }
                }
                n.cancel = Cancel::Succeeded;
            }
            Cancel::Succeeded | Cancel::Refused => return,
        }
        add(&format!("cancel: {:?}", s.cancel), n);
    }
}

impl Model for Lifecycle {
    type State = State;

    fn start(&self) -> State {
        State {
            file: None,
            summary: None,
            launcher: Launcher::WriteFile,
            workers: [Worker::NotStarted; 2],
            engines: [false; 2],
            reused: [false; 2],
            cancel: Cancel::NotAsked,
            sweep: Sweep::Idle,
            late: false,
            claims: 0,
        }
    }

    fn steps(&self, s: &State) -> Vec<(String, Result<State, String>)> {
        let mut out = Vec::new();
        // A finished job keeps its outcome, in both places it is written.
        let mut add = |name: &str, n: State| {
            let changed = |old: Option<Record>, new: Option<Record>| {
                old.is_some_and(|o| {
                    matches!(o.status, Status::Cancelled | Status::Completed)
                        && new.map(|r| r.status) != Some(o.status)
                })
            };
            let next = if changed(s.file, n.file) || changed(s.summary, n.summary) {
                Err("a cancelled or completed job changed its status".to_owned())
            } else {
                Ok(n)
            };
            out.push((name.to_owned(), next));
        };
        self.launcher(s, &mut add);
        for w in 0..2 {
            self.worker(s, w, &mut add);
        }
        self.cancel(s, &mut add);
        if s.sweep != Sweep::Idle || s.summary.is_some_and(|r| s.is_stale(self, r)) {
            add(&format!("sweep: {:?}", s.sweep), s.sweep_step(self));
        }
        if !s.late {
            let mut n = s.clone();
            n.late = true;
            add("a minute passes", n);
        }
        out
    }

    fn check(&self, s: &State) -> Result<(), String> {
        if s.claims > 1 {
            return Err("two workers ran the same job".into());
        }
        let working = s.engines.contains(&true) || s.workers.contains(&Worker::Running);
        if s.cancel == Cancel::Succeeded && working {
            return Err("still working after a successful cancel".into());
        }
        let settled = s.launcher == Launcher::Gone
            && !(0..2).any(|w| s.runs(w))
            && s.sweep == Sweep::Idle
            && !matches!(s.cancel, Cancel::Read(_) | Cancel::Marked(_));
        if settled && s.summary.is_some() {
            let after = s.swept(self);
            for (place, record) in [("file", after.file), ("summary", after.summary)] {
                if record.is_some_and(|r| r.status.is_active()) {
                    return Err(format!("a dead job stays active for ever in its {place}"));
                }
            }
            if after.engines.contains(&true) {
                return Err("nobody stops what a dead worker started".into());
            }
        }
        Ok(())
    }
}

#[test]
fn every_order_of_steps_keeps_the_rules() {
    match explore(&REAL) {
        Ok(states) => assert!(
            states > 1000,
            "only {states} states: the model lost its steps"
        ),
        Err(broken) => panic!("{broken}"),
    }
}

#[test]
fn a_missing_safeguard_is_noticed() {
    let cases = [
        (
            Lifecycle {
                keeps_cancelled: false,
                ..REAL
            },
            "changed its status",
        ),
        (
            Lifecycle {
                claims_only_queued: false,
                ..REAL
            },
            "",
        ),
        (
            Lifecycle {
                notices_reused_pids: false,
                ..REAL
            },
            "stays active for ever",
        ),
        (
            Lifecycle {
                cancel_stops_orphans: false,
                ..REAL
            },
            "still working after a successful cancel",
        ),
    ];
    for (model, rule) in cases {
        let broken = explore(&model).expect_err(rule);
        assert!(broken.contains(rule), "{broken}");
    }
}
