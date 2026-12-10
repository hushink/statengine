use crate::compat::*;
use smallvec::SmallVec;

/// The active state configuration of a machine.
///
/// `regions` maps every active region to its directly active child state.
/// `active` additionally contains composite ancestors, so `is_active` answers
/// the UML "is this state active?" question without walking the tree.
///
/// Both collections use inline storage so cloning a small configuration (the
/// common case) does not allocate.
#[derive(Debug, Clone)]
pub struct Configuration<S> {
    regions: SmallVec<[(RegionKey<S>, S); 8]>,
    active: SmallVec<[S; 8]>,
}

#[cfg(feature = "serde")]
impl<S> serde::Serialize for Configuration<S>
where
    S: serde::Serialize + Eq + core::hash::Hash,
{
    fn serialize<Ser>(&self, serializer: Ser) -> Result<Ser::Ok, Ser::Error>
    where
        Ser: serde::Serializer,
    {
        use serde::ser::SerializeStruct;

        let regions: HashMap<&RegionKey<S>, &S> = self
            .regions
            .iter()
            .map(|(region, state)| (region, state))
            .collect();
        let mut structure = serializer.serialize_struct("Configuration", 2)?;
        structure.serialize_field("regions", &regions)?;
        structure.serialize_field("active", self.active.as_slice())?;
        structure.end()
    }
}

#[cfg(feature = "serde")]
impl<'de, S> serde::Deserialize<'de> for Configuration<S>
where
    S: serde::Deserialize<'de> + Eq + core::hash::Hash,
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(serde::Deserialize)]
        #[serde(bound(deserialize = "S: serde::Deserialize<'de> + Eq + core::hash::Hash"))]
        struct Repr<S> {
            regions: HashMap<RegionKey<S>, S>,
            active: Vec<S>,
        }

        let repr = Repr::deserialize(deserializer)?;
        Ok(Self {
            regions: repr.regions.into_iter().collect(),
            active: repr.active.into_iter().collect(),
        })
    }
}

impl<S> Configuration<S>
where
    S: Clone + Eq + core::hash::Hash,
{
    pub(crate) fn empty() -> Self {
        Self {
            regions: SmallVec::new(),
            active: SmallVec::new(),
        }
    }

    pub(crate) fn activate(&mut self, region: RegionKey<S>, state: S) {
        if !self.active.iter().any(|active| active == &state) {
            self.active.push(state.clone());
        }
        match self
            .regions
            .iter_mut()
            .find(|(active_region, _)| active_region == &region)
        {
            Some((_, active_state)) => *active_state = state,
            None => self.regions.push((region, state)),
        }
    }

    pub(crate) fn deactivate(&mut self, region: &RegionKey<S>, state: &S) {
        if let Some(index) = self
            .regions
            .iter()
            .position(|(active_region, _)| active_region == region)
        {
            self.regions.remove(index);
        }
        self.active.retain(|active| active != state);
    }

    pub fn current_state(&self) -> Option<&S> {
        self.regions
            .iter()
            .find(|(region, _)| matches!(region, RegionKey::Root))
            .map(|(_, state)| state)
    }

    pub fn active_in(&self, region: &RegionKey<S>) -> Option<&S> {
        self.regions
            .iter()
            .find(|(active_region, _)| active_region == region)
            .map(|(_, state)| state)
    }

    pub fn is_active(&self, state: &S) -> bool {
        self.active.iter().any(|active| active == state)
    }

    pub fn active_states(&self) -> impl Iterator<Item = &S> {
        self.active.iter()
    }

    pub fn regions(&self) -> impl Iterator<Item = (&RegionKey<S>, &S)> {
        self.regions.iter().map(|(region, state)| (region, state))
    }
}

/// Stable identifier of an orthogonal region.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RegionId(Arc<str>);

impl RegionId {
    pub fn new(name: impl Into<Arc<str>>) -> Self {
        Self(name.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Identifies a region without losing the typed parent state.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RegionKey<S> {
    Root,
    Nested { parent: S, id: RegionId },
}

/// Stable identifier of a transition in declaration order.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TransitionId(usize);

impl TransitionId {
    pub(crate) fn new(index: usize) -> Self {
        Self(index)
    }

    pub fn get(&self) -> usize {
        self.0
    }
}
