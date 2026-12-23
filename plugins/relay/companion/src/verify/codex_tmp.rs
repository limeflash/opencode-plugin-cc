//! Three Codex runs in one workspace that share its temp directory ([`crate::codex::TempRoot`]) and, on
//! Windows, prepare the sandbox one at a time. Every companion can die at any point; its codex goes on.

use std::time::Duration;

use super::{explore, Model};
use crate::codex::marker_counts;

const RUNS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Step {
    /// Try the exclusive lock.
    Open,
    /// Holds it, and looks at the files of earlier runs.
    Look,
    /// Holds it, and may empty the directory.
    Clean,
    /// Waits for the shared lock.
    Share,
    /// Holds the shared lock from here on; waits for the sandbox lock.
    Prepare,
    Preparing,
    /// About to write the `starting` file.
    Announce,
    Spawn,
    /// Codex runs, but its pid is not written yet.
    Name,
    Wait,
    Gone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Marker {
    Starting,
    Pid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Run {
    step: Step,
    codex: bool,
    marker: Option<Marker>,
}

impl Run {
    fn exclusive(self) -> bool {
        matches!(self.step, Step::Look | Step::Clean)
    }

    fn shared(self) -> bool {
        matches!(
            self.step,
            Step::Prepare
                | Step::Preparing
                | Step::Announce
                | Step::Spawn
                | Step::Name
                | Step::Wait
        )
    }
}

/// Turned off one at a time to see that the exploration notices.
struct Runs {
    pid_files: bool,
    starting_files: bool,
}

const REAL: Runs = Runs {
    pid_files: true,
    starting_files: true,
};

fn name(run: usize, marker: Marker) -> String {
    match marker {
        Marker::Starting => format!("starting-{run}"),
        Marker::Pid => format!("{}", 100 + run),
    }
}

impl Runs {
    fn step(&self, runs: &[Run; RUNS], me: usize) -> Option<Result<[Run; RUNS], String>> {
        let mut n = *runs;
        n[me].step = match runs[me].step {
            Step::Open if runs.iter().any(|r| r.exclusive() || r.shared()) => Step::Share,
            Step::Open => Step::Look,
            Step::Look => {
                let is_alive =
                    |pid: u32| (0..RUNS).any(|r| pid as usize == 100 + r && runs[r].codex);
                let mut used = false;
                for (r, run) in n.iter_mut().enumerate() {
                    if let Some(marker) = run.marker {
                        if marker_counts(&name(r, marker), Duration::ZERO, is_alive) {
                            used = true;
                        } else {
                            run.marker = None;
                        }
                    }
                }
                if used {
                    Step::Share
                } else {
                    Step::Clean
                }
            }
            Step::Clean if runs.iter().any(|r| r.codex) => {
                return Some(Err("emptied the temp directory of a running codex".into()));
            }
            Step::Clean => Step::Share,
            Step::Share if runs.iter().any(|r| r.exclusive()) => return None,
            Step::Share => Step::Prepare,
            Step::Prepare if runs.iter().any(|r| r.step == Step::Preparing) => return None,
            Step::Prepare => Step::Preparing,
            Step::Preparing => Step::Announce,
            Step::Announce => {
                if self.starting_files {
                    n[me].marker = Some(Marker::Starting);
                }
                Step::Spawn
            }
            Step::Spawn => {
                n[me].codex = true;
                Step::Name
            }
            Step::Name => {
                n[me].marker = self.pid_files.then_some(Marker::Pid);
                Step::Wait
            }
            Step::Wait if runs[me].codex => return None,
            Step::Wait => {
                n[me].marker = None;
                Step::Gone
            }
            Step::Gone => return None,
        };
        Some(Ok(n))
    }
}

impl Model for Runs {
    type State = [Run; RUNS];

    fn start(&self) -> Self::State {
        [Run {
            step: Step::Open,
            codex: false,
            marker: None,
        }; RUNS]
    }

    fn steps(&self, runs: &Self::State) -> Vec<(String, Result<Self::State, String>)> {
        let mut out = Vec::new();
        for me in 0..RUNS {
            if let Some(next) = self.step(runs, me) {
                out.push((format!("run {me}: {:?}", runs[me].step), next));
            }
            if runs[me].codex {
                let mut n = *runs;
                n[me].codex = false;
                out.push((format!("codex {me} ends"), Ok(n)));
            }
            if runs[me].step != Step::Gone {
                let mut n = *runs;
                n[me].step = Step::Gone;
                out.push((format!("companion {me} dies"), Ok(n)));
            }
        }
        out
    }

    fn check(&self, runs: &Self::State) -> Result<(), String> {
        let waiting = runs.iter().any(|r| r.step != Step::Gone);
        let moves = (0..RUNS).any(|me| runs[me].codex || self.step(runs, me).is_some());
        if waiting && !moves {
            return Err("every run waits for another".into());
        }
        Ok(())
    }
}

#[test]
fn the_temp_directory_is_never_emptied_under_a_running_codex() {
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
    for model in [
        Runs {
            pid_files: false,
            ..REAL
        },
        Runs {
            starting_files: false,
            ..REAL
        },
    ] {
        let broken = explore(&model).expect_err("must break");
        assert!(broken.contains("emptied the temp directory"), "{broken}");
    }
}
