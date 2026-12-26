//! The statements that one device knows.
use crate::{
    keys::{Key, Secret},
    roster::Roster,
    statement::{Id, Invalid, Kind, Place, Statement},
};
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Refused {
    #[error(transparent)]
    Invalid(#[from] Invalid),
    #[error("the statement belongs to a different mesh")]
    OtherMesh,
    /// The statement can be correct later. A later sync sends it again.
    #[error("the signer is not known")]
    UnknownSigner,
}

/// A set of statements that only grows.
#[derive(Clone, Debug)]
pub struct Store {
    genesis: Statement,
    all: BTreeMap<Id, Statement>,
    /// Control devices and invites that a statement names. Other keys cannot fill the disk.
    signers: HashSet<Key>,
    invites: HashSet<Key>,
    roster: Roster,
}

impl Store {
    pub fn new(genesis: Statement) -> Result<Store, Refused> {
        if !matches!(genesis.kind, Kind::Genesis { .. })
            || genesis.mesh != Id::ZERO
            || genesis.seq != 0
        {
            return Err(Refused::OtherMesh);
        }
        let all = BTreeMap::from([(genesis.id, genesis.clone())]);
        let roster = Roster::evaluate(&genesis, &all);
        let signers = HashSet::from([genesis.signer]);
        Ok(Store {
            genesis,
            all,
            signers,
            invites: HashSet::new(),
            roster,
        })
    }

    #[allow(
        clippy::misnamed_getters,
        reason = "the mesh ID is the hash of the genesis"
    )]
    pub fn mesh(&self) -> Id {
        self.genesis.id
    }

    pub fn genesis(&self) -> &Statement {
        &self.genesis
    }

    pub fn roster(&self) -> &Roster {
        &self.roster
    }

    pub fn statements(&self) -> impl Iterator<Item = &Statement> {
        self.all.values()
    }

    pub fn get(&self, id: &Id) -> Option<&Statement> {
        self.all.get(id)
    }

    /// Adds statements in any order, and returns the new ones and the refused ones.
    /// The caller must write the new ones to the disk.
    pub fn insert(
        &mut self,
        list: impl IntoIterator<Item = Statement>,
    ) -> (Vec<Id>, Vec<(Id, Refused)>) {
        let mut wait: Vec<Statement> = list.into_iter().collect();
        let mut added = Vec::new();
        let mut refused = Vec::new();
        loop {
            let mut later = Vec::new();
            let before = added.len();
            for s in wait {
                if self.all.contains_key(&s.id) {
                    continue;
                }
                match self.check(&s) {
                    Ok(()) => {
                        match &s.kind {
                            Kind::ControllerAdd { key, .. } => _ = self.signers.insert(*key),
                            Kind::InviteOpen { key, .. } => _ = self.invites.insert(*key),
                            _ => {}
                        }
                        added.push(s.id);
                        self.all.insert(s.id, s);
                    }
                    Err(Refused::UnknownSigner) => later.push(s),
                    Err(e) => refused.push((s.id, e)),
                }
            }
            wait = later;
            if added.len() == before || wait.is_empty() {
                break;
            }
        }
        refused.extend(wait.into_iter().map(|s| (s.id, Refused::UnknownSigner)));
        if !added.is_empty() {
            self.roster = Roster::evaluate(&self.genesis, &self.all);
        }
        (added, refused)
    }

    fn check(&self, s: &Statement) -> Result<(), Refused> {
        if s.mesh != self.genesis.id {
            return Err(Refused::OtherMesh);
        }
        let known = match &s.kind {
            Kind::MachineJoin { invite, .. } => self.invites.contains(invite),
            _ => self.signers.contains(&s.signer),
        };
        if known {
            Ok(())
        } else {
            Err(Refused::UnknownSigner)
        }
    }

    /// The last statement of a signer. If its chain has two ends, this is the longer one.
    pub fn last_of(&self, signer: &Key) -> Option<&Statement> {
        self.all
            .values()
            .filter(|s| s.signer == *signer)
            .max_by_key(|s| (s.seq, s.id))
    }

    /// The statements of `signer` that are not in the chain that ends with `last`.
    ///
    /// A control device that the owner restored from an old backup can sign a second statement
    /// with a number that it used before. Then its chain has two ends. Both have an effect, but
    /// a removal of the device can name only one.
    pub fn outside(&self, signer: &Key, last: Option<Id>) -> Vec<&Statement> {
        let mut chain = HashSet::new();
        let mut at = last.and_then(|id| self.all.get(&id));
        while let Some(s) = at {
            chain.insert(s.id);
            at = self.all.get(&s.prev).filter(|_| s.seq > 0);
        }
        let mut out: Vec<_> = self
            .all
            .values()
            .filter(|s| s.signer == *signer && !chain.contains(&s.id))
            .collect();
        out.sort_by_key(|s| (s.seq, s.id));
        out
    }

    /// What a different device must sign before it removes `signer` with the last good statement
    /// `last`. Without it, a removed machine could come back. The second list has the statements
    /// that lose their effect. They give rights or set values, so a person must decide on them.
    ///
    /// The signer of the new statements can have more rights than `signer`. So both lists are
    /// empty if `signer` has no right to manage: its statements had no effect before.
    pub fn rescue(&self, signer: &Key, last: Option<Id>) -> (Vec<Kind>, Vec<&Statement>) {
        let (mut again, mut lost) = (Vec::new(), Vec::new());
        if !self.roster.caps(signer).has(crate::Caps::MANAGE) {
            return (again, lost);
        }
        for s in self.outside(signer, last) {
            match &s.kind {
                // Only if it has an effect now. A thief can also name the root key here.
                Kind::ControllerRemove { key, .. } => {
                    let gone = self.roster.controllers.get(key).is_some_and(|c| c.removed);
                    if gone && *key != self.roster.root {
                        again.push(s.kind.clone());
                    }
                }
                Kind::MachineRemove { .. }
                | Kind::MachineConfirm { .. }
                | Kind::PasskeyRemove { .. }
                | Kind::InviteClose { .. } => again.push(s.kind.clone()),
                // The machines of the invite stay, but nobody else can use it.
                Kind::InviteOpen { key, .. } => {
                    again.push(s.kind.clone());
                    if let Some(i) = self.roster.invites.get(key).filter(|i| !i.closed) {
                        again.push(Kind::InviteClose {
                            key: *key,
                            joined: i.joined.iter().copied().collect(),
                        });
                    }
                }
                _ => lost.push(s),
            }
        }
        (again, lost)
    }

    /// Signs a statement and adds it.
    pub fn sign(&mut self, secret: &Secret, kind: Kind) -> Result<Statement, Refused> {
        let (seq, prev) = self
            .last_of(&secret.public())
            .map_or((0, Id::ZERO), |s| (s.seq + 1, s.id));
        let at = Place {
            mesh: self.mesh(),
            seq,
            prev,
            clock: self.roster.clock.saturating_add(1),
        };
        let s = Statement::sign(secret, at, kind)?;
        match self.insert([s.clone()]).1.pop() {
            Some((_, e)) => Err(e),
            None => Ok(s),
        }
    }
}
