# B. Stretch Goal: Replicating `rkv`

`rkv` survives a process crash and a power cut, but not the loss of its machine. The disk can die, the host can burn down, or a cloud provider can retire the instance. The standard answer is **replication**: keep copies of the log on other machines, so that one of them can take over.

This appendix builds the simplest form, leader/follower log shipping, as a small deterministic model (`code/appb-replication`). It then breaks the model in the ways real systems break. The goal isn't a production design. It's to see, with numbers, exactly which problems the next level of machinery (consensus, the subject of this book's sequel) exists to solve.

## Log shipping

`rkv` is already log-structured (chapter 19). Every change is a record appended to a log, so replicating the database means replicating the log. One node, the **leader**, accepts writes. **Followers** receive the leader's log and apply it in the same order. Because every node applies the same records in the same order, every node computes the same state. This is *state machine replication*.

The model has three nodes, each with a log of entries, and a network that a scenario can cut and heal:

```rust,ignore
{{#include ../../code/appb-replication/src/lib.rs:types}}
```

A leader brings each follower it can reach up to date. In the simplest version, it sends everything after the follower's current length:

```rust,ignore
{{#include ../../code/appb-replication/src/lib.rs:ship}}
```

**Catch-up is free with logs.** A follower that was disconnected doesn't need special handling. When it comes back, its log length says exactly where it stopped:

```rust,ignore
{{#include ../../code/appb-replication/src/main.rs:catch_up}}
```

```console
$ cargo run -p appb-replication
1. catch-up: node 2 was sent 500 entries in one round; logs equal: true
```

In real `rkv`, this would be a new protocol request, "send me segment *s* from offset *o*", answered by streaming raw records, which already carry CRCs. The follower appends them to its own segments through the same `append` path chapter 18 made durable.

## When does the leader say "OK"?

That's the decision that matters. The model supports two answers:

```rust,ignore
{{#include ../../code/appb-replication/src/lib.rs:write}}
```

The scenarios below crash and partition the cluster, then count two things on each node:

- **lost**: acknowledged writes the node doesn't have.
- **phantom**: writes the node has that no client was ever told succeeded.

### Asynchronous replication loses acknowledged writes on failover

```rust,ignore
{{#include ../../code/appb-replication/src/main.rs:async_failover}}
```

```text
2. async, leader crashes, promote node 1   acked   950   lost/phantom   down     50/0     50/0     agree: yes
```

The leader acknowledged 950 writes and shipped every 100. It died after write 950, so writes 901–950 existed only on the dead machine. The new leader and its follower agree with each other perfectly, on a history missing 50 writes that clients were told were stored.

This is the trade-off of asynchronous replication, as used by default in MySQL, Redis and PostgreSQL streaming replication. It's chapter 18's ack-before-fsync bug moved up one level: the promise was made before the data was anywhere safe.

### Majority acknowledgement survives one failure, if you promote the right node

With `Ack::Majority`, a write is acknowledged only once a majority of nodes (two of three) have it. Node 2 is partitioned the whole time, so every write lives on nodes 0 and 1. Then node 0 crashes:

```rust,ignore
{{#include ../../code/appb-replication/src/main.rs:majority_failover}}
```

```text
3a. majority, promote up-to-date node 1    acked  1000   lost/phantom   down      0/0      0/0     agree: yes
3b. majority, promote stale node 2         acked  1000   lost/phantom   down   1000/0   1000/0     agree: yes
```

The two outcomes are as far apart as they can be:

- **Promote node 1**, which has every write, and nothing is lost: any majority overlaps any other majority, so some survivor always has each acknowledged write.
- **Promote node 2**, which was partitioned and has nothing, and all 1,000 acknowledged writes disappear.

The cluster ends up *agreeing* on the wrong history, because the new leader's log is, by definition, the truth that gets shipped to everyone else. Majority acknowledgement is necessary but not sufficient. The election must also refuse candidates whose logs are behind. Raft calls this the *election restriction*: a node votes only for candidates whose log is at least as up to date as its own.

## Split brain

The worst failure isn't a crash. It's a partition. The old leader is still alive, and still reachable by some clients, but cut off from the others, who conclude it's dead and promote a new leader:

![Split brain: two leaders](../diagrams/appb-split-brain.svg)

```rust,ignore
{{#include ../../code/appb-replication/src/main.rs:split_brain}}
```

```text
4. split brain, async, ship by offset      acked   200   lost/phantom   50/0     50/0     50/0     agree: NO
                                           read x on node 0: Some("old-leader-49"), on node 1: Some("new-leader-49")
5a. split brain, majority, ship by offset  acked   150   lost/phantom   50/50     0/0      0/0     agree: NO
                                           read x on node 0: Some("old-leader-49"), on node 1: Some("new-leader-49")
5b. split brain, majority, check terms     acked   150   lost/phantom    0/0      0/0      0/0     agree: yes
                                           read x on node 0: Some("new-leader-49"), on node 1: Some("new-leader-49")
```

**4. Async.** Both leaders acknowledged 50 writes to `x`. After the partition heals, node 1 ships "everything after node 0's length". The logs are the same length, so it ships nothing. The replicas have diverged permanently and silently: reading `x` gives a different answer depending on which node you ask, and whichever side eventually "wins", 50 acknowledged writes are gone.

**5a. Majority acks, offset shipping.** The isolated old leader can't reach a majority, so none of its 50 writes were acknowledged. Its clients got errors, which is honest. But the writes are still in its log, at the same positions as the new leader's real ones. Offset-based shipping can't tell the two logs apart, so node 0 keeps serving `old-leader-49`, a **phantom** value no client was ever promised.

**5b. Majority acks, term checks.** Every entry carries the **term** (leader epoch) that created it, and a promotion starts a new term. When the new leader ships, it walks back to the last index where both logs have the same term. It cuts the follower's log there, discarding entries the leader never had, and resends the rest. Node 0's 50 phantom entries from term 1 are replaced by the term-2 entries. Every replica agrees, and nothing acknowledged is lost.

This works because of *log matching*. If two logs have an entry with the same index and the same term, they're identical up to that point, since only one leader ever writes in a given term. A test (`majority_with_term_checks_never_loses_acknowledged_writes_in_split_brain`) pins this result down.

## What's still missing

Scenario 5b looks like it solved everything, but this model cheats in three places, and each is a core part of a consensus protocol like Raft:

1. **Who promotes whom?** Here, the scenario calls `promote(1)`, playing an omniscient operator. Real failure detection uses timeouts, and timeouts can't distinguish a dead leader from a slow network. Two nodes can each decide to become leader. Raft makes this safe with **votes**: a candidate needs a majority, each node votes at most once per term, and the election restriction from scenario 3 decides who can win.
2. **One leader per term.** Term checks only work if each term has a single leader. That guarantee also comes from the majority vote, and from leaders stepping down the moment they see a higher term.
3. **When is an entry committed?** "A majority has it" is subtly wrong across leader changes. An entry from an old term can be on a majority and still be overwritten. Raft commits an old-term entry only once an entry from the *current* term is replicated on top of it (figure 8 of the Raft paper).

Each of these takes a few lines to state and a great deal of testing to get right. The sequel to this book builds that protocol, and tests it with the deterministic simulation approach from chapter 20, extended to a network that drops, delays, duplicates and reorders messages.

## Exercises

1. Add a "lagging" metric to the model: for each follower, the number of entries it's behind the leader. Plot it during scenario 1. What would you alert on in production?
2. Implement the election restriction in `promote`: refuse a candidate unless its last entry's term and index are at least as high as a majority's. Re-run 3b. What does the cluster do instead?
3. In scenario 5b, the old leader's clients got errors for writes that were later discarded. Is that correct behaviour? What *should* a client do after an error on a write: retry, or ask whether it landed? What does that require from the protocol (hint: request IDs)?
4. Add replication to real `rkv`: a `REPLICATE segment offset` request that streams raw records, and a `--follow ADDR` mode that applies them. Use chapter 20's fault injector on the follower's log, and chapter 21's `load` to measure how far behind the follower falls under 64-client load.
5. Read the Raft paper (appendix D) and map each of its five safety properties onto one scenario in this appendix.
