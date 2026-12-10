use core::fmt;
use core::fmt::Debug;
use core::hash::{Hash, Hasher};
use core::time::Duration;

use crate::compat::*;

use crate::behavior::{ActionRef, GuardRef, StateBehavior, TransitionBehavior};
use crate::builder::MachineBuilder;
use crate::configuration::{Configuration, RegionKey};
use crate::event::Event;

/// A stable fingerprint of a compiled model's structure.
///
/// The fingerprint covers state/region topology, transitions, deferred events,
/// pseudostates, joins, and the optional user model version. Closures are not
/// part of the fingerprint.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ModelFingerprint(u64);

impl ModelFingerprint {
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// The kind of a transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TransitionKind {
    /// Exits the source state (and ancestors up to the LCA) and enters the target.
    External,
    /// Runs the transition action without exiting or entering any state.
    Internal,
    /// Keeps the source state active when the target is a descendant.
    Local,
}

/// A state declared in a compiled model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateDef<S> {
    id: S,
    parent: Option<S>,
    region: RegionKey<S>,
    depth: usize,
}

impl<S> StateDef<S> {
    pub fn id(&self) -> &S {
        &self.id
    }

    pub fn parent(&self) -> Option<&S> {
        self.parent.as_ref()
    }

    pub fn region(&self) -> &RegionKey<S> {
        &self.region
    }

    pub fn depth(&self) -> usize {
        self.depth
    }

    pub(crate) fn new(id: S, parent: Option<S>, region: RegionKey<S>, depth: usize) -> Self {
        Self {
            id,
            parent,
            region,
            depth,
        }
    }
}

/// A region declared in a compiled model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionDef<S> {
    key: RegionKey<S>,
    parent: Option<S>,
    initial: S,
}

impl<S> RegionDef<S> {
    pub fn key(&self) -> &RegionKey<S> {
        &self.key
    }

    pub fn parent(&self) -> Option<&S> {
        self.parent.as_ref()
    }

    pub fn initial(&self) -> &S {
        &self.initial
    }

    pub(crate) fn new(key: RegionKey<S>, parent: Option<S>, initial: S) -> Self {
        Self {
            key,
            parent,
            initial,
        }
    }
}

/// How much of a composite state's active configuration history is restored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum HistoryKind {
    Shallow,
    Deep,
}

impl HistoryKind {
    pub const fn shallow() -> Self {
        Self::Shallow
    }

    pub const fn deep() -> Self {
        Self::Deep
    }
}

/// Structural, closure-free view of a pseudostate.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PseudoStateKind<S> {
    Choice {
        targets: Vec<S>,
        else_target: Option<S>,
    },
    Junction {
        targets: Vec<S>,
        else_target: Option<S>,
    },
    History {
        kind: HistoryKind,
        default: S,
    },
    Fork {
        targets: Vec<S>,
    },
    Join {
        sources: Vec<S>,
        target: S,
    },
    Terminate,
}

/// Structural view of a timer trigger.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TimerTrigger {
    After(Duration),
    Every(Duration),
}

pub(crate) enum PseudoStateDef<Ctx: 'static, S, E: Event> {
    Choice(ChoiceDef<Ctx, S, E>),
    Junction(ChoiceDef<Ctx, S, E>),
    History(HistoryDef<S>),
    Fork(ForkDef<S>),
    Join(JoinDef<S>),
    Terminate,
}

pub(crate) struct HistoryDef<S> {
    pub(crate) kind: HistoryKind,
    pub(crate) default: S,
    pub(crate) region: RegionKey<S>,
}

#[derive(Clone)]
pub(crate) struct ForkDef<S> {
    pub(crate) targets: Vec<S>,
}

#[derive(Clone)]
pub(crate) struct JoinDef<S> {
    pub(crate) sources: Vec<S>,
    pub(crate) target: S,
}

pub(crate) struct ChoiceDef<Ctx: 'static, S, E: Event> {
    pub(crate) branches: Vec<ChoiceBranch<Ctx, S, E>>,
    pub(crate) else_target: Option<S>,
}

