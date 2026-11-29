# Systems Programming and Engineering from First Principles in Rust

The book's landing page is [`src/README.md`](src/README.md); the plan is in [`PLAN.md`](PLAN.md).

```text
src/          book source (SUMMARY.md, tutorials/, appendices/, diagrams/*.svg)
code/         Cargo workspace: one crate per chapter + the rkv capstone
diagrams/     diagram sources (*.json) and editable *.excalidraw exports
tools/        diagrams.py renders diagrams/*.json -> src/diagrams/*.svg + *.excalidraw
```

```console
$ mdbook serve --open                 # read the book
$ (cd code && cargo test --workspace) # build and test every listing
$ python3 tools/diagrams.py           # re-render diagrams after editing diagrams/*.json
```
