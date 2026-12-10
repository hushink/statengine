use statengine_core::{CompiledModel, DeniedReason, Event, EventOutcome, StateMachine};
use statengine_macros::statemachine;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    Idle,
    Running,
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Start,
    Stop,
    Tick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Start,
    Stop,
    Tick,
}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        match self {
            Ev::Start => Key::Start,
            Ev::Stop => Key::Stop,
            Ev::Tick => Key::Tick,
        }
    }
}

#[derive(Default)]
struct Ctx {
    starts: usize,
    ticks: usize,
    allowed: bool,
    log: Vec<&'static str>,
}

fn chart() -> CompiledModel<Ctx, State, Ev> {
    statemachine! {
        context: Ctx,
        state: State,
        event: Ev,
        initial: State::Idle,
        initial_action: |cx, _| {
            cx.log.push("init");
            Ok(())
        },
        states: {
            State::Idle => {
                entry: |cx, _| {
                    cx.log.push("enter:idle");
                    Ok(())
                },
                exit: |cx, _| {
                    cx.log.push("exit:idle");
                    Ok(())
                },
                defer: Key::Tick,
                on Key::Start => State::Running {
                    action: |cx, _| {
                        cx.starts += 1;
                        Ok(())
                    },
                },
            },
            State::Running => {
                entry: |cx, _| {
                    cx.log.push("enter:running");
                    Ok(())
                },
                exit: |cx, _| {
                    cx.log.push("exit:running");
                    Ok(())
                },
                on Key::Stop if |cx, _| cx.allowed => State::Idle,
                on Key::Tick => internal {
                    action: |cx, _| {
                        cx.ticks += 1;
                        Ok(())
                    },
                },
            },
            State::Done => {},
        },
    }
}

#[test]
fn macro_chart_builds_and_runs() {
    let mut machine = StateMachine::uninitialized(chart(), Ctx::default());

    machine.start().expect("start succeeds");
    assert_eq!(machine.ctx().log, vec!["init", "enter:idle"]);

    machine.ctx_mut().allowed = true;
    let report = machine.send(Ev::Start).expect("start event succeeds");

    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Accepted { .. })
    ));
    assert_eq!(machine.current_state(), Some(&State::Running));
    assert_eq!(machine.ctx().starts, 1);
    assert_eq!(
        machine.ctx().log,
        vec!["init", "enter:idle", "exit:idle", "enter:running"]
    );
}

#[test]
fn macro_guard_can_deny_transition() {
    let mut machine = StateMachine::uninitialized(chart(), Ctx::default());
    machine.start().expect("start succeeds");
    machine.send(Ev::Start).expect("start event succeeds");

    let report = machine.send(Ev::Stop).expect("stop event succeeds");

    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Denied {
            reason: DeniedReason::GuardsRejected
        })
    ));
    assert_eq!(machine.current_state(), Some(&State::Running));

    machine.ctx_mut().allowed = true;
    let report = machine.send(Ev::Stop).expect("stop event succeeds");

    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Accepted { .. })
    ));
    assert_eq!(machine.current_state(), Some(&State::Idle));
}

#[test]
fn macro_internal_transition_and_deferred_recall() {
    let mut machine = StateMachine::uninitialized(chart(), Ctx::default());
    machine.start().expect("start succeeds");

    let report = machine.send(Ev::Tick).expect("tick is deferred");

    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Deferred { position: 0 })
    ));
    assert_eq!(machine.ctx().ticks, 0);

    let report = machine.send(Ev::Start).expect("start event succeeds");

    assert_eq!(machine.current_state(), Some(&State::Running));
    assert_eq!(machine.ctx().ticks, 1);
    assert_eq!(report.follow_ups().len(), 1);
    assert!(matches!(
        report.follow_ups()[0].outcome,
        EventOutcome::Accepted { .. }
    ));
}
