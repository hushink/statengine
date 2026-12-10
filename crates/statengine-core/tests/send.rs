use statengine_core::{
    ActionError, ActionFailurePolicy, ActionPhase, CompiledModel, DeniedReason, Event,
    EventOutcome, StateMachine, TriggerKind,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
    C,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Go,
    Note,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum EvKey {
    Go,
    Note,
    Other,
}

impl Event for Ev {
    type Key = EvKey;

    fn key(&self) -> EvKey {
        match self {
            Ev::Go => EvKey::Go,
            Ev::Note => EvKey::Note,
            Ev::Other => EvKey::Other,
        }
    }
}

#[derive(Default, Debug)]
struct Ctx {
    allow: bool,
    log: Vec<&'static str>,
    error_seen: bool,
}

fn build_ab() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Go).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("valid model")
}

#[test]
fn send_accepts_external_transition() {
    let mut machine = StateMachine::new(build_ab(), Ctx::default());

    let report = machine.send(Ev::Go).expect("send succeeds");

    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Accepted { .. })
    ));
    assert_eq!(report.results().len(), 1);
    assert_eq!(machine.current_state(), Some(&State::B));
    assert!(machine.configuration().is_active(&State::B));
    assert_eq!(machine.configuration().active_states().count(), 1);
    assert!(report.follow_ups().is_empty());
}

#[test]
fn send_denies_without_matching_transition() {
    let mut machine = StateMachine::new(build_ab(), Ctx::default());

    let report = machine.send(Ev::Other).expect("send succeeds");

    match report.outcome() {
        Some(EventOutcome::Denied { reason }) => {
            assert_eq!(*reason, DeniedReason::NoMatchingTransition);
        }
        other => panic!("expected denial, got {other:?}"),
    }
    assert_eq!(machine.current_state(), Some(&State::A));
}

#[test]
fn guard_false_denies_with_guards_rejected() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Go).to(State::B).guard(|cx, _| cx.allow);
        })
        .state(State::B, |_| {})
        .build()
        .expect("valid model");
    let mut machine = StateMachine::new(model, Ctx::default());

    let report = machine.send(Ev::Go).expect("send succeeds");

    match report.outcome() {
        Some(EventOutcome::Denied { reason }) => {
            assert_eq!(*reason, DeniedReason::GuardsRejected);
        }
        other => panic!("expected guard denial, got {other:?}"),
    }
    assert_eq!(machine.current_state(), Some(&State::A));
}

#[test]
fn guard_selection_uses_declaration_order() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Go).to(State::B).guard(|cx, _| cx.allow);
            s.on(EvKey::Go).to(State::C).guard(|_, _| true);
        })
        .state(State::B, |_| {})
        .state(State::C, |_| {})
        .build()
        .expect("valid model");
    let mut machine = StateMachine::new(model, Ctx::default());

    machine.send(Ev::Go).expect("send succeeds");

    assert_eq!(machine.current_state(), Some(&State::C));
}

#[test]
fn actions_run_in_uml_order() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.exit(|cx, _| {
                cx.log.push("A.exit");
                Ok(())
            });
            s.on(EvKey::Go).to(State::B).action(|cx, ctx| {
                assert_eq!(ctx.phase, ActionPhase::Transition);
                assert_eq!(ctx.meta.from, &State::A);
                assert_eq!(ctx.meta.to, Some(&State::B));
                assert_eq!(ctx.meta.event, Some(&Ev::Go));
                assert_eq!(ctx.meta.trigger, TriggerKind::Event);
                cx.log.push("transition");
                Ok(())
            });
        })
        .state(State::B, |s| {
            s.entry(|cx, _| {
                cx.log.push("B.entry");
                Ok(())
            });
        })
        .build()
        .expect("valid model");
    let mut machine = StateMachine::new(model, Ctx::default());

    machine.send(Ev::Go).expect("send succeeds");

    assert_eq!(machine.ctx().log, vec!["A.exit", "transition", "B.entry"]);
}

#[test]
fn internal_transition_runs_action_only() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.exit(|cx, _| {
                cx.log.push("A.exit");
                Ok(())
            });
            s.on(EvKey::Note).internal().action(|cx, _| {
                cx.log.push("note");
                Ok(())
            });
        })
        .build()
        .expect("valid model");
    let mut machine = StateMachine::new(model, Ctx::default());

    machine.send(Ev::Note).expect("send succeeds");

    assert_eq!(machine.ctx().log, vec!["note"]);
    assert_eq!(machine.current_state(), Some(&State::A));
}

#[test]
fn action_failure_aborts_and_keeps_source_state() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Go)
                .to(State::B)
                .action(|_, _| Err(ActionError::new("boom")));
        })
        .state(State::B, |s| {
            s.entry(|cx, _| {
                cx.log.push("B.entry");
                Ok(())
            });
        })
        .build()
        .expect("valid model");
    let mut machine = StateMachine::new(model, Ctx::default());

    let report = machine.send(Ev::Go).expect("send succeeds");

    match report.outcome() {
        Some(EventOutcome::Failed { error }) => {
            assert_eq!(error.phase(), ActionPhase::Transition);
            assert!(error.transition().is_some());
            assert_eq!(error.message(), "boom");
        }
        other => panic!("expected action failure, got {other:?}"),
    }
    assert_eq!(machine.current_state(), Some(&State::A));
    assert!(machine.ctx().log.is_empty());
}

