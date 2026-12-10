use core::fmt::Debug;
use core::hash::Hash;
use core::time::Duration;

use crate::behavior::{ActionError, ActionRef, GuardRef};
use crate::compat::*;
use crate::configuration::{RegionId, RegionKey};
use crate::context::{ActionCtx, GuardCtx};
use crate::error::{BuildError, IssueCode, IssueLocation, ModelIssue};
use crate::event::Event;
use crate::model::{
    ChoiceBranch, ChoiceDef, CompiledModel, ForkDef, HistoryDef, HistoryKind, JoinDef,
    PseudoStateDef, RegionDef, StateDef, TimerSpec, TransitionDef, TransitionKind,
};

struct StateEntry<Ctx: 'static, S, E: Event> {
    id: S,
    parent: Option<S>,
    region: RegionKey<S>,
    depth: usize,
    configured: bool,
    is_composite: bool,
    entry: Option<ActionRef<Ctx, S, E>>,
    exit: Option<ActionRef<Ctx, S, E>>,
    on_error: Option<ActionRef<Ctx, S, E>>,
    deferred: Vec<E::Key>,
}

struct RegionEntry<Ctx: 'static, S, E: Event> {
    key: RegionKey<S>,
    parent: Option<S>,
    initial: Option<S>,
    initial_action: Option<ActionRef<Ctx, S, E>>,
}

struct PseudoEntry<Ctx: 'static, S, E: Event> {
    state: S,
    region: RegionKey<S>,
    def: PseudoStateDef<Ctx, S, E>,
}

pub(crate) struct PendingTransition<Ctx: 'static, S, E: Event> {
    sources: Vec<S>,
    key: Option<E::Key>,
    timer: Option<TimerSpec>,
    target: Option<S>,
    kind: TransitionKind,
    guard: Option<GuardRef<Ctx, S, E>>,
    action: Option<ActionRef<Ctx, S, E>>,
    on_error: Option<ActionRef<Ctx, S, E>>,
}

struct BuildState<Ctx: 'static, S, E: Event> {
    initial: Option<S>,
    states: Vec<StateEntry<Ctx, S, E>>,
    state_index: HashMap<S, usize>,
    regions: Vec<RegionEntry<Ctx, S, E>>,
    region_index: HashMap<RegionKey<S>, usize>,
    pseudo_states: Vec<PseudoEntry<Ctx, S, E>>,
    pseudo_index: HashMap<S, usize>,
    transitions: Vec<PendingTransition<Ctx, S, E>>,
    issues: Vec<ModelIssue<S>>,
    model_version: Option<String>,
}

