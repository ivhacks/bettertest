// Runs a run's tasks: each as soon as every task it depends on has passed, all of them at the same
// time but for the ones that take turns in a Sandbox they share.

use super::*;

/// The pipeline's sandboxes that are up, by name. The worker's restart looks for its own here.
pub(super) type Spanning = Arc<Mutex<BTreeMap<String, Up>>>;

/// A Sandbox that is up: where, and the last task that used it, whose log shows it stopping.
#[derive(Clone)]
pub(super) struct Up {
    pub(super) worker: WorkerClient,
    pub(super) target: client::Target,
    pub(super) last: Uuid,
}

/// What the tasks of one Sandbox are at.
#[derive(Default)]
struct Lane {
    // One of its tasks waits for a slot, and for the Sandbox itself, if it is not up yet.
    claiming: bool,
    // How many of its tasks run.
    running: usize,
    // It would not come up: none of its tasks can run.
    broken: bool,
}

/// What one of the schedule's own tokio tasks came to. Pipeline tasks go by their place in it.
enum Done {
    /// A task ended, and its end is recorded: one without a Sandbox, or the last in one, which has
    /// stopped.
    Ended(usize, TaskState),
    /// A task got a slot beside its Sandbox, or did not.
    Claimed(usize, Result<Up, Unclaimed>),
    /// A task's body ended in its Sandbox. Its end is not recorded yet.
    Ran(usize, TaskState),
    /// A Sandbox stopped whose last task had ended before.
    Stopped,
}

pub(super) struct Schedule<'a> {
    r: &'a Running,
    pipeline: &'a Pipeline,
    graph: Graph<'a>,
    states: Vec<TaskState>,
    lanes: BTreeMap<String, Lane>,
    // How each set of alternatives stands, shared by the tasks that choose among them.
    choices: BTreeMap<Vec<usize>, Arc<Mutex<Choices>>>,
    going: JoinSet<Done>,
    // The tasks Play starts meanwhile, by their place in the pipeline.
    played: mpsc::UnboundedReceiver<usize>,
}

