use statengine_core::{
    CompiledModel, DeniedReason, Event, EventOutcome, IssueCode, RegionId, RegionKey, StateMachine,
    TransitionConflictPolicy,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    Idle,
    Processing,
    AwaitingPayment,
    Paid,
    Packing,
    Shipped,
    Done,
    A,
    B,
    C,
    D,
    Outside,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Start,
    Pay,
    Ship,
    Stop,
    Go,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum EvKey {
    Start,
    Pay,
    Ship,
    Stop,
    Go,
    Other,
}

impl Event for Ev {
    type Key = EvKey;

    fn key(&self) -> EvKey {
        match self {
            Ev::Start => EvKey::Start,
            Ev::Pay => EvKey::Pay,
            Ev::Ship => EvKey::Ship,
            Ev::Stop => EvKey::Stop,
            Ev::Go => EvKey::Go,
            Ev::Other => EvKey::Other,
        }
    }
}

#[derive(Default, Debug)]
struct Ctx {
    log: Vec<&'static str>,
}

#[test]
fn event_keys_are_stable() {
    assert_eq!(Ev::Start.key(), EvKey::Start);
    assert_eq!(Ev::Pay.key(), EvKey::Pay);
    assert_eq!(Ev::Ship.key(), EvKey::Ship);
    assert_eq!(Ev::Stop.key(), EvKey::Stop);
    assert_eq!(Ev::Go.key(), EvKey::Go);
    assert_eq!(Ev::Other.key(), EvKey::Other);
}

fn region(parent: State, name: &str) -> RegionKey<State> {
    RegionKey::Nested {
        parent,
        id: RegionId::new(name),
    }
}

fn two_region_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::Idle)
        .state(State::Idle, |s| {
            s.on(EvKey::Start).to(State::Processing);
        })
        .composite(State::Processing, |c| {
            c.entry(|cx, _| {
                cx.log.push("Processing.entry");
                Ok(())
            });
            c.exit(|cx, _| {
                cx.log.push("Processing.exit");
                Ok(())
            });
            c.on(EvKey::Stop).to(State::Idle);
            c.region("payment", |r| {
                r.initial(State::AwaitingPayment);
                r.state(State::AwaitingPayment, |s| {
                    s.entry(|cx, _| {
                        cx.log.push("AwaitingPayment.entry");
                        Ok(())
                    });
                    s.exit(|cx, _| {
                        cx.log.push("AwaitingPayment.exit");
                        Ok(())
                    });
                    s.on(EvKey::Pay).to(State::Paid);
                });
                r.state(State::Paid, |s| {
                    s.entry(|cx, _| {
                        cx.log.push("Paid.entry");
                        Ok(())
                    });
                });
            });
            c.region("shipping", |r| {
                r.initial(State::Packing);
                r.state(State::Packing, |s| {
                    s.entry(|cx, _| {
                        cx.log.push("Packing.entry");
                        Ok(())
                    });
                    s.exit(|cx, _| {
                        cx.log.push("Packing.exit");
                        Ok(())
                    });
                    s.on(EvKey::Ship).to(State::Shipped);
                });
                r.state(State::Shipped, |s| {
                    s.entry(|cx, _| {
                        cx.log.push("Shipped.entry");
                        Ok(())
                    });
                });
            });
        })
        .state(State::Done, |_| {})
        .build()
        .expect("two-region model is valid")
}

#[test]
fn entering_composite_initializes_all_regions() {
    let mut machine = StateMachine::new(two_region_model(), Ctx::default());

    machine.send(Ev::Start).expect("start succeeds");

    assert_eq!(machine.current_state(), Some(&State::Processing));
    assert!(machine.configuration().is_active(&State::Processing));
    assert!(machine.configuration().is_active(&State::AwaitingPayment));
    assert!(machine.configuration().is_active(&State::Packing));
    assert!(!machine.configuration().is_active(&State::Paid));
    assert!(!machine.configuration().is_active(&State::Shipped));
    assert_eq!(
        machine.ctx().log,
        vec!["Processing.entry", "AwaitingPayment.entry", "Packing.entry"]
    );
}

