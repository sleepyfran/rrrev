//! GitHub pull requests through the `gh` CLI: finding one, checking it out
//! in a worktree of its own for the language servers to read, and posting
//! the review back to it.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use git2::Repository;
use serde::{Deserialize, Serialize};

use crate::export::{self, Export, ExportedComment};
use crate::review::VerdictKind;

/// A pull request, as checked out for review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    pub url: String,
    /// Where it lives: `github.com` (or an Enterprise host), owner and name.
    pub repo: RepoSlug,
    pub base_ref: String,
    pub head_ref: String,
    /// The commits fetched: the head reviewed, which the review is posted
    /// on, and the base branch's tip, which GitHub diffs against the
    /// merge base with.
    pub head: String,
    pub base: String,
}

impl PullRequest {
    /// `PR #12 Title (feature → main)`.
    pub fn describe(&self) -> String {
        format!(
            "PR #{} {} ({} → {})",
            self.number, self.title, self.head_ref, self.base_ref
        )
    }
}

/// A repository on a GitHub host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoSlug {
    pub host: String,
    pub owner: String,
    pub name: String,
}

impl RepoSlug {
    /// The host, owner and name in a remote's URL, in any of the forms git
    /// takes: `https://host/owner/name(.git)`, `ssh://git@host/owner/name`
    /// or `git@host:owner/name`.
    pub fn from_url(url: &str) -> Option<Self> {
        let url = url.trim().trim_end_matches('/');
        let url = url.strip_suffix(".git").unwrap_or(url);
        let (host, path) = if let Some((_, rest)) = url.split_once("://") {
            rest.split_once('/')?
        } else {
            // scp-like: `user@host:owner/name`.
            url.split_once(':')?
        };
        let host = host.rsplit('@').next()?;
        // A port isn't part of which host it is.
        let host = host.split(':').next()?.to_ascii_lowercase();
        let mut parts = path.split('/').filter(|p| !p.is_empty());
        let (owner, name) = (parts.next()?, parts.next()?);
        Some(RepoSlug {
            host,
            owner: owner.to_string(),
            name: name.to_string(),
        })
    }

    fn same_repo(&self, other: &RepoSlug) -> bool {
        self.host == other.host && self.same_path(other)
    }

    /// Same owner and name, on whatever host: a remote can reach the
    /// web's host under another name, like an `ssh.` one or an alias in
    /// `~/.ssh/config`.
    fn same_path(&self, other: &RepoSlug) -> bool {
        self.owner.eq_ignore_ascii_case(&other.owner) && self.name.eq_ignore_ascii_case(&other.name)
    }
}

/// What `gh pr view --json` says about a pull request.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrView {
    number: u64,
    title: String,
    url: String,
    base_ref_name: String,
    head_ref_name: String,
}

const VIEW_FIELDS: &str = "number,title,url,baseRefName,headRefName";

/// Finds the pull request `selector` names (a number, URL or branch, as
/// `gh pr view` takes them), fetches it
/// and checks its head out in a worktree of its own. Returns the pull
/// request and the worktree, which the review then runs in.
pub fn checkout(dir: &Path, selector: &str) -> Result<(PullRequest, PathBuf)> {
    let repo = Repository::discover(dir).context("not inside a git repository")?;
    let workdir = repo
        .workdir()
        .context("a bare repository has nowhere to check the pull request out")?
        .to_path_buf();
    let view = view(&workdir, selector)?;
    let slug = RepoSlug::from_url(&view.url)
        .with_context(|| format!("can't tell the repository from `{}`", view.url))?;

    let refs = format!("refs/rrrev/pr/{}", view.number);
    let remote = remote_for(&repo, &slug)
        .unwrap_or_else(|| format!("https://{}/{}/{}.git", slug.host, slug.owner, slug.name));
    eprintln!("Fetching PR #{} from {remote}…", view.number);
    git(
        &workdir,
        &[
            "fetch",
            "--no-tags",
            "--quiet",
            &remote,
            &format!("+refs/pull/{}/head:{refs}/head", view.number),
            &format!("+refs/heads/{}:{refs}/base", view.base_ref_name),
        ],
    )
    .with_context(|| format!("could not fetch PR #{}", view.number))?;
    let oid = |name: &str| -> Result<String> {
        Ok(repo
            .refname_to_id(&format!("{refs}/{name}"))
            .with_context(|| format!("`{refs}/{name}` is missing after the fetch"))?
            .to_string())
    };
    let (head, base) = (oid("head")?, oid("base")?);

    let worktree = repo
        .commondir()
        .join("rrrev")
        .join("worktrees")
        .join(format!("pr-{}", view.number));
    check_out(&workdir, &worktree, &head)?;
    copy_review_config(&workdir, &worktree)?;

    Ok((
        PullRequest {
            number: view.number,
            title: view.title,
            url: view.url,
            repo: slug,
            base_ref: view.base_ref_name,
            head_ref: view.head_ref_name,
            head,
            base,
        },
        worktree,
    ))
}

