"""Narrow Publisher adjudication rules. Response comparison remains unchanged."""

import hashlib
import json
from pathlib import Path
import re
from collections import Counter
from copy import deepcopy

from replay_r4_report import batch_entries, echo_gap, json_key, param, result_flag

DATA = "Proved data difference"
GAP = "Product compatibility gap"
HISTORICAL = "Historical reference differs from pinned worker"
SNOMED_EDITION = re.compile(r"http://snomed\.info/sct/(\d+)/version/(\d{8})")
# Verified in the pinned edition databases' concept.display columns.
LOINC_REVISED_DISPLAYS = {
    "100719-4": (
        "Surgical oncology Discharge summary",
        "Surgical Oncology Discharge Summary",
    ),
    "64292-6": (
        "Release of information consent Document",
        "Release of Information Consent Document",
    ),
}
BCP47_TRANSLATIONS = {
    ("zh", "中文", "Chinese"),
    ("de-CH", "Deutsch (Schweiz)", "German (Switzerland)"),
    ("fr-CH", "Français (Suisse)", "French (Switzerland)"),
}


# Complete pinned Parameters on the historical and candidate editions, in that
# order. The proof covers only these response pairs and never changes matching.
NESTED_EDITION_PROOFS = {
    "inami.fhir.be.ereferral@release-3.0.0~hl7-be#65": "79ac1b22204718036c70a859dd578d9907c58007443ad56cb4dce51c921dbee5",
    "inami.fhir.be.ereferral@release-3.0.0~hl7-be#67": "d892dc8fe0a1f12fcbbc87040e94c6677b78f551f5ad8a011fb87cb4ed903ba8",
    "inami.fhir.be.ereferral@release-3.0.0~hl7-be#99": "190266d8b73941eca2b0ddb112736bfcf78e84004dd2466ccc7538af53964bab",
    "hl7.fhir.eu.health-data-api@eu-health-data-api-ballot-recon-auth~euridice-org#38": "ea8d407fd21e1769117618c42818b6033f1e3708634843ea246341b156bbbda9",
    "ch.fhir.ig.ch-core@issue451_ch_addr_2_country_prefix~hl7ch#123": "5ec3f66150a5e35344b8fdf2c97360d0ca2bd7f6e28c18b47989c771213bbe41",
    "iknl.fhir.r4.pzp@questionnaire-update~IKNL#73": "0f58047ec216f8eaeae2afe10fbb2b3999ec7440de6683a729d6b5827f19d8c8",
    "iknl.fhir.r4.pzp@questionnaire-update~IKNL#116": "bf3d517544ad555fc2782a1087fa7a229aa7864ac41b7be63231632bd5292f25",
}


def replacing(resource, edit):
    changed = deepcopy(resource)
    edit(changed)
    return changed


def display_gap(left, right):
    if result_flag(left) is not True or result_flag(right) is not True:
        return None
    system = param(left, "system", "valueUri")
    code = param(left, "code", "valueCode")
    reference = param(left, "display", "valueString")
    candidate = param(right, "display", "valueString")
    if not reference or not candidate or reference == candidate:
        return None

    def set_display(body):
        for item in body.get("parameter", []):
            if item == {"name": "display", "valueString": reference}:
                item["valueString"] = candidate

    if replacing(left, set_display) != right:
        return None
    # The pinned MIME provider defaults to the normalized code (cs-mimetypes.js
    # display); UCUM marks the code as the primary DISPLAY and its human names
    # as SYNONYM (cs-ucum.js designations).
    if system == "http://unitsofmeasure.org" and reference == code:
        return "UCUM validation returns a human-readable synonym instead of the primary code display"
    if system == "urn:ietf:bcp:13" and reference == code:
        return "MIME validation returns a media label instead of the normalized code display"
    # cs-lang.js exposes translated designations for these language/region names.
    if (
        system == "urn:ietf:bcp:47"
        and (code, reference, candidate) in BCP47_TRANSLATIONS
    ):
        return "BCP47 validation returns the English label instead of the recorded translated designation"
    return None


def batch_edition_delta(left, right):
    if result_flag(left) != result_flag(right):
        return False
    if not isinstance(result_flag(left), bool):
        return False

    # Restrict evidence to a version parameter or an explicit terminology
    # diagnostic in the entry. Each remaining typed field and its order must match.
    def version_sources(entry):
        version = param(entry, "version", "valueString")
        message = param(entry, "message", "valueString") or ""
        return set(SNOMED_EDITION.findall((version or "") + " " + message))

    editions = version_sources(left), version_sources(right)
    if any(len(e) != 1 for e in editions):
        return False
    (module, date), (new_module, new_date) = (next(iter(e)) for e in editions)
    if module != new_module or date == new_date:
        return False
    old_uri = f"http://snomed.info/sct/{module}/version/{date}"
    new_uri = f"http://snomed.info/sct/{module}/version/{new_date}"

    def project(entry):
        for item in entry.get("parameter", []):
            if item.get("name") in {"version", "message"} and isinstance(
                item.get("valueString"), str
            ):
                item["valueString"] = item["valueString"].replace(old_uri, new_uri)
            if item.get("name") == "issues":
                for issue in item.get("resource", {}).get("issue", []):
                    details = issue.get("details", {})
                    for obj, key in ((issue, "diagnostics"), (details, "text")):
                        if isinstance(obj.get(key), str):
                            obj[key] = obj[key].replace(old_uri, new_uri)

    return replacing(left, project) == right