#[test]
fn fail_forward_commits_target_state() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Go)
                .to(State::B)
                .action(|_, _| Err(ActionError::new("boom")));
        })
        .state(State::B, |_| {})
        .build()
        .expect("valid model");
    let mut machine = StateMachine::new(model, Ctx::default())
        .with_action_failure_policy(ActionFailurePolicy::FailForward);

    let report = machine.send(Ev::Go).expect("send succeeds");

    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Failed { .. })
    ));
    assert_eq!(machine.current_state(), Some(&State::B));
}

#[test]
fn action_can_enqueue_follow_up_event() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Go).to(State::B).action(|_, ctx| {
                ctx.enqueue(Ev::Go);
                Ok(())
            });
        })
        .state(State::B, |s| {
            s.on(EvKey::Go).to(State::C);
        })
        .state(State::C, |_| {})
        .build()
        .expect("valid model");
    let mut machine = StateMachine::new(model, Ctx::default());

    let report = machine.send(Ev::Go).expect("send succeeds");

    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Accepted { .. })
    ));
    assert_eq!(report.follow_ups().len(), 1);
    assert!(matches!(
        &report.follow_ups()[0].outcome,
        EventOutcome::Accepted { .. }
    ));
    assert_eq!(machine.current_state(), Some(&State::C));
}

#[test]
fn on_error_observes_action_failure() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Go)
                .to(State::B)
                .action(|_, _| Err(ActionError::new("boom")))
                .on_error(|cx, ctx| {
                    assert_eq!(ctx.phase, ActionPhase::ErrorHandling);
                    assert!(ctx.error().is_some());
                    cx.error_seen = ctx.error().is_some();
                    Ok(())
                });
        })
        .state(State::B, |_| {})
        .build()
        .expect("valid model");
    let mut machine = StateMachine::new(model, Ctx::default());

    let report = machine.send(Ev::Go).expect("send succeeds");

    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Failed { .. })
    ));
    assert!(machine.ctx().error_seen);
    assert_eq!(machine.current_state(), Some(&State::A));
}

#[test]
fn ensure_ok_surfaces_action_failure() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Go)
                .to(State::B)
                .action(|_, _| Err(ActionError::new("boom")));
        })
        .state(State::B, |_| {})
        .build()
        .expect("valid model");
    let mut machine = StateMachine::new(model, Ctx::default());

    let report = machine.send(Ev::Go).expect("send succeeds");

    assert!(report.ensure_ok().is_err());
}

#[test]
fn guard_context_exposes_event_from_and_to() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Go).to(State::B).guard(|_, ctx| {
                ctx.meta.from == &State::A
                    && ctx.meta.to == Some(&State::B)
                    && matches!(ctx.meta.event, Some(Ev::Go))
                    && ctx.meta.trigger == TriggerKind::Event
            });
        })
        .state(State::B, |_| {})
        .build()
        .expect("valid model");
    let mut machine = StateMachine::new(model, Ctx::default());

    machine.send(Ev::Go).expect("send succeeds");

    assert_eq!(machine.current_state(), Some(&State::B));
}

#[test]
fn action_failure_stops_follow_up_processing() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Go).to(State::B).action(|_, ctx| {
                ctx.enqueue(Ev::Go);
                Err(ActionError::new("boom"))
            });
        })
        .state(State::B, |s| {
            s.entry(|cx, _| {
                cx.log.push("B.entry");
                Ok(())
            });
        })
        .build()
        .expect("valid model");
    let mut machine = StateMachine::new(model, Ctx::default());

    let report = machine.send(Ev::Go).expect("send succeeds");

    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Failed { .. })
    ));
    assert!(report.follow_ups().is_empty());
    assert_eq!(machine.current_state(), Some(&State::A));
    assert!(machine.ctx().log.is_empty());
}

#[test]
fn action_error_carries_source() {
    let source = std::sync::Arc::new(std::io::Error::other("io failure"));

    let error = ActionError::with_source("boom", source);

    assert_eq!(error.message(), "boom");
    assert!(error.source_error().is_some());
}

#[test]
fn entry_action_failure_aborts_and_reports_entry_phase() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Go).to(State::B);
        })
        .state(State::B, |s| {
            s.entry(|_, _| Err(ActionError::new("entry failed")));
        })
        .build()
        .expect("valid model");
    let mut machine = StateMachine::new(model, Ctx::default());

    let report = machine.send(Ev::Go).expect("send succeeds");

    match report.outcome() {
        Some(EventOutcome::Failed { error }) => {
            assert_eq!(error.phase(), ActionPhase::Entry);
            assert_eq!(error.message(), "entry failed");
        }
        other => panic!("expected entry failure, got {other:?}"),
    }
    assert_eq!(machine.current_state(), Some(&State::A));
}
