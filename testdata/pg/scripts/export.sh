#!/usr/bin/env bash
# td-export 로 shop DB 의 모든 스키마를 SQL·Markdown 으로 내보낸다.
# 사용: export.sh <pg-major> <v1|v2>    (컨테이너 tdm-pg-sample-<pg-major>, 포트 554<pg-major>)
set -euo pipefail

pg="$1"
ver="$2"
TD="${TD_EXPORT:-td-export}"
td_ver="$("$TD" --version | awk '{print $2}')"
out="/tmp/pg-samples/td-export-$td_ver/pg$pg/$ver"
log_dir="/tmp/pg-samples/logs"
mkdir -p "$out" "$log_dir"

# 비밀번호는 컨테이너 환경변수에서 읽어 환경변수로만 넘긴다 (화면 출력·파일 기록 없음)
TD_EXPORT_PASSWORD="$(docker exec "tdm-pg-sample-$pg" printenv POSTGRES_PASSWORD)"
export TD_EXPORT_PASSWORD

for fmt in sql markdown; do
  log="$log_dir/td-export-pg$pg-$ver-$fmt.log"
  # --target-db·--except-tables 를 주지 않으면 프롬프트가 뜬다. 빈 줄 두 개 = 전체 스키마, 제외 없음
  if printf '\n\n' | "$TD" --db-type postgresql --endpoint 127.0.0.1 --port "554$pg" \
       --user postgres --database shop --ssl-mode disable \
       --output "$fmt" --output-dir "$out" > "$log" 2>&1; then
    echo "pg$pg $ver $fmt: OK"
  else
    echo "pg$pg $ver $fmt: FAILED (exit $?) — see $log"
  fi
done
