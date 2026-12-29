#!/bin/bash
# Weekly upstream sync: main mirrors upstream, port branches merge main.
set -e
cd "$(dirname "$0")/.."
git fetch upstream
git checkout main
git merge --ff-only upstream/main
git push origin main
for b in mac-port android-port; do
  git checkout $b
  if git merge main --no-edit; then
    git push origin $b
    echo "OK $b synced"
  else
    echo "CONFLICT $b needs manual resolve"
    git merge --abort
  fi
done
