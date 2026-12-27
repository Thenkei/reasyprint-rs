#!/usr/bin/env bash
# Independent conformance check: renders the committed conformance documents
# (tests/conformance/*.html) and validates the PDFs with veraPDF, the
# reference PDF/A and PDF/UA validator. reasyprint only refuses documents
# that krilla's built-in validator rejects; this script checks that the
# files it accepts really conform.
#
# Usage:
#   scripts/verapdf.sh [--render-only] [OUT_DIR]
#
#   OUT_DIR        where PDFs and reports go (default: target/conformance)
#   --render-only  render the documents and stop, without veraPDF
#
# Environment:
#   REASYPRINT     renderer binary (default: target/release/reasyprint,
#                  built with `cargo build --release` when missing)
#   VERAPDF        veraPDF CLI command (default: `verapdf` on PATH, else
#                  the Docker image below)
#   VERAPDF_IMAGE  Docker image used when no CLI is available
#                  (default: verapdf/cli:latest)
#
# Each document is rendered three times:
#   NAME.pdfa-2b.pdf             --pdf-variant pdf/a-2b          checked as 2b
#   NAME.pdfa-2b-ua-1.pdf        --pdf-variant pdf/a-2b+pdf/ua-1 checked as 2b and ua1
#   NAME.pdfa-2b-ua-1.raw.pdf    the same with --compression none, checked as
#                                2b and ua1 (uncompressed content streams)
# Each document of the public benchmark corpus (bench/corpus/*.html) is
# rendered once, as corpus-NAME.pdfa-2b-ua-1.pdf, and checked as 2b and ua1.
# The creation date PDF/A requires comes from each document's
# <meta name="dcterms.created">, which exercises that path too.
#
# The script fails when a document renders with a warning, when veraPDF
# reports a non-compliant file, or when veraPDF fails or returns fewer
# reports than files. Both the exit code and the XML report are checked:
# veraPDF exits 0 when every file conforms, 1 when one does not, and 2-10
# on errors (bad parameters, parse failures, out of memory...).
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
render_only=false
out_dir=""
for arg in "$@"; do
  case $arg in
    --render-only) render_only=true ;;
    -h | --help) sed -n '2,36p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    -*) echo "unknown option: $arg" >&2; exit 2 ;;
    *) out_dir=$arg ;;
  esac
done
out_dir=${out_dir:-$root/target/conformance}
mkdir -p "$out_dir/reports"
out_dir=$(cd "$out_dir" && pwd)

reasyprint=${REASYPRINT:-$root/target/release/reasyprint}
if [[ ! -x $reasyprint ]]; then
  (cd "$root" && cargo build --release --locked)
fi

# ---- render ----------------------------------------------------------------