pub(crate) struct ChoiceBranch<Ctx: 'static, S, E: Event> {
    pub(crate) guard: GuardRef<Ctx, S, E>,
    pub(crate) target: S,
}

/// Timer trigger configuration attached to a transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum TimerKind {
    After,
    Every,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TimerSpec {
    kind: TimerKind,
    duration: Duration,
}

impl TimerSpec {
    pub(crate) fn after(duration: Duration) -> Self {
        Self {
            kind: TimerKind::After,
            duration,
        }
    }

    pub(crate) fn every(duration: Duration) -> Self {
        Self {
            kind: TimerKind::Every,
            duration,
        }
    }

    pub(crate) fn kind(&self) -> TimerKind {
        self.kind
    }

    pub(crate) fn duration(&self) -> Duration {
        self.duration
    }
}

/// A transition declared in a compiled model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransitionDef<S, K> {
    source: S,
    target: Option<S>,
    key: Option<K>,
    kind: TransitionKind,
    timer: Option<TimerSpec>,
}

impl<S, K> TransitionDef<S, K> {
    pub fn source(&self) -> &S {
        &self.source
    }

    pub fn target(&self) -> Option<&S> {
        self.target.as_ref()
    }

    /// The event key of an event-triggered transition.
    ///
    /// Timer-only transitions have no event key; prefer [`Self::event_key`].
    pub fn key(&self) -> &K {
        self.key
            .as_ref()
            .expect("timer-only transitions have no event key")
    }

    pub fn event_key(&self) -> Option<&K> {
        self.key.as_ref()
    }

    pub fn kind(&self) -> TransitionKind {
        self.kind
    }

    pub(crate) fn timer(&self) -> Option<TimerSpec> {
        self.timer
    }

    /// Structural timer trigger, if this is a timer transition.
    pub fn timer_trigger(&self) -> Option<TimerTrigger> {
        self.timer.map(|spec| match spec.kind() {
            TimerKind::After => TimerTrigger::After(spec.duration()),
            TimerKind::Every => TimerTrigger::Every(spec.duration()),
        })
    }

    pub(crate) fn new(
        source: S,
        target: Option<S>,
        key: Option<K>,
        kind: TransitionKind,
        timer: Option<TimerSpec>,
    ) -> Self {
        Self {
            source,
            target,
            key,
            kind,
            timer,
        }
    }
}

/// An immutable, validated state machine definition.
///
/// The `Ctx` parameter binds the model to the user context type used by guards,
/// actions, and listeners. A model is cheap to share through `Arc`.
pub struct CompiledModel<Ctx: 'static, S, E: Event> {
    states: Vec<StateDef<S>>,
    state_index: HashMap<S, usize>,
    regions: Vec<RegionDef<S>>,
    region_index: HashMap<RegionKey<S>, usize>,
    state_regions: HashMap<S, Vec<RegionKey<S>>>,
    pseudo_states: HashMap<S, PseudoStateDef<Ctx, S, E>>,
    pseudo_regions: HashMap<S, RegionKey<S>>,
    joins: Vec<JoinDef<S>>,
    region_initial_actions: HashMap<RegionKey<S>, ActionRef<Ctx, S, E>>,
    transitions: Vec<TransitionDef<S, E::Key>>,
    state_behaviors: Vec<StateBehavior<Ctx, S, E>>,
    transition_behaviors: Vec<TransitionBehavior<Ctx, S, E>>,
    initial: S,
    fingerprint: ModelFingerprint,
}

