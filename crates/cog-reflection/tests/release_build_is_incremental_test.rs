//! The site build has to reuse its persistent Cargo caches across revisions.
//!
//! `CARGO_TARGET_DIR`, `CARGO_HOME`, `RUSTUP_HOME` and the source checkout are
//! hostPath-mounted on the builder node, and the checkout keeps unchanged
//! mtimes so Cargo's fingerprints skip untouched crates. The Dockerfile must
//! not throw that away by touching every crate's sources or recompiling dummy
//! placeholder crates first.

use std::path::Path;

fn tree_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("the workspace root")
}

#[test]
fn dockerfile_reuses_cargo_fingerprints_instead_of_touching_all_sources() {
    let dockerfile = std::fs::read_to_string(tree_root().join("Dockerfile")).unwrap();
    assert!(
        dockerfile.contains("COPY Cargo.toml Cargo.lock ./"),
        "Dockerfile must copy the workspace manifests"
    );
    assert!(
        dockerfile.contains("COPY crates/ ./crates/"),
        "Dockerfile must copy the workspace crates from the checkout"
    );
    assert!(
        !dockerfile.contains("touch crates/*/src/lib.rs"),
        "touching every crate's lib.rs forces a full workspace rebuild on every revision"
    );
    assert!(
        !dockerfile.contains("Create dummy sources"),
        "the dummy dependency warm-up layer recompiles placeholder workspace crates and is not part of the persistent-target build"
    );
}

#[test]
fn site_build_mounts_persistent_target_and_cargo_home_and_reuses_checkout() {
    let supply =
        std::fs::read_to_string(tree_root().join("crates/cog-reflection/src/site_image_supply.rs"))
            .unwrap();
    assert!(supply.contains("SITE_CARGO_TARGET=\"$site_cache/target\""));
    assert!(supply.contains("SITE_CARGO_HOME=\"$site_cache/cargo-home\""));
    assert!(supply.contains("--volume \"$SITE_CARGO_TARGET:/build/target\""));
    assert!(supply.contains("--volume \"$SITE_CARGO_HOME:/build/cargo-home\""));
    assert!(supply.contains("--volume \"$SITE_RUSTUP_HOME:/build/rustup-home\""));
    assert!(
        supply.contains(
            "git checkout -q -f \"$REV\" && git reset -q --hard \"$REV\" && git clean -fdq"
        ),
        "the checkout must be reused in place so unchanged files keep their mtimes"
    );
    assert!(
        !supply.contains("rm -rf /work/worktree"),
        "wiping the checkout each build discards the mtime fingerprint of every unchanged crate"
    );
}
