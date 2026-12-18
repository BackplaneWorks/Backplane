"""Pick the release baseline of a dev cut. Its exact build ID remains the commit."""
import re
import subprocess
import sys
from pathlib import Path


def version_key(version):
    # update/rel.rs and guard/appkeep.rs order prereleases by their two numbers.
    match = re.fullmatch(
        r"([0-9]{1,10})\.([0-9]{1,10})\.([0-9]{1,10})"
        r"(?:-(?:beta\.([0-9]{1,10})|nightly\.([0-9]{1,10})\.([0-9]{1,10})))?",
        version,
    )
    if match:
        major, minor, patch, beta, day, run = match.groups()
        return (int(major), int(minor), int(patch), not (beta or day),
                int(beta or day or 0), int(run or 0))


def baseline(root, commit):
    # Stable releases can live on a separate branch. Only count tags in this
    # build's history, and never go below a package bump already in the tree.
    manifest = (root / "native/host/Cargo.toml").read_text()
    package = re.search(r'^version = "([^"]+)"', manifest, re.MULTILINE)[1]
    tags = subprocess.check_output(
        ["git", "-C", root, "tag", "--merged", commit, "--list", "v[0-9]*"]
    ).decode("ascii", errors="replace").splitlines()
    versions = [package] + [tag[1:] for tag in tags]
    return max((v for v in versions if version_key(v)), key=version_key)


if __name__ == "__main__":
    print(baseline(Path(sys.argv[1]), sys.argv[2]))
