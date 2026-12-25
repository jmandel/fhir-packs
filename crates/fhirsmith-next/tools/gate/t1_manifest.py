# usage: t1_manifest.py OUT_MANIFEST PORT SESSION_DIR [official|replay]
# The server manifest of the gate runs: config/replay.t1.local.json with its paths made absolute, every edition taken
# by file name from the edition directory FHIRSMITH_EDITIONS (a symlink there is used as it is) with the sha256 of
# that file, supplement_index_dir set to SUPPLEMENTS and the listen port set. official (default): sessions in
# SESSION_DIR/sessions.sqlite, the OMOP and UNII editions added (the `omop` suite). replay: sessions in memory, no
# editions added. Fails, naming the files, if an edition is missing from the edition directory.
# Prints the editions used as [config path, file used] pairs.
# Inputs, each an overridable default:
#   CONFIG_ROOT         the checkout containing this script (reads CONFIG_ROOT/config/replay.t1.local.json)
#   MANIFEST_BASE       ~/hobby/fhirsmith-next/config (the manifest's relative paths resolve against it: ../state, ~/.fhir)
#   GATE_SCRATCH        ~/hobby/.agent-scratch/fhirsmith-next (base of the defaults below)
#   FHIRSMITH_SSD_CAS   ~/hobby/.tx-cas (two-tier CAS SSD root)
#   FHIRSMITH_EDITIONS  $FHIRSMITH_SSD_CAS/gate-editions (edition files)
#   SUPPLEMENTS         active CAS view supplements/ directory
#   SHA_CACHE           $GATE_OUT/sha-cache.json, GATE_OUT default $GATE_SCRATCH/gate; keyed by the resolved
#                       file path, size and mtime, so a changed or substituted file gets a new sha256
import hashlib, json, os, sys
from pathlib import Path

TOOLS = Path(__file__).resolve().parents[1]
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))
from tx_harness import paths as harness_paths

out, port, sess = Path(sys.argv[1]), sys.argv[2], Path(sys.argv[3])
mode = sys.argv[4] if len(sys.argv) > 4 else 'official'
if mode not in ('official', 'replay'): raise SystemExit(f'unknown mode {mode} (official|replay)')
env = os.environ.get
here = Path(env('MANIFEST_BASE', str(Path.home() / 'hobby/fhirsmith-next/config'))).resolve()
src = Path(env('CONFIG_ROOT', str(Path(__file__).resolve().parents[2]))) / 'config/replay.t1.local.json'
EDITIONS = harness_paths.editions_dir()
CACHE = Path(env('SHA_CACHE', str(harness_paths.gate_out_dir() / 'sha-cache.json')))
if not EDITIONS.is_dir(): raise SystemExit(f'edition directory {EDITIONS} (FHIRSMITH_EDITIONS) does not exist')

cas_manifest_shas = {}
cas_manifest_path = EDITIONS.resolve().parent / 'manifest.json'
if cas_manifest_path.is_file():
    try:
        cm = json.loads(cas_manifest_path.read_text())
        for entry in cm.get('editions', []):
            if isinstance(entry, dict) and entry.get('name') and entry.get('sha256'):
                cas_manifest_shas[entry['name']] = (entry['sha256'], entry.get('size'))
    except Exception:
        pass

m = json.loads(src.read_text())
def paths(obj):
    if isinstance(obj, str): return str(here / obj)
    return {k: paths(v) if k in ('path', 'source', 'receipt') else v for k, v in obj.items()}
for k in ('resources', 'r5_resources'):
    if k in m: m[k] = list(map(paths, m[k]))
for k in ('language_registry', 'media_type_registry', 'ucum_essence', 'ucum_common_enumeration'):
    if k in m: m[k] = paths(m[k])

cache = json.loads(CACHE.read_text()) if CACHE.exists() else {}
def sha256(f):
    real = f.resolve(); st = real.stat()
    cm_hit = cas_manifest_shas.get(f.name)
    if cm_hit and (cm_hit[1] is None or cm_hit[1] == st.st_size):
        return cm_hit[0]
    key = f'{real}|{st.st_size}|{st.st_mtime_ns}'
    if key not in cache:
        with open(real, 'rb') as h: cache[key] = hashlib.file_digest(h, 'sha256').hexdigest()
        CACHE.parent.mkdir(parents=True, exist_ok=True)
        CACHE.write_text(json.dumps(cache, indent=0))
    return cache[key]

wanted = [(e.get('path'), Path(e['path']).name, e.get('id')) for e in m['editions'] if 'path' in e]
if len(wanted) != len(m['editions']): raise SystemExit(f'{src}: an edition entry has no path')
if mode == 'official':  # task 109: the OMOP (CI subset) and UNII editions, so that the `omop` suite runs
    wanted += [(None, 'omop-20240716.db', None), (None, 'unii-2024-06-22.db', None)]
missing = [name for _, name, _ in wanted if not (EDITIONS / name).is_file()]
if missing: raise SystemExit(f'missing from {EDITIONS} (FHIRSMITH_EDITIONS): {" ".join(missing)}')
eds, used = [], []
for orig, name, id_ in wanted:
    f = EDITIONS / name
    new = {'path': str(f), 'sha256': sha256(f)}
    if id_: new['id'] = id_
    eds.append(new); used.append((orig, str(f)))
m['editions'] = eds
m['supplement_index_dir'] = str(harness_paths.supplements_dir())
m['session_db'] = ':memory:' if mode == 'replay' else str(sess / 'sessions.sqlite')
m['listen'] = '127.0.0.1:' + port
eco_reg = env('ECOSYSTEM_REGISTRY_URL', '').strip()
if eco_reg and eco_reg.lower() != 'off':
    m['ecosystem'] = {'registry_url': eco_reg}
out.write_text(json.dumps(m, indent=2))
print(json.dumps(used, indent=0))