/// An open pull request, as `gh pr list` has it, for picking one.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrSummary {
    pub number: u64,
    pub title: String,
    pub author: Author,
    pub head_ref_name: String,
    pub base_ref_name: String,
    #[serde(default)]
    pub is_draft: bool,
    /// ISO 8601, e.g. `2026-12-09T10:11:12Z`.
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct Author {
    #[serde(default)]
    pub login: String,
}

impl PrSummary {
    /// `12-09`, the month and day it was last updated.
    pub fn updated(&self) -> &str {
        self.updated_at.get(5..10).unwrap_or("")
    }
}

/// How many open pull requests the picker lists, most recently updated
/// first.
const LIST_LIMIT: &str = "300";

/// The repository's open pull requests, most recently updated first, with
/// the checked-out branch's PR, if it has one, moved to the top.
pub fn list(dir: &Path) -> Result<Vec<PrSummary>> {
    let repo = Repository::discover(dir).context("not inside a git repository")?;
    let workdir = repo.workdir().unwrap_or(repo.path()).to_path_buf();
    let out = gh(
        &workdir,
        &[
            "pr",
            "list",
            "--state",
            "open",
            "--limit",
            LIST_LIMIT,
            "--json",
            "number,title,author,headRefName,baseRefName,isDraft,updatedAt",
        ],
        None,
    )?;
    let mut prs: Vec<PrSummary> =
        serde_json::from_slice(&out).context("could not read what `gh pr list` said")?;
    prs.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    let branch = repo
        .head()
        .ok()
        .filter(|h| h.is_branch())
        .and_then(|h| h.shorthand().ok().map(str::to_string));
    if let Some(i) = branch.and_then(|b| prs.iter().position(|pr| pr.head_ref_name == b)) {
        let current = prs.remove(i);
        prs.insert(0, current);
    }
    Ok(prs)
}

fn view(dir: &Path, selector: &str) -> Result<PrView> {
    let args = ["pr", "view", selector, "--json", VIEW_FIELDS];
    let out = gh(dir, &args, None)?;
    serde_json::from_slice(&out).context("could not read what `gh pr view` said")
}

/// The name of a remote of `repo` that points at `slug`, so the fetch goes
/// through whatever credentials it's set up with.
fn remote_for(repo: &Repository, slug: &RepoSlug) -> Option<String> {
    let remotes = repo.remotes().ok()?;
    let remotes: Vec<(String, String)> = remotes
        .iter()
        .flatten()
        .flatten()
        .filter_map(|name| {
            let url = repo.find_remote(name).ok()?.url().ok()?.to_string();
            Some((name.to_string(), url))
        })
        .collect();
    pick_remote(&remotes, slug)
}

/// Of `(name, url)` remotes, the one at `slug`: on its host, or else with
/// its owner and name under another host name.
fn pick_remote(remotes: &[(String, String)], slug: &RepoSlug) -> Option<String> {
    let parsed: Vec<(&String, RepoSlug)> = remotes
        .iter()
        .filter_map(|(name, url)| Some((name, RepoSlug::from_url(url)?)))
        .collect();
    let found = |matches: &dyn Fn(&RepoSlug) -> bool| {
        parsed
            .iter()
            .find(|(_, s)| matches(s))
            .map(|(name, _)| name.to_string())
    };
    found(&|s| s.same_repo(slug)).or_else(|| found(&|s| s.same_path(slug)))
}