impl<Ctx, S, E> BuildState<Ctx, S, E>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    fn new() -> Self {
        let root = RegionEntry {
            key: RegionKey::Root,
            parent: None,
            initial: None,
            initial_action: None,
        };
        let mut region_index = HashMap::new();
        region_index.insert(RegionKey::Root, 0);
        Self {
            initial: None,
            states: Vec::new(),
            state_index: HashMap::new(),
            regions: vec![root],
            region_index,
            pseudo_states: Vec::new(),
            pseudo_index: HashMap::new(),
            transitions: Vec::new(),
            issues: Vec::new(),
            model_version: None,
        }
    }

    fn register_join(&mut self, state: S, region: RegionKey<S>, config: JoinConfig<S>) {
        let (sources, target) = config.into_parts();
        match target {
            Some(target) => self.register_pseudo(
                state,
                region,
                PseudoStateDef::Join(JoinDef { sources, target }),
            ),
            None => self.issues.push(ModelIssue::error(
                IssueCode::JoinWithoutTarget,
                Some(IssueLocation::State(state)),
                "join has no target",
            )),
        }
    }

    fn register_pseudo(&mut self, state: S, region: RegionKey<S>, def: PseudoStateDef<Ctx, S, E>) {
        if self.pseudo_index.contains_key(&state) {
            self.issues.push(ModelIssue::error(
                IssueCode::DuplicateState,
                Some(IssueLocation::State(state)),
                "pseudo state is declared more than once",
            ));
            return;
        }
        let index = self.pseudo_states.len();
        self.pseudo_index.insert(state.clone(), index);
        self.pseudo_states.push(PseudoEntry { state, region, def });
    }

    fn set_initial(&mut self, state: S) {
        if let Some(existing) = &self.initial {
            self.issues.push(ModelIssue::error(
                IssueCode::DuplicateInitial,
                Some(IssueLocation::State(state.clone())),
                format!("initial state is already set to {existing:?}"),
            ));
        } else {
            self.initial = Some(state.clone());
            self.regions[0].initial = Some(state.clone());
            self.register_state(state, RegionKey::Root, None);
        }
    }

    fn set_region_initial(&mut self, region_key: &RegionKey<S>, state: S) {
        let index = self.region_index[region_key];
        let parent = self.regions[index].parent.clone();
        if let Some(existing) = &self.regions[index].initial {
            self.issues.push(ModelIssue::error(
                IssueCode::DuplicateInitial,
                Some(IssueLocation::State(state.clone())),
                format!("region initial state is already set to {existing:?}"),
            ));
        } else {
            self.regions[index].initial = Some(state.clone());
            self.register_state(state, region_key.clone(), parent);
        }
    }

    fn register_region(&mut self, key: RegionKey<S>, parent: Option<S>) -> usize {
        if let Some(&index) = self.region_index.get(&key) {
            self.issues.push(ModelIssue::error(
                IssueCode::DuplicateRegion,
                Some(IssueLocation::Region(key.clone())),
                "region is declared more than once",
            ));
            return index;
        }
        let index = self.regions.len();
        self.region_index.insert(key.clone(), index);
        self.regions.push(RegionEntry {
            key,
            parent,
            initial: None,
            initial_action: None,
        });
        index
    }

    fn register_state(&mut self, state: S, region: RegionKey<S>, parent: Option<S>) -> usize {
        if let Some(&index) = self.state_index.get(&state) {
            return index;
        }
        let depth = parent
            .as_ref()
            .and_then(|parent| self.state_index.get(parent))
            .map(|index| self.states[*index].depth + 1)
            .unwrap_or(0);
        let index = self.states.len();
        self.state_index.insert(state.clone(), index);
        self.states.push(StateEntry {
            id: state,
            parent,
            region,
            depth,
            configured: false,
            is_composite: false,
            entry: None,
            exit: None,
            on_error: None,
            deferred: Vec::new(),
        });
        index
    }

    fn configure_state<F>(
        &mut self,
        state: S,
        region: RegionKey<S>,
        parent: Option<S>,
        configure: F,
    ) where
        F: FnOnce(&mut StateConfig<Ctx, S, E>),
    {
        self.register_state(state.clone(), region, parent);
        let index = self.state_index[&state];
        if self.states[index].configured {
            self.issues.push(ModelIssue::error(
                IssueCode::DuplicateState,
                Some(IssueLocation::State(state)),
                "state is configured more than once",
            ));
        } else {
            self.states[index].configured = true;
        }

        let source = self.states[index].id.clone();
        let mut config = StateConfig::new(source);
        configure(&mut config);
        let parts = config.into_parts();
        self.states[index].entry = parts.entry;
        self.states[index].exit = parts.exit;
        self.states[index].on_error = parts.on_error;
        self.states[index].deferred = parts.deferred;
        self.transitions.extend(parts.transitions);
    }

    fn configure_composite<F>(
        &mut self,
        state: S,
        region: RegionKey<S>,
        parent: Option<S>,
        configure: F,
    ) where
        F: FnOnce(&mut CompositeConfig<Ctx, S, E>),
    {
        self.register_state(state.clone(), region, parent);
        let index = self.state_index[&state];
        if self.states[index].configured {
            self.issues.push(ModelIssue::error(
                IssueCode::DuplicateState,
                Some(IssueLocation::State(state.clone())),
                "state is configured more than once",
            ));
        } else {
            self.states[index].configured = true;
        }
        self.states[index].is_composite = true;

        let mut config = CompositeConfig {
            state: state.clone(),
            state_config: StateConfig::new(state.clone()),
            build: self,
        };
        configure(&mut config);

        let CompositeConfig { state_config, .. } = config;
        let parts = state_config.into_parts();
        let index = self.state_index[&state];
        self.states[index].entry = parts.entry;
        self.states[index].exit = parts.exit;
        self.states[index].on_error = parts.on_error;
        self.states[index].deferred = parts.deferred;
        self.transitions.extend(parts.transitions);
    }

    fn build(self) -> Result<CompiledModel<Ctx, S, E>, BuildError<S>> {
        let BuildState {
            initial,
            states: state_entries,
            state_index,
            regions: region_entries,
            region_index,
            pseudo_states: pseudo_entries,
            pseudo_index,
            transitions,
            mut issues,
            model_version,
        } = self;

        if initial.is_none() {
            issues.push(ModelIssue::error(
                IssueCode::MissingInitial,
                None,
                "model has no initial state",
            ));
        }

        if let Some(initial_state) = &initial
            && pseudo_index.contains_key(initial_state)
        {
            issues.push(ModelIssue::error(
                IssueCode::PseudoStateAsInitial,
                Some(IssueLocation::State(initial_state.clone())),
                "root initial state cannot be a pseudo state",
            ));
        }

        for (index, region) in region_entries.iter().enumerate() {
            if index == 0 {
                continue;
            }
            match &region.initial {
                None => issues.push(ModelIssue::error(
                    IssueCode::MissingRegionInitial,
                    Some(IssueLocation::Region(region.key.clone())),
                    "region has no initial state",
                )),
                Some(initial_state) => {
                    let valid = state_index
                        .get(initial_state)
                        .map(|state_index| state_entries[*state_index].region == region.key)
                        .unwrap_or(false);
                    if !valid {
                        issues.push(ModelIssue::error(
                            IssueCode::UnknownRegionInitial,
                            Some(IssueLocation::Region(region.key.clone())),
                            format!(
                                "region initial state {initial_state:?} is not declared in this region"
                            ),
                        ));
                    }
                    if pseudo_index.contains_key(initial_state) {
                        issues.push(ModelIssue::error(
                            IssueCode::PseudoStateAsInitial,
                            Some(IssueLocation::State(initial_state.clone())),
                            "region initial state cannot be a pseudo state",
                        ));
                    }
                }
            }
        }

        for pseudo in &pseudo_entries {
            if state_index.contains_key(&pseudo.state) {
                issues.push(ModelIssue::error(
                    IssueCode::DuplicateState,
                    Some(IssueLocation::State(pseudo.state.clone())),
                    "state id is used by both a state and a pseudo state",
                ));
            }

            match &pseudo.def {
                PseudoStateDef::Choice(def) | PseudoStateDef::Junction(def) => {
                    if def.else_target.is_none() {
                        issues.push(ModelIssue::error(
                            IssueCode::ChoiceWithoutElse,
                            Some(IssueLocation::State(pseudo.state.clone())),
                            "choice/junction requires an else branch",
                        ));
                    }
                    for branch in &def.branches {
                        validate_pseudo_target(
                            &pseudo.state,
                            &branch.target,
                            &state_index,
                            &pseudo_index,
                            &pseudo_entries,
                            &mut issues,
                        );
                    }
                    if let Some(target) = &def.else_target {
                        validate_pseudo_target(
                            &pseudo.state,
                            target,
                            &state_index,
                            &pseudo_index,
                            &pseudo_entries,
                            &mut issues,
                        );
                    }
                }
                PseudoStateDef::Fork(def) => {
                    if def.targets.len() < 2 {
                        issues.push(ModelIssue::error(
                            IssueCode::UnsupportedPseudoTarget,
                            Some(IssueLocation::State(pseudo.state.clone())),
                            "fork requires at least two targets",
                        ));
                    }
                    for target in &def.targets {
                        if !state_index.contains_key(target) {
                            issues.push(ModelIssue::error(
                                IssueCode::UnknownPseudoTarget,
                                Some(IssueLocation::State(pseudo.state.clone())),
                                format!("fork target {target:?} is not a declared state"),
                            ));
                        }
                    }
                    match build_common_lca(&def.targets, &state_entries, &state_index) {
                        Some(common) => {
                            let has_regions = region_entries
                                .iter()
                                .any(|region| region.parent.as_ref() == Some(&common));
                            if !has_regions {
                                issues.push(ModelIssue::error(
                                    IssueCode::UnsupportedPseudoTarget,
                                    Some(IssueLocation::State(pseudo.state.clone())),
                                    "fork targets need a common composite ancestor",
                                ));
                            } else {
                                let mut direct_regions = HashSet::new();
                                for target in &def.targets {
                                    if let Some(region) = build_direct_region_under(
                                        &common,
                                        target,
                                        &state_entries,
                                        &state_index,
                                    ) && !direct_regions.insert(region)
                                    {
                                        issues.push(ModelIssue::error(
                                            IssueCode::ForkTargetsMustDiverge,
                                            Some(IssueLocation::State(pseudo.state.clone())),
                                            "fork targets must occupy distinct regions",
                                        ));
                                    }
                                }
                            }
                        }
                        None => issues.push(ModelIssue::error(
                            IssueCode::UnsupportedPseudoTarget,
                            Some(IssueLocation::State(pseudo.state.clone())),
                            "fork targets need a common composite ancestor",
                        )),
                    }
                }
                PseudoStateDef::Join(def) => {
                    if def.sources.len() < 2 {
                        issues.push(ModelIssue::error(
                            IssueCode::UnsupportedPseudoTarget,
                            Some(IssueLocation::State(pseudo.state.clone())),
                            "join requires at least two source states",
                        ));
                    }
                    let mut source_regions = HashSet::new();
                    for source in &def.sources {
                        match state_index.get(source) {
                            Some(index) => {
                                if !source_regions.insert(state_entries[*index].region.clone()) {
                                    issues.push(ModelIssue::error(
                                        IssueCode::JoinSourcesMustDiverge,
                                        Some(IssueLocation::State(pseudo.state.clone())),
                                        "join sources must occupy distinct regions",
                                    ));
                                }
                            }
                            None => issues.push(ModelIssue::error(
                                IssueCode::UnknownPseudoTarget,
                                Some(IssueLocation::State(pseudo.state.clone())),
                                format!("join source {source:?} is not a declared state"),
                            )),
                        }
                    }
                    if !state_index.contains_key(&def.target) {
                        issues.push(ModelIssue::error(
                            IssueCode::UnknownPseudoTarget,
                            Some(IssueLocation::State(pseudo.state.clone())),
                            format!("join target {:?} is not a declared state", def.target),
                        ));
                    }
                }
                PseudoStateDef::History(def) => {
                    let valid = state_index
                        .get(&def.default)
                        .map(|index| {
                            build_region_is_ancestor(
                                &def.region,
                                &state_entries[*index].region,
                                &state_entries,
                                &state_index,
                            )
                        })
                        .unwrap_or(false);
                    if !valid {
                        issues.push(ModelIssue::error(
                            IssueCode::UnsupportedPseudoTarget,
                            Some(IssueLocation::State(pseudo.state.clone())),
                            "history default state must be inside the history region",
                        ));
                    }
                }
                PseudoStateDef::Terminate => {}
            }
        }

        validate_pseudo_cycles(&pseudo_entries, &pseudo_index, &mut issues);

        for state in &state_entries {
            if state.is_composite
                && !region_entries
                    .iter()
                    .any(|region| region.parent.as_ref() == Some(&state.id))
            {
                issues.push(ModelIssue::error(
                    IssueCode::CompositeWithoutRegions,
                    Some(IssueLocation::State(state.id.clone())),
                    "composite state has no regions",
                ));
            }
        }

        for pending in &transitions {
            for source in &pending.sources {
                if !state_index.contains_key(source) {
                    issues.push(ModelIssue::error(
                        IssueCode::UnknownTransitionSource,
                        Some(IssueLocation::Transition {
                            source: source.clone(),
                            target: pending.target.clone(),
                        }),
                        format!("transition source {source:?} is not a declared state"),
                    ));
                }
            }

            if let Some(target) = &pending.target
                && !state_index.contains_key(target)
                && !pseudo_index.contains_key(target)
            {
                issues.push(ModelIssue::error(
                    IssueCode::UnknownTransitionTarget,
                    pending
                        .sources
                        .first()
                        .cloned()
                        .map(|source| IssueLocation::Transition {
                            source,
                            target: Some(target.clone()),
                        }),
                    format!("transition target {target:?} is not a declared state"),
                ));
            }

            if let Some(target) = &pending.target
                && let Some(index) = pseudo_index.get(target)
                && matches!(&pseudo_entries[*index].def, PseudoStateDef::Join(_))
            {
                issues.push(ModelIssue::error(
                    IssueCode::UnsupportedPseudoTarget,
                    pending
                        .sources
                        .first()
                        .cloned()
                        .map(|source| IssueLocation::Transition {
                            source,
                            target: Some(target.clone()),
                        }),
                    "join is a synchronization point and cannot be a transition target",
                ));
            }

            if pending.kind == TransitionKind::External && pending.target.is_none() {
                issues.push(ModelIssue::error(
                    IssueCode::ExternalTransitionWithoutTarget,
                    pending
                        .sources
                        .first()
                        .cloned()
                        .map(|source| IssueLocation::Transition {
                            source,
                            target: None,
                        }),
                    "external transition has no target; use .internal() for an internal transition",
                ));
            }

            if pending.kind == TransitionKind::Local && pending.target.is_none() {
                issues.push(ModelIssue::error(
                    IssueCode::LocalTransitionWithoutTarget,
                    pending
                        .sources
                        .first()
                        .cloned()
                        .map(|source| IssueLocation::Transition {
                            source,
                            target: None,
                        }),
                    "local transition has no target",
                ));
            }

            if let Some(target) = &pending.target {
                let target_region = if let Some(target_index) = state_index.get(target) {
                    Some(state_entries[*target_index].region.clone())
                } else {
                    pseudo_index
                        .get(target)
                        .map(|index| pseudo_entries[*index].region.clone())
                };

                for source in &pending.sources {
                    if let (Some(source_index), Some(target_region)) =
                        (state_index.get(source), target_region.as_ref())
                    {
                        let source_region = &state_entries[*source_index].region;
                        if !build_regions_overlap(
                            source_region,
                            target_region,
                            &state_entries,
                            &state_index,
                        ) {
                            issues.push(ModelIssue::error(
                                IssueCode::CrossRegionTransition,
                                Some(IssueLocation::Transition {
                                    source: source.clone(),
                                    target: Some(target.clone()),
                                }),
                                "transition crosses sibling regions; use a parent transition or a join/fork",
                            ));
                        }
                    }
                }
            }
        }

        if !issues.is_empty() {
            return Err(BuildError::new(issues));
        }

        let state_behaviors = state_entries
            .iter()
            .map(|state| crate::behavior::StateBehavior {
                entry: state.entry.clone(),
                exit: state.exit.clone(),
                on_error: state.on_error.clone(),
                deferred: state.deferred.clone(),
            })
            .collect();

        let states = state_entries
            .into_iter()
            .map(|state| StateDef::new(state.id, state.parent, state.region, state.depth))
            .collect();

        let region_initial_actions: HashMap<RegionKey<S>, ActionRef<Ctx, S, E>> = region_entries
            .iter()
            .filter_map(|region| {
                region
                    .initial_action
                    .clone()
                    .map(|action| (region.key.clone(), action))
            })
            .collect();

        let regions = region_entries
            .into_iter()
            .map(|region| {
                RegionDef::new(
                    region.key,
                    region.parent,
                    region
                        .initial
                        .expect("validated regions always have an initial state"),
                )
            })
            .collect::<Vec<_>>();

        let mut state_regions: HashMap<S, Vec<RegionKey<S>>> = HashMap::new();
        for region in &regions {
            if let Some(parent) = region.parent() {
                state_regions
                    .entry(parent.clone())
                    .or_default()
                    .push(region.key().clone());
            }
        }

        let mut transition_defs = Vec::new();
        let mut transition_behaviors = Vec::new();
        for pending in transitions {
            let PendingTransition {
                sources,
                key,
                timer,
                target,
                kind,
                guard,
                action,
                on_error,
            } = pending;
            for source in sources {
                transition_defs.push(TransitionDef::new(
                    source,
                    target.clone(),
                    key.clone(),
                    kind,
                    timer,
                ));
                transition_behaviors.push(crate::behavior::TransitionBehavior {
                    guard: guard.clone(),
                    action: action.clone(),
                    on_error: on_error.clone(),
                });
            }
        }

        let joins: Vec<JoinDef<S>> = pseudo_entries
            .iter()
            .filter_map(|pseudo| match &pseudo.def {
                PseudoStateDef::Join(join) => Some(join.clone()),
                _ => None,
            })
            .collect();

        let pseudo_regions: HashMap<S, RegionKey<S>> = pseudo_entries
            .iter()
            .map(|pseudo| (pseudo.state.clone(), pseudo.region.clone()))
            .collect();

        let pseudo_states: HashMap<S, PseudoStateDef<Ctx, S, E>> = pseudo_entries
            .into_iter()
            .map(|pseudo| (pseudo.state, pseudo.def))
            .collect();

        let initial = initial.expect("validated model always has an initial state");
        Ok(CompiledModel::new(
            states,
            state_index,
            regions,
            region_index,
            state_regions,
            pseudo_states,
            pseudo_regions,
            joins,
            region_initial_actions,
            transition_defs,
            state_behaviors,
            transition_behaviors,
            initial,
            model_version,
        ))
    }
}

