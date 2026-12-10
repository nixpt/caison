# caison — Crush (downstream)

Crush is not a CAISON implementation of its own. A Crush program parses CAISON
with the `caison.parse` host capability from
[crush-ast](https://github.com/nixpt/crush-ast) (`crates/crush-caison`), which
wraps the Rust reference parser from this repo at the version crush-ast pins.
This directory runs the conformance corpus against that capability, so a
caison fix that has not reached Crush yet shows up as drift.

```bash
# from the repository root, with crush-run on PATH (nixpt/setup-crush in CI)
crush-run run --fs --process --max-steps unlimited --max-wall-ms unlimited \
    impl/crush/runner.crush
```

- `project.crush` parses one file and prints the result as JSON.
- `runner.crush` runs `project.crush` once per vector, because a failing
  capability cannot be caught inside a Crush program. Each run has a 5-second
  `timeout`, so a parser hang is reported, not waited on.

**Values only.** `caison.parse` returns plain Crush values: confidence and
annotations are dropped, and a synthesized value becomes the string
`"<< SYNTHESIZE: description >>"`. A valid vector passes when that matches
`.expected.json` with the SPEC §6 wrappers (`$value`, `$confidence`,
`$annotations`, `$synthesize`) stripped. An invalid vector passes when the run
fails inside `caison.parse` and the message contains the `.error` substring.

**Known failures.** `expected-failures.txt` lists the vectors the pinned Crush
release fails, with the cause of each. The runner passes only while the failing
set equals that list exactly. It fails on a regression (an unlisted failure)
and on a listed vector that now passes, which must be removed from the list.
