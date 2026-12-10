use std::sync::{Arc, Mutex};

use statengine_core::{
    ActionError, CompiledModel, DeniedReason, Event, EventOutcome, Interceptor, LifecycleState,
    Listener, ListenerCtx, RegionResult, StateMachine, TransitionMeta,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
    C,
    End,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Go,
    Noop,
    Follow,
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum EvKey {
    Go,
    Noop,
    Follow,
    Stop,
}

impl Event for Ev {
    type Key = EvKey;

    fn key(&self) -> EvKey {
        match self {
            Ev::Go => EvKey::Go,
            Ev::Noop => EvKey::Noop,
            Ev::Follow => EvKey::Follow,
            Ev::Stop => EvKey::Stop,
        }
    }
}

type Log = Arc<Mutex<Vec<String>>>;

fn push(log: &Log, line: impl Into<String>) {
    log.lock().expect("log mutex").push(line.into());
}

fn entries(log: &Log) -> Vec<String> {
    log.lock().expect("log mutex").clone()
}

fn clear(log: &Log) {
    log.lock().expect("log mutex").clear();
}

fn label(meta: &TransitionMeta<'_, State, Ev>) -> String {
    let from = format!("{:?}", meta.from);
    let to = meta
        .to
        .map(|state| format!("{state:?}"))
        .unwrap_or_else(|| "none".to_string());
    format!("{from}->{to}")
}

#[derive(Clone, Default)]
struct Recorder {
    log: Log,
}

impl Recorder {
    fn new() -> Self {
        Self::default()
    }

    fn entries(&self) -> Vec<String> {
        entries(&self.log)
    }

    fn clear(&self) {
        clear(&self.log);
    }
}

impl Listener<(), State, Ev> for Recorder {
    fn machine_started(&self, _cx: &(), _out: &mut ListenerCtx<'_, Ev>) {
        push(&self.log, "machine_started");
    }

    fn machine_stopped(&self, _cx: &(), _out: &mut ListenerCtx<'_, Ev>) {
        push(&self.log, "machine_stopped");
    }

    fn machine_reset(&self, _cx: &(), _out: &mut ListenerCtx<'_, Ev>) {
        push(&self.log, "machine_reset");
    }

    fn machine_terminated(&self, _cx: &(), _out: &mut ListenerCtx<'_, Ev>) {
        push(&self.log, "machine_terminated");
    }

    fn event_received(&self, _cx: &(), _out: &mut ListenerCtx<'_, Ev>, event: &Ev) {
        push(&self.log, format!("received:{event:?}"));
    }

    fn event_accepted(
        &self,
        _cx: &(),
        _out: &mut ListenerCtx<'_, Ev>,
        event: &Ev,
        _result: &RegionResult<State>,
    ) {
        push(&self.log, format!("accepted:{event:?}"));
    }

    fn event_denied(
        &self,
        _cx: &(),
        _out: &mut ListenerCtx<'_, Ev>,
        event: &Ev,
        result: &RegionResult<State>,
    ) {
        if let EventOutcome::Denied { reason } = &result.outcome {
            push(&self.log, format!("denied:{event:?}:{reason:?}"));
        }
    }

    fn event_deferred(
        &self,
        _cx: &(),
        _out: &mut ListenerCtx<'_, Ev>,
        event: &Ev,
        _position: usize,
    ) {
        push(&self.log, format!("deferred:{event:?}"));
    }

    fn transition_started(
        &self,
        _cx: &(),
        _out: &mut ListenerCtx<'_, Ev>,
        meta: &TransitionMeta<'_, State, Ev>,
    ) {
        push(&self.log, format!("started:{}", label(meta)));
    }

    fn transition_completed(
        &self,
        _cx: &(),
        _out: &mut ListenerCtx<'_, Ev>,
        meta: &TransitionMeta<'_, State, Ev>,
    ) {
        push(&self.log, format!("completed:{}", label(meta)));
    }

    fn state_entered(&self, _cx: &(), _out: &mut ListenerCtx<'_, Ev>, state: &State) {
        push(&self.log, format!("entered:{state:?}"));
    }

    fn state_exited(&self, _cx: &(), _out: &mut ListenerCtx<'_, Ev>, state: &State) {
        push(&self.log, format!("exited:{state:?}"));
    }

    fn action_failed(
        &self,
        _cx: &(),
        _out: &mut ListenerCtx<'_, Ev>,
        _meta: &TransitionMeta<'_, State, Ev>,
        error: &ActionError,
    ) {
        push(&self.log, format!("failed:{}", error.message()));
    }
}

struct EnqueueOnGo {
    log: Log,
}

impl Listener<(), State, Ev> for EnqueueOnGo {
    fn event_received(&self, _cx: &(), out: &mut ListenerCtx<'_, Ev>, event: &Ev) {
        push(&self.log, format!("received:{event:?}"));
        if event == &Ev::Go {
            out.enqueue(Ev::Follow);
        }
    }
}

#[derive(Clone)]
struct Gate {
    log: Log,
    blocked: EvKey,
}

impl Gate {
    fn new(blocked: EvKey) -> Self {
        Self {
            log: Log::default(),
            blocked,
        }
    }

    fn entries(&self) -> Vec<String> {
        entries(&self.log)
    }
}

impl Interceptor<(), State, Ev> for Gate {
    fn before_event(&self, _cx: &(), event: &Ev) -> bool {
        push(&self.log, format!("before:{event:?}"));
        event.key() != self.blocked
    }

    fn after_event(&self, _cx: &(), event: &Ev, results: &[RegionResult<State>]) {
        push(&self.log, format!("after:{event:?}:{}", results.len()));
    }

    fn on_error(&self, _cx: &(), _meta: &TransitionMeta<'_, State, Ev>, error: &ActionError) {
        push(&self.log, format!("error:{}", error.message()));
    }

    fn before_start(&self, _cx: &()) {
        push(&self.log, "before_start");
    }

    fn after_start(&self, _cx: &()) {
        push(&self.log, "after_start");
    }

    fn before_stop(&self, _cx: &()) {
        push(&self.log, "before_stop");
    }

    fn after_stop(&self, _cx: &()) {
        push(&self.log, "after_stop");
    }
}

fn simple_model() -> CompiledModel<(), State, Ev> {
    CompiledModel::<(), State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Go).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("simple model is valid")
}