fn validate_pseudo_target<Ctx, S, E>(
    owner: &S,
    target: &S,
    state_index: &HashMap<S, usize>,
    pseudo_index: &HashMap<S, usize>,
    pseudo_entries: &[PseudoEntry<Ctx, S, E>],
    issues: &mut Vec<ModelIssue<S>>,
) where
    Ctx: 'static,
    S: Clone + Eq + Hash + Debug,
    E: Event,
{
    if state_index.contains_key(target) {
        return;
    }

    match pseudo_index.get(target) {
        None => issues.push(ModelIssue::error(
            IssueCode::UnknownPseudoTarget,
            Some(IssueLocation::State(owner.clone())),
            format!("pseudo target {target:?} is not a declared state"),
        )),
        Some(_) if target == owner => issues.push(ModelIssue::error(
            IssueCode::UnsupportedPseudoTarget,
            Some(IssueLocation::State(owner.clone())),
            "pseudo state cannot target itself",
        )),
        Some(index) => {
            if !matches!(
                &pseudo_entries[*index].def,
                PseudoStateDef::Terminate | PseudoStateDef::Choice(_) | PseudoStateDef::Junction(_)
            ) {
                issues.push(ModelIssue::error(
                    IssueCode::UnsupportedPseudoTarget,
                    Some(IssueLocation::State(owner.clone())),
                    "choice/junction may only chain to another choice/junction or terminate",
                ));
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PseudoMark {
    Visiting,
    Done,
}

fn validate_pseudo_cycles<Ctx, S, E>(
    pseudo_entries: &[PseudoEntry<Ctx, S, E>],
    pseudo_index: &HashMap<S, usize>,
    issues: &mut Vec<ModelIssue<S>>,
) where
    Ctx: 'static,
    S: Clone + Eq + Hash + Debug,
    E: Event,
{
    let mut marks = HashMap::new();
    for entry in pseudo_entries {
        if matches!(
            entry.def,
            PseudoStateDef::Choice(_) | PseudoStateDef::Junction(_)
        ) {
            visit_pseudo_cycle(
                &entry.state,
                pseudo_entries,
                pseudo_index,
                &mut marks,
                issues,
            );
        }
    }
}

fn visit_pseudo_cycle<Ctx, S, E>(
    state: &S,
    pseudo_entries: &[PseudoEntry<Ctx, S, E>],
    pseudo_index: &HashMap<S, usize>,
    marks: &mut HashMap<S, PseudoMark>,
    issues: &mut Vec<ModelIssue<S>>,
) where
    Ctx: 'static,
    S: Clone + Eq + Hash + Debug,
    E: Event,
{
    match marks.get(state) {
        Some(PseudoMark::Done | PseudoMark::Visiting) => return,
        None => {}
    }
    marks.insert(state.clone(), PseudoMark::Visiting);

    if let Some(index) = pseudo_index.get(state)
        && let PseudoStateDef::Choice(def) | PseudoStateDef::Junction(def) =
            &pseudo_entries[*index].def
    {
        for target in def
            .branches
            .iter()
            .map(|branch| &branch.target)
            .chain(def.else_target.iter())
        {
            if target == state || !pseudo_index.contains_key(target) {
                continue;
            }
            match marks.get(target) {
                Some(PseudoMark::Visiting) => {
                    issues.push(ModelIssue::error(
                        IssueCode::PseudoTargetCycle,
                        Some(IssueLocation::State(state.clone())),
                        "choice/junction chain contains a cycle",
                    ));
                }
                Some(PseudoMark::Done) => {}
                None => visit_pseudo_cycle(target, pseudo_entries, pseudo_index, marks, issues),
            }
        }
    }

    marks.insert(state.clone(), PseudoMark::Done);
}

fn build_region_parent<Ctx, S, E>(
    region: &RegionKey<S>,
    states: &[StateEntry<Ctx, S, E>],
    state_index: &HashMap<S, usize>,
) -> Option<RegionKey<S>>
where
    Ctx: 'static,
    S: Clone + Eq + Hash,
    E: Event,
{
    match region {
        RegionKey::Root => None,
        RegionKey::Nested { parent, .. } => state_index
            .get(parent)
            .map(|index| states[*index].region.clone()),
    }
}

fn build_region_is_ancestor<Ctx, S, E>(
    ancestor: &RegionKey<S>,
    descendant: &RegionKey<S>,
    states: &[StateEntry<Ctx, S, E>],
    state_index: &HashMap<S, usize>,
) -> bool
where
    Ctx: 'static,
    S: Clone + Eq + Hash,
    E: Event,
{
    if ancestor == descendant {
        return true;
    }
    let mut current = build_region_parent(descendant, states, state_index);
    while let Some(region) = current {
        if &region == ancestor {
            return true;
        }
        current = build_region_parent(&region, states, state_index);
    }
    false
}

fn build_regions_overlap<Ctx, S, E>(
    left: &RegionKey<S>,
    right: &RegionKey<S>,
    states: &[StateEntry<Ctx, S, E>],
    state_index: &HashMap<S, usize>,
) -> bool
where
    Ctx: 'static,
    S: Clone + Eq + Hash,
    E: Event,
{
    build_region_is_ancestor(left, right, states, state_index)
        || build_region_is_ancestor(right, left, states, state_index)
}

fn build_lca<Ctx, S, E>(
    left: &S,
    right: &S,
    states: &[StateEntry<Ctx, S, E>],
    state_index: &HashMap<S, usize>,
) -> Option<S>
where
    Ctx: 'static,
    S: Clone + Eq + Hash,
    E: Event,
{
    let mut left_ancestors = Vec::new();
    let mut current = Some(left.clone());
    while let Some(state) = current {
        left_ancestors.push(state.clone());
        current = state_index
            .get(&state)
            .and_then(|index| states[*index].parent.clone());
    }

    let mut current = Some(right.clone());
    while let Some(state) = current {
        if left_ancestors.contains(&state) {
            return Some(state);
        }
        current = state_index
            .get(&state)
            .and_then(|index| states[*index].parent.clone());
    }
    None
}

fn build_common_lca<Ctx, S, E>(
    targets: &[S],
    states: &[StateEntry<Ctx, S, E>],
    state_index: &HashMap<S, usize>,
) -> Option<S>
where
    Ctx: 'static,
    S: Clone + Eq + Hash,
    E: Event,
{
    let mut iter = targets.iter();
    let mut common = iter.next()?.clone();
    for target in iter {
        common = build_lca(&common, target, states, state_index)?;
    }
    Some(common)
}

fn build_direct_region_under<Ctx, S, E>(
    ancestor: &S,
    target: &S,
    states: &[StateEntry<Ctx, S, E>],
    state_index: &HashMap<S, usize>,
) -> Option<RegionKey<S>>
where
    Ctx: 'static,
    S: Clone + Eq + Hash,
    E: Event,
{
    let mut current = target.clone();
    loop {
        let index = *state_index.get(&current)?;
        let parent = states[index].parent.clone()?;
        if &parent == ancestor {
            return Some(states[index].region.clone());
        }
        current = parent;
    }
}

/// Builder for an immutable [`CompiledModel`].
pub struct MachineBuilder<Ctx: 'static, S, E: Event> {
    build: BuildState<Ctx, S, E>,
}

impl<Ctx, S, E> MachineBuilder<Ctx, S, E>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    pub(crate) fn new() -> Self {
        Self {
            build: BuildState::new(),
        }
    }

    /// Sets a user model version included in the model fingerprint.
    pub fn model_version(mut self, version: impl Into<String>) -> Self {
        self.build.model_version = Some(version.into());
        self
    }

    /// Sets the initial state of the root region.
    pub fn initial(mut self, state: S) -> Self {
        self.build.set_initial(state);
        self
    }

    /// Sets the root region's initial action.
    pub fn initial_action<F>(mut self, action: F) -> Self
    where
        F: Fn(&mut Ctx, &mut ActionCtx<S, E>) -> Result<(), ActionError> + Send + Sync + 'static,
    {
        self.build.regions[0].initial_action = Some(Arc::new(action));
        self
    }

    /// Configures one non-composite state in the root region.
    pub fn state<F>(mut self, state: S, configure: F) -> Self
    where
        F: FnOnce(&mut StateConfig<Ctx, S, E>),
    {
        self.build
            .configure_state(state, RegionKey::Root, None, configure);
        self
    }

    /// Configures a composite state in the root region.
    pub fn composite<F>(mut self, state: S, configure: F) -> Self
    where
        F: FnOnce(&mut CompositeConfig<Ctx, S, E>),
    {
        self.build
            .configure_composite(state, RegionKey::Root, None, configure);
        self
    }

    /// Adds transitions with multiple source states.
    pub fn states<I, F>(mut self, sources: I, configure: F) -> Self
    where
        I: IntoIterator<Item = S>,
        F: FnOnce(&mut MultiSourceConfig<Ctx, S, E>),
    {
        let mut config = MultiSourceConfig::new(sources.into_iter().collect());
        configure(&mut config);
        self.build.transitions.extend(config.into_transitions());
        self
    }

    /// Declares a choice pseudostate in the root region.
    pub fn choice<F>(mut self, state: S, configure: F) -> Self
    where
        F: FnOnce(&mut ChoiceConfig<Ctx, S, E>),
    {
        let mut config = ChoiceConfig::new();
        configure(&mut config);
        self.build.register_pseudo(
            state,
            RegionKey::Root,
            PseudoStateDef::Choice(config.into_def()),
        );
        self
    }

    /// Declares a junction pseudostate in the root region.
    pub fn junction<F>(mut self, state: S, configure: F) -> Self
    where
        F: FnOnce(&mut ChoiceConfig<Ctx, S, E>),
    {
        let mut config = ChoiceConfig::new();
        configure(&mut config);
        self.build.register_pseudo(
            state,
            RegionKey::Root,
            PseudoStateDef::Junction(config.into_def()),
        );
        self
    }

    /// Declares a terminate pseudostate in the root region.
    pub fn terminate(mut self, state: S) -> Self {
        self.build
            .register_pseudo(state, RegionKey::Root, PseudoStateDef::Terminate);
        self
    }

    /// Declares a fork pseudostate in the root region.
    pub fn fork<F>(mut self, state: S, configure: F) -> Self
    where
        F: FnOnce(&mut ForkConfig<S>),
    {
        let mut config = ForkConfig::new();
        configure(&mut config);
        self.build.register_pseudo(
            state,
            RegionKey::Root,
            PseudoStateDef::Fork(config.into_def()),
        );
        self
    }

    /// Declares an automatic join pseudostate in the root region.
    pub fn join<F>(mut self, state: S, configure: F) -> Self
    where
        F: FnOnce(&mut JoinConfig<S>),
    {
        let mut config = JoinConfig::new();
        configure(&mut config);
        self.build.register_join(state, RegionKey::Root, config);
        self
    }

    /// Validates the model and compiles it.
    pub fn build(self) -> Result<CompiledModel<Ctx, S, E>, BuildError<S>> {
        self.build.build()
    }
}

pub(crate) struct StateConfigParts<Ctx: 'static, S, E: Event> {
    entry: Option<ActionRef<Ctx, S, E>>,
    exit: Option<ActionRef<Ctx, S, E>>,
    on_error: Option<ActionRef<Ctx, S, E>>,
    deferred: Vec<E::Key>,
    transitions: Vec<PendingTransition<Ctx, S, E>>,
}

/// Configuration scope for a choice or junction pseudostate.
pub struct ChoiceConfig<Ctx: 'static, S, E: Event> {
    branches: Vec<ChoiceBranch<Ctx, S, E>>,
    else_target: Option<S>,
}

