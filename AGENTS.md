# RenkuNotes Agent Instructions

- **License:** MIT (`SPDX-License-Identifier: MIT` required on every source/script file).
- **Safety:** `#![forbid(unsafe_code)]` at crate root and every Rust module; zero `Arc<Mutex<...>>`.
- **Style & Architecture:** Match RenkuOS/Haiku GPUI conventions (`renku-kit`, `renku-window`), DRY/KISS/SOLID, full HiDPI scaling, and 5-locale `.catkeys` parity (`en`, `de`, `es`, `fr`, `ja`).
- **Local Testing:** Always use `VERSION=<next-ci-version>~dev<N>` when building local pre-push `.hpkg` archives for hardware testing.
- **Verification:** Run `cargo test --locked --target x86_64-unknown-linux-gnu`, `cargo clippy --locked --target x86_64-unknown-linux-gnu --all-targets -- -D warnings`, cross-build `x86_64-unknown-haiku`, and run `/strict-code-reviewer` + `/security-reviewer` before pushing.
