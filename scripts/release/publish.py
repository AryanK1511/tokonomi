"""GitHub Actions adapter. The signing key belongs only to the prepare step."""
import json
import os
from pathlib import Path
import re
import tempfile
from run import REPO, ROOT, TARGET, VERSION, check_pin, eligible, gh, history, require, run, version

API = f"repos/{REPO}"
DIST = TARGET / "debug/tokonomi-dist"
ACTION = os.environ.get("RELEASE_ACTION")
RUN = os.environ.get("GITHUB_RUN_ID")
SOURCE = os.environ.get("GITHUB_SHA")
LABEL = os.environ.get("RELEASE_LABEL", "")
OUT = ROOT / "artifacts"
RESERVATION = "tokonomi-reservations/"


def api(path, *args):
    return json.loads(gh("api", f"{API}/{path}", *args))


def plan():
    check_pin()
    releases = history()
    if ACTION == "rc":
        require(SOURCE == os.environ["REQUESTED_COMMIT"], "Dispatch from the clean main checkout with just release-rc")
        eligible(VERSION, releases)
        refs = api(f"git/matching-refs/tags/{RESERVATION}v{VERSION}-rc.")
        used = [name for name in releases if name.startswith(f"{VERSION}-rc.")]
        retry = None
        for ref in refs:
            tag = ref["ref"].rsplit("/", 1)[-1]
            match = re.fullmatch(r"v(.+-rc\.[1-9][0-9]*)-run-([0-9]+)", tag)
            if match:
                used.append(match[1])
                if match[2] == RUN:
                    require(ref["object"]["sha"] == SOURCE, "Retry commit changed")
                    retry = match[1]
        label = retry or f"{VERSION}-rc.{max([version(v)[4] for v in used], default=0) + 1}"
        require(label not in releases, "Already published")
        if not retry:
            require(api("commits/main")["sha"] == SOURCE, "main moved. Update your checkout and retry")
            api("git/refs", "-X", "POST", "-f", f"ref=refs/tags/{RESERVATION}v{label}-run-{RUN}", "-f", f"sha={SOURCE}")
        commit = SOURCE
    else:
        label = LABEL
        require(label in releases and version(label)[3] == (ACTION == "homebrew"), "Wrong or missing release")
        entry = releases[label]
        commit = api(f"git/ref/tags/v{label}")["object"]["sha"]
        require(entry["target_commitish"] == commit, "Release tag no longer matches its source")
        if ACTION == "promote":
            eligible(label.split("-")[0], releases)
            receipt = re.search(r"<!-- tokonomi-run ([0-9]+) -->", entry["body"])
            require(receipt, "Missing candidate check receipt")
            run_info = api(f"actions/runs/{receipt[1]}")
            require(run_info["head_sha"] == commit and run_info["event"] == "workflow_dispatch"
                    and run_info["path"] == ".github/workflows/release.yml"
                    and run_info["conclusion"] == "success", "Candidate checks have not passed")
        else:
            require(not any(version(r)[3] and version(r) > version(label) for r in releases), "Stale Homebrew retry")
    with open(os.environ["GITHUB_OUTPUT"], "a") as stream:
        print(f"label={label}\ncommit={commit}",file=stream)
    print(f"{ACTION} {label} at {commit}. Retry failures by rerunning Actions run {RUN}.")


def fetch(label, path):
    version(label)
    run("gh", "release", "download", "v"+label, "--repo", REPO, "--dir", path,
        "--pattern", "tokonomi-*", "--pattern", "SHA256SUMS*")


def prepare():
    mode = ACTION
    if mode == "rc":
        source = ROOT / "native"
    elif mode == "promote":
        source = ROOT / "candidate"
    else:
        raise SystemExit("Unexpected signing operation")
    run(DIST, mode, LABEL, os.environ["RELEASE_COMMIT"], source, OUT)