impl<Ctx, S, E> ChoiceConfig<Ctx, S, E>
where
    E: Event,
{
    pub(crate) fn new() -> Self {
        Self {
            branches: Vec::new(),
            else_target: None,
        }
    }

    /// Adds a guarded branch. Branches are evaluated in declaration order.
    pub fn branch<F>(&mut self, guard: F, target: S) -> &mut Self
    where
        F: Fn(&Ctx, &GuardCtx<S, E>) -> bool + Send + Sync + 'static,
    {
        self.branches.push(ChoiceBranch {
            guard: Arc::new(guard),
            target,
        });
        self
    }

    /// Sets the fallback target.
    pub fn else_(&mut self, target: S) -> &mut Self {
        self.else_target = Some(target);
        self
    }

    pub(crate) fn into_def(self) -> ChoiceDef<Ctx, S, E> {
        ChoiceDef {
            branches: self.branches,
            else_target: self.else_target,
        }
    }
}

/// Configuration scope for a fork pseudostate.
pub struct ForkConfig<S> {
    targets: Vec<S>,
}

impl<S> ForkConfig<S> {
    pub(crate) fn new() -> Self {
        Self {
            targets: Vec::new(),
        }
    }

    /// Adds one fork target. Forks require at least two targets.
    pub fn to(&mut self, target: S) -> &mut Self {
        self.targets.push(target);
        self
    }

