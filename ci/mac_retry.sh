#!/usr/bin/env bash
# Rerun a CI run's job that GitHub gave up on because it had no free machine, nearly always the
# macOS build. Any other failure, and a job a newer push cancelled, is left as it is.
#
#   ci/mac_retry.sh <run id>              # watch the run, up to 4 retries (mac-retry.yml)
#   ci/mac_retry.sh --lost <run id> <n>   # only print such a job's id in attempt n
#
# One process watches the run to its end, because an attempt started with a workflow's own token
# may not start this workflow again. Needs GH_TOKEN and GITHUB_REPOSITORY.
set -euo pipefail
api="repos/$GITHUB_REPOSITORY"

lost() {
  local job
  for job in $(gh api "$api/actions/runs/$1/attempts/$2/jobs?per_page=100" -q '.jobs[] | select(.conclusion == "cancelled").id'); do
    # Only this note tells it from a job cancelled by a newer push: neither ever had a runner.
    if [ "$(gh api "$api/check-runs/$job/annotations" \
      -q 'any(.[]; .message | contains("not acquired by Runner of type hosted"))')" = true ]; then
      echo "$job"
      return
    fi
  done
}
if [ "$1" = --lost ]; then
  lost "$2" "$3"
  exit
fi

run=$1
state() { gh api "$api/actions/runs/$run" -q '"\(.run_attempt) \(.status) \(.event) \(.head_sha)"'; }
next=1
for _ in 1 2 3 4; do
  while read -r attempt status event sha <<< "$(state)"; [ "$status" != completed ] || [ "$attempt" -lt $next ]; do sleep 60; done
  job=$(lost "$run" "$attempt")
  [ -n "$job" ] || { echo "attempt $attempt: no job lost for want of a machine"; exit; }
  sleep 600
  # A rerun of a PR's older commit would cancel the run of its newest one (ci.yml, concurrency).
  if [ "$event" = pull_request ] &&
    [ "$(gh api "$api/commits/$sha/pulls" -q "any(.[]; .state == \"open\" and .head.sha == \"$sha\")")" != true ]; then
    echo "$sha is no longer the head of an open pull request"
    exit
  fi
  # Unless someone reran it meanwhile.
  if [ "$(state)" = "$attempt $status $event $sha" ]; then
    echo "attempt $attempt: job $job never got a machine, running it again"
    gh api -X POST "$api/actions/jobs/$job/rerun"
  fi
  next=$((attempt + 1))
done
