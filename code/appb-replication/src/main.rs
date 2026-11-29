//! Five replication scenarios on a three-node cluster (node 0 starts as leader).
use appb_replication::{Ack, Cluster, Shipping};

/// For each node: acknowledged writes it lacks / writes it has that were never acknowledged.
fn report(name: &str, c: &Cluster) {
    let per_node: Vec<String> = (0..c.nodes.len())
        .map(|i| if c.nodes[i].up { format!("{:>4}/{:<3}", c.lost(i), c.phantom(i)) } else { "  down  ".into() })
        .collect();
    println!("{name:<42} acked {:>5}   lost/phantom {}   agree: {}",
        c.acked.len(), per_node.join(" "), if c.agree() { "yes" } else { "NO" });
}

fn main() {
    // ANCHOR: catch_up
    // 1. A follower is cut off, misses writes, and catches up from its own offset.
    let mut c = Cluster::new(3, Ack::Async, Shipping::ByOffset);
    c.partition(&[&[0, 1], &[2]]);
    for i in 0..500 {
        c.write(0, &format!("k{}", i % 50), &format!("v{i}"));
        if i % 50 == 49 {
            c.ship(0);
        }
    }
    c.heal();
    let sent = c.ship(0);
    println!("1. catch-up: node 2 was sent {sent} entries in one round; logs equal: {}", c.agree());
    // ANCHOR_END: catch_up

    // ANCHOR: async_failover
    // 2. Asynchronous replication, then the leader dies between shipping rounds.
    let mut c = Cluster::new(3, Ack::Async, Shipping::ByOffset);
    for i in 0..950 {
        c.write(0, &format!("k{}", i % 50), &format!("v{i}"));
        if i % 100 == 99 {
            c.ship(0); // every 100 writes
        }
    }
    c.crash(0);
    c.promote(1);
    c.ship(1);
    report("2. async, leader crashes, promote node 1", &c);
    // ANCHOR_END: async_failover

    // ANCHOR: majority_failover
    // 3. Majority acks. Node 2 is partitioned the whole time, so the majority is {0, 1}.
    for (promoted, label) in [(1, "3a. majority, promote up-to-date node 1"), (2, "3b. majority, promote stale node 2")] {
        let mut c = Cluster::new(3, Ack::Majority, Shipping::CheckTerms);
        c.partition(&[&[0, 1], &[2]]);
        for i in 0..1000 {
            c.write(0, &format!("k{}", i % 50), &format!("v{i}"));
        }
        c.crash(0);
        c.heal();
        c.promote(promoted);
        c.ship(promoted);
        report(label, &c);
    }
    // ANCHOR_END: majority_failover

    // ANCHOR: split_brain
    // 4-5. Split brain: node 0 is cut off but still alive, still taking writes from
    //      clients that can reach it, while {1, 2} promote node 1.
    for (ack, shipping, label) in [
        (Ack::Async, Shipping::ByOffset, "4. split brain, async, ship by offset"),
        (Ack::Majority, Shipping::ByOffset, "5a. split brain, majority, ship by offset"),
        (Ack::Majority, Shipping::CheckTerms, "5b. split brain, majority, check terms"),
    ] {
        let mut c = Cluster::new(3, ack, shipping);
        for i in 0..100 {
            c.write(0, "x", &format!("before-{i}"));
        }
        c.ship(0);
        c.partition(&[&[0], &[1, 2]]);
        c.promote(1);
        for i in 0..50 {
            c.write(0, "x", &format!("old-leader-{i}"));
            c.write(1, "x", &format!("new-leader-{i}"));
            c.ship(0);
            c.ship(1);
        }
        c.heal();
        c.ship(1); // the new leader repairs everyone it can
        report(label, &c);
        println!("{:<42} read x on node 0: {:?}, on node 1: {:?}", "", c.read(0, "x"), c.read(1, "x"));
    }
    // ANCHOR_END: split_brain
}
