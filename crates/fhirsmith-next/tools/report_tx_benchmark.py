"""Collect authors' k6 cell summaries and generate FHIRsmith Next's local benchmark tables."""
import argparse
from collections import Counter
from hashlib import sha256
import json
from pathlib import Path
import re
import subprocess

CASES = {
    "FS01":"ValueSet and CodeSystem search", "LK01":"SNOMED lookup", "LK02":"LOINC lookup",
    "LK03":"Package CodeSystem lookup", "LK04":"RxNorm lookup", "LK05":"Unknown SNOMED lookup",
    "VC01":"SNOMED implicit ValueSet validation", "VC02":"SNOMED code and display",
    "VC03":"SNOMED hierarchy membership", "EX01":"SNOMED implicit paged expansion",
    "EX02":"SNOMED hierarchy filters", "EX03":"SNOMED text search", "EX04":"VSAC expansion",
    "EX05":"Intensional SNOMED expansion", "EX06":"Intensional RxNorm expansion",
    "EX07":"Multi-system text expansion", "EX08":"Combined SNOMED filters",
    "SS01":"SNOMED subsumption", "CM01":"SNOMED replacement translation",
    "CM02":"Package ConceptMap translation",
}


def audit_cases(directory):
    summary = {}
    for key in CASES:
        file = directory/f"{key}.log"
        if not file.is_file():
            continue
        rows = []
        for line in file.read_text().splitlines():
            try:
                event=json.loads(line)
                if event.get("source") == "console":
                    rows.append(json.loads(event["msg"]))
            except (ValueError, AttributeError):
                continue
        assert rows and len({r["i"] for r in rows})==len(rows), key
        statuses = Counter(r["status"] for r in rows)
        check_failures = Counter(check for row in rows for check in row["failures"])
        result = {"queries":len(rows), "http_statuses":dict(statuses),
                  "inputs_failing_any_original_check":sum(bool(r["failures"]) for r in rows),
                  "assertion_failures":dict(check_failures)}
        if key=="SS01":
            result["decision_pairs"] = dict(Counter(
                f"expected {r['entry']['expected']}; returned {r.get('outcome')}" for r in rows))
            result["decision_matches"]=sum(r["entry"]["expected"]==r.get("outcome") for r in rows)
        if key in ("VC01","VC02","VC03"):
            result["results"]=dict(Counter(str(r.get("result")) for r in rows))
        if key=="FS01":
            result["bad_query_parameters"] = dict(Counter(
                ",".join(sorted(r["entry"]["params"])) for r in rows if r["status"]!=200))
            result["error_messages"] = dict(Counter(r.get("issue") for r in rows if r["status"]!=200))
        if key=="SS01":
            result["mismatches"]=[dict(**r["entry"],returned=r.get("outcome")) for r in rows
                                  if r["entry"]["expected"]!=r.get("outcome")]
        summary[key]=result
    return summary


def quality_row(label, cell):
    passed, failed = cell["checks_pass"], cell["checks_fail"]
    return (f"| {label} | {cell['vus']} | {cell['throughput']:.1f} | {cell['duration']['p95']:.2f} "
            f"| {cell['error_rate']*100:.2f}% | {failed:,} / {passed+failed:,} "
            f"({100*failed/(passed+failed):.2f}%) |")


def fs01_retest(directory, original):
    relative = Path("published/results/retest/fhirsmith-next")
    preflight = json.loads((directory/relative/"preflight.json").read_text())["tests"]["FS01"]
    if preflight["status"] != "pass":
        raise ValueError("The retest's published FS01 preflight did not pass")
    cells = [json.loads((directory/relative/f"benchmark/FS01_vus{v}.json").read_text()) for v in (1,10,50)]
    assert [c["vus"] for c in cells] == [1,10,50] and all(c["test"]=="FS01" and c["iterations"]>0 for c in cells)
    audit = audit_cases(directory/"audit")["FS01"]
    pool = json.loads((directory/"published/k6/pools/fhir-search/requests.json").read_text())
    observed = []
    for line in (directory/"audit/FS01.log").read_text().splitlines():
        try:
            event=json.loads(line)
            if event.get("source")=="console":
                observed.append(json.loads(event["msg"]))
        except (ValueError, AttributeError):
            continue
    assert [r["i"] for r in observed] == list(range(len(pool)))
    assert [r["entry"] for r in observed] == pool and len(pool)==1800
    assert (directory/"manifest.json").read_bytes()==(original/"manifest.json").read_bytes()
    return {"case":"FS01","candidate_sha256":sha256((directory/"server").read_bytes()).hexdigest(),
            "artifact_directory":directory.name,"manifest_sha256":sha256((directory/"manifest.json").read_bytes()).hexdigest(),
            "preflight":preflight,"cells":cells,"full_pool":audit,
            "full_pool_checks":{"assertions":2*len(pool),"failed":sum(len(r["failures"]) for r in observed)}}


