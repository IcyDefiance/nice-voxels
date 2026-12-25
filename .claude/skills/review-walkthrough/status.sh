#!/usr/bin/env bash
# Shows how far the review walkthrough is, and which files need attention.
# Takes another checklist as an optional argument.
set -euo pipefail

list=$(realpath "${1:-$(dirname "$0")/checklist.md}")
cd "$(git -C "$(dirname "$0")" rev-parse --show-toplevel)"

entry='^- \[([ ~x])\] ([^ ,]+\.rs)(.*)$'
total=0 done=0 next='' notes='' listed=$'\n'

while IFS= read -r line; do
    [[ $line =~ $entry ]] || continue
    state=${BASH_REMATCH[1]} file=${BASH_REMATCH[2]} rest=${BASH_REMATCH[3]}
    total=$((total + 1))
    listed+="$file"$'\n'

    if [[ ! -f $file ]]; then
        notes+="Missing: $file"$'\n'
        continue
    fi
    case $state in
    ' ') next=${next:-$file} ;;
    '~') notes+="In progress: $file$rest"$'\n' ;;
    x)
        done=$((done + 1))
        hash=${rest# @ }
        if [[ ! $hash =~ ^[0-9a-f]{12,}$ ]]; then
            notes+="No valid hash: $file"$'\n'
        elif [[ $(git hash-object "$file") != "$hash"* ]]; then
            notes+="Changed since review: $file (reviewed at $hash)"$'\n'
        fi
        ;;
    esac
done <"$list"

# Includes new files that aren't committed yet, but not deleted ones.
while IFS= read -r file; do
    if [[ -f $file && $listed != *$'\n'"$file"$'\n'* ]]; then
        notes+="Not in the checklist: $file"$'\n'
    fi
done < <(git ls-files --cached --others --exclude-standard '*.rs')

echo "Reviewed: $done of $total files"
echo "Next: ${next:-none}"
printf '%s' "$notes"
