"""Mirror all PoseSnap downloadable engine components to a Hugging Face repo.

Streams one file at a time (download -> verify exact size & SHA-256 -> upload -> delete)
so it runs cleanly on GitHub Actions (~14 GB free disk) or locally with minimal scratch space.
Idempotent: skips files already present in the target HF repo with matching size/SHA-256.
"""
from __future__ import annotations

import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import shutil
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
CATALOGUE_PATH = ROOT / "src-tauri" / "engine-catalogue.json.gz"

# Known moved upstream URLs so mirroring succeeds even before the catalogue is updated.
UPSTREAM_OVERRIDES: dict[str, list[str]] = {
    "280741fd09bc3f403ccff9967784c2a391b52d2c0742ae3efdb21d9f90cc1a01": [
        "https://huggingface.co/microsoft/moge-2-vitl-normal/resolve/645fabb53d03bef4aba84af20855c47b5dc0fe50/model.pt",
        "https://hf-mirror.com/microsoft/moge-2-vitl-normal/resolve/645fabb53d03bef4aba84af20855c47b5dc0fe50/model.pt",
    ],
}


def repo_path_for(component: dict, artifact: dict, item: dict) -> str:
    cid = component["id"]
    target = artifact.get("target")
    if target and not artifact.get("parts"):
        rel = target
        for root in component.get("roots", []):
            prefix = root.rstrip("/") + "/"
            if target.startswith(prefix):
                rel = target[len(prefix):]
                break
            if target == root:
                rel = PurePosixPath(target).name
                break
        return f"components/{cid}/{rel}"
    first_url = item["urls"][0]
    name = PurePosixPath(urllib.parse.urlparse(first_url).path).name
    return f"components/{cid}/{name}"


def collect_items(catalogue: dict, selected: set[str] | None) -> list[dict]:
    items: list[dict] = []
    seen_paths: set[str] = set()
    for component in catalogue["components"]:
        cid = component["id"]
        if selected and cid not in selected:
            continue
        if not component.get("artifacts"):
            continue
        for artifact in component["artifacts"]:
            entries = artifact.get("parts") or [artifact]
            for entry in entries:
                sha = entry["sha256"]
                urls = list(UPSTREAM_OVERRIDES.get(sha, []))
                for url in entry.get("urls", []):
                    if url not in urls:
                        urls.append(url)
                rpath = repo_path_for(component, artifact, entry)
                if rpath in seen_paths:
                    raise ValueError(f"Duplicate mirror path generated: {rpath}")
                seen_paths.add(rpath)
                items.append({
                    "component": cid,
                    "label": component["label"],
                    "repoPath": rpath,
                    "target": artifact.get("target"),
                    "size": int(entry["size"]),
                    "sha256": sha,
                    "urls": urls,
                })
    return items


def existing_repo_files(api, repo_id: str, repo_type: str) -> dict[str, dict]:
    info = api.repo_info(repo_id=repo_id, repo_type=repo_type, files_metadata=True)
    out: dict[str, dict] = {}
    for sibling in info.siblings or []:
        lfs = getattr(sibling, "lfs", None) or {}
        if isinstance(lfs, dict):
            lfs_sha = lfs.get("sha256")
            lfs_size = lfs.get("size")
        else:
            lfs_sha = getattr(lfs, "sha256", None)
            lfs_size = getattr(lfs, "size", None)
        out[sibling.rfilename] = {
            "size": lfs_size if lfs_size is not None else getattr(sibling, "size", None),
            "sha256": lfs_sha,
        }
    return out


def already_mirrored(remote: dict | None, size: int, sha256: str) -> bool:
    if not remote:
        return False
    if remote.get("sha256"):
        return remote["sha256"] == sha256 and remote.get("size") == size
    return remote.get("size") == size


