use std::path::{Path, PathBuf};

use proptest::prelude::*;
use tempfile::TempDir;
use tokonomi_agent::project::{
    ProjectResolver, SessionProjectTracker, normalize_remote_url, normalize_tilde_path,
    parse_git_origin_url,
};
use tokonomi_core::model::{Tool, compute_event_id};

// Covers: R-AGNT-9
#[test]
fn remote_url_normalization_handles_https_ssh_scp_credentials_ports_and_git_suffix() {
    assert_eq!(
        normalize_remote_url("https://GitHub.com/AryanK1511/tokonomi.git"),
        Some("github.com/AryanK1511/tokonomi".to_owned())
    );
    assert_eq!(
        normalize_remote_url("https://user:s3cr3t@GitHub.COM:443/Owner/Repo.git/"),
        Some("github.com/Owner/Repo".to_owned())
    );
    assert_eq!(
        normalize_remote_url("http://token@GitLab.Example.com/group/sub/repo.git"),
        Some("gitlab.example.com/group/sub/repo".to_owned())
    );
    assert_eq!(
        normalize_remote_url("git@GitHub.com:AryanK1511/tokonomi.git"),
        Some("github.com/AryanK1511/tokonomi".to_owned())
    );
    assert_eq!(
        normalize_remote_url("ssh://git@BitBucket.org:22/team/project.git"),
        Some("bitbucket.org/team/project".to_owned())
    );
    assert_eq!(
        normalize_remote_url("git://GitHub.com/org/repo"),
        Some("github.com/org/repo".to_owned())
    );
    assert_eq!(normalize_remote_url("/local/path/repo.git"), None);
    assert_eq!(normalize_remote_url("file:///tmp/repo.git"), None);
    assert_eq!(normalize_remote_url(""), None);
}

// Covers: R-AGNT-9
proptest! {
    #[test]
    fn remote_url_normalization_strips_credentials_and_lowercases_host(
        host in "[A-Za-z]{3,10}\\.[A-Za-z]{2,5}",
        user in "[a-z0-9]{2,8}",
        pass in "[a-z0-9]{2,8}",
        owner in "[A-Za-z0-9_-]{2,10}",
        repo in "[A-Za-z0-9_-]{2,10}",
    ) {
        let https_url = format!("https://{user}:{pass}@{host}/{owner}/{repo}.git");
        let scp_url = format!("{user}@{host}:{owner}/{repo}.git");
        let expected = format!("{}/{owner}/{repo}", host.to_ascii_lowercase());

        let got_https = normalize_remote_url(&https_url);
        let got_scp = normalize_remote_url(&scp_url);
        prop_assert_eq!(got_https.as_deref(), Some(expected.as_str()));
        prop_assert_eq!(got_scp.as_deref(), Some(expected.as_str()));
    }
}

// Covers: R-AGNT-9
#[test]
fn git_config_walk_up_supports_standard_repo_and_worktree_git_file()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;

    // Standard .git directory
    let repo = dir.path().join("workspace/my-repo");
    let nested = repo.join("crates/agent/src");
    std::fs::create_dir_all(&nested)?;
    std::fs::create_dir_all(repo.join(".git"))?;
    std::fs::write(
        repo.join(".git/config"),
        r#"[core]
    repositoryformatversion = 0
[remote "upstream"]
    url = https://github.com/other/repo.git
[remote "origin"]
    url = git@GitHub.com:AryanK1511/tokonomi.git
"#,
    )?;

    assert_eq!(
        parse_git_origin_url("[remote \"origin\"]\n\turl = https://GitHub.com/a/b.git\n"),
        Some("https://GitHub.com/a/b.git".to_owned())
    );

    let mut resolver = ProjectResolver::new(Some(dir.path().to_path_buf()));
    assert_eq!(
        resolver.resolve(Some(&nested)),
        Some("github.com/AryanK1511/tokonomi".to_owned())
    );

    // Worktree .git file pointing to gitdir with commondir
    let main_git = dir.path().join("main/.git");
    let wt_gitdir = main_git.join("worktrees/feature-a");
    std::fs::create_dir_all(&wt_gitdir)?;
    std::fs::write(
        main_git.join("config"),
        "[remote \"origin\"]\n\turl = https://tok:pw@GitLab.com/acme/widget.git\n",
    )?;
    std::fs::write(wt_gitdir.join("commondir"), "../..\n")?;

    let wt_dir = dir.path().join("worktrees/feature-a/sub");
    std::fs::create_dir_all(&wt_dir)?;
    std::fs::write(
        dir.path().join("worktrees/feature-a/.git"),
        format!("gitdir: {}\n", wt_gitdir.display()),
    )?;

    assert_eq!(
        resolver.resolve(Some(&wt_dir)),
        Some("gitlab.com/acme/widget".to_owned())
    );
    Ok(())
}