pdfa_files=()    # validated as PDF/A-2b
ua_files=()      # validated as PDF/A-2b and PDF/UA-1
shopt -s nullglob
documents=("$root"/tests/conformance/*.html)
if ((${#documents[@]} == 0)); then
  echo "no documents in tests/conformance" >&2
  exit 1
fi

render() { # render HTML PDF VARIANT [EXTRA ARGS...]
  local warnings
  if ! warnings=$("$reasyprint" "$1" "$2" --pdf-variant "$3" "${@:4}" 2>&1); then
    echo "FAIL render $(basename "$1") as $3:" >&2
    echo "$warnings" >&2
    exit 1
  fi
  # Conformance documents must be clean: a warning means something was
  # dropped or approximated, so the file would not test what it claims.
  if [[ -n $warnings ]]; then
    echo "FAIL $(basename "$1") rendered with warnings as $3:" >&2
    echo "$warnings" >&2
    exit 1
  fi
  echo "rendered $(basename "$2")"
}

for html in "${documents[@]}"; do
  name=$(basename "$html" .html)
  render "$html" "$out_dir/$name.pdfa-2b.pdf" pdf/a-2b
  render "$html" "$out_dir/$name.pdfa-2b-ua-1.pdf" pdf/a-2b+pdf/ua-1
  render "$html" "$out_dir/$name.pdfa-2b-ua-1.raw.pdf" pdf/a-2b+pdf/ua-1 --compression none
  pdfa_files+=("$name.pdfa-2b.pdf" "$name.pdfa-2b-ua-1.pdf" "$name.pdfa-2b-ua-1.raw.pdf")
  ua_files+=("$name.pdfa-2b-ua-1.pdf" "$name.pdfa-2b-ua-1.raw.pdf")
done

# The public benchmark corpus (bench/corpus/*.html, synthetic documents of
# ten kinds) is rendered once, claiming both standards, and checked as both.
for html in "$root"/bench/corpus/*.html; do
  name=corpus-$(basename "$html" .html)
  render "$html" "$out_dir/$name.pdfa-2b-ua-1.pdf" pdf/a-2b+pdf/ua-1
  pdfa_files+=("$name.pdfa-2b-ua-1.pdf")
  ua_files+=("$name.pdfa-2b-ua-1.pdf")
done

if $render_only; then
  echo "render only: PDFs in $out_dir"
  exit 0
fi

# ---- validate --------------------------------------------------------------

# Runs veraPDF on files of $out_dir (given relative to it), XML on stdout.
# With Docker, $out_dir is mounted read-only at /data.
verapdf() {
  if [[ -n ${VERAPDF:-} ]] || command -v verapdf >/dev/null 2>&1; then
    local cli=${VERAPDF:-verapdf} args=() file
    for file in "${@:3}"; do args+=("$out_dir/$file"); done
    "$cli" "$1" "$2" --format xml "${args[@]}"
  else
    local args=() file
    for file in "${@:3}"; do args+=("/data/$file"); done
    docker run --rm -v "$out_dir:/data:ro" "${VERAPDF_IMAGE:-verapdf/cli:latest}" \
      "$1" "$2" --format xml "${args[@]}"
  fi
}

# Checks one veraPDF XML report: exactly EXPECTED validation reports, all
# compliant. Prints the failed rules of non-compliant files.
check_report() { # REPORT EXPECTED
  python3 -I - "$1" "$2" <<'PY'
import sys
import xml.etree.ElementTree as ET

path, expected = sys.argv[1], int(sys.argv[2])
try:
    tree = ET.parse(path)
except ET.ParseError as error:
    sys.exit(f"{path}: not an XML report ({error})")

failed = False
reports = 0
for job in tree.iter("job"):
    name = job.findtext("item/name", default="?").rsplit("/", 1)[-1]
    report = job.find("validationReport")
    if report is None:
        failed = True
        message = job.findtext(".//exceptionMessage") or "no validation report"
        print(f"  ERROR {name}: {message}")
        continue
    reports += 1
    profile = report.get("profileName", "?")
    if report.get("isCompliant") == "true":
        print(f"  ok    {name}: {profile}")
        continue
    failed = True
    print(f"  FAIL  {name}: {profile}")
    for rule in report.iter("rule"):
        if rule.get("status") != "failed":
            continue
        clause = f"{rule.get('specification')} {rule.get('clause')}-{rule.get('testNumber')}"
        description = " ".join((rule.findtext("description") or "").split())
        print(f"        {clause} ({rule.get('failedChecks')} checks): {description}")
        for check in list(rule.iter("check"))[:3]:
            context = check.findtext("context") or ""
            message = " ".join((check.findtext("errorMessage") or "").split())
            print(f"          at {context}: {message}")

if reports != expected:
    failed = True
    print(f"  expected {expected} validation reports, got {reports}")
sys.exit(1 if failed else 0)
PY
}

status=0
validate() { # FLAVOUR FILE...
  local flavour=$1 report="$out_dir/reports/verapdf-$1.xml" code=0
  shift
  echo "veraPDF --flavour $flavour on $# files"
  verapdf --flavour "$flavour" "$@" >"$report" || code=$?
  case $code in
    0 | 1) ;; # 1 = non-compliant: the report says which file and why
    *) echo "  veraPDF failed with exit code $code (see $report)" >&2; status=1 ;;
  esac
  check_report "$report" $# || status=1
  # Belt and braces: the exit code must agree with the report.
  if ((code == 1)); then status=1; fi
}

validate 2b "${pdfa_files[@]}"
validate ua1 "${ua_files[@]}"

if ((status == 0)); then
  echo "all files conform; reports in $out_dir/reports"
else
  echo "conformance check failed; reports in $out_dir/reports" >&2
fi
exit $status