def cm_retest(directory, original):
    profiles=directory/"published/results/retest/fhirsmith-next"
    statuses=json.loads((profiles/"preflight.json").read_text())["tests"]
    assert set(statuses)=={"CM01","CM02"} and all(test["status"]=="pass" for test in statuses.values())
    assert (directory/"manifest.json").read_bytes()==(original/"manifest.json").read_bytes()
    result=json.loads((directory/"oracle/map-audit-summary.json").read_text())
    cases=[]
    for name in ("CM01","CM02"):
        cells=[json.loads((profiles/f"benchmark/{name}_vus{v}.json").read_text()) for v in (1,10,50)]
        assert all(c["test"]==name and c["iterations"]>0 for c in cells)
        cases.append({"case":name,"preflight":statuses[name],"cells":cells,"source_oracle":result[name]})
    return {"candidate_sha256":sha256((directory/"server").read_bytes()).hexdigest(),
            "known_snomed":result["known_snomed"],"artifact_directory":directory.name,
            "package_inventory":json.loads((directory/"retest-packages.json").read_text()),"tests":cases}


def adjudication_report(path):
    """Only count exact source-supported negatives. Missing capture evidence stays visible."""
    import gzip
    from adjudicate_tx_benchmark import FIXTURE
    from tx_benchmark_sources import FILES, file_hash

    if path is None:
        return {'status':'unverified','reason':'No deterministic source-bound pool audit was supplied.'}
    with gzip.open(FIXTURE,'rt') as fh:
        fixture=json.load(fh)
    contents=path.read_bytes()
    audit=json.loads(gzip.decompress(contents) if contents.startswith(b'\x1f\x8b') else contents)
    if (audit.get('format')!=1 or audit.get('fixture_sha256')!=file_hash(FIXTURE)
            or audit.get('upstream')!=fixture['upstream']):
        raise ValueError('Unrecognized semantic audit or source expectation fixture')
    families={}
    seen=set()
    for case in FILES:
        facts=fixture['families'][case]['inputs']
        counts=Counter()
        for row in (r for r in audit['records'] if r['case']==case):
            key=row['entry_sha256']
            if (case,key) in seen:
                raise ValueError(f'Duplicate semantic evidence for {case} {key}')
            seen.add((case,key))
            fact=facts.get(key)
            bound=audit.get('source_binding')=='verified local launch' and audit.get('candidate_sha256')
            verdict=row['verdict']
            if verdict not in ('pass','fail','unverified'):
                raise ValueError(f'Unknown semantic verdict {verdict}')
            if not bound or fact is None:
                verdict='unverified'
            if row.get('reference_differences') and verdict=='pass':
                raise ValueError('Reference discrepancy reported as passed')
            counts[verdict]+=1
            counts['raw_inputs_failing']+=bool(row['raw_failed'])
            counts['reference_disagreements']+=bool(row.get('reference_differences'))
            if verdict=='pass' and row['raw_failed'] and not row.get('source_supported_raw_negative'):
                raise ValueError('Raw failure counted as a semantic pass without exact negative evidence')
            if row.get('source_supported_raw_negative'):
                expected=(fact and (fact.get('total')==0 if case.startswith('EX') else fact.get('result') is False))
                required=['has results'] if case.startswith('EX') else ['result true']
                if not (expected and bound and verdict=='pass' and row.get('status')==200 and row['raw_failed']==required):
                    raise ValueError('Negative exception does not match this input and decision')
                counts['source_supported_raw_negatives']+=1
        missing=sum((case,k) not in seen for k in facts)
        counts['unverified']+=missing
        families[case]={'expected_inputs':len(facts),'missing':missing,**counts}
    if any(r['case'] not in FILES for r in audit['records']):
        raise ValueError('Unknown case in source audit')
    state='fail' if any(x.get('fail') for x in families.values()) else (
        'unverified' if any(x.get('unverified') for x in families.values()) else 'pass')
    return {'status':state,'candidate_sha256':audit.get('candidate_sha256'),'source_binding':audit.get('source_binding'),
            'fixture_sha256':audit['fixture_sha256'],'response_ledger_sha256':file_hash(path),'families':families}


