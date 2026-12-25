#!/usr/bin/env python3
"""Offline authoring checks; runtime Rust parser remains authoritative."""
import argparse
import json
import re
from pathlib import Path

GROUPS = {
    'categories': 'mice keyboards keypads gamepads headsets mouse-docks mouse-mats rgb-controllers accessories',
    'capabilities': 'polling-rate high-polling-rate smart-polling dpi sensitivity-stages on-the-fly-sensitivity sensitivity-clutch button-mapping snap-tap rgb-lighting chroma lighting-effects brightness idle-lighting smart-dimming battery oled scroll-wheel smart-reel calibration',
    'connections': 'wired wireless bluetooth',
    'platforms': 'windows macos linux',
}
KINDS = 'new-feature improvement bug-fix compatibility breaking-change information'.split()

def require(ok, message):
    if not ok:
        raise ValueError(message)

def fields(obj, required, optional=()):
    require(isinstance(obj, dict), 'Expected object')
    require(set(required) <= obj.keys() <= set(required) | set(optional), 'Missing or unknown fields')

def nonempty(s):
    return isinstance(s, str) and bool(s.strip())

def slug(s):
    return isinstance(s, str) and bool(re.fullmatch(r'[a-z0-9-]{1,80}', s))

def unique_object(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, f"Duplicate field: {key}")
        result[key] = value
    return result

def validate(raw, version):
    require(len(raw) <= 2*1024*1024, 'File exceeds 2 MiB')
    d = json.loads(raw, object_pairs_hook=unique_object)
    fields(d, ['schema_version','version','sections'], ['published_at','contributors'])
    require(type(d['schema_version']) is int and d['schema_version'] == 1, 'Unsupported schema')
    require(d['version'] == version.removeprefix('v').removeprefix('V'), 'Version mismatch')
    require(isinstance(d['version'], str) and re.fullmatch(r'(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?', d['version']), 'Invalid version')
    require(d.get('published_at') is None or isinstance(d['published_at'], str), 'Invalid date')
    require(isinstance(d.get('contributors', []), list) and all(nonempty(x) for x in d.get('contributors', [])), 'Invalid contributors')
    require(isinstance(d['sections'], list) and 1 <= len(d['sections']) <= 128, 'Invalid section count')
    ids = set()
    for s in d['sections']:
        fields(s, ['id','title','icon','changes'])
        require(slug(s['id']) and s['id'] not in ids and slug(s['icon']) and nonempty(s['title']), 'Invalid section')
        ids.add(s['id'])
        require(isinstance(s['changes'], list) and 1 <= len(s['changes']) <= 512, 'Invalid change count')
        for c in s['changes']:
            fields(c, ['text','type'], ['targets'])
            require(nonempty(c['text']) and c['type'] in KINDS, 'Invalid change')
            t = c.get('targets', {})
            fields(t, [], [*GROUPS, 'models'])
            for k, values in t.items():
                require(isinstance(values, list) and all(nonempty(x) for x in values), f'Invalid {k}')
                if k != 'models':
                    require(all(x in GROUPS[k].split() for x in values), f'Unknown {k}: {values}')
    return d

if __name__ == '__main__':
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('file', type=Path)
    p.add_argument('version')
    a = p.parse_args()
    try:
        validate(a.file.read_bytes(), a.version)
    except (ValueError, OSError, TypeError) as e:
        p.exit(1, f'Invalid changelog: {e}\n')
    print('Changelog authoring checks passed.')