def download_and_verify(urls: list[str], dest: Path, expected_size: int, expected_sha: str) -> str:
    errors: list[str] = []
    for url in urls:
        for attempt in range(1, 4):
            try:
                if dest.exists():
                    dest.unlink()
                req = urllib.request.Request(
                    url,
                    headers={"User-Agent": "PoseSnap-mirror-sync/1.0", "Accept-Encoding": "identity"},
                )
                hasher = hashlib.sha256()
                total = 0
                started = time.monotonic()
                with urllib.request.urlopen(req, timeout=60) as resp, dest.open("wb") as out:
                    cl = resp.headers.get("Content-Length")
                    if cl is not None and int(cl) != expected_size:
                        raise ValueError(f"Content-Length {cl} != expected {expected_size}")
                    while chunk := resp.read(4 * 1024 * 1024):
                        out.write(chunk)
                        hasher.update(chunk)
                        total += len(chunk)
                        if total > expected_size:
                            raise ValueError("Response exceeded expected size")
                if total != expected_size:
                    raise ValueError(f"Downloaded {total} bytes != expected {expected_size}")
                digest = hasher.hexdigest()
                if digest != expected_sha:
                    raise ValueError(f"SHA-256 mismatch: {digest} != {expected_sha}")
                elapsed = max(time.monotonic() - started, 0.01)
                mbps = (total / 1e6) / elapsed
                print(f"  Verified {total / 1e6:.1f} MB in {elapsed:.1f}s ({mbps:.1f} MB/s) from {url}", flush=True)
                return url
            except urllib.error.HTTPError as err:
                msg = f"{url} -> HTTP {err.code}"
                errors.append(msg)
                print(f"  WARN: {msg}", flush=True)
                if err.code in (401, 403, 404, 410):
                    break
                time.sleep(2 * attempt)
            except Exception as err:
                msg = f"{url} -> {err}"
                errors.append(msg)
                print(f"  WARN (attempt {attempt}/3): {msg}", flush=True)
                time.sleep(2 * attempt)
    raise RuntimeError("All upstream URLs failed:\n  " + "\n  ".join(errors))


