"""Built-in base Genesis 8 and 9 facial profiles for offline .duf export fallback."""
import copy
import hashlib
import json
from functools import lru_cache
from urllib.parse import quote

from rigs import RIG_LABELS

EYE_LIMITS = {'XRotate': (-16.0, 16.0), 'YRotate': (-20.0, 20.0)}


def _driver_url(key, owner, prop):
    if owner.startswith('node:'):
        return f"name://@selection/{quote(owner[5:], safe='')}#{quote(prop, safe='')}:?value/value"
    target = owner[9:] if owner.startswith('modifier:') else key
    return f"name://@selection#{quote(target, safe='')}:?value/value"


@lru_cache(maxsize=4)
def _build_default_profile(rig_id):
    import expression

    if rig_id not in RIG_LABELS:
        raise ValueError('Unsupported Genesis generation')

    table = expression.G9 if rig_id == 'g9' else expression.G8
    seen = {}
    neg_drivers = set()
    for action in (*expression.ACTIONS, *expression.EXTRAS):
        for name, weight in table.get(action, []):
            if weight < 0:
                neg_drivers.add(name)

    drivers = []
    for action in (*expression.ACTIONS, *expression.EXTRAS):
        for name, _ in table.get(action, []):
            if name in seen:
                continue
            if name.startswith(('lEye.', 'rEye.', 'l_eye.', 'r_eye.')):
                node, prop = name.split('.', 1)
                owner = 'node:' + node
                lo, hi = EYE_LIMITS[prop]
            elif rig_id == 'g9':
                owner = 'modifier:' + name
                prop = 'Value'
                lo, hi = 0.0, 1.0
            else:
                owner = 'figure'
                prop = name
                lo = -1.0 if (name in neg_drivers or '-' in name) else 0.0
                hi = 1.0
            driver = dict(
                id=name,
                owner=owner,
                property=prop,
                label=name,
                min=lo,
                max=hi,
                default=0.0,
                locked=False,
                dependencies=[],
                url=_driver_url(name, owner, prop),
            )
            seen[name] = driver
            drivers.append(driver)

    mappings = []
    for action in (*expression.ACTIONS, *expression.EXTRAS):
        for name, weight in table.get(action, []):
            driver = seen.get(name)
            if not driver:
                continue
            mappings.append(dict(
                action=action,
                driver=driver['id'],
                weight=weight,
                region=expression.region(action),
            ))

    profile = dict(
        version=1,
        mappingVersion=9,
        rigId=rig_id,
        label=RIG_LABELS[rig_id],
        metadataSource='builtin',
        drivers=drivers,
        mappings=mappings,
        unsupported=[a for a in (*expression.ACTIONS, *expression.EXTRAS) if not any(m['action'] == a for m in mappings)],
        pairedGazeAxes=[],
        anatomy=dict(eyes=True, tongue=True),
    )
    profile['signature'] = hashlib.sha256(
        json.dumps(profile, sort_keys=True, separators=(',', ':')).encode()
    ).hexdigest()
    return profile


def default_profile(rig_id):
    return copy.deepcopy(_build_default_profile(rig_id))