#[test]
fn orthogonal_regions_process_events_independently() {
    let mut machine = StateMachine::new(two_region_model(), Ctx::default());
    machine.send(Ev::Start).expect("start succeeds");

    let pay_report = machine.send(Ev::Pay).expect("pay succeeds");
    assert!(machine.configuration().is_active(&State::Paid));
    assert!(!machine.configuration().is_active(&State::AwaitingPayment));
    assert!(machine.configuration().is_active(&State::Packing));
    assert!(!machine.configuration().is_active(&State::Shipped));

    let payment = region(State::Processing, "payment");
    let shipping = region(State::Processing, "shipping");
    assert_eq!(pay_report.results().len(), 3);
    let payment_result = pay_report
        .results()
        .iter()
        .find(|result| result.region == payment)
        .expect("payment result exists");
    assert!(matches!(
        &payment_result.outcome,
        EventOutcome::Accepted { .. }
    ));
    let shipping_result = pay_report
        .results()
        .iter()
        .find(|result| result.region == shipping)
        .expect("shipping result exists");
    match &shipping_result.outcome {
        EventOutcome::Denied { reason } => {
            assert_eq!(*reason, DeniedReason::NoMatchingTransition);
        }
        other => panic!("expected shipping denial, got {other:?}"),
    }

    machine.send(Ev::Ship).expect("ship succeeds");
    assert!(machine.configuration().is_active(&State::Paid));
    assert!(machine.configuration().is_active(&State::Shipped));
    assert!(!machine.configuration().is_active(&State::Packing));
}

#[test]
fn transition_from_composite_exits_active_subtree() {
    let mut machine = StateMachine::new(two_region_model(), Ctx::default());
    machine.send(Ev::Start).expect("start succeeds");
    machine.ctx_mut().log.clear();

    machine.send(Ev::Stop).expect("stop succeeds");

    assert_eq!(machine.current_state(), Some(&State::Idle));
    assert!(!machine.configuration().is_active(&State::Processing));
    assert!(!machine.configuration().is_active(&State::AwaitingPayment));
    assert!(!machine.configuration().is_active(&State::Packing));
    assert_eq!(
        machine.ctx().log,
        vec!["Packing.exit", "AwaitingPayment.exit", "Processing.exit"]
    );
}

fn conflict_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::C)
        .composite(State::C, |c| {
            c.on(EvKey::Go).to(State::Outside);
            c.region("r", |r| {
                r.initial(State::A);
                r.state(State::A, |s| {
                    s.on(EvKey::Go).to(State::B);
                });
                r.state(State::B, |_| {});
            });
        })
        .state(State::Outside, |_| {})
        .build()
        .expect("conflict model is valid")
}

#[test]
fn child_transition_wins_by_default() {
    let mut machine = StateMachine::new(conflict_model(), Ctx::default());
    assert!(machine.configuration().is_active(&State::C));
    assert!(machine.configuration().is_active(&State::A));

    machine.send(Ev::Go).expect("send succeeds");

    assert_eq!(machine.current_state(), Some(&State::C));
    assert!(machine.configuration().is_active(&State::B));
    assert!(!machine.configuration().is_active(&State::A));
    assert!(!machine.configuration().is_active(&State::Outside));
}

#[test]
fn parent_policy_selects_parent_transition() {
    let mut machine = StateMachine::new(conflict_model(), Ctx::default())
        .with_transition_conflict_policy(TransitionConflictPolicy::Parent);

    machine.send(Ev::Go).expect("send succeeds");

    assert_eq!(machine.current_state(), Some(&State::Outside));
    assert!(!machine.configuration().is_active(&State::C));
    assert!(!machine.configuration().is_active(&State::A));
}

fn local_or_external_model(local: bool) -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::C)
        .composite(State::C, |c| {
            c.entry(|cx, _| {
                cx.log.push("C.entry");
                Ok(())
            });
            c.exit(|cx, _| {
                cx.log.push("C.exit");
                Ok(())
            });
            if local {
                c.on(EvKey::Go).to(State::B).local();
            } else {
                c.on(EvKey::Go).to(State::B);
            }
            c.region("r", |r| {
                r.initial(State::A);
                r.state(State::A, |s| {
                    s.exit(|cx, _| {
                        cx.log.push("A.exit");
                        Ok(())
                    });
                });
                r.state(State::B, |s| {
                    s.entry(|cx, _| {
                        cx.log.push("B.entry");
                        Ok(())
                    });
                });
            });
        })
        .build()
        .expect("model is valid")
}

#[test]
fn local_transition_to_descendant_keeps_source_active() {
    let mut machine = StateMachine::new(local_or_external_model(true), Ctx::default());
    machine.ctx_mut().log.clear();

    machine.send(Ev::Go).expect("send succeeds");

    assert_eq!(machine.current_state(), Some(&State::C));
    assert!(machine.configuration().is_active(&State::C));
    assert!(machine.configuration().is_active(&State::B));
    assert!(!machine.configuration().is_active(&State::A));
    assert_eq!(machine.ctx().log, vec!["A.exit", "B.entry"]);
}