    pub(crate) fn into_def(self) -> ForkDef<S> {
        ForkDef {
            targets: self.targets,
        }
    }
}

/// Configuration scope for a join pseudostate.
pub struct JoinConfig<S> {
    sources: Vec<S>,
    target: Option<S>,
}

impl<S> JoinConfig<S> {
    pub(crate) fn new() -> Self {
        Self {
            sources: Vec::new(),
            target: None,
        }
    }

    /// Sets the states that must all be active before the join fires.
    pub fn sources<I>(&mut self, sources: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
    {
        self.sources = sources.into_iter().collect();
        self
    }

    /// Sets the join target.
    pub fn to(&mut self, target: S) -> &mut Self {
        self.target = Some(target);
        self
    }

    pub(crate) fn into_parts(self) -> (Vec<S>, Option<S>) {
        (self.sources, self.target)
    }
}

/// Configuration scope for a single state.
pub struct StateConfig<Ctx: 'static, S, E: Event> {
    source: S,
    entry: Option<ActionRef<Ctx, S, E>>,
    exit: Option<ActionRef<Ctx, S, E>>,
    on_error: Option<ActionRef<Ctx, S, E>>,
    deferred: Vec<E::Key>,
    transitions: Vec<PendingTransition<Ctx, S, E>>,
}

