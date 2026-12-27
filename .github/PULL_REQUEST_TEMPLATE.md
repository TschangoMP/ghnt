## Summary

<!-- Describe what this PR changes and why. Link the related issue if applicable. -->
Fixes #

## Verification

<!-- Paste or summarize the exact local checks you ran. -->
- [ ] `cargo fmt --all -- --check`
- [ ] `cargo test --workspace --locked`
- [ ] `cargo clippy --workspace --all-targets --locked -- -D warnings`
- [ ] `cd web && npm test && npm run build` (if frontend files changed)

## Checklist

- [ ] No prompt text, completion text, secrets, or personal host paths are logged or stored.
- [ ] I did not hand-edit compiled bundles under `crates/ghnt/web-dist/` (any diff was generated cleanly by `npm run build`).
- [ ] Any new Cargo/npm dependency or workflow change is justified above.
- [ ] AI assistance disclosure: <!-- State "None" or describe how AI tools were used; confirm you reviewed and tested every line. -->