def publish():
    commit = os.environ["RELEASE_COMMIT"]
    candidate = ACTION == "rc"
    label = LABEL if candidate else LABEL.split("-")[0]
    tag = f"v{label}"
    latest = "--latest=false" if candidate else "--latest=true"
    releases = history()
    eligible(label.split("-")[0], releases)
    require(label not in releases, "Already published")
    refs = api(f"git/matching-refs/tags/{tag}")
    require(not any(r["ref"] == f"refs/tags/{tag}" for r in refs), "Conflicting tag")
    pages = json.loads(gh("api",f"{API}/releases?per_page=100","--paginate","--slurp"))
    drafts = [row for page in pages for row in page if row["draft"] and row["tag_name"] == tag]
    receipt = f"<!-- tokonomi-run {RUN} -->"
    if drafts:
        require(len(drafts) == 1 and receipt in drafts[0]["body"] and drafts[0]["target_commitish"] == commit,
                "Existing draft belongs to a different attempt")
    else:
        args = ["--prerelease"] if candidate else []
        run("gh","release","create",tag,"--repo",REPO,"--target",commit,"--draft",
            "--generate-notes","--notes",receipt,"--title",f"Tokonomi {tag}",*args)
    # Resume an interrupted upload without overwriting an asset, even in a draft.
    names = set(json.loads(gh("release","view",tag,"--repo",REPO,"--json","assets","--jq","[.assets[].name]")))
    files = {path.name:path for path in OUT.iterdir()}
    require(names <= files.keys(), "Unexpected files in draft")
    missing = [p for name,p in files.items() if name not in names]
    if missing:
        run("gh","release","upload",tag,*missing,"--repo",REPO)
    with tempfile.TemporaryDirectory() as tmp:
        fetch(label,Path(tmp))
        for name,path in files.items():
            require((Path(tmp)/name).read_bytes()==path.read_bytes(),f"Draft upload mismatch: {name}")
    releases = history()
    eligible(label.split("-")[0], releases)
    require(label not in releases, "Already published")
    run("gh","release","edit",tag,"--repo",REPO,"--draft=false",latest)


def tap():
    candidate = ACTION == "rc"
    label = LABEL.split("-")[0] if ACTION == "promote" else LABEL
    name = "tokonomi-rc" if candidate else "tokonomi"
    releases = history()
    # A stable release supersedes RCs for the same target. Newer RCs never supersede stable.
    current = max((r for r in releases if candidate or version(r)[3]), key=version, default=None)
    require(label == current and version(label)[3] != candidate, "Stale or unpublished Homebrew release")
    commit = api(f"git/ref/tags/v{label}")["object"]["sha"]
    require(commit == releases[label]["target_commitish"] == os.environ["RELEASE_COMMIT"],
            "Homebrew release source does not match the planned commit")
    tap_dir = ROOT / "tap"
    formula = Path("Formula") / f"{name}.rb"
    path = tap_dir / formula
    path.parent.mkdir(exist_ok=True)
    if not OUT.exists():
        fetch(label,OUT)
    run(DIST,"formula",label,commit,OUT,path)
    if not run("git","status","--porcelain","--",formula,cwd=tap_dir,capture=True):
        print("Tap already current")
        return
    run("ruby","-c",path)
    run("brew","tap-new","--no-git","local/tokonomi-test")
    local = Path(run("brew","--repository","local/tokonomi-test",capture=True))
    (local/"Formula").mkdir(exist_ok=True)
    (local / formula).write_bytes(path.read_bytes())
    run("brew","install",f"local/tokonomi-test/{name}")
    run("brew","test",f"local/tokonomi-test/{name}")
    run("git","add","--",formula,cwd=tap_dir)
    run("git","-c","user.name=github-actions[bot]","-c","user.email=41898282+github-actions[bot]@users.noreply.github.com",
        "commit","-m",f"{name} {label}","--",formula,cwd=tap_dir)
    run("git","push","origin","HEAD:main",cwd=tap_dir)


if __name__ == "__main__":
    import sys
    require(os.environ.get("GITHUB_REF")=="refs/heads/main" and os.environ.get("GITHUB_EVENT_NAME")=="workflow_dispatch"
            and os.environ.get("GITHUB_REPOSITORY")==REPO,"Only dispatch from the upstream main branch")
    {"plan":plan,"fetch":lambda:fetch(LABEL,ROOT/"candidate"),"prepare":prepare,"publish":publish,"tap":tap}[sys.argv[1]]()