def build_readme(repo_id: str, catalogue: dict, items: list[dict]) -> str:
    by_comp: dict[str, list[dict]] = {}
    for item in items:
        by_comp.setdefault(item["component"], []).append(item)
    lines = [
        "---",
        "license: other",
        "pretty_name: PoseSnap Engine & Model Mirror",
        "tags:",
        "- posesnap",
        "- 3d-pose",
        "- mirror",
        "---",
        "",
        f"# {repo_id}",
        "",
        "Official fallback mirror for **PoseSnap** portable runtimes and pinned model weights.",
        "Every file is SHA-256 verified against `src-tauri/engine-catalogue.json.gz`.",
        "Each upstream component remains subject to its original license (see `source` links below).",
        "",
        "| Component | Version | Files | Size (MB) | Upstream Source |",
        "| :--- | :--- | ---: | ---: | :--- |",
    ]
    for comp in catalogue["components"]:
        cid = comp["id"]
        if cid not in by_comp:
            continue
        size_mb = sum(i["size"] for i in by_comp[cid]) / 1e6
        src = comp.get("source") or "PoseSnap"
        lines.append(f"| `{cid}` ({comp['label']}) | {comp['version']} | {len(by_comp[cid])} | {size_mb:.1f} | {src} |")
    lines.append("")
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", default="AithaEzio/PoseSnap-Engines")
    parser.add_argument("--repo-type", choices=("dataset", "model"), default="dataset")
    parser.add_argument("--components", default="all", help="Comma-separated component IDs or 'all'")
    parser.add_argument("--local-root", type=Path, default=None, help="Optional local PoseSnap folder to reuse raw files")
    parser.add_argument("--dry-run", action="store_true")
    parser.add_argument("--summary-out", type=Path, default=None)
    args = parser.parse_args()

    catalogue = json.loads(gzip.decompress(CATALOGUE_PATH.read_bytes()))
    selected = None if args.components.strip().lower() in ("", "all") else {
        c.strip() for c in args.components.split(",") if c.strip()
    }
    items = collect_items(catalogue, selected)
    total_gb = sum(i["size"] for i in items) / 1e9
    print(f"Mirror plan: {len(items)} files ({total_gb:.2f} GB) -> {args.repo_type}:{args.repo}", flush=True)
    if args.dry_run:
        for item in items:
            print(f"  [{item['component']}] {item['repoPath']} ({item['size'] / 1e6:.1f} MB) <- {item['urls'][0]}")
        return 0

    token = os.environ.get("HF_TOKEN") or os.environ.get("HUGGING_FACE_HUB_TOKEN")
    from huggingface_hub import HfApi

    api = HfApi(token=token)
    api.create_repo(repo_id=args.repo, repo_type=args.repo_type, private=False, exist_ok=True)
    remote_files = existing_repo_files(api, args.repo, args.repo_type)

    uploaded = 0
    skipped = 0
    with tempfile.TemporaryDirectory(prefix="posesnap-mirror-") as tmp_str:
        tmp_dir = Path(tmp_str)
        for index, item in enumerate(items, 1):
            rpath = item["repoPath"]
            print(f"[{index}/{len(items)}] {rpath} ({item['size'] / 1e6:.1f} MB)", flush=True)
            if already_mirrored(remote_files.get(rpath), item["size"], item["sha256"]):
                print("  SKIP: already mirrored with matching size/SHA-256", flush=True)
                skipped += 1
                continue

            local_candidate = args.local_root / item["target"] if (args.local_root and item["target"]) else None
            staging = tmp_dir / "payload.bin"
            try:
                if local_candidate and local_candidate.is_file() and local_candidate.stat().st_size == item["size"]:
                    h = hashlib.sha256()
                    with local_candidate.open("rb") as src:
                        while chunk := src.read(4 * 1024 * 1024):
                            h.update(chunk)
                    if h.hexdigest() == item["sha256"]:
                        print(f"  Using verified local copy: {local_candidate}", flush=True)
                        upload_source = local_candidate
                    else:
                        download_and_verify(item["urls"], staging, item["size"], item["sha256"])
                        upload_source = staging
                else:
                    download_and_verify(item["urls"], staging, item["size"], item["sha256"])
                    upload_source = staging

                print(f"  Uploading to {args.repo}/{rpath}...", flush=True)
                api.upload_file(
                    path_or_fileobj=str(upload_source),
                    path_in_repo=rpath,
                    repo_id=args.repo,
                    repo_type=args.repo_type,
                    commit_message=f"Mirror {item['component']}: {PurePosixPath(rpath).name}",
                )
                uploaded += 1
            finally:
                if staging.exists():
                    staging.unlink()

        readme_path = tmp_dir / "README.md"
        readme_path.write_text(build_readme(args.repo, catalogue, items), encoding="utf-8")
        api.upload_file(
            path_or_fileobj=str(readme_path),
            path_in_repo="README.md",
            repo_id=args.repo,
            repo_type=args.repo_type,
            commit_message="Update PoseSnap mirror README",
        )

    final_info = api.repo_info(repo_id=args.repo, repo_type=args.repo_type)
    revision = final_info.sha
    prefix = f"datasets/{args.repo}" if args.repo_type == "dataset" else args.repo
    manifest = {
        "repo": args.repo,
        "repoType": args.repo_type,
        "revision": revision,
        "hfBaseUrl": f"https://huggingface.co/{prefix}/resolve/{revision}",
        "hfMirrorBaseUrl": f"https://hf-mirror.com/{prefix}/resolve/{revision}",
        "uploaded": uploaded,
        "skipped": skipped,
        "totalFiles": len(items),
        "files": [
            {
                "component": i["component"],
                "repoPath": i["repoPath"],
                "size": i["size"],
                "sha256": i["sha256"],
                "hfUrl": f"https://huggingface.co/{prefix}/resolve/{revision}/{i['repoPath']}",
                "hfMirrorUrl": f"https://hf-mirror.com/{prefix}/resolve/{revision}/{i['repoPath']}",
            }
            for i in items
        ],
    }
    if args.summary_out:
        args.summary_out.parent.mkdir(parents=True, exist_ok=True)
        args.summary_out.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")

    print(
        f"Done! uploaded={uploaded}, skipped={skipped}, revision={revision}\n"
        f"HF Base:        {manifest['hfBaseUrl']}\n"
        f"HF-Mirror Base: {manifest['hfMirrorBaseUrl']}",
        flush=True,
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
