//! Appendix B: leader/follower log shipping, and what breaks without consensus.
//!
//! A deterministic, in-memory model: three nodes, each with a replicated log, and a
//! network that scenarios can partition and heal. No timers and no randomness, so
//! every scenario prints the same result every time.

// ANCHOR: types
/// One write. `term` is the leader epoch that created it (bumped on every promotion).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub term: u64,
    pub key: String,
    pub value: String,
}

pub struct Node {
    pub log: Vec<Entry>,
    pub term: u64,
    pub up: bool,
}

/// When does a leader tell the client "OK"?
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ack {
    /// As soon as the write is in its own log. Followers catch up later.
    Async,
    /// Once a majority of nodes (counting itself) have the write.
    Majority,
}

/// How does a leader bring a follower's log up to date?
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shipping {
    /// Send everything after the follower's current length.
    ByOffset,
    /// Find the last index where both logs have the same term, cut the follower's log
    /// there, then send the rest (Raft's log-matching rule).
    CheckTerms,
}
// ANCHOR_END: types

pub struct Cluster {
    pub nodes: Vec<Node>,
    reach: Vec<Vec<bool>>, // reach[a][b]: a message from a gets to b
    pub ack: Ack,
    pub shipping: Shipping,
    /// Every write a client was told succeeded, in order.
    pub acked: Vec<Entry>,
}

impl Cluster {
    pub fn new(n: usize, ack: Ack, shipping: Shipping) -> Self {
        Cluster {
            nodes: (0..n).map(|_| Node { log: Vec::new(), term: 1, up: true }).collect(),
            reach: vec![vec![true; n]; n],
            ack,
            shipping,
            acked: Vec::new(),
        }
    }

    /// Only nodes in the same group can talk.
    pub fn partition(&mut self, groups: &[&[usize]]) {
        for a in 0..self.nodes.len() {
            for b in 0..self.nodes.len() {
                self.reach[a][b] = groups.iter().any(|g| g.contains(&a) && g.contains(&b));
            }
        }
    }

    pub fn heal(&mut self) {
        self.reach.iter_mut().for_each(|row| row.fill(true));
    }

    pub fn crash(&mut self, i: usize) {
        self.nodes[i].up = false;
    }

    /// Make `i` a leader in a new term (what an operator or a failover script does).
    pub fn promote(&mut self, i: usize) {
        self.nodes[i].term = self.nodes.iter().map(|n| n.term).max().unwrap() + 1;
    }

    // ANCHOR: write
    /// A client sends a write to `leader`. Returns true if the client was told "OK".
    pub fn write(&mut self, leader: usize, key: &str, value: &str) -> bool {
        if !self.nodes[leader].up {
            return false;
        }
        let entry = Entry { term: self.nodes[leader].term, key: key.into(), value: value.into() };
        self.nodes[leader].log.push(entry.clone());
        let ok = match self.ack {
            Ack::Async => true,
            Ack::Majority => {
                self.ship(leader);
                let index = self.nodes[leader].log.len() - 1;
                let copies = self.nodes.iter().filter(|n| n.up && n.log.get(index) == Some(&entry)).count();
                copies * 2 > self.nodes.len()
            }
        };
        if ok {
            self.acked.push(entry);
        }
        ok
    }
    // ANCHOR_END: write

    // ANCHOR: ship
    /// The leader brings every follower it can reach up to date. Returns entries sent.
    pub fn ship(&mut self, leader: usize) -> usize {
        let mut sent = 0;
        for f in 0..self.nodes.len() {
            if f == leader || !self.reach[leader][f] || !self.nodes[f].up || !self.nodes[leader].up {
                continue;
            }
            let src = self.nodes[leader].log.clone();
            let term = self.nodes[leader].term;
            let dst = &mut self.nodes[f];
            let from = match self.shipping {
                Shipping::ByOffset => dst.log.len().min(src.len()),
                Shipping::CheckTerms => {
                    // Same index + same term => same entry and same history before it.
                    let mut m = dst.log.len().min(src.len());
                    while m > 0 && dst.log[m - 1].term != src[m - 1].term {
                        m -= 1;
                    }
                    dst.log.truncate(m); // discard entries the leader never had
                    m
                }
            };
            if dst.log.len() == from {
                dst.log.extend_from_slice(&src[from..]);
                sent += src.len() - from;
            }
            dst.term = dst.term.max(term);
        }
        sent
    }
    // ANCHOR_END: ship

    /// What a read of `key` returns on node `i`.
    pub fn read(&self, i: usize, key: &str) -> Option<&str> {
        self.nodes[i].log.iter().rev().find(|e| e.key == key).map(|e| e.value.as_str())
    }

    /// Acknowledged writes that node `i`'s log doesn't contain.
    pub fn lost(&self, i: usize) -> usize {
        self.acked.iter().filter(|e| !self.nodes[i].log.contains(e)).count()
    }

    /// Writes in node `i`'s log that no client was ever told succeeded.
    pub fn phantom(&self, i: usize) -> usize {
        self.nodes[i].log.iter().filter(|e| !self.acked.contains(e)).count()
    }

    /// Do all live nodes hold exactly the same log?
    pub fn agree(&self) -> bool {
        let live: Vec<_> = self.nodes.iter().filter(|n| n.up).collect();
        live.windows(2).all(|w| w[0].log == w[1].log)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn majority_with_term_checks_never_loses_acknowledged_writes_in_split_brain() {
        let mut c = Cluster::new(3, Ack::Majority, Shipping::CheckTerms);
        for i in 0..10 {
            assert!(c.write(0, "x", &format!("a{i}")));
        }
        c.partition(&[&[0], &[1, 2]]);
        c.promote(1);
        for i in 0..5 {
            assert!(!c.write(0, "x", &format!("old{i}")), "isolated leader must not ack");
            assert!(c.write(1, "x", &format!("new{i}")));
        }
        c.heal();
        c.ship(1);
        assert!(c.agree());
        assert_eq!((c.lost(0), c.phantom(0)), (0, 0));
        assert_eq!(c.read(0, "x"), Some("new4"));
    }

    #[test]
    fn async_failover_loses_unshipped_writes() {
        let mut c = Cluster::new(3, Ack::Async, Shipping::ByOffset);
        for i in 0..10 {
            c.write(0, "k", &i.to_string());
        }
        c.ship(0);
        c.write(0, "k", "unshipped");
        c.crash(0);
        c.promote(1);
        assert_eq!(c.lost(1), 1);
    }
}