fn deferring_model() -> CompiledModel<(), State, Ev> {
    CompiledModel::<(), State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.defer(EvKey::Follow);
            s.on(EvKey::Go).to(State::B);
        })
        .state(State::B, |s| {
            s.on(EvKey::Follow).to(State::C);
        })
        .state(State::C, |_| {})
        .build()
        .expect("deferring model is valid")
}

fn failing_model() -> CompiledModel<(), State, Ev> {
    CompiledModel::<(), State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Go)
                .to(State::B)
                .action(|_, _| Err(ActionError::new("boom")));
        })
        .state(State::B, |_| {})
        .build()
        .expect("failing model is valid")
}

#[test]
fn listener_observes_lifecycle_and_transition_order() {
    let recorder = Recorder::new();
    let mut machine =
        StateMachine::uninitialized(simple_model(), ()).with_listener(recorder.clone());

    machine.start().expect("start succeeds");
    assert_eq!(recorder.entries(), vec!["entered:A", "machine_started"]);

    recorder.clear();
    machine.send(Ev::Go).expect("go succeeds");

    assert_eq!(
        recorder.entries(),
        vec![
            "received:Go",
            "started:A->B",
            "exited:A",
            "entered:B",
            "completed:A->B",
            "accepted:Go",
        ]
    );
    assert!(machine.is_active(&State::B));
    assert!(!machine.is_active(&State::A));
    assert_eq!(
        machine.active_states().cloned().collect::<Vec<_>>(),
        vec![State::B]
    );
}

#[test]
fn listener_observes_denied_events() {
    let recorder = Recorder::new();
    let mut machine = StateMachine::new(simple_model(), ()).with_listener(recorder.clone());

    let report = machine.send(Ev::Noop).expect("send succeeds");

    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Denied {
            reason: DeniedReason::NoMatchingTransition
        })
    ));
    assert_eq!(
        recorder.entries(),
        vec!["received:Noop", "denied:Noop:NoMatchingTransition"]
    );
}

