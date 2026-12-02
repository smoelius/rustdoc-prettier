#! /bin/bash

# set -x
set -euo pipefail

JOBS="repos/$GITHUB_REPOSITORY/actions/runs/$GITHUB_RUN_ID/jobs?filter=latest"

gh api --paginate "$JOBS" --jq '.jobs[] | select(.name | startswith("test (")) | .id' > job-ids.txt

test -s job-ids.txt

cat job-ids.txt |
while read -r id; do
    gh api --allow-escape-sequences "repos/$GITHUB_REPOSITORY/actions/jobs/$id/logs" > job.log
    if grep 'test [^ ]* has been running for over 60 seconds' job.log; then
        URL="$GITHUB_SERVER_URL/$GITHUB_REPOSITORY/actions/runs/$GITHUB_RUN_ID/job/$id"
        echo "Slow test in $URL"
        exit 1
    fi
done
