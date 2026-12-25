#!/usr/bin/env bash
# Probe features listed in docs/not-implemented.md against <run-dir>/server with <run-dir>/manifest.json.
#   tools/feature_probes.sh <run-dir> > <run-dir>/probes/probes.txt   (uses the port in manifest.json: 19986)
set -u
D=$1; B=http://127.0.0.1:19986
ss -ltn | grep -q "127.0.0.1:19986 " && { echo "port busy"; exit 2; }
"$D/server" --manifest "$D/manifest.json" >"$D/probes/server.log" 2>&1 &
pid=$!
trap 'kill $pid 2>/dev/null' EXIT
for i in $(seq 1 600); do
  kill -0 $pid 2>/dev/null || { echo "server exited"; exit 3; }
  curl -fsS -m 2 -o /dev/null "$B/r4/metadata" 2>/dev/null && break
  sleep 0.5
done
echo "ready after $i polls"
p(){ name=$1; shift; echo "### $name"; echo "\$ curl $*"; curl -s -m 25 -w '\nHTTP %{http_code} %{content_type}\n' "$@" | head -c 700; echo; }
p xml-accept -H 'Accept: application/fhir+xml' "$B/r4/CodeSystem/\$lookup?system=http://loinc.org&code=8867-4"
p xml-format "$B/r4/metadata?_format=xml"
p xml-body -X POST -H 'Content-Type: application/fhir+xml' -d '<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="url"/><valueUri value="http://hl7.org/fhir/ValueSet/administrative-gender"/></parameter></Parameters>' "$B/r4/ValueSet/\$expand"
p r3 "$B/r3/metadata"
p closure -X POST -H 'Content-Type: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"name","valueString":"t1"}]}' "$B/r4/\$closure"
p related -X POST -H 'Content-Type: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[]}' "$B/r4/ValueSet/\$related"
p compare -X POST -H 'Content-Type: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[]}' "$B/r4/ValueSet/\$compare"
p hgvs "$B/r4/CodeSystem/\$validate-code?url=http://varnomen.hgvs.org&code=NM_005228.3:c.2369C%3ET"
p icd11-postcoord "$B/r4/CodeSystem/\$validate-code?url=http://id.who.int/icd/release/11/mms&code=XN109%262B5Z"
p icd11-lookup-property "$B/r4/CodeSystem/\$lookup?system=http://id.who.int/icd/release/11/mms&code=1A00&property=parent"
p icd11-foundation "$B/r4/CodeSystem/\$lookup?system=http://id.who.int/icd/entity&code=1435254666"
p omop "$B/r4/CodeSystem/\$lookup?system=https://fhir-terminology.ohdsi.org&code=1"
p ndc-lookup "$B/r4/CodeSystem/\$lookup?system=http://hl7.org/fhir/sid/ndc&code=0002-0013"
p ndc-11-digit "$B/r4/CodeSystem/\$validate-code?url=http://hl7.org/fhir/sid/ndc&code=10006000101"
p unii-lookup "$B/r4/CodeSystem/\$lookup?system=http://fdasis.nlm.nih.gov&code=362O9ITL9D"
p snomed-edition-translate -X POST -H 'Content-Type: application/fhir+json' -d '{"resourceType":"Parameters","parameter":[{"name":"sourceCoding","valueCoding":{"system":"http://snomed.info/sct","version":"http://snomed.info/xsct/31000003106","code":"86259008"}},{"name":"targetSystem","valueUri":"http://snomed.info/sct|http://snomed.info/sct/900000000000207008"}]}' "$B/r4/ConceptMap/\$translate"