#[test]
fn external_transition_to_descendant_reenters_source() {
    let mut machine = StateMachine::new(local_or_external_model(false), Ctx::default());
    machine.ctx_mut().log.clear();

    machine.send(Ev::Go).expect("send succeeds");

    assert_eq!(machine.current_state(), Some(&State::C));
    assert!(machine.configuration().is_active(&State::B));
    assert_eq!(
        machine.ctx().log,
        vec!["A.exit", "C.exit", "C.entry", "B.entry"]
    );
}

#[test]
fn nested_composites_initialize_recursively() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::C)
        .composite(State::C, |c| {
            c.region("outer", |r| {
                r.initial(State::D);
                r.composite(State::D, |d| {
                    d.region("r1", |r1| {
                        r1.initial(State::A);
                        r1.state(State::A, |_| {});
                    });
                    d.region("r2", |r2| {
                        r2.initial(State::B);
                        r2.state(State::B, |_| {});
                    });
                });
            });
        })
        .build()
        .expect("nested model is valid");

    let machine = StateMachine::new(model, Ctx::default());

    assert!(machine.configuration().is_active(&State::C));
    assert!(machine.configuration().is_active(&State::D));
    assert!(machine.configuration().is_active(&State::A));
    assert!(machine.configuration().is_active(&State::B));
    assert_eq!(machine.current_state(), Some(&State::C));
}

#[test]
fn cross_region_transition_is_rejected() {
    let err = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::Idle)
        .state(State::Idle, |s| {
            s.on(EvKey::Start).to(State::Processing);
        })
        .composite(State::Processing, |c| {
            c.region("payment", |r| {
                r.initial(State::AwaitingPayment);
                r.state(State::AwaitingPayment, |s| {
                    s.on(EvKey::Other).to(State::Shipped);
                });
            });
            c.region("shipping", |r| {
                r.initial(State::Packing);
                r.state(State::Packing, |_| {});
                r.state(State::Shipped, |_| {});
            });
        })
        .build()
        .expect_err("cross-region transition must be rejected");

    assert!(
        err.issues()
            .iter()
            .any(|issue| issue.code == IssueCode::CrossRegionTransition)
    );
}

#[test]
fn region_requires_initial_state() {
    let err = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::C)
        .composite(State::C, |c| {
            c.region("r", |r| {
                r.state(State::A, |_| {});
            });
        })
        .build()
        .expect_err("region without initial state must be rejected");

    assert!(
        err.issues()
            .iter()
            .any(|issue| issue.code == IssueCode::MissingRegionInitial)
    );
}

#[test]
fn duplicate_region_is_rejected() {
    let err = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::C)
        .composite(State::C, |c| {
            c.region("r", |r| {
                r.initial(State::A);
                r.state(State::A, |_| {});
            });
            c.region("r", |r| {
                r.initial(State::B);
                r.state(State::B, |_| {});
            });
        })
        .build()
        .expect_err("duplicate region id must be rejected");

    assert!(
        err.issues()
            .iter()
            .any(|issue| issue.code == IssueCode::DuplicateRegion)
    );
}

fn self_transition_model(kind: &'static str) -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.entry(|cx, _| {
                cx.log.push("A.entry");
                Ok(())
            });
            s.exit(|cx, _| {
                cx.log.push("A.exit");
                Ok(())
            });
            match kind {
                "external" => {
                    s.on(EvKey::Go).to(State::A);
                }
                "internal" => {
                    s.on(EvKey::Go).internal().action(|cx, _| {
                        cx.log.push("action");
                        Ok(())
                    });
                }
                "local" => {
                    s.on(EvKey::Go).to(State::A).local().action(|cx, _| {
                        cx.log.push("action");
                        Ok(())
                    });
                }
                _ => unreachable!(),
            }
        })
        .build()
        .expect("self-transition model is valid")
}

#[test]
fn external_self_transition_reenters_state() {
    let mut machine = StateMachine::new(self_transition_model("external"), Ctx::default());
    machine.ctx_mut().log.clear();

    machine.send(Ev::Go).expect("send succeeds");

    assert_eq!(machine.ctx().log, vec!["A.exit", "A.entry"]);
}

#[test]
fn internal_and_local_self_transitions_do_not_reenter_state() {
    for kind in ["internal", "local"] {
        let mut machine = StateMachine::new(self_transition_model(kind), Ctx::default());
        machine.ctx_mut().log.clear();

        machine.send(Ev::Go).expect("send succeeds");

        assert_eq!(machine.ctx().log, vec!["action"], "kind = {kind}");
    }
}
