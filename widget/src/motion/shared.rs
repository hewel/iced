use super::{Frame, Projection, State};
use crate::core::renderer::{Group, Snapshot};
use crate::core::widget::{Id, Tree, tree};
use crate::core::{Point, Renderer};

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

type Origins = HashMap<Id, Option<(u64, Option<Box<Projection>>)>>;

struct Paint {
    id: Id,
    snapshot: Snapshot,
    position: Point,
    opacity: f32,
}

type Paints = Rc<RefCell<Vec<Paint>>>;

pub(super) struct Participant {
    paints: Paints,
    pub paired: bool,
}

impl Participant {
    pub fn save(&self, id: &Id, snapshot: &Snapshot, position: Point, opacity: f32) {
        self.paints.borrow_mut().push(Paint {
            id: id.clone(),
            snapshot: snapshot.clone(),
            position,
            opacity,
        });
    }
}

// A future replacement can match any subset of the current IDs. Keep these
// paints separate until reconciliation tells us which ones must fade out.
#[derive(Default)]
pub(super) struct Slot {
    live: Paints,
    retired: Vec<Paint>,
    pairs: Option<Rc<HashSet<Id>>>,
}

impl Slot {
    pub fn begin(&self, renderer: &mut impl Renderer, frame: &Frame) {
        self.live.borrow_mut().clear();
        for paint in &self.retired {
            renderer.group(Group::Paint {
                snapshot: paint.snapshot.clone(),
                position: paint.position
                    + (frame.bounds.position() - Point::ORIGIN)
                    + frame.outgoing,
                opacity: paint.opacity * frame.old_alpha,
            });
        }
    }

    pub fn finish(&self, renderer: &mut impl Renderer, frame: &Frame, opacity: f32) {
        for paint in self.live.borrow_mut().iter_mut() {
            if !self.paired(&paint.id) {
                paint.opacity *= frame.alpha;
            }
            renderer.group(Group::Paint {
                snapshot: paint.snapshot.clone(),
                position: paint.position,
                opacity: opacity * paint.opacity,
            });
            paint.position = Point::ORIGIN + (paint.position - frame.bounds.position());
        }
    }

    pub fn settle(&mut self) {
        self.retired.clear();
        self.pairs = None;
    }

    fn paired(&self, id: &Id) -> bool {
        self.pairs.as_ref().is_some_and(|pairs| pairs.contains(id))
    }

    pub fn retire(&mut self) {
        self.pairs = None;
        self.retired = self.live.take();
    }
}

// Only explicit groups pay for matching. Inspect the actual reconciled tree
// before and after replacement, stopping at nested groups in both passes.
fn visit(tree: &Tree, f: &mut impl FnMut(&Id, &State)) {
    if tree.tag == tree::Tag::of::<State>() {
        let state = tree.state.downcast_ref::<State>();
        if state.group {
            return;
        }
        if let Some(id) = &state.id {
            f(id, state);
        }
    }
    for child in &tree.children {
        visit(child, f);
    }
}

pub(super) fn origins(tree: &Tree) -> Origins {
    let mut previous = Origins::new();
    visit(tree, &mut |id, state| {
        let _ = previous
            .entry(id.clone())
            .and_modify(|slot| *slot = None)
            .or_insert_with(|| Some((state.identity, state.projection.clone())));
    });
    previous
}

pub(super) fn connect(tree: &mut Tree, mut previous: Origins) {
    let mut unique = HashMap::new();
    visit(tree, &mut |id, state| {
        let _ = unique
            .entry(id.clone())
            .and_modify(|slot| *slot = None)
            .or_insert(Some(state.identity));
    });
    let pairs = Rc::new(
        unique
            .iter()
            .filter_map(|(id, identity)| {
                let (key, _) = previous.get(id)?.as_ref()?;
                (Some(*key) == *identity).then(|| id.clone())
            })
            .collect(),
    );
    link(tree, &mut previous, &unique, &pairs, None);
}

fn link<'a>(
    tree: &'a mut Tree,
    previous: &mut Origins,
    unique: &HashMap<Id, Option<u64>>,
    pairs: &Rc<HashSet<Id>>,
    mut owner: Option<&'a Slot>,
) {
    if tree.tag == tree::Tag::of::<State>() {
        let state = tree.state.downcast_mut::<State>();
        if state.group {
            return;
        }
        if let Some(id) = &state.id
            && unique[id].is_some()
        {
            if pairs.contains(id)
                && let Some(Some((_, origin))) = previous.remove(id)
            {
                state.projection = origin;
            }
            state.shared = owner.map(|slot| Participant {
                paints: slot.live.clone(),
                paired: slot.paired(id),
            });
        }
        if state.key.is_some() {
            let slot = state.slot.get_or_insert_with(Box::default);
            if state.outgoing.is_some() && slot.pairs.is_none() {
                slot.pairs = Some(pairs.clone());
                slot.retired.retain(|paint| !pairs.contains(&paint.id));
            }
            owner = Some(slot);
        }
    }
    for child in &mut tree.children {
        link(child, previous, unique, pairs, owner);
    }
}