impl<Ctx, S, E> StateConfig<Ctx, S, E>
where
    S: Clone,
    E: Event,
{
    pub(crate) fn new(source: S) -> Self {
        Self {
            source,
            entry: None,
            exit: None,
            on_error: None,
            deferred: Vec::new(),
            transitions: Vec::new(),
        }
    }

    /// Sets the state entry action.
    pub fn entry<F>(&mut self, action: F) -> &mut Self
    where
        F: Fn(&mut Ctx, &mut ActionCtx<S, E>) -> Result<(), ActionError> + Send + Sync + 'static,
    {
        self.entry = Some(Arc::new(action));
        self
    }

    /// Sets the state exit action.
    pub fn exit<F>(&mut self, action: F) -> &mut Self
    where
        F: Fn(&mut Ctx, &mut ActionCtx<S, E>) -> Result<(), ActionError> + Send + Sync + 'static,
    {
        self.exit = Some(Arc::new(action));
        self
    }

    /// Sets the state-level error handler for entry/exit action failures.
    ///
    /// It runs before the transition-level `on_error` and does not consume the
    /// failure: the transition is still reported as failed.
    pub fn on_error<F>(&mut self, action: F) -> &mut Self
    where
        F: Fn(&mut Ctx, &mut ActionCtx<S, E>) -> Result<(), ActionError> + Send + Sync + 'static,
    {
        self.on_error = Some(Arc::new(action));
        self
    }

    /// Defers an event while this state is active.
    pub fn defer(&mut self, key: E::Key) -> &mut Self {
        if !self.deferred.contains(&key) {
            self.deferred.push(key);
        }
        self
    }

    /// Starts an outgoing transition for this state.
    pub fn on(&mut self, key: E::Key) -> TransitionBuilder<'_, Ctx, S, E> {
        TransitionBuilder::new(vec![self.source.clone()], key, &mut self.transitions)
    }

    /// Starts a one-shot timer transition for this state.
    pub fn after(&mut self, duration: Duration) -> TransitionBuilder<'_, Ctx, S, E> {
        TransitionBuilder::new_timer(
            vec![self.source.clone()],
            TimerSpec::after(duration),
            &mut self.transitions,
        )
    }

    /// Starts a periodic timer transition for this state.
    pub fn every(&mut self, duration: Duration) -> TransitionBuilder<'_, Ctx, S, E> {
        TransitionBuilder::new_timer(
            vec![self.source.clone()],
            TimerSpec::every(duration),
            &mut self.transitions,
        )
    }

    pub(crate) fn into_parts(self) -> StateConfigParts<Ctx, S, E> {
        StateConfigParts {
            entry: self.entry,
            exit: self.exit,
            on_error: self.on_error,
            deferred: self.deferred,
            transitions: self.transitions,
        }
    }
}