/// Puts `worktree` at `commit`: adding it the first time, moving it there
/// after. git refuses to move one with edits the move would lose.
fn check_out(workdir: &Path, worktree: &Path, commit: &str) -> Result<()> {
    // One deleted by hand is still registered until pruned, and can't be
    // added again until then.
    let _ = git(workdir, &["worktree", "prune"]);
    if worktree.join(".git").exists() {
        git(worktree, &["checkout", "--detach", "--quiet", commit]).with_context(|| {
            format!(
                "could not move {} to the pull request's head",
                worktree.display()
            )
        })?;
    } else {
        let path = worktree.to_string_lossy();
        git(
            workdir,
            &["worktree", "add", "--detach", "--quiet", &path, commit],
        )
        .with_context(|| format!("could not add a worktree at {path}"))?;
    }
    Ok(())
}

/// What `cleanup` did with the pull request worktrees.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Cleanup {
    /// Pull request numbers whose worktree was removed.
    pub removed: Vec<u64>,
    /// Those kept, with why.
    pub kept: Vec<(u64, String)>,
}

/// Removes the worktrees `checkout` made. One with edits of your own is
/// kept. The review itself (verdict and comments) lives elsewhere and stays.
pub fn cleanup(dir: &Path) -> Result<Cleanup> {
    let repo = Repository::discover(dir).context("not inside a git repository")?;
    let common = repo.commondir().to_path_buf();
    let root = common.join("rrrev").join("worktrees");
    let mut done = Cleanup::default();
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Ok(done);
    };
    let mut found: Vec<(u64, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let number = e.file_name().to_str()?.strip_prefix("pr-")?.parse().ok()?;
            Some((number, e.path()))
        })
        .collect();
    found.sort();
    for (number, path) in found {
        if path.join(".git").exists() && has_own_edits(&path)? {
            done.kept
                .push((number, "it has changes of your own".into()));
            continue;
        }
        let target = path.to_string_lossy();
        match git(&common, &["worktree", "remove", "--force", &target]) {
            Ok(_) => done.removed.push(number),
            Err(e) => done.kept.push((number, format!("{e:#}"))),
        }
    }
    // Drops the registration of any folder that's already gone.
    let _ = git(&common, &["worktree", "prune"]);
    let _ = std::fs::remove_dir(&root);
    Ok(done)
}

/// Whether `worktree` has edits beyond the `.rrrev` folder `checkout` copies in.
fn has_own_edits(worktree: &Path) -> Result<bool> {
    let out = git(
        worktree,
        &["status", "--porcelain", "--untracked-files=all"],
    )?;
    Ok(String::from_utf8_lossy(&out)
        .lines()
        .any(|l| !l.get(3..).unwrap_or("").starts_with(".rrrev/")))
}

/// Copies the checkout's `.rrrev` folder (the architecture config, usually
/// gitignored) into the pull request's worktree. A `.rrrev` already there,
/// from the pull request itself or an earlier run, is left as it is.
fn copy_review_config(workdir: &Path, worktree: &Path) -> Result<()> {
    let (from, to) = (workdir.join(".rrrev"), worktree.join(".rrrev"));
    if !from.is_dir() || to.exists() {
        return Ok(());
    }
    copy_dir(&from, &to)
        .with_context(|| format!("could not copy {} into the worktree", from.display()))
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Runs git in `dir`, its error output the error when it fails.
fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .context("could not run git")?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(out.stdout)
}

/// Runs `gh` in `dir`, with `input` on its stdin. Its output, or what it
/// said went wrong: its error output and, for an API error, the response.
fn gh(dir: &Path, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>> {
    let mut child = Command::new("gh")
        .args(args)
        .current_dir(dir)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("could not run `gh`, the GitHub CLI: is it installed and on the PATH?")?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        stdin.write_all(input)?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        let said = [&out.stderr, &out.stdout]
            .iter()
            .map(|b| String::from_utf8_lossy(b).trim().to_string())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        bail!(
            "`gh {}` failed: {said}",
            args[..2.min(args.len())].join(" ")
        );
    }
    Ok(out.stdout)
}

/// A review as GitHub's API takes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Review {
    pub commit_id: String,
    pub event: &'static str,
    pub body: String,
    pub comments: Vec<ReviewComment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReviewComment {
    pub path: String,
    pub body: String,
    pub line: u32,
    pub side: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_side: Option<&'static str>,
}

