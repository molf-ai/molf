// The build's identifier (D204), shared by the `build.rs` of `molf` and of
// `molf-server` through `include!`: the window and the server it talks to
// must name the same build the same way, and a daemon of another build is
// told apart before a byte of the protocol is exchanged.
//
// `MOLF_BUILD_ID` wins: the Nix package has no `.git` and passes the flake's
// revision. Otherwise the commit, and for a tree with changes the commit
// plus a hash of them — two different edits of one commit must not read as
// one build. Only what goes into the binaries counts: an edit of the docs
// changes nothing that runs.

/// What the binaries are built from; an edit elsewhere is not a new build.
const BUILD_INPUTS: &[&str] = &["crates", "Cargo.toml", "Cargo.lock", "vendor/ghostty.toml", "vendor/patches", "tools"];

fn build_id(workspace: &std::path::Path) -> String {
    println!("cargo:rerun-if-env-changed=MOLF_BUILD_ID");
    if let Some(id) = std::env::var("MOLF_BUILD_ID").ok().filter(|id| !id.is_empty()) {
        return id;
    }
    // A commit moves HEAD or the branch it names; staging moves the index.
    for watched in [".git/HEAD", ".git/index"] {
        println!("cargo:rerun-if-changed={}", workspace.join(watched).display());
    }
    if let Ok(head) = std::fs::read_to_string(workspace.join(".git/HEAD"))
        && let Some(branch) = head.trim().strip_prefix("ref: ")
    {
        println!("cargo:rerun-if-changed={}", workspace.join(".git").join(branch).display());
    }
    for input in BUILD_INPUTS {
        println!("cargo:rerun-if-changed={}", workspace.join(input).display());
    }
    let git = |args: &[&str]| -> Option<Vec<u8>> {
        let out = std::process::Command::new("git").current_dir(workspace).args(args).output().ok()?;
        out.status.success().then_some(out.stdout)
    };
    let Some(rev) = git(&["rev-parse", "--short=12", "HEAD"]) else {
        return "unknown".to_string();
    };
    let rev = String::from_utf8_lossy(&rev).trim().to_string();
    let mut changes = Vec::new();
    let mut diff = vec!["diff", "HEAD", "--"];
    diff.extend(BUILD_INPUTS);
    changes.extend(git(&diff).unwrap_or_default());
    // New files are no part of a diff; their names and contents are.
    let mut others = vec!["ls-files", "--others", "--exclude-standard", "-z", "--"];
    others.extend(BUILD_INPUTS);
    for name in git(&others).unwrap_or_default().split(|b| *b == 0).filter(|n| !n.is_empty()) {
        changes.extend(name);
        changes.extend(std::fs::read(workspace.join(String::from_utf8_lossy(name).as_ref())).unwrap_or_default());
    }
    if changes.is_empty() {
        return rev;
    }
    // FNV-1a: stable across Rust releases, unlike `DefaultHasher`, so the
    // window and the server built by two compilers still agree.
    let hash = changes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100_0000_01b3));
    format!("{rev}-dirty-{:08x}", hash as u32)
}