def attribute_timing(audit, measurements):
    cohorts={'original matrix':measurements['binary_sha256']}
    for name,label in [('fs01_retest','FS01 retest'),('concept_map_retest','CM retest')]:
        if name in measurements:
            cohorts[label]=measurements[name]['candidate_sha256']
    # Even identical executables do not prove what an unsampled timed request returned.
    audited=audit.get('candidate_sha256') if audit.get('source_binding')=='verified local launch' else None
    audit['timing_attribution']={k:('same executable; separate deterministic replay' if audited==v
                                    else 'unverified for this timing executable') for k,v in cohorts.items()}


def adjudication_markdown(result):
    if 'families' not in result:
        return '### Source-bound adjudication\n\nUnverified. '+result['reason']
    rows=['### Source-bound adjudication', '',
          f"An independent untimed replay scored this R4 executable (`{result['candidate_sha256']}`). "
          'The raw column counts requests failing an original assertion in this deterministic replay. '
          'The timed k6 assertion totals appear above.', '',
          '| Case | Expected inputs | Raw failures | Verified negative answers | Semantic pass | Fail | Unverified |',
          '|---|---:|---:|---:|---:|---:|---:|']
    for case,d in result['families'].items():
        rows.append(f"| {case} | {d['expected_inputs']} | {d.get('raw_inputs_failing',0)} | "
                    f"{d.get('source_supported_raw_negatives',0)} | {d.get('pass',0)} | "
                    f"{d.get('fail',0)} | {d.get('unverified',0)} |")
    diffs=result['families']['EX04'].get('reference_disagreements',0)
    rows+=['',f"EX04 had {diffs} discrepancies against the independent reference's total or ordered visible codes. "
           'For filtered positives, the reference uses a particular text-matching policy. '
           'A disagreement requires a source-level finding before it can certify a speed comparison. '
           'The SNOMED checks cover exact total, distinct returned codes, page size, served edition and eligibility of every member. '
           'Translation checks cover the boolean decision and the complete set of returned target systems, codes and equivalences, including authored unmatched entries. '
           '[Pinned expectations](benchmarks/tx-expectations.json.gz) · [Scorer](tools/adjudicate_tx_benchmark.py)']
    unknown=[key for key,value in result['timing_attribution'].items() if value.startswith('unverified')]
    same=[key for key in result['timing_attribution'] if key not in unknown]
    if unknown:
        labels=', '.join(unknown)
        rows+=['', 'Semantic attribution is unverified for these historical timing cohorts ('+labels+'). Their executable hashes differ from the audited candidate.']
    if same:
        rows+=['', 'The timed '+', '.join(same)+' used the audited executable. This audit checked a separate deterministic replay.']
    return '\n'.join(rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("json_output", type=Path)
    parser.add_argument("report", type=Path)
    parser.add_argument("--fs01-retest", type=Path)
    parser.add_argument("--cm-retest", type=Path)
    parser.add_argument("--adjudication", type=Path, help="Source-bound response ledger (default: RUN/adjudication.json if present)")
    args = parser.parse_args()
    repo = args.run / "upstream"
    path = repo / "results/local/fhirsmith-next"
    preflight = json.loads((path/"preflight.json").read_text())
    assert set(preflight["tests"]) == set(CASES)
    records = []
    table = ["| Case | Preflight | 1 VU | 10 VUs | 50 VUs |", "|---|---|---:|---:|---:|"]
    quality = []
    for key, title in CASES.items():
        outcome = preflight["tests"][key]
        test = repo/f"k6/{key[:2]}/{key}.js"
        filename, = re.findall(r"loadPool\('([^']+)'\)",test.read_text())
        pool = json.loads((repo/"k6/pools"/filename).read_text())
        row = {"case":key,"description":title,"pool":filename,"pool_size":len(pool),"preflight":outcome,"cells":[]}
        fields=[f"{key} · {title}",outcome["status"]]

        for vus in (1,10,50):
            file=path/f"benchmark/{key}_vus{vus}.json"
            if outcome["status"]!="pass":
                assert not file.exists()
                fields.append("—")
                continue
            cell=json.loads(file.read_text())
            assert cell["test"]==key and cell["vus"]==vus and cell["iterations"]>0
            row["cells"].append(cell)
            duration=cell["duration"]
            fields.append(f"{duration['p95']:.2f} / {cell['throughput']:.1f}")
            if key in {"FS01","EX02","EX04","EX05"}:
                quality.append(quality_row(f"{key} original",cell))
        table.append("| "+" | ".join(fields)+" |")
        if outcome["status"]=="skip":
            quality.append(f"| {key} original | — | — | — | skipped | — |")
        records.append(row)
    total=sum(c["iterations"] for r in records for c in r["cells"])
    numb=sum(len(r["cells"]) for r in records)
    obj={"method":"Round 0 cases, local replay; 5s warm-up and 30s per VU level",
         "upstream_commit":subprocess.check_output(["git","-C",str(repo),"rev-parse","HEAD"],text=True).strip(),
         "binary_sha256":sha256((args.run/"server").read_bytes()).hexdigest(),"iterations":total,
         "cells":numb,"edition_controls":(args.run/"semantic-controls.log").read_text().splitlines(),
         "untimed_pool_audit":audit_cases(args.run/"audit"),"environment":json.loads((args.run/"environment.json").read_text()),"tests":records}
    evidence=args.run.parent/"ex-indep/pinned.log"
    obj["pinned_expansion_controls"]={"artifact":"ex-indep/pinned.log","observations":[
        {"edition":edition,"filter":term,"total":int(total),"returned":int(returned)}
        for edition,term,total,returned in (line.split() for line in evidence.read_text().splitlines())]}
    assert len(obj["pinned_expansion_controls"]["observations"])==8
    if args.fs01_retest:
        obj["fs01_retest"]=fs01_retest(args.fs01_retest, args.run)
        quality.extend(quality_row("FS01 revised",cell) for cell in obj["fs01_retest"]["cells"])
    if args.cm_retest:
        obj["concept_map_retest"]=cm_retest(args.cm_retest,args.run)
        for case in obj["concept_map_retest"]["tests"]:
            quality.extend(quality_row(case["case"]+" revised",c) for c in case["cells"])
    ledger = args.adjudication or args.run / 'adjudication.json'
    obj['source_adjudication'] = adjudication_report(ledger if args.adjudication or ledger.exists() else None)
    attribute_timing(obj['source_adjudication'],obj)
    args.json_output.write_text(json.dumps(obj,indent=2)+"\n")
    header = "## Measured results"
    text = args.report.read_text().split("\n"+header,1)[0].rstrip()
    intro = (f"Completed {numb} cells and {total:,} iterations. Each table cell shows "
             "**p95 latency in milliseconds / requests per second**. Rates include all completed "
             "responses, including errors. The machine-readable record also contains p50, p99, "
             "mean, min, max, check counts and the HTTP error rate for each cell. "
             "[Local measurements](benchmarks/tx-benchmark.json)")
    parts=[text,header,intro,"\n".join(table)]
    parts += ["### Throughput and pooled checks",
              "Each row reports completed requests per second including failures, p95 latency, HTTP "
              "failure rate, and the number of failed assertions out of all assertions. An HTTP 200 "
              "expansion can still fail the nonempty-result assertion. The two translation cases "
              "were excluded at the original preflight. Their revised measurements appear separately.",
              "\n".join(["| Case | VUs | Requests/s | p95 (ms) | HTTP failures | Failed assertions / total |",
                         "|---|---:|---:|---:|---:|---:|",*quality])]
    if args.fs01_retest:
        retest=obj["fs01_retest"]
        result=retest["full_pool"]
        checks=retest["full_pool_checks"]
        parts+=["### Focused FS01 retest",
                f"The revised binary (`{retest['candidate_sha256']}`) ran the same published "
                "preflight, five-second warm-up and three 30-second cells against the byte-identical "
                "manifest. Its measurements are separate from the original 54-cell matrix. "
                f"A deterministic replay checked the request and index for every one of the {result['queries']:,} "
                f"pool entries. HTTP status counts were {dict(result['http_statuses'])}. "
                f"{checks['failed']:,} of {checks['assertions']:,} published assertions failed. "
                f"Raw artifacts reside in `../.agent-scratch/fhirsmith-next/runs/{retest['artifact_directory']}`."]
    audit=obj["untimed_pool_audit"]
    if audit:
        fs=audit["FS01"]
        assert fs["queries"]==1800 and fs["bad_query_parameters"]=={"_count,_summary":400}
        parts+=["### Untimed semantic checks",
                "A separate deterministic replay runs after timing. It retains the published request "
                "builders and per-case assertions, records each HTTP response, and checks subsumption "
                "against the result supplied in the authors’ input pool. The JSON record includes "
                "sample size, statuses and failed assertions for each case.",
                f"All 1,800 FS01 requests were replayed. The 400 `_summary=true` searches returned "
                f"HTTP 400. The remaining {fs['http_statuses'][200]:,} returned HTTP 200. "
                "The negative-search rate explains the pooled FS01 failures.",
                f"SS01 returned the pool’s expected relation for {audit['SS01']['decision_matches']} "
                f"of {audit['SS01']['queries']} inputs. Its published timed assertions check HTTP 200 "
                "and the Parameters resource type. The two differing labels are the same pair reversed. "
                "A recursive query of active is-a relationships found no ancestry in either direction "
                "between 773094000 and 723065009 in International 20260701. In International 20250201, "
                "773094000 was an ancestor of 723065009. The exact International 20260201 relationships "
                "could not be verified locally.",
                "VC01 and VC02 each returned true on all 2,000 entries in their respective code and "
                "code-and-display pools. The 279-entry package lookup pool also passed every direct check.",
                f"Nonempty-result checks failed for {audit['EX02']['inputs_failing_any_original_check']}/"
                f"{audit['EX02']['queries']} EX02 inputs, {audit['EX04']['inputs_failing_any_original_check']}/"
                f"{audit['EX04']['queries']} EX04 inputs and {audit['EX05']['inputs_failing_any_original_check']}/"
                f"{audit['EX05']['queries']} EX05 inputs. Each returned HTTP 200 with an empty expansion. "
                "EX02 and EX05 reduce to three condition pairs beneath SNOMED concept 74732009. "
                "Independent traversal and exact active attribute joins found zero members for all three "
                "pairs in both July 2026 and February 2025. EX04 filtered the VSAC ValueSet ending in "
                "1078.781 using “triptan”. Of 2,357 stored displays, 158 contain those letters and zero "
                "have a word beginning with them. This distinguishes substring matching from the "
                "server’s token-prefix behavior for this case.",
                "Pinned FHIRsmith independently returned zero members for each of the three SNOMED "
                "condition pairs on both International 20260701 and 20250201. With the same VSAC "
                "ValueSet and March 2026 RxNorm, it returned zero for “triptan” and a total of 76 "
                "for “sumatriptan”. The raw controls are in `../.agent-scratch/fhirsmith-next/runs/"
                "ex-indep/pinned.log`; all eight observations are included in the structured measurements."]
    if args.cm_retest:
        cm=obj["concept_map_retest"]
        parts+=["### ConceptMap retest",
                f"The revised binary (`{cm['candidate_sha256']}`) passed both original translation "
                "preflights and ran six 30-second cells with the published k6 scripts. The original "
                "54-cell matrix and preflight skips remain above. The manifest and package archives are "
                "the same. The revised package loader ingests the authored ConceptMap resources. "
                "The side-by-side table includes raw throughput and failed assertions for these cells.",
                "An independent audit sent all 228 CM01 and 430 CM02 requests in pool order. It compared "
                "each boolean result and the complete list of target systems, target codes and R4 "
                "equivalences against the International 20260701 association rows or the authored "
                "package maps. The CM01 known input 225983005 resolves to 441207001 in the native "
                "cache. The benchmark source comment names 40845000; its preflight checks only that "
                "translation succeeds.",
                "| Case | Pool | Positive source mappings | Expected negative | Exact decision and all targets |",
                *[f"| {t['case']} | {t['source_oracle']['queries']} | {t['source_oracle']['expected_positive']} | "
                  f"{t['source_oracle']['expected_negative']} | {t['source_oracle']['correct_decision_and_targets']} |" for t in cm["tests"]]]
        parts[-3:] = ["\n".join([parts[-3],"|---|---:|---:|---:|---:|",*parts[-2:]])]
        parts+=["The published timed checks require a positive result for every pool input. Six CM01 "
                "inputs lack a replacement row in the installed edition. Six CM02 IPS elements "
                "explicitly declare `unmatched` without a target code. Consequently a semantically "
                "correct negative result fails one timed assertion. Per-input evidence and the native "
                "source control are in `../.agent-scratch/fhirsmith-next/runs/"+cm["artifact_directory"]+
                "/oracle`. [Source-audit runner](tools/audit_tx_benchmark_maps.py)"]
    # Preserve the manually maintained published-server comparison when refreshing local results.
    prior=args.report.read_text()
    comparison=re.search(r"(?ms)^### Comparison with published servers\n.*?(?=^### |\Z)",prior)
    if comparison:
        parts.insert(4,comparison.group(0).strip())
    parts.append(adjudication_markdown(obj['source_adjudication']))
    args.report.write_text("\n\n".join(parts)+"\n")


if __name__=="__main__":
    main()