impl<Ctx, S, E> CompiledModel<Ctx, S, E>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    /// Starts building a model whose runtime context type is `Ctx`.
    pub fn builder() -> MachineBuilder<Ctx, S, E> {
        MachineBuilder::new()
    }

    /// Returns the structural fingerprint used by snapshot validation.
    pub fn fingerprint(&self) -> ModelFingerprint {
        self.fingerprint
    }

    pub fn initial_state(&self) -> &S {
        &self.initial
    }

    pub fn states(&self) -> impl Iterator<Item = &S> {
        self.states.iter().map(|state| state.id())
    }

    pub fn state(&self, state: &S) -> Option<&StateDef<S>> {
        self.state_index
            .get(state)
            .map(|index| &self.states[*index])
    }

    pub fn regions(&self) -> &[RegionDef<S>] {
        &self.regions
    }

    pub fn region(&self, key: &RegionKey<S>) -> Option<&RegionDef<S>> {
        self.region_index
            .get(key)
            .map(|index| &self.regions[*index])
    }

    pub fn region_order(&self, key: &RegionKey<S>) -> Option<usize> {
        self.region_index.get(key).copied()
    }

    pub fn state_region(&self, state: &S) -> Option<&RegionKey<S>> {
        self.state_index
            .get(state)
            .map(|index| self.states[*index].region())
    }

    pub fn parent_state(&self, state: &S) -> Option<&S> {
        self.state_index
            .get(state)
            .and_then(|index| self.states[*index].parent())
    }

    pub fn depth(&self, state: &S) -> Option<usize> {
        self.state_index
            .get(state)
            .map(|index| self.states[*index].depth())
    }

    pub fn child_regions(&self, state: &S) -> &[RegionKey<S>] {
        self.state_regions
            .get(state)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn transitions(&self) -> &[TransitionDef<S, E::Key>] {
        &self.transitions
    }

    pub(crate) fn pseudo_state(&self, state: &S) -> Option<&PseudoStateDef<Ctx, S, E>> {
        self.pseudo_states.get(state)
    }

    /// Iterates over pseudostate IDs. Order is unspecified.
    pub fn pseudo_states(&self) -> impl Iterator<Item = &S> {
        self.pseudo_states.keys()
    }

    /// Returns the region that declares a pseudostate.
    pub fn pseudo_state_region(&self, state: &S) -> Option<&RegionKey<S>> {
        self.pseudo_regions.get(state)
    }

    /// Returns the closure-free structure of a pseudostate.
    pub fn pseudo_state_kind(&self, state: &S) -> Option<PseudoStateKind<S>> {
        self.pseudo_states.get(state).map(|def| match def {
            PseudoStateDef::Choice(choice) | PseudoStateDef::Junction(choice) => {
                let targets = choice
                    .branches
                    .iter()
                    .map(|branch| branch.target.clone())
                    .collect();
                let else_target = choice.else_target.clone();
                match def {
                    PseudoStateDef::Choice(_) => PseudoStateKind::Choice {
                        targets,
                        else_target,
                    },
                    _ => PseudoStateKind::Junction {
                        targets,
                        else_target,
                    },
                }
            }
            PseudoStateDef::History(history) => PseudoStateKind::History {
                kind: history.kind,
                default: history.default.clone(),
            },
            PseudoStateDef::Fork(fork) => PseudoStateKind::Fork {
                targets: fork.targets.clone(),
            },
            PseudoStateDef::Join(join) => PseudoStateKind::Join {
                sources: join.sources.clone(),
                target: join.target.clone(),
            },
            PseudoStateDef::Terminate => PseudoStateKind::Terminate,
        })
    }

    pub(crate) fn joins(&self) -> &[JoinDef<S>] {
        &self.joins
    }

    pub(crate) fn region_initial_action(
        &self,
        region: &RegionKey<S>,
    ) -> Option<&ActionRef<Ctx, S, E>> {
        self.region_initial_actions.get(region)
    }

    pub fn state_count(&self) -> usize {
        self.states.len()
    }

    pub fn transition_count(&self) -> usize {
        self.transitions.len()
    }

    pub fn contains_state(&self, state: &S) -> bool {
        self.state_index.contains_key(state)
    }

    pub fn is_ancestor(&self, ancestor: &S, descendant: &S) -> bool {
        if ancestor == descendant {
            return true;
        }
        let mut current = self.parent_state(descendant);
        while let Some(state) = current {
            if state == ancestor {
                return true;
            }
            current = self.parent_state(state);
        }
        false
    }

    pub fn is_strict_descendant(&self, descendant: &S, ancestor: &S) -> bool {
        descendant != ancestor && self.is_ancestor(ancestor, descendant)
    }

    pub fn lca(&self, left: &S, right: &S) -> Option<S> {
        let mut left_ancestors: smallvec::SmallVec<[S; 8]> = smallvec::SmallVec::new();
        let mut current = Some(left.clone());
        while let Some(state) = current {
            left_ancestors.push(state.clone());
            current = self.parent_state(&state).cloned();
        }

        let mut current = Some(right.clone());
        while let Some(state) = current {
            if left_ancestors.contains(&state) {
                return Some(state);
            }
            current = self.parent_state(&state).cloned();
        }
        None
    }

    pub fn region_parent(&self, region: &RegionKey<S>) -> Option<RegionKey<S>> {
        match region {
            RegionKey::Root => None,
            RegionKey::Nested { parent, .. } => self.state_region(parent).cloned(),
        }
    }

    pub fn region_is_ancestor(&self, ancestor: &RegionKey<S>, descendant: &RegionKey<S>) -> bool {
        if ancestor == descendant {
            return true;
        }
        let mut current = self.region_parent(descendant);
        while let Some(region) = current {
            if &region == ancestor {
                return true;
            }
            current = self.region_parent(&region);
        }
        false
    }

    pub fn regions_overlap(&self, left: &RegionKey<S>, right: &RegionKey<S>) -> bool {
        self.region_is_ancestor(left, right) || self.region_is_ancestor(right, left)
    }

    pub(crate) fn initial_configuration(&self) -> Configuration<S> {
        let mut configuration = Configuration::empty();
        let initial = self.initial.clone();
        self.enter_initial(&initial, &mut configuration);
        configuration
    }

    fn enter_initial(&self, state: &S, configuration: &mut Configuration<S>) {
        let region = self
            .state_region(state)
            .expect("declared states always have a region")
            .clone();
        configuration.activate(region, state.clone());
        for region in self.child_regions(state) {
            let initial = self
                .region(region)
                .expect("child regions are always registered")
                .initial()
                .clone();
            self.enter_initial(&initial, configuration);
        }
    }

    pub(crate) fn state_behavior(&self, state: &S) -> &StateBehavior<Ctx, S, E> {
        let index = self.state_index[state];
        &self.state_behaviors[index]
    }

    pub(crate) fn transition_behavior(&self, index: usize) -> &TransitionBehavior<Ctx, S, E> {
        &self.transition_behaviors[index]
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        states: Vec<StateDef<S>>,
        state_index: HashMap<S, usize>,
        regions: Vec<RegionDef<S>>,
        region_index: HashMap<RegionKey<S>, usize>,
        state_regions: HashMap<S, Vec<RegionKey<S>>>,
        pseudo_states: HashMap<S, PseudoStateDef<Ctx, S, E>>,
        pseudo_regions: HashMap<S, RegionKey<S>>,
        joins: Vec<JoinDef<S>>,
        region_initial_actions: HashMap<RegionKey<S>, ActionRef<Ctx, S, E>>,
        transitions: Vec<TransitionDef<S, E::Key>>,
        state_behaviors: Vec<StateBehavior<Ctx, S, E>>,
        transition_behaviors: Vec<TransitionBehavior<Ctx, S, E>>,
        initial: S,
        model_version: Option<String>,
    ) -> Self {
        let fingerprint = compute_fingerprint(
            &states,
            &regions,
            &transitions,
            &state_behaviors,
            &joins,
            &pseudo_states,
            &pseudo_regions,
            &initial,
            model_version.as_deref(),
        );
        Self {
            states,
            state_index,
            regions,
            region_index,
            state_regions,
            pseudo_states,
            pseudo_regions,
            joins,
            region_initial_actions,
            transitions,
            state_behaviors,
            transition_behaviors,
            initial,
            fingerprint,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_fingerprint<Ctx, S, E>(
    states: &[StateDef<S>],
    regions: &[RegionDef<S>],
    transitions: &[TransitionDef<S, E::Key>],
    state_behaviors: &[StateBehavior<Ctx, S, E>],
    joins: &[JoinDef<S>],
    pseudo_states: &HashMap<S, PseudoStateDef<Ctx, S, E>>,
    pseudo_regions: &HashMap<S, RegionKey<S>>,
    initial: &S,
    model_version: Option<&str>,
) -> ModelFingerprint
where
    Ctx: 'static,
    S: Clone + Eq + Hash + Debug,
    E: Event,
{
    let mut hasher = StableHasher::new();
    "statengine-model-v1".hash(&mut hasher);
    model_version.hash(&mut hasher);
    initial.hash(&mut hasher);

    for state in states {
        state.id.hash(&mut hasher);
        state.parent.hash(&mut hasher);
        state.region.hash(&mut hasher);
        state.depth.hash(&mut hasher);
    }

    for region in regions {
        region.key.hash(&mut hasher);
        region.parent.hash(&mut hasher);
        region.initial.hash(&mut hasher);
    }

    for transition in transitions {
        transition.source.hash(&mut hasher);
        transition.target.hash(&mut hasher);
        transition.key.hash(&mut hasher);
        transition.kind.hash(&mut hasher);
        match transition.timer {
            Some(spec) => {
                true.hash(&mut hasher);
                spec.kind.hash(&mut hasher);
                spec.duration.hash(&mut hasher);
            }
            None => false.hash(&mut hasher),
        }
    }

    for (state, behavior) in states.iter().zip(state_behaviors) {
        state.id.hash(&mut hasher);
        behavior.entry.is_some().hash(&mut hasher);
        behavior.exit.is_some().hash(&mut hasher);
        behavior.deferred.hash(&mut hasher);
    }

    for join in joins {
        join.sources.hash(&mut hasher);
        join.target.hash(&mut hasher);
    }

    // `pseudo_states` is a HashMap, so fold each entry independently and
    // combine with addition to keep the fingerprint iteration-order agnostic.
    let mut pseudo_fingerprint = 0_u64;
    for (state, def) in pseudo_states {
        let mut entry = StableHasher::new();
        state.hash(&mut entry);
        pseudo_regions.get(state).hash(&mut entry);
        match def {
            PseudoStateDef::Choice(choice) => {
                0_u8.hash(&mut entry);
                hash_choice(choice, &mut entry);
            }
            PseudoStateDef::Junction(junction) => {
                1_u8.hash(&mut entry);
                hash_choice(junction, &mut entry);
            }
            PseudoStateDef::History(history) => {
                2_u8.hash(&mut entry);
                history.kind.hash(&mut entry);
                history.default.hash(&mut entry);
                history.region.hash(&mut entry);
            }
            PseudoStateDef::Fork(fork) => {
                3_u8.hash(&mut entry);
                fork.targets.hash(&mut entry);
            }
            PseudoStateDef::Join(join) => {
                4_u8.hash(&mut entry);
                join.sources.hash(&mut entry);
                join.target.hash(&mut entry);
            }
            PseudoStateDef::Terminate => {
                5_u8.hash(&mut entry);
            }
        }
        pseudo_fingerprint = pseudo_fingerprint.wrapping_add(entry.finish());
    }
    pseudo_fingerprint.hash(&mut hasher);

    ModelFingerprint(hasher.finish())
}

fn hash_choice<Ctx, S, E>(choice: &ChoiceDef<Ctx, S, E>, hasher: &mut StableHasher)
where
    S: Hash,
    E: Event,
{
    choice.else_target.hash(hasher);
    (choice.branches.len() as u64).hash(hasher);
    for branch in &choice.branches {
        branch.target.hash(hasher);
    }
}

impl<Ctx, S, E> fmt::Debug for CompiledModel<Ctx, S, E>
where
    S: fmt::Debug,
    E: Event,
    E::Key: fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompiledModel")
            .field("initial", &self.initial)
            .field("states", &self.states)
            .field("regions", &self.regions)
            .field("transitions", &self.transitions)
            .finish_non_exhaustive()
    }
}
