#!/usr/bin/env bash
# GitHub(푸시 미러)에 올라온 릴리스를 Gitea 에 똑같이 만든다. Gitea Actions 에서 돈다.
# 사용법: sync-github-releases.sh [기다릴 태그]
#   태그를 주면 GitHub 에 그 릴리스가 나올 때까지 기다린다. 그다음 Gitea 에 없거나 파일 수가 다른 릴리스를 모두 복사한다.
# 필요한 환경 변수: MIRROR_REPOSITORY, GITHUB_SERVER_URL, GITHUB_REPOSITORY, GITEA_TOKEN, GH_TOKEN(조회 한도용)
set -euo pipefail

WAIT_SECONDS=30
WAIT_LIMIT=120 # 30초 × 120 = 1시간
wait_tag="${1:-}"
github="https://api.github.com/repos/$MIRROR_REPOSITORY"
gitea="$GITHUB_SERVER_URL/api/v1/repos/$GITHUB_REPOSITORY/releases"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

gh_curl() { curl -sS --retry 3 -H "Authorization: Bearer $GH_TOKEN" "$@"; }
gt_curl() { curl -sS --retry 3 -H "Authorization: token $GITEA_TOKEN" "$@"; }

if [ -n "$wait_tag" ]; then
  for ((i = 1; ; i++)); do
    status="$(gh_curl -o /dev/null -w '%{http_code}' "$github/releases/tags/$wait_tag")"
    [ "$status" = 200 ] && break
    [ "$status" = 404 ] || { echo "::error::GitHub 릴리스를 확인하지 못했습니다: HTTP $status"; exit 1; }
    # 빌드가 이미 실패했으면 시간 초과까지 러너를 붙잡지 않는다
    failed="$(gh_curl --fail-with-body "$github/actions/runs?event=push&branch=$wait_tag&per_page=20" |
      jq -r '[.workflow_runs[] | select(.conclusion == "failure" or .conclusion == "cancelled")][0].html_url // empty')"
    [ -z "$failed" ] || { echo "::error::GitHub 빌드가 실패했습니다: $failed"; exit 1; }
    ((i < WAIT_LIMIT)) || { echo "::error::$wait_tag 릴리스가 1시간 안에 나오지 않았습니다"; exit 1; }
    sleep "$WAIT_SECONDS"
  done
fi

for ((page = 1; ; page++)); do
  gh_curl --fail-with-body "$github/releases?per_page=100&page=$page" > "$work/page.json"
  jq -c '.[] | select(.draft | not)' "$work/page.json" >> "$work/releases.jsonl"
  [ "$(jq length "$work/page.json")" -eq 100 ] || break
done

# 오래된 것부터 만든다
tail -r "$work/releases.jsonl" > "$work/ordered.jsonl" 2>/dev/null || tac "$work/releases.jsonl" > "$work/ordered.jsonl"
while read -r release; do
  tag="$(jq -r .tag_name <<< "$release")"
  want="$(jq '.assets | length' <<< "$release")"
  status="$(gt_curl -o "$work/old.json" -w '%{http_code}' "$gitea/tags/$tag")"
  case "$status" in
    200)
      [ "$(jq '.assets | length' "$work/old.json")" -eq "$want" ] && continue
      # 앞선 실행이 도중에 끊긴 릴리스다. 지우고 다시 만든다(태그는 남는다)
      gt_curl --fail-with-body -X DELETE "$gitea/$(jq -r .id "$work/old.json")"
      ;;
    404) ;;
    *) echo "::error::Gitea 릴리스를 확인하지 못했습니다: $tag HTTP $status"; exit 1 ;;
  esac

  rm -rf "$work/assets" && mkdir "$work/assets"
  while IFS=$'\t' read -r name url; do
    curl -fsSL --retry 3 -o "$work/assets/$name" "$url" < /dev/null
  done < <(jq -r '.assets[] | [.name, .browser_download_url] | @tsv' <<< "$release")

  id="$(jq '{tag_name, name: (.name // .tag_name), body: (.body // ""), prerelease}' <<< "$release" |
    gt_curl --fail-with-body -X POST -H 'Content-Type: application/json' -d @- "$gitea" | jq -er .id)"
  for file in "$work"/assets/*; do
    [ -e "$file" ] || continue
    gt_curl --fail-with-body -o /dev/null -X POST -F "attachment=@$file" "$gitea/$id/assets?name=$(jq -rn --arg n "$(basename "$file")" '$n | @uri')" < /dev/null
  done
  echo "복사함 $tag (파일 $want개)"
done < "$work/ordered.jsonl"