impl<'a> Schedule<'a> {
    /// A schedule of the pending tasks of `r`'s run of `pipeline`, and of the ones `played`. The
    /// others are as they ended. The run was created from this pipeline, so its tasks line up one to
    /// one.
    pub(super) fn new(
        r: &'a Running,
        pipeline: &'a Pipeline,
        played: mpsc::UnboundedReceiver<usize>,
    ) -> Schedule<'a> {
        let graph = Graph::new(pipeline);
        let sets = graph.either.iter().filter(|either| !either.is_empty());
        let choices = sets.map(|set| (set.clone(), Arc::default())).collect();
        let mut schedule = Schedule {
            r,
            pipeline,
            graph,
            choices,
            states: r.run.tasks.iter().map(|task| task.state).collect(),
            lanes: BTreeMap::new(),
            going: JoinSet::new(),
            played,
        };
        schedule.keep_choices();
        schedule
    }

    /// Tells the tasks that wait for a worker to suit one of their alternatives which have passed.
    fn keep_choices(&mut self) {
        for (set, choices) in &self.choices {
            let mut choices = lock(choices);
            *choices = Choices::default();
            for &i in set {
                match (self.states.get(i), self.graph.tasks.get(i)) {
                    (Some(TaskState::Pass), Some(task)) => {
                        choices
                            .passed
                            .push((task.name.clone(), task.labels.clone()));
                    }
                    (Some(state), _) if !state.is_over() => choices.coming = true,
                    _ => {}
                }
            }
        }
        if !self.choices.is_empty() {
            self.r.boss.dispatch_now();
        }
    }

    /// Runs them all, each recorded as it ends.
    pub(super) async fn run(mut self) {
        self.leave_out().await;
        loop {
            self.start().await;
            if self.going.is_empty() && self.is_over() {
                return;
            }
            tokio::select! {
                Some(done) = self.going.join_next() => match done {
                    Ok(done) => self.done(done).await,
                    // It panicked, which only a test build survives: whatever waits for it never runs.
                    Err(e) => eprintln!("run {}: {e}", self.r.run.id),
                },
                Some(i) = self.played.recv() => self.set(i, TaskState::Pending),
            }
        }
    }

    /// Skips the disabled tasks at once, no worker, no failure.
    async fn leave_out(&mut self) {
        for (i, task) in self.r.run.tasks.iter().enumerate() {
            if task.disabled && task.state == TaskState::Pending {
                self.r.skip(task.id).await;
                self.set(i, TaskState::Skipped);
            }
        }
    }

    /// Whether Play has started nothing more. Then it can no longer: decided under the lock Play
    /// takes, so no task goes to a schedule that is over.
    fn is_over(&mut self) -> bool {
        let _going = lock(&self.r.boss.going);
        let over = self.played.is_empty();
        if over {
            self.played.close();
        }
        over
    }

    /// Starts every task that can start now, and skips every one that never will: something it
    /// depends on did not pass, its Sandbox would not come up, or the run was cancelled.
    async fn start(&mut self) {
        self.keep_choices();
        let cancelled = self.r.is_cancelled();
        // A broken Sandbox dooms its tasks, and they whatever depends on them.
        loop {
            let mut ended = false;
            for (i, fate) in self.graph.fates(&self.states).into_iter().enumerate() {
                let Some(fate) = fate else { continue };
                let broken = (self.sandbox_of(i))
                    .is_some_and(|name| self.lanes.get(name).is_some_and(|lane| lane.broken));
                if cancelled || broken || fate == Fate::Doomed {
                    self.r.skip(self.id(i)).await;
                    self.set(i, TaskState::Skipped);
                } else if fate == Fate::Ready {
                    self.start_task(i).await;
                }
                ended |= self.states.get(i).is_some_and(|state| state.is_over());
            }
            if !ended {
                break;
            }
        }
        // An alternative skipped just now is not coming.
        self.keep_choices();
        self.stop_unused();
    }

    /// Starts task `i`, which is ready, unless it has to wait for its turn in its Sandbox.
    async fn start_task(&mut self, i: usize) {
        let (r, id) = (self.r.clone(), self.id(i));
        let Some(name) = self.sandbox_of(i) else {
            let Some(task) = self.graph.tasks.get(i).cloned() else {
                return;
            };
            self.set(i, TaskState::Running);
            let choices = (self.graph.either.get(i)).and_then(|set| self.choices.get(set).cloned());
            self.going
                .spawn(async move { Done::Ended(i, r.run_alone(id, &task, choices).await) });
            return;
        };
        let Some(sandbox) = self.pipeline.sandboxes.get(name) else {
            let why = format!("the pipeline has no sandbox {name}");
            let state = self.r.unclaimed(id, Unclaimed::Refused(why)).await;
            return self.set(i, state);
        };
        // One claim at a time, so slots go to the tasks in order, and only one starts the Sandbox.
        let lane = self.lanes.entry(name.to_string()).or_default();
        if lane.claiming || (lane.running > 0 && !sandbox.parallel) {
            return;
        }
        lane.claiming = true;
        self.set(i, TaskState::Running);
        let (name, sandbox) = (name.to_string(), sandbox.clone());
        self.going
            .spawn(async move { Done::Claimed(i, r.bring_up(id, &name, &sandbox).await) });
    }

    async fn done(&mut self, done: Done) {
        match done {
            Done::Ended(i, state) => self.set(i, state),
            Done::Stopped => {}
            Done::Claimed(i, claimed) => {
                let Some(name) = self.sandbox_of(i) else {
                    return;
                };
                let is_up = lock(&self.r.spanning).contains_key(name);
                let lane = self.lanes.entry(name.to_string()).or_default();
                lane.claiming = false;
                match claimed {
                    Ok(up) => self.run_in(i, up),
                    Err(why) => {
                        lane.broken = !is_up;
                        let state = self.r.unclaimed(self.id(i), why).await;
                        self.set(i, state);
                    }
                }
            }
            Done::Ran(i, state) => self.ran(i, state).await,
        }
    }

    /// Runs task `i` in its Sandbox, which is `up`, on the slot it has.
    fn run_in(&mut self, i: usize, up: Up) {
        let Some(task) = self.graph.tasks.get(i).cloned() else {
            return;
        };
        if let Some(name) = &task.sandbox {
            self.lanes.entry(name.clone()).or_default().running += 1;
        }
        let (r, id) = (self.r.clone(), self.id(i));
        self.going.spawn(async move {
            let ran = r.run_task(id, &up.worker, &task, &up.target);
            Done::Ran(i, ran.await)
        });
    }

    /// Task `i` ended in its Sandbox, as `state`. Its slot goes to the next task there, if one is
    /// ready to take its turn, before its end is recorded, so no other task gets the worker in
    /// between. If no task is left to use the Sandbox, it stops first, for the same reason.
    async fn ran(&mut self, i: usize, state: TaskState) {
        let (id, Some(name)) = (self.id(i), self.sandbox_of(i)) else {
            return;
        };
        let lane = self.lanes.entry(name.to_string()).or_default();
        lane.running = lane.running.saturating_sub(1);
        let idle = lane.running == 0 && !lane.claiming;
        self.set(i, state);
        let up = lock(&self.r.spanning).get_mut(name).map(|up| {
            up.last = id;
            up.clone()
        });
        let Some(up) = up.filter(|_| idle) else {
            return self.r.end(id, state).await;
        };
        let cancelled = self.r.is_cancelled();
        // The tasks still to run in it.
        let users: Vec<(usize, Fate)> = (self.graph.fates(&self.states).into_iter().enumerate())
            .filter(|(j, _)| !cancelled && self.sandbox_of(*j) == Some(name))
            .filter_map(|(j, fate)| Some((j, fate.filter(|fate| *fate != Fate::Doomed)?)))
            .collect();
        if users.is_empty() {
            lock(&self.r.spanning).remove(name);
            // Nothing that depends on it starts before it is known to have stopped.
            self.set(i, TaskState::Running);
            let r = self.r.clone();
            self.going
                .spawn(async move { Done::Ended(i, r.end_last(&up, state).await) });
            return;
        }
        if let Some(&(next, _)) = users.iter().find(|(_, fate)| *fate == Fate::Ready) {
            // Under the locks start_task_on needs, which ending the task before takes again.
            {
                let (db, mut workers) = (self.r.boss.db(), lock(&self.r.boss.workers));
                let (run, next) = (&self.r.run, self.id(next));
                (self.r.boss).start_task_on(&db, &mut workers, run, next, &up.worker.url);
            }
            self.set(next, TaskState::Running);
            self.r.end(id, state).await;
            return self.run_in(next, up);
        }
        self.r.end(id, state).await;
    }

    /// Stops every Sandbox that is up, with no task in it and none left that will use it: the ones
    /// that would have were skipped.
    fn stop_unused(&mut self) {
        for (name, lane) in &self.lanes {
            let used = |(i, state): (usize, &TaskState)| {
                *state == TaskState::Pending && self.sandbox_of(i) == Some(name)
            };
            if lane.claiming || lane.running > 0 || self.states.iter().enumerate().any(used) {
                continue;
            }
            if let Some(up) = lock(&self.r.spanning).remove(name) {
                let r = self.r.clone();
                self.going.spawn(async move {
                    r.stop_sandbox(&up).await;
                    Done::Stopped
                });
            }
        }
    }

    fn id(&self, i: usize) -> Uuid {
        (self.r.run.tasks.get(i)).map_or_else(Uuid::default, |task| task.id)
    }

    fn set(&mut self, i: usize, state: TaskState) {
        if let Some(at) = self.states.get_mut(i) {
            *at = state;
        }
    }

    fn sandbox_of(&self, i: usize) -> Option<&'a str> {
        let task: &'a Task = self.graph.tasks.get(i)?;
        task.sandbox.as_deref()
    }
}