#[test]
fn listener_observes_deferred_event_and_recall() {
    let recorder = Recorder::new();
    let mut machine = StateMachine::new(deferring_model(), ()).with_listener(recorder.clone());

    machine.send(Ev::Follow).expect("deferred send succeeds");
    assert_eq!(machine.current_state(), Some(&State::A));
    assert_eq!(
        recorder.entries(),
        vec!["received:Follow", "deferred:Follow"]
    );

    recorder.clear();
    let report = machine.send(Ev::Go).expect("go succeeds");

    assert_eq!(machine.current_state(), Some(&State::C));
    assert_eq!(report.results().len(), 1);
    assert_eq!(report.follow_ups().len(), 1);
    assert_eq!(
        recorder.entries(),
        vec![
            "received:Go",
            "started:A->B",
            "exited:A",
            "entered:B",
            "completed:A->B",
            "accepted:Go",
            "received:Follow",
            "started:B->C",
            "exited:B",
            "entered:C",
            "completed:B->C",
            "accepted:Follow",
        ]
    );
}

#[test]
fn listener_can_enqueue_follow_up_event() {
    let log = Log::default();
    let listener = EnqueueOnGo { log: log.clone() };
    let mut machine = StateMachine::new(deferring_model(), ()).with_listener(listener);

    let report = machine.send(Ev::Go).expect("go succeeds");

    assert_eq!(machine.current_state(), Some(&State::C));
    assert_eq!(report.results().len(), 1);
    assert_eq!(report.follow_ups().len(), 1);
    assert!(matches!(
        report.follow_ups()[0].outcome,
        EventOutcome::Accepted { .. }
    ));
    assert_eq!(entries(&log), vec!["received:Go", "received:Follow"]);
}

#[test]
fn interceptor_can_block_an_event() {
    let gate = Gate::new(EvKey::Go);
    let recorder = Recorder::new();
    let mut machine = StateMachine::new(simple_model(), ())
        .with_listener(recorder.clone())
        .with_interceptor(gate.clone());

    let report = machine.send(Ev::Go).expect("send succeeds");

    assert_eq!(machine.current_state(), Some(&State::A));
    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Denied {
            reason: DeniedReason::InterceptorBlocked
        })
    ));
    assert_eq!(
        recorder.entries(),
        vec!["received:Go", "denied:Go:InterceptorBlocked"]
    );
    assert_eq!(gate.entries(), vec!["before:Go", "after:Go:1"]);
}

#[test]
fn interceptor_observes_acceptance_and_action_errors() {
    let gate = Gate::new(EvKey::Noop);
    let recorder = Recorder::new();
    let mut machine = StateMachine::new(failing_model(), ())
        .with_listener(recorder.clone())
        .with_interceptor(gate.clone());

    let report = machine.send(Ev::Go).expect("send succeeds");

    assert!(report.ensure_ok().is_err());
    assert_eq!(machine.current_state(), Some(&State::A));
    assert_eq!(
        recorder.entries(),
        vec!["received:Go", "started:A->B", "failed:boom"]
    );
    assert_eq!(
        gate.entries(),
        vec!["before:Go", "error:boom", "after:Go:1"]
    );
}

#[test]
fn interceptor_observes_lifecycle_hooks() {
    let gate = Gate::new(EvKey::Noop);
    let recorder = Recorder::new();
    let mut machine = StateMachine::uninitialized(simple_model(), ())
        .with_listener(recorder.clone())
        .with_interceptor(gate.clone());

    machine.start().expect("start succeeds");
    machine.stop();
    machine.reset();

    assert_eq!(
        gate.entries(),
        vec!["before_start", "after_start", "before_stop", "after_stop"]
    );
    assert_eq!(
        recorder.entries(),
        vec![
            "entered:A",
            "machine_started",
            "machine_stopped",
            "machine_reset",
        ]
    );
}

#[test]
fn listener_observes_termination() {
    let recorder = Recorder::new();
    let model = CompiledModel::<(), State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Stop).to(State::End);
        })
        .terminate(State::End)
        .build()
        .expect("terminate model is valid");
    let mut machine = StateMachine::new(model, ()).with_listener(recorder.clone());

    machine.send(Ev::Stop).expect("stop succeeds");

    assert!(machine.is_terminated());
    assert_eq!(machine.lifecycle(), LifecycleState::Terminated);
    assert_eq!(
        recorder.entries(),
        vec![
            "received:Stop",
            "started:A->none",
            "exited:A",
            "completed:A->none",
            "accepted:Stop",
            "machine_terminated",
        ]
    );
}