def loinc_edition_delta(left, right):
    if result_flag(left) is not True or result_flag(right) is not True:
        return False
    if param(left, "system", "valueUri") != "http://loinc.org":
        return False
    if (
        param(left, "version", "valueString"),
        param(right, "version", "valueString"),
    ) != ("2.82", "2.83"):
        return False
    code = param(left, "code", "valueCode")
    displays = (
        param(left, "display", "valueString"),
        param(right, "display", "valueString"),
    )
    if displays[0] != displays[1] and LOINC_REVISED_DISPLAYS.get(code) != displays:
        return False

    def project(entry):
        for item in entry["parameter"]:
            if item == {"name": "version", "valueString": "2.82"}:
                item["valueString"] = "2.83"
            if displays[0] != displays[1] and item == {
                "name": "display",
                "valueString": displays[0],
            }:
                item["valueString"] = displays[1]

    return replacing(left, project) == right


def loinc_display_diagnostic_delta(left, right):
    if param(left, "system", "valueUri") != "http://loinc.org":
        return False
    version = param(left, "version", "valueString")
    if not version or version != param(right, "version", "valueString"):
        return False
    original = param(left, "message", "valueString") or ""
    revised = param(right, "message", "valueString") or ""
    prefix, separator, choices = original.partition(". Valid display is one of ")
    if not separator or not prefix.startswith("Wrong Display Name "):
        return False
    revised_prefix, separator, chosen = revised.partition(". Valid display is ")
    if not separator or prefix != revised_prefix:
        return False
    count, separator, alternatives = choices.partition(" choices: ")
    if not separator or not count.isdecimal() or int(count) < 2:
        return False
    original_choices, separator, languages = alternatives.partition(
        " (for the language(s) "
    )
    one_choice, revised_separator, revised_languages = chosen.partition(
        " (for the language(s) "
    )
    if not separator or not revised_separator or languages != revised_languages:
        return False
    if one_choice not in re.split(r", (?=')| or (?=')", original_choices):
        return False

    def project(entry):
        for item in entry["parameter"]:
            if item == {"name": "message", "valueString": original}:
                item["valueString"] = revised
            if item.get("name") == "issues":
                for issue in item.get("resource", {}).get("issue", []):
                    details = issue.get("details", {})
                    if (
                        issue.get("code") == "invalid"
                        and details.get("text") == original
                    ):
                        details["text"] = revised

    return replacing(left, project) == right


def batch_entry_evidence(left, right):
    return Counter(
        (
            "matched"
            if a == b
            else (
                "SNOMED edition identifier only"
                if batch_edition_delta(a, b)
                else (
                    "verified LOINC edition fields"
                    if loinc_edition_delta(a, b)
                    else (
                        "LOINC diagnostic display alternatives"
                        if loinc_display_diagnostic_delta(a, b)
                        else "other body differences"
                    )
                )
            )
        )
        for a, b in zip(batch_entries(left), batch_entries(right))
        if isinstance(a, dict) and isinstance(b, dict)
    )