/// Configuration scope for a composite state.
pub struct CompositeConfig<'a, Ctx: 'static, S, E: Event> {
    state: S,
    state_config: StateConfig<Ctx, S, E>,
    build: &'a mut BuildState<Ctx, S, E>,
}

impl<'a, Ctx, S, E> CompositeConfig<'a, Ctx, S, E>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    /// Sets the composite state entry action.
    pub fn entry<F>(&mut self, action: F) -> &mut Self
    where
        F: Fn(&mut Ctx, &mut ActionCtx<S, E>) -> Result<(), ActionError> + Send + Sync + 'static,
    {
        self.state_config.entry(action);
        self
    }

    /// Sets the composite state exit action.
    pub fn exit<F>(&mut self, action: F) -> &mut Self
    where
        F: Fn(&mut Ctx, &mut ActionCtx<S, E>) -> Result<(), ActionError> + Send + Sync + 'static,
    {
        self.state_config.exit(action);
        self
    }

    /// Sets the state-level error handler for entry/exit action failures.
    pub fn on_error<F>(&mut self, action: F) -> &mut Self
    where
        F: Fn(&mut Ctx, &mut ActionCtx<S, E>) -> Result<(), ActionError> + Send + Sync + 'static,
    {
        self.state_config.on_error(action);
        self
    }

    /// Defers an event while this composite state is active.
    pub fn defer(&mut self, key: E::Key) -> &mut Self {
        self.state_config.defer(key);
        self
    }

    /// Starts an outgoing transition for this composite state.
    pub fn on(&mut self, key: E::Key) -> TransitionBuilder<'_, Ctx, S, E> {
        self.state_config.on(key)
    }

    /// Starts a one-shot timer transition for this composite state.
    pub fn after(&mut self, duration: Duration) -> TransitionBuilder<'_, Ctx, S, E> {
        self.state_config.after(duration)
    }

    /// Starts a periodic timer transition for this composite state.
    pub fn every(&mut self, duration: Duration) -> TransitionBuilder<'_, Ctx, S, E> {
        self.state_config.every(duration)
    }

    /// Declares an orthogonal region inside this composite state.
    pub fn region<F>(&mut self, name: &str, configure: F) -> &mut Self
    where
        F: FnOnce(&mut RegionConfig<Ctx, S, E>),
    {
        let key = RegionKey::Nested {
            parent: self.state.clone(),
            id: RegionId::new(name),
        };
        self.build
            .register_region(key.clone(), Some(self.state.clone()));
        let mut region = RegionConfig {
            build: &mut *self.build,
            key,
            parent: Some(self.state.clone()),
        };
        configure(&mut region);
        self
    }
}

/// Configuration scope for a region.
pub struct RegionConfig<'a, Ctx: 'static, S, E: Event> {
    build: &'a mut BuildState<Ctx, S, E>,
    key: RegionKey<S>,
    parent: Option<S>,
}

impl<Ctx, S, E> RegionConfig<'_, Ctx, S, E>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    /// Sets the region's initial state.
    pub fn initial(&mut self, state: S) {
        self.build.set_region_initial(&self.key, state);
    }

    /// Sets the region's initial action.
    pub fn initial_action<F>(&mut self, action: F)
    where
        F: Fn(&mut Ctx, &mut ActionCtx<S, E>) -> Result<(), ActionError> + Send + Sync + 'static,
    {
        let index = self.build.region_index[&self.key];
        self.build.regions[index].initial_action = Some(Arc::new(action));
    }

    /// Configures a non-composite state in this region.
    pub fn state<F>(&mut self, state: S, configure: F)
    where
        F: FnOnce(&mut StateConfig<Ctx, S, E>),
    {
        self.build
            .configure_state(state, self.key.clone(), self.parent.clone(), configure);
    }

    /// Configures a composite state in this region.
    pub fn composite<F>(&mut self, state: S, configure: F)
    where
        F: FnOnce(&mut CompositeConfig<Ctx, S, E>),
    {
        self.build
            .configure_composite(state, self.key.clone(), self.parent.clone(), configure);
    }

    /// Declares a choice pseudostate in this region.
    pub fn choice<F>(&mut self, state: S, configure: F)
    where
        F: FnOnce(&mut ChoiceConfig<Ctx, S, E>),
    {
        let mut config = ChoiceConfig::new();
        configure(&mut config);
        self.build.register_pseudo(
            state,
            self.key.clone(),
            PseudoStateDef::Choice(config.into_def()),
        );
    }

    /// Declares a junction pseudostate in this region.
    pub fn junction<F>(&mut self, state: S, configure: F)
    where
        F: FnOnce(&mut ChoiceConfig<Ctx, S, E>),
    {
        let mut config = ChoiceConfig::new();
        configure(&mut config);
        self.build.register_pseudo(
            state,
            self.key.clone(),
            PseudoStateDef::Junction(config.into_def()),
        );
    }

    /// Declares a terminate pseudostate in this region.
    pub fn terminate(&mut self, state: S) {
        self.build
            .register_pseudo(state, self.key.clone(), PseudoStateDef::Terminate);
    }

    /// Declares a fork pseudostate in this region.
    pub fn fork<F>(&mut self, state: S, configure: F)
    where
        F: FnOnce(&mut ForkConfig<S>),
    {
        let mut config = ForkConfig::new();
        configure(&mut config);
        self.build.register_pseudo(
            state,
            self.key.clone(),
            PseudoStateDef::Fork(config.into_def()),
        );
    }

    /// Declares an automatic join pseudostate in this region.
    pub fn join<F>(&mut self, state: S, configure: F)
    where
        F: FnOnce(&mut JoinConfig<S>),
    {
        let mut config = JoinConfig::new();
        configure(&mut config);
        self.build.register_join(state, self.key.clone(), config);
    }

    /// Declares a history pseudostate in this region.
    pub fn history(&mut self, state: S, kind: HistoryKind, default: S) {
        self.build.register_pseudo(
            state,
            self.key.clone(),
            PseudoStateDef::History(HistoryDef {
                kind,
                default,
                region: self.key.clone(),
            }),
        );
    }
}

