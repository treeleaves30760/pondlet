# pondlet

The small terrarium for the coding agents you already have: a team of agent CLIs with a top
agent, a hierarchy, channels, wires and workflows, which can graduate to KohakuTerrarium.

- **The contract is `docs/design/2026-12-04-pondlet-design.md`.** Section 1 is the owner's own
  words; the rest is design. If something cannot be built as written, say so and change the
  document in the same pass — do not diverge silently.
- **`ROADMAP.md`** says what is built next. Update it in the same pass as any change that
  affects it. Finished work is recorded in `../changelogs/YYYY-MM-DD.md` (rules in
  `../CLAUDE.md`), not here.
- The core crate may not name `alc` or `pairmux`; they are adapters. A test enforces it.
- The name appears only in crate and binary names, one `APP` constant, and what derives from it.
- Vocabulary shared with KohakuTerrarium keeps KohakuTerrarium's meaning (design, section 4).
- Performance rules (design, section 7) are requirements: no subprocess per request, poll or
  keystroke; each rule has a test or benchmark.
- Gate: `cargo fmt -- --check`, `cargo clippy --all-targets --all-features -- -D warnings`,
  `cargo test --all-targets --all-features`, `node --test crates/pondlet/web/*.test.js` (the
  page's pure modules; Node 18+, no packages, no build step). Tests use a throwaway config
  dir, stub agents, and assert that no process is left behind.
- Nothing is committed, published or pushed unless the owner asks.