# The digest binds the original request and both strict response projections.
# A different request, returned field or repeated parameter invalidates the proof.
PROJECTION_PROOFS = json.loads(
    Path(__file__).with_name("validation_projection_proofs.json").read_text()
)
PROJECTION_EXPLANATIONS = {
    "order-unknown": (GAP, "Standalone Coding reports its ValueSet nonmembership before its unavailable CodeSystem; pinned issue order matches history"),
    "unrelated-definition": (GAP, "Indeterminate membership adds an invalid listed code from another clause; pinned worker reports only the unavailable submitted system"),
    "unlisted-cap-single": ("Intentional policy or representation", "Unlisted CAP code is provably outside the explicit include; history and pinned worker treat the missing provider as blocking membership"),
    "listed-cap-single": (HISTORICAL, "CAP code is explicitly listed; both workers match the missing-provider rejection, while history adds a membership warning"),
    "version-summary": (HISTORICAL, "Same-session pinned worker matches the unknown-version issue and summary; history adds an unversioned missing-system sentence"),
    "paired-editions-with-historical-trace": (
        "Historical reference differs from pinned worker",
        "Both LOINC releases reproduce the validation fields; only the historical execution trace remains on 2.81",
    ),
    "paired-edition-batch": (DATA, "Pinned validation reproduces all ordered batch entries on each respective edition"),
    "paired-editions": (DATA, "Pinned worker reproduces the complete body on each respective edition"),
    "paired-display": (GAP, "Pinned worker keeps the same display on both editions; candidate selects another on the installed edition"),
    "paired-display-and-edition": (GAP, "LOINC display changes by edition; candidate still uses a different display than the pinned worker on 2.83"),
    "paired-inactive-diagnostic": ("Intentional policy or representation", "Installed-edition pinned diagnostics suggest verified inactive designations; candidate keeps only active labels"),
    "paired-fallback-note": (GAP, "Candidate omits the pinned default-language display note on the installed edition"),
    "paired-regional-labels": (GAP, "Candidate omits the pinned German regional display alternatives on installed LOINC 2.83"),
    "march-trace": ("Historical reference differs from pinned worker", "Both release-controlled bodies match the pinned worker; the March capture adds a historical execution trace"),
    "march-display": ("Historical reference differs from pinned worker", "Both release-controlled bodies match the pinned worker; the March capture returns a different active SNOMED description and a historical execution trace"),
    "march-clause-version": ("Historical reference differs from pinned worker", "Both release-controlled workers honor the explicit US 20230301 ValueSet include; the capture reports US 20250301 with a historical trace"),
    "march-old-projection": (GAP, "Earlier candidate differed from the installed worker on display or issues; independent March controls also establish historical display and trace differences"),
    "old-loinc-projection": (GAP, "Earlier candidate differed from the installed worker; recovered LOINC 2.81 controls attribute the historical trace separately"),
    "undefined-version": ("Intentional policy or representation", "The imported clause omits its version; history and pinned worker assert a mismatch with 'undefined', while the candidate identifies the unavailable submitted edition"),
    "batch-inactive": ("Intentional policy or representation", "Batch entries match singles; release identifiers and verified inactive display suggestions differ"),
    "selected-cbs": (HISTORICAL, "Pinned worker selects the CBS display on both International editions; history displays its SNOMED companion"),
    "unlisted-cap": ("Intentional policy or representation", "Explicit CAP list excludes the submitted code independently of the unavailable CodeSystem; history and pinned worker mark membership indeterminate"),
    "listed-cap": (HISTORICAL, "Both US editions reproduce the pinned missing-provider rejection; history changes version placement and membership diagnostics"),
    "loinc": ("Historical reference differs from pinned worker", "Both LOINC releases match the pinned rejection; history reports the edition at top level and repeats individual membership details in the summary"),
    "snomed": (HISTORICAL, "Both US editions reproduce the pinned rejection; history reports the edition at top level and repeats membership details in the summary"),
}


def classify_validation(original, left, right):
    """Return an attribution when stricter evidence isolates the whole difference."""
    if (
        left.get("resourceType") != "Parameters"
        or right.get("resourceType") != "Parameters"
    ):
        return None
    if (result_flag(left) is False and result_flag(right) is False
            and (param(left, "message", "valueString") or "").startswith("Unknown code '")
            and batch_edition_delta(left, right)):
        return DATA, "Identical unknown-code rejection except for the SNOMED edition in the diagnostic"
    case_id = f"{original.get('bid')}#{original.get('seq')}"
    if projection := PROJECTION_PROOFS.get(case_id):
        # A later candidate body can establish a different cause for the same
        # historical request while the old snapshot retains its disposition.
        groups = [projection] if isinstance(projection[0], str) else projection
        observed = json_key([original.get("req_body"), left, right])
        digest = hashlib.sha256(observed.encode()).hexdigest()
        for group, *digests in groups:
            if digest in digests:
                return PROJECTION_EXPLANATIONS[group]
    a, b = batch_entries(left), batch_entries(right)
    if a or b:
        if len(a) != len(b):
            return None
        evidence = batch_entry_evidence(left, right)
        if evidence["other body differences"] or evidence.total() != len(a):
            return None
        if evidence["matched"] == len(a):
            return None

        entries = iter(b)

        def transplant_batch_entries(body):
            for item in body.get("parameter", []):
                if item.get("name") == "validation":
                    item["resource"] = next(entries)

        if replacing(left, transplant_batch_entries) == right:
            if evidence["LOINC diagnostic display alternatives"]:
                if evidence["LOINC diagnostic display alternatives"] + evidence[
                    "matched"
                ] == len(a):
                    return (
                        GAP,
                        "Same-edition LOINC validation lists fewer alternative displays in diagnostics",
                    )
                return None
            if not evidence["verified LOINC edition fields"]:
                return (
                    DATA,
                    "Only the same-module SNOMED release identifier differs in batch entries",
                )
            return (
                DATA,
                "Only verified LOINC display and edition fields or SNOMED release identifiers differ in batch entries",
            )
        return None
    if reason := display_gap(left, right):
        return GAP, reason
    if (proof := NESTED_EDITION_PROOFS.get(case_id)) and hashlib.sha256(
        json_key([left, right]).encode()
    ).hexdigest() == proof:
        return DATA, "Nested Coding versions match the pinned worker on each respective edition"
    if echo_gap(original, left, right):
        return (
            GAP,
            "Coding echo adds the already reported resolved version to the original request",
        )
    return None
