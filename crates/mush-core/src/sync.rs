//! How two devices find the statements that differ. This module makes and reads messages; the
//! network code moves them.
//!
//! 1. The caller sends `Top`. If the hashes are equal, the answer is `Same`.
//! 2. If not, the answer is `Parts`: one hash for each of the 256 parts of the set.
//! 3. The caller sends `Have`: the numbers of the parts that differ, and its IDs in them.
//! 4. The answer is the statements that the caller does not have, and then `Want`.
//! 5. The caller sends the statements in `Want`.
use crate::{
    statement::{Id, Statement},
    store::Store,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// The largest sync message. A sender splits more statements into several messages.
pub const MAX_MESSAGE: usize = 1 << 20;
const BATCH: usize = 512 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Message {
    Top([u8; 32]),
    Same,
    /// 256 hashes of 8 bytes. A wrong match only delays the sync, because `Top` still differs.
    Parts(Vec<[u8; 8]>),
    Have {
        parts: Vec<u8>,
        ids: Vec<Id>,
    },
    Want(Vec<Id>),
    Statements {
        list: Vec<Vec<u8>>,
        more: bool,
    },
}

impl Message {
    pub fn encode(&self) -> Vec<u8> {
        postcard::to_stdvec(self).expect("plain data always encodes")
    }

    pub fn decode(bytes: &[u8]) -> Option<Message> {
        match postcard::take_from_bytes(bytes) {
            Ok((m, [])) => Some(m),
            _ => None,
        }
    }
}

impl Store {
    pub fn part_hashes(&self) -> Vec<[u8; 8]> {
        let mut parts = vec![blake3::Hasher::new(); 256];
        for s in self.statements() {
            parts[s.id.0[0] as usize].update(&s.id.0);
        }
        parts
            .iter()
            .map(|h| {
                *h.finalize()
                    .as_bytes()
                    .first_chunk()
                    .expect("a hash has 32 bytes")
            })
            .collect()
    }

    /// One hash for the full set.
    pub fn top_hash(&self) -> [u8; 32] {
        let mut h = blake3::Hasher::new();
        for s in self.statements() {
            h.update(&s.id.0);
        }
        *h.finalize().as_bytes()
    }

    pub fn answer_top(&self, top: [u8; 32]) -> Message {
        if top == self.top_hash() {
            Message::Same
        } else {
            Message::Parts(self.part_hashes())
        }
    }

    /// The numbers of the parts that differ, and our IDs in them.
    pub fn have(&self, theirs: &[[u8; 8]]) -> Option<(Vec<u8>, Vec<Id>)> {
        if theirs.len() != 256 {
            return None;
        }
        let ours = self.part_hashes();
        let parts: Vec<u8> = (0..=255u8)
            .filter(|i| ours[*i as usize] != theirs[*i as usize])
            .collect();
        let ids = self.ids_in(&parts);
        Some((parts, ids))
    }

    fn ids_in(&self, parts: &[u8]) -> Vec<Id> {
        self.statements()
            .map(|s| s.id)
            .filter(|id| parts.contains(&id.0[0]))
            .collect()
    }

    /// What the other side needs from us, and what we want from it.
    pub fn compare(&self, parts: &[u8], theirs: &[Id]) -> (Vec<Id>, Vec<Id>) {
        let known: HashSet<_> = theirs.iter().collect();
        let give = self
            .ids_in(parts)
            .into_iter()
            .filter(|id| !known.contains(id))
            .collect();
        let want = theirs
            .iter()
            .filter(|id| self.get(id).is_none())
            .copied()
            .collect();
        (give, want)
    }

    /// The statements as one or more messages.
    pub fn pack(&self, ids: &[Id]) -> Vec<Message> {
        let mut out: Vec<Vec<Vec<u8>>> = vec![vec![]];
        let mut size = 0;
        for s in ids.iter().filter_map(|id| self.get(id)) {
            if size + s.bytes().len() > BATCH {
                out.push(vec![]);
                size = 0;
            }
            size += s.bytes().len();
            out.last_mut()
                .expect("the list is never empty")
                .push(s.bytes().to_vec());
        }
        let n = out.len();
        out.into_iter()
            .enumerate()
            .map(|(i, list)| Message::Statements {
                list,
                more: i + 1 < n,
            })
            .collect()
    }
}

/// Reads the statements of a message. It leaves out those with a wrong format or signature.
pub fn unpack(list: &[Vec<u8>]) -> impl Iterator<Item = Statement> + '_ {
    list.iter().filter_map(|b| Statement::parse(b).ok())
}
