// The graph a pipeline's tasks make: which each depends on, and what follows from it. No db, no
// network. Tasks go by their place in the pipedef, which is after everything they depend on
// (parse refuses a pipedef where it is not).

use bettertest_shared::{Pipeline, Task, TaskState};

pub(super) struct Graph<'a> {
    pub(super) tasks: &'a [Task],
    // What each task depends on.
    pub(super) needs: Vec<Vec<usize>>,
    // Those of them of which one is enough.
    pub(super) either: Vec<Vec<usize>>,
}

/// What becomes of a task that has yet to start.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Fate {
    /// Everything it depends on has passed.
    Ready,
    /// Something it depends on is still to end.
    Waits,
    /// Something it depends on did not pass, and so it never runs.
    Doomed,
}

impl<'a> Graph<'a> {
    pub(super) fn new(pipeline: &'a Pipeline) -> Graph<'a> {
        let tasks = &pipeline.tasks;
        let at: std::collections::HashMap<&str, usize> = (tasks.iter().enumerate())
            .map(|(i, task)| (task.name.as_str(), i))
            .collect();
        let places = |names: &[String]| -> Vec<usize> {
            let names = names.iter();
            names
                .filter_map(|name| at.get(name.as_str()).copied())
                .collect()
        };
        Graph {
            tasks,
            needs: tasks.iter().map(|task| places(&task.needs)).collect(),
            either: tasks.iter().map(|task| places(&task.either)).collect(),
        }
    }

    /// The fate of each task that is still pending, its run's tasks being in `states`. None for
    /// the rest. A task is doomed as soon as one it depends on is, however far back it started.
    pub(super) fn fates(&self, states: &[TaskState]) -> Vec<Option<Fate>> {
        let mut fates: Vec<Option<Fate>> = Vec::with_capacity(states.len());
        let all = states.iter().zip(self.needs.iter().zip(&self.either));
        for (state, (needs, either)) in all {
            let fate = (*state == TaskState::Pending).then(|| {
                let of = |&i: &usize| (states.get(i).copied(), fates.get(i).copied().flatten());
                let ended = |&(s, f): &(Option<TaskState>, Option<Fate>)| {
                    matches!(s, Some(TaskState::Fail | TaskState::Skipped))
                        || f == Some(Fate::Doomed)
                };
                let passed =
                    |&(s, _): &(Option<TaskState>, Option<Fate>)| s == Some(TaskState::Pass);
                let strict = || needs.iter().filter(|n| !either.contains(n)).map(of);
                let none = !either.is_empty() && either.iter().map(of).all(|o| ended(&o));
                let one = either.is_empty() || either.iter().map(of).any(|o| passed(&o));
                if none || strict().any(|o| ended(&o)) {
                    Fate::Doomed
                } else if one && strict().all(|o| passed(&o)) {
                    Fate::Ready
                } else {
                    Fate::Waits
                }
            });
            fates.push(fate);
        }
        fates
    }

    /// Which tasks run again when those `again` marks do: every task that depends on one that
    /// does, and, of a task in a Sandbox, those it depends on there. The Sandbox went with its
    /// run, and what they did to it with it.
    pub(super) fn runs_again(&self, mut again: Vec<bool>) -> Vec<bool> {
        loop {
            let before = again.iter().filter(|again| **again).count();
            for (i, needs) in self.needs.iter().enumerate() {
                if needs.iter().any(|&n| marked(&again, n)) {
                    mark(&mut again, i);
                }
            }
            for i in 0..self.tasks.len() {
                if marked(&again, i) {
                    for n in self.built_on(i) {
                        mark(&mut again, n);
                    }
                }
            }
            if again.iter().filter(|again| **again).count() == before {
                return again;
            }
        }
    }

    /// Which tasks the `asked` ones depend on, directly or not.
    pub(super) fn behind(&self, asked: &[bool]) -> Vec<bool> {
        let mut behind = vec![false; self.tasks.len()];
        // From the last up: every task is after what it depends on.
        for (i, needs) in self.needs.iter().enumerate().rev() {
            if marked(asked, i) || marked(&behind, i) {
                needs.iter().for_each(|&n| mark(&mut behind, n));
            }
        }
        behind
    }

    /// The tasks that task `i` depends on, directly or not, in the Sandbox it runs in: what they
    /// did there, it finds.
    pub(super) fn built_on(&self, i: usize) -> Vec<usize> {
        let sandbox = |i: usize| self.tasks.get(i).and_then(|task| task.sandbox.as_deref());
        let Some(here) = sandbox(i) else {
            return vec![];
        };
        let mut asked = vec![false; self.tasks.len()];
        mark(&mut asked, i);
        let behind = self.behind(&asked).into_iter().enumerate();
        behind
            .filter(|(n, behind)| *behind && sandbox(*n) == Some(here))
            .map(|(n, _)| n)
            .collect()
    }
}

fn marked(marks: &[bool], i: usize) -> bool {
    marks.get(i).copied().unwrap_or(false)
}

fn mark(marks: &mut [bool], i: usize) {
    if let Some(mark) = marks.get_mut(i) {
        *mark = true;
    }
}

#[cfg(test)]
#[path = "../../test/graph.rs"]
mod tests;
