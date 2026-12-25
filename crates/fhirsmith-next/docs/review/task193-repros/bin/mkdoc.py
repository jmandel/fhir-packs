import json, sys, glob, os
out, D = sys.argv[1], sys.argv[2]
recs = {os.path.basename(f)[:-5]: json.load(open(f)) for f in glob.glob(out + "/*.json")}
# id -> (title, expected, result, [cases])
M = [
("001", "Stored-expansion ValueSet (no compose): `$expand` ignores `count`, `filter`, `activeOnly`", "Apply the parameters or return an error (FHIR valueset.html, stored expansions).", "Reproduced", ["001-count", "001-filter", "001-active"]),
("002", "`valueset-unclosed` extension emitted once per fragment include", "At most one `valueset-unclosed` on the expansion.", "Reproduced", ["002", "002-one"]),
("003", "Error lists a rejected `example` / `not-present` CodeSystem version as a valid version", "Do not offer the rejected version as valid.", "Reproduced", ["003-example", "003-notpresent", "003-absent"]),
("004", "`$subsumes` answers from nesting whatever `hierarchyMeaning` says", "Spec: subsumption follows the code system's semantics (see `hierarchyMeaning`); it does not prescribe an outcome for `part-of` / `grouped-by`.", "Reproduced (behaviour as described; whether it is wrong is a spec reading)", ["004-partof", "004-groupedby"]),
("006", "`$lookup` parent/child `description` ignores `displayLanguage`", "Parent description in the requested language, as the top-level display is.", "Reproduced", ["006-param", "006-header"]),
("007", "OMOP `$expand` puts `valueDate` in R5 `expansion.contains.property`", "R5 allows code, Coding, string, integer, boolean, dateTime, decimal there; not date.", "Reproduced", ["007"]),
("008", "`count=0` total ignores `activeOnly`", "Same total for `count=0` and `count>0`.", "Reproduced (185 vs 178)", ["008-count0", "008-count1000", "008-count0-all"]),
("009", "Imported value set rows lose `version` when the outer value set mixes versions", "Rows carry `version` whether the include is direct or by import.", "Reproduced", ["009", "009-direct"]),
("010", "ECL reverse flag with `116680003 |Is a|` matches nothing", "`* : R 116680003 = X` selects the concepts X is-a (its parents).", "Reproduced (0 vs 2 parents)", ["010-reverse", "010-parents", "010-forward", "010-children"]),
("012", "`designation-usage#display` designation missing from the list of valid displays", "The designation is listed among valid displays.", "Reproduced, narrower than the ledger says: the designation is accepted when sent as the display (`012`), but is left out of the valid-display list in the wrong-display message (`012-wrong`).", ["012", "012-wrong", "012-nouse"]),
("013", "SNOMED expression with only a term or definition-status prefix gets no `normalized-code`", "A `normalized-code` (and the not-in-normal-form note) as for other non-normal expressions.", "Reproduced", ["013-term", "013-status", "013-notnormal"]),
("015", "`$batch-validate-code` ignores `cache-id` sent as a body parameter", "Same handling as the `X-Cache-Id` header and as other operations.", "Reproduced, two ways: resources are not added to the cache, and a never-issued id is not rejected.", ["015-a1", "015-a2", "015-a3", "015-b1", "015-b2", "015-b3", "015-c1", "015-c2"]),
("016", "Wrong primitive type in a parameter: HTTP 500, or a number echoed as `valueCode`", "HTTP 400.", "Reproduced", ["016-url", "016-code"]),
("017", "R4 `ConceptMap/102` served without `product` on its 7 `unmatched` targets", "`product` preserved.", "Reproduced (package file has 93 targets with `product`; the served resource has 86; the 7 missing are the `unmatched` targets with no code)", ["017"]),
("018", "Circular import between `valueSet` and a `tx-resource` reports the value set as not found", "A circular-reference error.", "Reproduced", ["018"]),
("019", "MIME code with an empty parameter name is valid", "`result: false` (RFC 6838 section 4.3, RFC 2045).", "Reproduced", ["019"]),
("020", "Invalid filter values give HTTP 500", "HTTP 4xx.", "Reproduced (all three)", ["020-lang", "020-mime", "020-sct"]),
("021", "SNOMED include with only `expressions = false` expands to nothing", "All pre-coordinated concepts.", "Reproduced", ["021"]),
("022", "Supplement properties missing on LOINC, SNOMED CT, UCUM", "The supplement's property is returned, as it is for an ordinary CodeSystem.", "Reproduced for `$lookup`. Not shown for `$expand`: my `$expand` request did not return the property even for the ordinary CodeSystem, so it shows nothing either way. The `urn:ietf:rfc:3986` part of the claim is not shown.", ["022-loinc", "022-sct", "022-ucum", "022-inline", "022-exp-loinc", "022-exp-inline", "022-exp-uri"]),
("023", "`count=0` total double-counts overlapping includes", "Total 4.", "Reproduced (6 vs 4)", ["023-count0", "023-count100"]),
("024", "`concept generalizes` filter not supported on CodeSystem resources", "Feature request, not a defect.", "Reproduced", ["024"]),
("026", "`GET ValueSet/$compare` returns HTTP 500", "A comparison, or HTTP 4xx.", "Reproduced", ["026"]),
("027", "`CodeSystem/{id}/$subsumes` on an unknown id: issue code `not found` (with a space)", "`not-found`.", "Reproduced", ["027"]),
("028", "R5 `$translate` product part is empty", "`attribute` and value from `target.product`.", "Reproduced", ["028"]),
("029", "`count=0` total ignores `excludeNotForUI`", "Total 3.", "Reproduced (4 vs 3)", ["029-count0", "029-count100"]),
("030", "`activeOnly=true` with a text `filter` returns an inactive concept", "No inactive rows.", "Reproduced", ["030", "030-nofilter"]),
("031", "SNOMED expression `$lookup` returns refinement attributes not asked for", "Only the requested properties.", "Reproduced", ["031"]),
("032", "Fragment CodeSystem without a version: message says `version 'null'`", "No version text.", "Reproduced", ["032"]),
("033", "UCUM `1`: the same valid display listed twice", "One choice.", "Reproduced", ["033"]),
("034", "`$closure` displays ignore a supplement's Spanish designations", "Spanish displays, as `$lookup` gives with the same supplement.", "Reproduced for `$closure` (with and without a top-level `language` on the supplement). `$lookup` with the same resources does use the supplement designation, so the fault does not reach every display path.", ["034-closure-nolang-1", "034-closure-nolang-2", "034-closure-lang-1", "034-closure-lang-2", "034-nolang", "034-lang", "034-display"]),
("035", "MIME parameters split inside quoted strings", "Quoted value kept whole.", "Reproduced", ["035"]),
("036", "`$translate` accepts a ConceptMap with an unknown `modifierExtension`", "Rejected, as `$expand` rejects a ValueSet with one.", "Reproduced", ["036", "036-expand"]),
("037", "`child exists false` returns parents when the CodeSystem declares a `child` property", "Contested: upstream may intend a declared property to take precedence.", "Reproduced (behaviour as described)", ["037", "037-undeclared"]),
("038", "`url|` and `|version` accepted as version rules; no `|` gives HTTP 500", "HTTP 400 for all three.", "Reproduced", ["038-emptyver", "038-emptyurl", "038-nopipe"]),
("039", "ECL: unspaced dotted attribute rejected; chained `MINUS` without brackets accepted", "`A.B` is valid ECL; chained `MINUS` needs brackets.", "Reproduced (both)", ["039-dot-unspaced", "039-dot-spaced", "039-minus-chain"]),
("041", "VCL parser: `urn:` rejected; `(system)` lost before a bracketed filter; nested exclusion applied to the whole value set", "a, b, e are faults. c and d are recorded as observed; the VCL specification has not been read.", "Reproduced (a, b, e); c and d behave as described", ["041a", "041b", "041b-control", "041c", "041d", "041e"]),
]
def curl(r):
    base = "$BASE" if r["rel"] == "root" else "$BASE/" + r["rel"]; path = r["path"].replace("(server root)", "")
    h = "".join(f" -H '{k}: {v}'" for k, v in r["headers"].items())
    if r["body"] is None: return f"curl -s '{base}{path}'{h}"
    return f"curl -s -X POST '{base}{path}' -H 'Content-Type: application/fhir+json'{h} -d @requests/{r['id']}.json"
L = []; n = 0
for id, title, expd, result, cases in M:
    L += [f"## {id}. {title}", "", f"- Result: {result}", f"- Expected: {expd}", ""]
    for cid in cases:
        r = recs[cid]; n += 1
        if r["body"] is not None: json.dump(r["body"], open(f"{D}/requests/{cid}.json", "w"), indent=1)
        json.dump(r["response"], open(f"{D}/responses/{cid}.json", "w"), indent=1)
        o = r["observed"]; o = o if len(o) <= 520 else o[:520] + " …"
        L += [f"`{cid}`" + (f" ({r['note']})" if r["note"] else ""), "", "```", curl(r), f"HTTP {r['status']}  {o}", "```", ""]
open(D + "/_cases.md", "w").write("\n".join(L)); print(len(M), "issues", n, "requests")