impl Review {
    /// The review for `pr` that `export` makes: its verdict, with each
    /// comment on its lines. Comments whose lines aren't in the diff any
    /// more go in the body, quoting what they were on.
    pub fn new(pr: &PullRequest, export: &Export) -> Self {
        let verdict = export.verdict.as_ref();
        let event = match verdict.map(|v| v.kind) {
            Some(VerdictKind::Approve) => "APPROVE",
            Some(VerdictKind::RequestChanges) => "REQUEST_CHANGES",
            Some(VerdictKind::Comment) | None => "COMMENT",
        };
        let mut body = verdict.map_or(String::new(), |v| v.message.trim().to_string());
        let mut comments = Vec::new();
        let mut loose = Vec::new();
        for comment in &export.comments {
            match on_lines(comment) {
                Some(placed) if !comment.outdated => comments.push(placed),
                _ => loose.push(comment),
            }
        }
        append_loose(&mut body, &loose);
        Review {
            commit_id: pr.head.clone(),
            event,
            body,
            comments,
        }
    }

    /// Whether there's anything to say: an approval says something on its
    /// own, the others need a word or a comment.
    pub fn is_empty(&self) -> bool {
        self.event != "APPROVE" && self.body.is_empty() && self.comments.is_empty()
    }

    /// The same review with every comment in the body, for when GitHub
    /// can't place them on their lines.
    fn all_in_body(&self, export: &Export) -> Self {
        let mut body = export
            .verdict
            .as_ref()
            .map_or(String::new(), |v| v.message.trim().to_string());
        append_loose(&mut body, &export.comments.iter().collect::<Vec<_>>());
        Review {
            body,
            comments: Vec::new(),
            ..self.clone()
        }
    }
}

/// A comment on its lines: the new side's when it has any, the old one's
/// for lines only removed.
fn on_lines(comment: &ExportedComment) -> Option<ReviewComment> {
    let (side, (start, end)) = match (comment.new_lines, comment.old_lines) {
        (Some(lines), _) => ("RIGHT", lines),
        (None, Some(lines)) => ("LEFT", lines),
        (None, None) => return None,
    };
    let range = start < end;
    Some(ReviewComment {
        path: comment.path.clone(),
        body: comment.text.trim().to_string(),
        line: end,
        side,
        start_line: range.then_some(start),
        start_side: range.then_some(side),
    })
}

/// Adds comments that aren't on a line of the diff to a review's body,
/// each with where it was and the code it was on.
fn append_loose(body: &mut String, loose: &[&ExportedComment]) {
    for comment in loose {
        if !body.is_empty() {
            body.push_str("\n\n");
        }
        let outdated = if comment.outdated {
            " (on code that has since changed)"
        } else {
            ""
        };
        body.push_str(&format!("**`{}`**{outdated}\n\n", comment.location()));
        if !comment.code.is_empty() {
            body.push_str(&export::fenced_diff(&comment.code));
            body.push('\n');
        }
        body.push_str(comment.text.trim());
    }
}

/// How a posted review went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Posted {
    /// The review on GitHub.
    pub url: Option<String>,
    /// GitHub couldn't place the comments on their lines, so they went in
    /// the body.
    pub moved_to_body: bool,
}

/// Posts `review` on `pr`. When GitHub turns comments down for lines it
/// can't find in its diff, posts it again with them in the body.
pub fn submit(dir: &Path, pr: &PullRequest, review: &Review, export: &Export) -> Result<Posted> {
    let post = |review: &Review| -> Result<Option<String>> {
        let endpoint = format!(
            "repos/{}/{}/pulls/{}/reviews",
            pr.repo.owner, pr.repo.name, pr.number
        );
        let mut args = vec!["api", "--method", "POST", &endpoint, "--input", "-"];
        if pr.repo.host != "github.com" {
            args.extend(["--hostname", &pr.repo.host]);
        }
        let out = gh(dir, &args, Some(&serde_json::to_vec(review)?))?;
        let response: serde_json::Value = serde_json::from_slice(&out).unwrap_or_default();
        Ok(response["html_url"].as_str().map(str::to_string))
    };
    match post(review) {
        Ok(url) => Ok(Posted {
            url,
            moved_to_body: false,
        }),
        Err(e) if !review.comments.is_empty() && is_unplaceable(&e) => {
            let url = post(&review.all_in_body(export))?;
            Ok(Posted {
                url,
                moved_to_body: true,
            })
        }
        Err(e) => Err(e),
    }
}