// Covers: R-AGNT-10, R-AGNT-11
#[test]
fn project_fallback_to_tilde_path_and_none_when_no_cwd() -> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let home = dir.path().join("alice");
    let sibling = dir.path().join("alice2/proj");
    let local_proj = home.join("scratch/demo");
    let local_git_no_origin = home.join("local-only-repo/nested");
    std::fs::create_dir_all(&sibling)?;
    std::fs::create_dir_all(&local_proj)?;
    std::fs::create_dir_all(&local_git_no_origin)?;
    std::fs::create_dir_all(home.join("local-only-repo/.git"))?;
    std::fs::write(
        home.join("local-only-repo/.git/config"),
        "[core]\n\tbare = false\n",
    )?;

    assert_eq!(normalize_tilde_path(&home, Some(&home)), "~");
    assert_eq!(
        normalize_tilde_path(&local_proj, Some(&home)),
        "~/scratch/demo"
    );
    assert_eq!(
        normalize_tilde_path(&sibling, Some(&home)),
        sibling.to_string_lossy()
    );

    let mut resolver = ProjectResolver::new(Some(home));
    assert_eq!(resolver.resolve(None), None);
    assert_eq!(resolver.resolve(Some(Path::new(""))), None);
    assert_eq!(
        resolver.resolve(Some(&local_proj)),
        Some("~/scratch/demo".to_owned())
    );
    assert_eq!(
        resolver.resolve(Some(&local_git_no_origin)),
        Some("~/local-only-repo/nested".to_owned())
    );
    assert_eq!(
        resolver.resolve(Some(&sibling)),
        Some(sibling.to_string_lossy().into_owned())
    );
    Ok(())
}

// Covers: R-AGNT-12
#[test]
fn project_resolver_caches_results_in_memory() -> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let repo = dir.path().join("cached-repo");
    std::fs::create_dir_all(repo.join(".git"))?;
    std::fs::write(
        repo.join(".git/config"),
        "[remote \"origin\"]\n\turl = https://github.com/org/first.git\n",
    )?;

    let mut resolver = ProjectResolver::new(Some(dir.path().to_path_buf()));
    assert_eq!(resolver.cache_len(), 0);

    let p1 = resolver.resolve(Some(&repo));
    assert_eq!(p1.as_deref(), Some("github.com/org/first"));
    assert_eq!(resolver.cache_len(), 1);

    // Mutate .git/config on disk; cached result must still be returned!
    std::fs::write(
        repo.join(".git/config"),
        "[remote \"origin\"]\n\turl = https://github.com/org/second.git\n",
    )?;
    let p2 = resolver.resolve(Some(&repo));
    assert_eq!(p2.as_deref(), Some("github.com/org/first"));

    // Clearing cache picks up updated config
    resolver.clear_cache();
    assert_eq!(resolver.cache_len(), 0);
    let p3 = resolver.resolve(Some(&repo));
    assert_eq!(p3.as_deref(), Some("github.com/org/second"));
    Ok(())
}

// Covers: R-AGNT-13
#[test]
fn subagents_inherit_parent_session_project_and_event_id_is_untouched()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let repo = dir.path().join("app");
    std::fs::create_dir_all(repo.join(".git"))?;
    std::fs::write(
        repo.join(".git/config"),
        "[remote \"origin\"]\n\turl = https://github.com/acme/app.git\n",
    )?;

    let mut resolver = ProjectResolver::new(Some(dir.path().to_path_buf()));
    let mut tracker = SessionProjectTracker::new();

    let parent_proj = tracker.resolve_for_session("sess-main", None, Some(&repo), &mut resolver);
    assert_eq!(parent_proj.as_deref(), Some("github.com/acme/app"));

    // Subagent with no cwd inherits from parent
    let child_proj =
        tracker.resolve_for_session("sess-child", Some("sess-main"), None, &mut resolver);
    assert_eq!(child_proj.as_deref(), Some("github.com/acme/app"));

    // Grandchild inherits transitively
    let grand_proj =
        tracker.resolve_for_session("sess-grand", Some("sess-child"), None, &mut resolver);
    assert_eq!(grand_proj.as_deref(), Some("github.com/acme/app"));

    // Orphan subagent with unknown parent and no cwd -> None
    let orphan =
        tracker.resolve_for_session("sess-orphan", Some("missing-parent"), None, &mut resolver);
    assert_eq!(orphan, None);

    // Explicit cwd on subagent overrides parent
    let other_dir = PathBuf::from("/tmp/other-work");
    let override_proj = tracker.resolve_for_session(
        "sess-override",
        Some("sess-main"),
        Some(&other_dir),
        &mut resolver,
    );
    assert_eq!(override_proj.as_deref(), Some("/tmp/other-work"));

    // INV-2: compute_event_id remains pure function of (tool, session_id, native_key)
    let id_a = compute_event_id(Tool::ClaudeCode, "sess-main", "msg1:req1");
    let id_b = compute_event_id(Tool::ClaudeCode, "sess-main", "msg1:req1");
    assert_eq!(id_a, id_b);
    assert_eq!(id_a.len(), 64);
    Ok(())
}
