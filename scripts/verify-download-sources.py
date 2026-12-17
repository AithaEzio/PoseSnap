"""Read-only availability checks; never downloads model bodies or uses credentials."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
import gzip
import json
from pathlib import Path
import urllib.error
import urllib.request

ROOT = Path(__file__).resolve().parents[1]


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--out',type=Path,required=True)
    parser.add_argument('--upstream-only',action='store_true')
    parser.add_argument('--require-all-mirrors',action='store_true')
    args=parser.parse_args()
    catalogue=json.loads(gzip.decompress((ROOT/'src-tauri/engine-catalogue.json.gz').read_bytes()))
    rows=[]
    for component in catalogue['components']:
        for artifact_idx, artifact in enumerate(component['artifacts']):
            for part_idx, item in enumerate(artifact.get('parts') or [artifact]):
                item_key=f"{component['id']}#{artifact_idx}.{part_idx}"
                for mirror_idx, url in enumerate(item['urls'], 1):
                    if args.upstream_only and url.startswith('https://github.com/AithaEzio/PoseSnap/'):
                        continue
                    rows.append(dict(component=component['id'],itemKey=item_key,mirrorIndex=mirror_idx,
                                     mirrorCount=len(item['urls']),url=url,expectedBytes=item['size']))
    def check(row):
        try:
            request=urllib.request.Request(row['url'],method='HEAD',headers={'User-Agent':'PoseSnap-component-verification/1.1.2','Accept-Encoding':'identity'})
            with urllib.request.urlopen(request,timeout=20) as response:
                size=response.headers.get('Content-Length')
                row.update(status=response.status,reportedBytes=int(size) if size else None,
                           passed=response.status==200 and (size is None or int(size)==row['expectedBytes']))
        except urllib.error.HTTPError as error:
            row.update(status=error.code,passed=False)
        except Exception as error:
            row.update(error=type(error).__name__,passed=False)
        return row
    with ThreadPoolExecutor(max_workers=8) as pool:
        results=list(pool.map(check,rows))
    by_item={}
    by_component={}
    for row in results:
        by_item.setdefault(row['itemKey'],[]).append(row)
        comp=by_component.setdefault(row['component'],dict(healthyMirrors=0,totalMirrors=0,failedMirrors=0))
        comp['totalMirrors']+=1
        if row['passed']:
            comp['healthyMirrors']+=1
        else:
            comp['failedMirrors']+=1
    all_mirrors_passed=all(r['passed'] for r in results)
    every_item_has_working_mirror=all(any(r['passed'] for r in group) for group in by_item.values())
    passed=all_mirrors_passed if args.require_all_mirrors else every_item_has_working_mirror
    report=dict(checkedUtc=datetime.now(timezone.utc).isoformat(),method='HEAD only; no credentials; no model bodies',
                passed=passed,allMirrorsPassed=all_mirrors_passed,everyItemReachable=every_item_has_working_mirror,
                componentHealth=by_component,checks=results)
    args.out.write_text(json.dumps(report,indent=2)+'\n',encoding='utf-8')
    print(json.dumps(dict(passed=report['passed'],allMirrorsPassed=all_mirrors_passed,
                          checked=len(results),components=len(by_component),
                          failures=[r for r in results if not r['passed']]),indent=2))
    return 0 if report['passed'] else 1


if __name__=='__main__':raise SystemExit(main())
