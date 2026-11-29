#!/bin/sh
# Throughput of a fresh rkv server: bench.sh [serve flags...]  (run from code/)
for mode in set get; do
  for clients in 1 16 64; do
    rm -rf target/ch21-bench
    ${RKV:-./target/release/rkv} serve --addr 127.0.0.1:7980 --dir target/ch21-bench "$@" >/dev/null 2>&1 &
    pid=$!; sleep 0.3
    printf "%-4s %3s clients: " $mode $clients
    ./target/release/hammer 127.0.0.1:7980 $clients 3 $mode
    kill $pid; wait $pid 2>/dev/null
  done
done