/// Configuration scope for a multi-source transition.
pub struct MultiSourceConfig<Ctx: 'static, S, E: Event> {
    sources: Vec<S>,
    transitions: Vec<PendingTransition<Ctx, S, E>>,
}

impl<Ctx, S, E> MultiSourceConfig<Ctx, S, E>
where
    S: Clone,
    E: Event,
{
    pub(crate) fn new(sources: Vec<S>) -> Self {
        Self {
            sources,
            transitions: Vec::new(),
        }
    }

    /// Starts a transition for every configured source state.
    pub fn on(&mut self, key: E::Key) -> TransitionBuilder<'_, Ctx, S, E> {
        TransitionBuilder::new(self.sources.clone(), key, &mut self.transitions)
    }

    /// Starts a one-shot timer transition for every configured source state.
    pub fn after(&mut self, duration: Duration) -> TransitionBuilder<'_, Ctx, S, E> {
        TransitionBuilder::new_timer(
            self.sources.clone(),
            TimerSpec::after(duration),
            &mut self.transitions,
        )
    }

    /// Starts a periodic timer transition for every configured source state.
    pub fn every(&mut self, duration: Duration) -> TransitionBuilder<'_, Ctx, S, E> {
        TransitionBuilder::new_timer(
            self.sources.clone(),
            TimerSpec::every(duration),
            &mut self.transitions,
        )
    }

    pub(crate) fn into_transitions(self) -> Vec<PendingTransition<Ctx, S, E>> {
        self.transitions
    }
}

/// Builder for one transition.
///
/// The transition is recorded when this value is dropped.
pub struct TransitionBuilder<'a, Ctx: 'static, S, E: Event> {
    sources: Vec<S>,
    key: Option<E::Key>,
    timer: Option<TimerSpec>,
    target: Option<S>,
    kind: TransitionKind,
    guard: Option<GuardRef<Ctx, S, E>>,
    action: Option<ActionRef<Ctx, S, E>>,
    on_error: Option<ActionRef<Ctx, S, E>>,
    out: &'a mut Vec<PendingTransition<Ctx, S, E>>,
}

impl<'a, Ctx, S, E> TransitionBuilder<'a, Ctx, S, E>
where
    E: Event,
{
    pub(crate) fn new(
        sources: Vec<S>,
        key: E::Key,
        out: &'a mut Vec<PendingTransition<Ctx, S, E>>,
    ) -> Self {
        Self {
            sources,
            key: Some(key),
            timer: None,
            target: None,
            kind: TransitionKind::External,
            guard: None,
            action: None,
            on_error: None,
            out,
        }
    }

    pub(crate) fn new_timer(
        sources: Vec<S>,
        timer: TimerSpec,
        out: &'a mut Vec<PendingTransition<Ctx, S, E>>,
    ) -> Self {
        Self {
            sources,
            key: None,
            timer: Some(timer),
            target: None,
            kind: TransitionKind::External,
            guard: None,
            action: None,
            on_error: None,
            out,
        }
    }

    /// Sets the target state and marks the transition as external.
    pub fn to(&mut self, target: S) -> &mut Self {
        self.target = Some(target);
        self.kind = TransitionKind::External;
        self
    }

    /// Makes this a one-shot timer transition.
    pub fn after(&mut self, duration: Duration) -> &mut Self {
        self.key = None;
        self.timer = Some(TimerSpec::after(duration));
        self
    }

    /// Makes this a periodic timer transition.
    pub fn every(&mut self, duration: Duration) -> &mut Self {
        self.key = None;
        self.timer = Some(TimerSpec::every(duration));
        self
    }

    /// Marks the transition as internal.
    pub fn internal(&mut self) -> &mut Self {
        self.target = None;
        self.kind = TransitionKind::Internal;
        self
    }

    /// Marks the transition as local.
    pub fn local(&mut self) -> &mut Self {
        self.kind = TransitionKind::Local;
        self
    }

    /// Adds a guard evaluated before the transition is selected.
    pub fn guard<F>(&mut self, guard: F) -> &mut Self
    where
        F: Fn(&Ctx, &GuardCtx<S, E>) -> bool + Send + Sync + 'static,
    {
        self.guard = Some(Arc::new(guard));
        self
    }

    /// Adds the transition action.
    pub fn action<F>(&mut self, action: F) -> &mut Self
    where
        F: Fn(&mut Ctx, &mut ActionCtx<S, E>) -> Result<(), ActionError> + Send + Sync + 'static,
    {
        self.action = Some(Arc::new(action));
        self
    }

    /// Adds an error action, called when an action in this transition fails.
    pub fn on_error<F>(&mut self, on_error: F) -> &mut Self
    where
        F: Fn(&mut Ctx, &mut ActionCtx<S, E>) -> Result<(), ActionError> + Send + Sync + 'static,
    {
        self.on_error = Some(Arc::new(on_error));
        self
    }
}

impl<Ctx: 'static, S, E: Event> Drop for TransitionBuilder<'_, Ctx, S, E> {
    fn drop(&mut self) {
        let key = self.key.take();
        let timer = self.timer.take();
        if key.is_some() || timer.is_some() {
            self.out.push(PendingTransition {
                sources: core::mem::take(&mut self.sources),
                key,
                timer,
                target: self.target.take(),
                kind: self.kind,
                guard: self.guard.take(),
                action: self.action.take(),
                on_error: self.on_error.take(),
            });
        }
    }
}
