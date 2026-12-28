"""Bind the helper to a GitHub-hosted main build and this checkout's inputs."""
import hashlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import zipfile
import zlib

REPO = "BackplaneWorks/Backplane"
WORKFLOW = ".github/workflows/step-helper.yml"
MANIFEST = "step-manifest.json"
INPUTS = (WORKFLOW, "scripts/build-occt.sh", "scripts/build-step2glb.sh",
          "scripts/restore-mesher.py", "native/step2glb")
LIMIT = 128 * 1024**2


def api(path):
    return subprocess.check_output(["gh", "api", f"repos/{REPO}/{path}"], timeout=45)


def inputs():
    # Use committed blobs so Git's Windows checkout line endings do not matter.
    records = subprocess.check_output(["git", "ls-tree", "-rz", "HEAD", "--", *INPUTS])
    files = {}
    for record in records.decode().rstrip("\0").split("\0"):
        info, path = record.split("\t", 1)
        mode, kind, sha = info.split()
        if kind != "blob" or mode not in ("100644", "100755"):
            raise ValueError("unexpected build input")
        files[path] = [mode, sha]
    return files


def key(target, files):
    digest = hashlib.sha256(json.dumps(files, sort_keys=True).encode()).hexdigest()
    image = os.environ["ImageOS"]
    if not re.fullmatch(r"[a-zA-Z0-9._-]+", image):
        raise ValueError("unknown image")
    return f"step-v2-{target}-{image}-{digest}"


def manifest(name, run_id, sha, binary):
    # The attested bytes bind the target and input set to one binary and run.
    return json.dumps(dict(key=name, run=run_id, commit=sha,
                           sha256=hashlib.sha256(binary).hexdigest()), sort_keys=True).encode()


def find_artifact(name):
    listing = json.loads(api(f"actions/artifacts?name={name}&per_page=100"))
    for item in listing["artifacts"]:
        origin = item.get("workflow_run") or {}
        if (item["name"] != name or item["expired"] or origin.get("head_branch") != "main"
                or origin.get("head_repository_id") != int(os.environ["GITHUB_REPOSITORY_ID"])
                or origin["repository_id"] != origin["head_repository_id"]):
            continue
        run = json.loads(api("actions/runs/%d" % origin["id"]))
        if (run["id"] == origin["id"] and run["event"] in ("schedule", "push")
                and run["conclusion"] == "success" and run["path"] == WORKFLOW
                and run["head_branch"] == "main" and run["head_sha"] == origin["head_sha"]
                and re.fullmatch("[0-9a-f]{40}", run["head_sha"])
                and run["head_repository"]["full_name"] == run["repository"]["full_name"] == REPO):
            item["attempt"] = run["run_attempt"]
            item["event"] = run["event"]
            return item
    return None


def verify_inputs(sha, files):
    tree = json.loads(api(f"git/trees/{sha}?recursive=1"))
    actual = {f["path"]: [f["mode"], f["sha"]] for f in tree["tree"]
              if f["type"] != "tree" and (f["path"] in INPUTS or f["path"].startswith("native/step2glb/"))}
    if tree["truncated"] or actual != files:
        raise ValueError("producer workflow or source inputs differ")


def verify_attestation(payload, item):
    origin = item["workflow_run"]
    sha = origin["head_sha"]
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / MANIFEST
        path.write_bytes(payload)
        result = subprocess.run(["gh", "attestation", "verify", str(path), "--repo", REPO,
                        "--signer-workflow", f"{REPO}/{WORKFLOW}", "--signer-digest", sha,
                        "--source-ref", "refs/heads/main", "--source-digest", sha,
                        "--predicate-type", "https://slsa.dev/provenance/v1",
                        "--deny-self-hosted-runners", "--format", "json"],
                       stdout=subprocess.PIPE, check=True, timeout=60)
    # A digest may have attestations from multiple attempts. Check the signed
    # certificate fields on the verified result, never an unverified bundle.
    invocation = f"https://github.com/{REPO}/actions/runs/{origin['id']}/attempts/{item['attempt']}"
    for entry in json.loads(result.stdout):
        cert = entry["verificationResult"]["signature"]["certificate"]
        if (cert["runInvocationURI"] == invocation and cert["buildTrigger"] == item["event"]
                and cert["sourceRepositoryIdentifier"] == os.environ["GITHUB_REPOSITORY_ID"]):
            return
    raise ValueError("attestation does not identify this producer run")


def unpack(item, data, dest, name):
    if len(data) > LIMIT or item["digest"] != "sha256:" + hashlib.sha256(data).hexdigest():
        raise ValueError("artifact digest mismatch")
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        if (sorted(archive.namelist()) != sorted([dest.name, MANIFEST])
                or not 0 < archive.getinfo(dest.name).file_size < LIMIT
                or not 0 < archive.getinfo(MANIFEST).file_size < 4096):
            raise ValueError("unexpected helper archive contents")
        binary = archive.read(dest.name)
        payload = archive.read(MANIFEST)
    origin = item["workflow_run"]
    if payload != manifest(name, origin["id"], origin["head_sha"], binary):
        raise ValueError("helper or build identity mismatch")
    verify_attestation(payload, item)
    # No extraction of archive paths. Publish only after every check passes.
    dest.parent.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dest.parent) as tmp:
        staged = Path(tmp) / dest.name
        staged.write_bytes(binary)
        staged.chmod(0o755)
        staged.replace(dest)


def output(line):
    with open(os.environ["GITHUB_OUTPUT"], "a") as out:
        print(line, file=out)


def main(mode, target, dest):
    if mode == "prepare":
        name = key(target, inputs())
        (dest.parent / MANIFEST).write_bytes(manifest(
            name, int(os.environ["GITHUB_RUN_ID"]), os.environ["GITHUB_SHA"], dest.read_bytes()))
        output("key=" + name)
        return
    if mode != "restore" or os.environ["GITHUB_REPOSITORY"] != REPO:
        return
    try:
        files = inputs()
        name = key(target, files)
        item = find_artifact(name)
        if item is None:
            print("No matching STEP helper, building from source")
            return
        verify_inputs(item["workflow_run"]["head_sha"], files)
        unpack(item, api("actions/artifacts/%d/zip" % item["id"]), dest, name)
    except (OSError, ValueError, TypeError, KeyError, subprocess.SubprocessError,
            zipfile.BadZipFile, zlib.error, RuntimeError) as error:
        print("::warning::STEP verification unavailable or rejected, building from source", type(error).__name__)
        return
    print("Verified STEP helper from main run", item["workflow_run"]["id"])
    output("restored=true")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2], Path(sys.argv[3]))
