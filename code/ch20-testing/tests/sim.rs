//! The simulator as a regular test: 1,000 seeds on every `cargo test`.
#[test]
fn a_thousand_crashy_histories() {
    for seed in 0..1_000 {
        if let Err(e) = ch20_testing::simulate(seed, 200, false) {
            panic!("{e}\nreplay: cargo run -p ch20-testing --bin sim -- --seed {seed} --trace");
        }
    }
}
