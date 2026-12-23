//! Checks of the companion's logic beyond single examples. Test-only.
//!
//! - [`lifecycle`] and [`codex_tmp`] are small models of processes that work on the same files. Every
//!   order of their steps, and a crash between any two, is explored. The decisions inside the steps are
//!   the real functions of [`crate::jobs`] and [`crate::codex`]; the steps around them are written by
//!   hand and must be kept like the code.
//! - [`properties`] tries rules on random input.
//!
//! What this shows is limited to the model: the numbers of processes given there, file locks and
//! renames that do what the system promises, and a process check and the kill after it as one step.

mod codex_tmp;
mod lifecycle;
mod properties;

use std::collections::{HashMap, VecDeque};
use std::fmt::Debug;
use std::hash::Hash;

/// A system whose next step is anyone's choice.
trait Model {
    type State: Clone + Eq + Hash + Debug;

    fn start(&self) -> Self::State;

    /// Every step possible now, with a name for the trace. A step that breaks a rule returns the rule.
    fn steps(&self, state: &Self::State) -> Vec<(String, Result<Self::State, String>)>;

    /// What must hold in every state.
    fn check(&self, state: &Self::State) -> Result<(), String>;
}

/// Visit every reachable state, nearest first. The number of states, or the shortest way to break a
/// rule.
fn explore<M: Model>(model: &M) -> Result<usize, String> {
    let start = model.start();
    let mut from: HashMap<M::State, Option<(M::State, String)>> = HashMap::new();
    from.insert(start.clone(), None);
    let mut queue = VecDeque::from([start]);
    while let Some(state) = queue.pop_front() {
        if let Err(rule) = model.check(&state) {
            return Err(trace(&from, &state, &rule));
        }
        for (name, next) in model.steps(&state) {
            match next {
                Err(rule) => return Err(trace(&from, &state, &format!("{name}: {rule}"))),
                Ok(next) if !from.contains_key(&next) => {
                    from.insert(next.clone(), Some((state.clone(), name)));
                    queue.push_back(next);
                }
                Ok(_) => {}
            }
        }
        assert!(from.len() < 2_000_000, "the model is too large to explore");
    }
    Ok(from.len())
}

fn trace<S: Eq + Hash + Debug>(
    from: &HashMap<S, Option<(S, String)>>,
    end: &S,
    rule: &str,
) -> String {
    let mut steps = Vec::new();
    let mut at = end;
    while let Some(Some((before, name))) = from.get(at) {
        steps.push(name.as_str());
        at = before;
    }
    steps.reverse();
    format!("{rule}\nafter: {}\nstate: {end:?}", steps.join(" -> "))
}
