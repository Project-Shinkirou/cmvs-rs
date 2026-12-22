import copy
import json
from pathlib import Path
from snapshot import check, TAG, SHA

root = Path(__file__).resolve().parents[1]
repo = "Project-Shinkirou/cmvs-rs"
record = json.loads((root / ".shinki/release-attribution.json").read_bytes())
check(repo, TAG, record, root)
for owner, tag, fields in [
    ("Project-Shinkirou/another-core", TAG, {}),
    (repo, "0.2.2-shinki-6", {}),
    (repo, TAG, {"commit": "0" * 40}),
    (repo, TAG, {"ref_kind": "tag", "ref_name": "v0.2.2"}),
    (repo, TAG, {"repo": "https://github.com/another/cmvs-rs"}),
    (repo, TAG, {"ref_name": "other"}),
]:
    bad = copy.deepcopy(record)
    bad["upstream_identity"].update(fields)
    try:
        check(owner, tag, bad, root)
    except ValueError:
        continue
    raise AssertionError((owner, tag, fields))
print("snapshot accepted, six invalid allocations rejected")