/// Whether GitHub turned a review down for a comment on a line outside its
/// diff, e.g. where it compares the files differently.
fn is_unplaceable(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}");
    text.contains("422")
        && ["line", "Line", "pull_request_review_thread", "diff hunk"]
            .iter()
            .any(|w| text.contains(w))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review::Verdict;
    use anyhow::anyhow;

    #[test]
    fn copies_the_review_config_unless_the_worktree_has_one() {
        let dir = tempfile::tempdir().unwrap();
        let (workdir, worktree) = (dir.path().join("main"), dir.path().join("pr"));
        std::fs::create_dir_all(workdir.join(".rrrev/nested")).unwrap();
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(workdir.join(".rrrev/arch.toml"), "new").unwrap();
        std::fs::write(workdir.join(".rrrev/nested/a.txt"), "a").unwrap();

        copy_review_config(&workdir, &worktree).unwrap();
        let read = |p: &str| std::fs::read_to_string(worktree.join(p)).unwrap();
        assert_eq!(read(".rrrev/arch.toml"), "new");
        assert_eq!(read(".rrrev/nested/a.txt"), "a");

        std::fs::write(workdir.join(".rrrev/arch.toml"), "newer").unwrap();
        copy_review_config(&workdir, &worktree).unwrap();
        assert_eq!(read(".rrrev/arch.toml"), "new");
    }

    fn run_git(dir: &Path, args: &[&str]) {
        git(dir, args).unwrap();
    }

    #[test]
    fn cleanup_removes_worktrees_but_keeps_ones_with_own_edits() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("main");
        std::fs::create_dir_all(&main).unwrap();
        run_git(&main, &["init", "--quiet"]);
        std::fs::write(main.join("a.txt"), "a").unwrap();
        run_git(&main, &["add", "."]);
        run_git(
            &main,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "--quiet",
                "-m",
                "init",
            ],
        );
        let root = main.join(".git/rrrev/worktrees");
        for n in [1, 2] {
            let path = root.join(format!("pr-{n}"));
            check_out(&main, &path, "HEAD").unwrap();
        }
        std::fs::create_dir_all(root.join("pr-1/.rrrev")).unwrap();
        std::fs::write(root.join("pr-1/.rrrev/arch.toml"), "x").unwrap();
        std::fs::write(root.join("pr-2/a.txt"), "edited").unwrap();

        let done = cleanup(&main).unwrap();
        assert_eq!(done.removed, vec![1]);
        assert_eq!(done.kept.len(), 1);
        assert_eq!(done.kept[0].0, 2);
        assert!(!root.join("pr-1").exists());
        assert!(root.join("pr-2").exists());

        assert_eq!(cleanup(&dir.path().join("main")).unwrap().removed.len(), 0);
    }

    #[test]
    fn cleanup_with_no_worktrees_does_nothing() {
        let dir = tempfile::tempdir().unwrap();
        run_git(dir.path(), &["init", "--quiet"]);
        assert_eq!(cleanup(dir.path()).unwrap(), Cleanup::default());
    }

    fn slug(host: &str, owner: &str, name: &str) -> Option<RepoSlug> {
        Some(RepoSlug {
            host: host.into(),
            owner: owner.into(),
            name: name.into(),
        })
    }

    #[test]
    fn reads_the_repository_from_any_kind_of_url() {
        let gh = slug("github.com", "octo", "cat");
        assert_eq!(
            RepoSlug::from_url("https://github.com/octo/cat/pull/12"),
            gh
        );
        assert_eq!(RepoSlug::from_url("https://github.com/octo/cat.git"), gh);
        assert_eq!(RepoSlug::from_url("git@github.com:octo/cat.git"), gh);
        assert_eq!(RepoSlug::from_url("ssh://git@github.com/octo/cat"), gh);
        assert_eq!(RepoSlug::from_url("https://GitHub.com/octo/cat/"), gh);
        assert_eq!(
            RepoSlug::from_url("ssh://git@ghe.corp:2222/team/repo.git"),
            slug("ghe.corp", "team", "repo")
        );
        assert_eq!(RepoSlug::from_url("not a url"), None);
    }

    #[test]
    fn picks_the_remote_on_the_host_then_any_with_the_same_repo() {
        let remotes = |list: &[(&str, &str)]| -> Vec<(String, String)> {
            list.iter()
                .map(|(n, u)| (n.to_string(), u.to_string()))
                .collect()
        };
        let ghe = slug("ghe.corp", "team", "repo").unwrap();
        // An ssh alias from `~/.ssh/config` names the host differently.
        let aliased = remotes(&[
            ("fork", "git@work:me/repo.git"),
            ("origin", "git@work:team/repo.git"),
        ]);
        assert_eq!(pick_remote(&aliased, &ghe).as_deref(), Some("origin"));
        let both = remotes(&[
            ("ssh", "git@ssh.ghe.corp:team/repo.git"),
            ("https", "https://ghe.corp/team/repo"),
        ]);
        assert_eq!(pick_remote(&both, &ghe).as_deref(), Some("https"));
        assert_eq!(
            pick_remote(&remotes(&[("fork", "git@work:me/repo")]), &ghe),
            None
        );
    }

    fn pr() -> PullRequest {
        PullRequest {
            number: 7,
            title: "Feature".into(),
            url: "https://github.com/octo/cat/pull/7".into(),
            repo: slug("github.com", "octo", "cat").unwrap(),
            base_ref: "main".into(),
            head_ref: "feature".into(),
            head: "abc".into(),
            base: "def".into(),
        }
    }

    fn comment(
        new_lines: Option<(u32, u32)>,
        old_lines: Option<(u32, u32)>,
        outdated: bool,
    ) -> ExportedComment {
        ExportedComment {
            path: "src/a.rs".into(),
            old_lines,
            new_lines,
            code: vec!["+let x = 1;".into()],
            text: "Why?\n".into(),
            outdated,
            changed_later: None,
        }
    }

    #[test]
    fn places_comments_on_their_lines_and_the_rest_in_the_body() {
        let export = Export {
            title: "PR".into(),
            verdict: Some(Verdict {
                kind: VerdictKind::RequestChanges,
                message: " A few things. ".into(),
            }),
            comments: vec![
                comment(Some((3, 5)), Some((3, 4)), false),
                comment(None, Some((9, 9)), false),
                comment(Some((1, 1)), None, true),
            ],
        };
        let review = Review::new(&pr(), &export);
        assert_eq!(review.event, "REQUEST_CHANGES");
        assert_eq!(review.commit_id, "abc");
        assert_eq!(
            review.comments,
            vec![
                ReviewComment {
                    path: "src/a.rs".into(),
                    body: "Why?".into(),
                    line: 5,
                    side: "RIGHT",
                    start_line: Some(3),
                    start_side: Some("RIGHT"),
                },
                ReviewComment {
                    path: "src/a.rs".into(),
                    body: "Why?".into(),
                    line: 9,
                    side: "LEFT",
                    start_line: None,
                    start_side: None,
                },
            ]
        );
        assert!(
            review
                .body
                .starts_with("A few things.\n\n**`src/a.rs:1`** (on code")
        );
        assert!(review.body.contains("+let x = 1;"));
        assert!(review.body.ends_with("Why?"));

        let json = serde_json::to_value(&review.comments[1]).unwrap();
        assert!(json.get("start_line").is_none());

        let moved = review.all_in_body(&export);
        assert!(moved.comments.is_empty());
        assert_eq!(moved.body.matches("Why?").count(), 3);
    }

    #[test]
    fn only_an_approval_can_say_nothing() {
        let mut export = Export {
            title: "PR".into(),
            verdict: None,
            comments: Vec::new(),
        };
        assert!(Review::new(&pr(), &export).is_empty());
        export.verdict = Some(Verdict {
            kind: VerdictKind::Approve,
            message: String::new(),
        });
        let review = Review::new(&pr(), &export);
        assert!(!review.is_empty());
        assert_eq!(review.event, "APPROVE");
    }

    #[test]
    fn tells_unplaceable_comments_from_other_errors() {
        let unplaceable = anyhow!(
            "`gh api --method` failed: gh: Unprocessable Entity (HTTP 422)\n\
             {{\"errors\":[\"Line could not be resolved\"]}}"
        );
        assert!(is_unplaceable(&unplaceable));
        assert!(!is_unplaceable(&anyhow!("gh: Not Found (HTTP 404)")));
        assert!(!is_unplaceable(&anyhow!(
            "gh: Unprocessable Entity (HTTP 422) Can not approve your own pull request"
        )));
    }
}
