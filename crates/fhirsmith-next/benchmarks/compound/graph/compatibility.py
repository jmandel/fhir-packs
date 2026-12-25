"""Expose a pre-existing version-specific ill-typed numeric/concept collision."""

import argparse
import http.client
import json
from pathlib import Path
import sys
from graph_bench import connect, prop


def main():
    p = argparse.ArgumentParser()
    for k in ["repo", "manifest", "baseline", "unguarded", "candidate", "out"]:
        p.add_argument("--" + k, type=Path, required=True)
    a = p.parse_args()
    a.out.mkdir(parents=True, exist_ok=True)
    sys.path.insert(0, str(a.repo / "tools"))
    import architecture_fixtures as af
    from replay_r4_report import canonical

    ed = next(
        e
        for e in json.loads(a.manifest.read_text())["editions"]
        if "sct-intl" in e["path"]
    )
    db = connect(Path(ed["path"]))
    literal = "1142135004"
    ss = "371145003"
    rhs = ["138875005", "48176007"]
    table = db.execute(
        """SELECT c.concept_id,p.value_kind,l.group_id,l.value FROM concept c JOIN concept_literal l USING(concept_id)
                        JOIN property_def p USING(property_id) WHERE c.code=? AND p.code=? AND l.active""",
        (ss, literal),
    ).fetchall()
    ids = db.execute(
        "select concept_id,code from concept where code IN (?,?)", rhs
    ).fetchall()
    typed_rows = db.execute(
        """SELECT a.target_id FROM concept c JOIN concept_link a ON c.concept_id=a.source_id
      JOIN property_def p USING(property_id) JOIN concept t ON t.concept_id=a.target_id
      WHERE c.code=? AND p.code=? AND t.code IN (?,?) AND a.active""",
        [ss, literal, *rhs],
    ).fetchall()
    assert table and not typed_rows
    data = af.expand(
        [
            dict(
                system="http://snomed.info/sct",
                filter=[
                    dict(
                        property="constraint",
                        op="=",
                        value=f"{ss} : {literal} = (" + " OR ".join(rhs) + ")",
                    )
                ],
            )
        ],
        ("count", "valueInteger", 1000),
    )
    manifest = a.out / "manifest.json"
    manifest.write_text(json.dumps(dict(editions=[ed], resources=[])))
    bodies = {}
    for label in ["baseline", "unguarded", "candidate"]:
        dest = a.out / label
        dest.mkdir(exist_ok=True)
        with af.server(getattr(a, label).absolute(), manifest, dest) as port:
            conn = http.client.HTTPConnection("127.0.0.1", port)
            conn.request(
                "POST",
                "/r4/ValueSet/$expand",
                json.dumps(data),
                {"Content-Type": "application/fhir+json"},
            )
            resp = conn.getresponse()
            bodies[label] = dict(
                status=resp.status,
                body=canonical(json.loads(resp.read()), "ValueSet/$expand"),
            )
            conn.close()
    assert bodies["baseline"] == bodies["candidate"]
    assert (
        bodies["baseline"]["body"]["expansion"]["total"] == 1
        and bodies["unguarded"]["body"]["expansion"]["total"] == 0
    )
    (a.out / "results.json").write_text(
        json.dumps(
            dict(
                request=data,
                typed_edges=typed_rows,
                literal_rows=table,
                rhs_ordinals=ids,
                responses=bodies,
            ),
            indent=1,
        )
    )


if __name__ == "__main__":
    main()
